//! The lock screen's password check: PAM, spoken to as if it were greetd,
//! so the login screen's conversation (`model::greeter::flow`) runs
//! unchanged. A worker thread answers each `Request` with one `Response`:
//!
//! - `CreateSession` runs `pam_authenticate` + `pam_acct_mgmt` right there.
//!   Each PAM question is sent as an `AuthMessage`, and the thread waits for
//!   the `PostAuthMessageResponse` that answers it. The end is `Success`
//!   or an `AuthError`.
//! - `StartSession` is `Success`: the shell unlocks.
//! - `CancelSession` is `Success`; mid-conversation it ends PAM first.
//!
//! libpam is opened at run time (`dlopen`), so building needs no PAM
//! headers. Its calls are the only `unsafe` here.

#![allow(unsafe_code)]

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    sync::mpsc,
};

use smithay::reexports::calloop::channel::Sender as LoopSender;

use super::ipc::Reply;
use crate::model::greeter::protocol::{AuthMessageType, ErrorType, Request, Response};

/// The PAM service: Safyre's own if installed, else `login` (what swaylock
/// uses). Never one that is missing: PAM would fall back to `other`, which
/// refuses everyone, and nobody could unlock.
pub fn service() -> &'static str {
    if std::path::Path::new("/etc/pam.d/meniscus-lock").exists() {
        "meniscus-lock"
    } else {
        "login"
    }
}

const PAM_SUCCESS: c_int = 0;
const PAM_CONV_ERR: c_int = 19;
const PAM_BUF_ERR: c_int = 5;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConvFn = unsafe extern "C" fn(
    c_int,
    *mut *const PamMessage,
    *mut *mut PamResponse,
    *mut c_void,
) -> c_int;

#[repr(C)]
struct PamConv {
    conv: ConvFn,
    appdata_ptr: *mut c_void,
}

type StartFn =
    unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *mut *mut c_void) -> c_int;
type HandleFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

struct Pam {
    _lib: libloading::Library,
    start: StartFn,
    authenticate: HandleFn,
    acct_mgmt: HandleFn,
    end: HandleFn,
}

impl Pam {
    fn open() -> Result<Pam, String> {
        // SAFETY: libpam's initialisers have no requirements; the symbols
        // are typed as in <security/pam_appl.h>.
        unsafe {
            let lib = libloading::Library::new("libpam.so.0").map_err(|e| e.to_string())?;
            let start = *lib
                .get::<StartFn>(b"pam_start\0")
                .map_err(|e| e.to_string())?;
            let authenticate = *lib
                .get::<HandleFn>(b"pam_authenticate\0")
                .map_err(|e| e.to_string())?;
            let acct_mgmt = *lib
                .get::<HandleFn>(b"pam_acct_mgmt\0")
                .map_err(|e| e.to_string())?;
            let end = *lib
                .get::<HandleFn>(b"pam_end\0")
                .map_err(|e| e.to_string())?;
            Ok(Pam {
                _lib: lib,
                start,
                authenticate,
                acct_mgmt,
                end,
            })
        }
    }
}

/// What the conversation callback needs: where questions go and answers
/// come from.
struct Talk<'a> {
    requests: &'a mpsc::Receiver<Request>,
    replies: &'a LoopSender<Reply>,
    /// A `CancelSession` arrived while PAM was asking.
    cancelled: bool,
    /// The shell went away.
    gone: bool,
}

impl Talk<'_> {
    /// Ask one question; `None` ends the conversation (cancel or gone).
    fn ask(&mut self, kind: AuthMessageType, text: String) -> Option<Option<String>> {
        let sent = self.replies.send(Reply::Response(Response::AuthMessage {
            auth_message_type: kind,
            auth_message: text,
        }));
        if sent.is_err() {
            self.gone = true;
            return None;
        }
        match self.requests.recv() {
            Ok(Request::PostAuthMessageResponse { response }) => Some(response),
            Ok(Request::CancelSession) => {
                self.cancelled = true;
                None
            }
            // Nothing else is sent mid-conversation; treat it as a cancel
            // (its reply is the cancel's).
            Ok(other) => {
                wipe(other);
                self.cancelled = true;
                None
            }
            Err(_) => {
                self.gone = true;
                None
            }
        }
    }
}

/// A copy of `s` in memory PAM frees with `free`.
fn malloc_str(s: &str) -> *mut c_char {
    let bytes = s.as_bytes();
    // SAFETY: a fresh allocation of len+1 bytes, filled and NUL-ended.
    unsafe {
        let p = libc::malloc(bytes.len() + 1) as *mut u8;
        if p.is_null() {
            return std::ptr::null_mut();
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        *p.add(bytes.len()) = 0;
        p as *mut c_char
    }
}

unsafe extern "C" fn converse(
    n: c_int,
    msgs: *mut *const PamMessage,
    out: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    if n <= 0 || msgs.is_null() || out.is_null() || data.is_null() {
        return PAM_CONV_ERR;
    }
    let n = n as usize;
    // SAFETY: `data` is the `Talk` `authenticate` passed to pam_start, alive
    // for the whole PAM call; PAM hands `n` valid messages (Linux-PAM's
    // layout: an array of pointers).
    unsafe {
        let talk = &mut *(data as *mut Talk);
        let answers = libc::calloc(n, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
        if answers.is_null() {
            return PAM_BUF_ERR;
        }
        for i in 0..n {
            let m = &**msgs.add(i);
            let text = if m.msg.is_null() {
                String::new()
            } else {
                CStr::from_ptr(m.msg).to_string_lossy().into_owned()
            };
            let kind = match m.msg_style {
                PAM_PROMPT_ECHO_OFF => AuthMessageType::Secret,
                PAM_PROMPT_ECHO_ON => AuthMessageType::Visible,
                PAM_ERROR_MSG => AuthMessageType::Error,
                _ => AuthMessageType::Info,
            };
            let Some(answer) = talk.ask(kind, text) else {
                free_answers(answers, i);
                return PAM_CONV_ERR;
            };
            if let Some(mut a) = answer {
                (*answers.add(i)).resp = malloc_str(&a);
                let mut bytes = std::mem::take(&mut a).into_bytes();
                bytes.fill(0);
                std::hint::black_box(&bytes);
            }
        }
        *out = answers;
    }
    PAM_SUCCESS
}

/// Free the first `filled` answers (zeroed) and the array.
unsafe fn free_answers(answers: *mut PamResponse, filled: usize) {
    // SAFETY: called by `converse` with its own calloc'd array.
    unsafe {
        for i in 0..filled {
            let r = (*answers.add(i)).resp;
            if !r.is_null() {
                let len = libc::strlen(r);
                std::ptr::write_bytes(r, 0, len);
                libc::free(r as *mut c_void);
            }
        }
        libc::free(answers as *mut c_void);
    }
}

/// The end of one `CreateSession`: what to reply, or nothing (the cancel
/// that ended it gets the reply, or the shell is gone).
fn authenticate(
    pam: &Pam,
    service: &str,
    user: &str,
    requests: &mpsc::Receiver<Request>,
    replies: &LoopSender<Reply>,
) -> Option<Response> {
    let (Ok(c_service), Ok(c_user)) = (CString::new(service), CString::new(user)) else {
        return Some(auth_error("Not a user name"));
    };
    let mut talk = Talk {
        requests,
        replies,
        cancelled: false,
        gone: false,
    };
    let conv = PamConv {
        conv: converse,
        appdata_ptr: &mut talk as *mut Talk as *mut c_void,
    };
    let mut handle: *mut c_void = std::ptr::null_mut();
    // SAFETY: valid C strings, a conversation that outlives the handle, and
    // the handle ended before returning.
    let code = unsafe {
        let started = (pam.start)(c_service.as_ptr(), c_user.as_ptr(), &conv, &mut handle);
        if started != PAM_SUCCESS || handle.is_null() {
            return Some(Response::Error {
                error_type: ErrorType::Error,
                description: "The password check isn't working".into(),
            });
        }
        let mut code = (pam.authenticate)(handle, 0);
        if code == PAM_SUCCESS {
            code = (pam.acct_mgmt)(handle, 0);
        }
        (pam.end)(handle, code);
        code
    };
    if talk.gone {
        return None;
    }
    if talk.cancelled {
        return Some(Response::Success);
    }
    Some(if code == PAM_SUCCESS {
        Response::Success
    } else {
        auth_error("Authentication failed")
    })
}

fn auth_error(why: &str) -> Response {
    Response::Error {
        error_type: ErrorType::AuthError,
        description: why.into(),
    }
}

fn wipe(req: Request) {
    if let Request::PostAuthMessageResponse { response: Some(s) } = req {
        let mut bytes = s.into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// Start the PAM thread for `service`. Same shape as `ipc::spawn_worker`:
/// any failure to start sends `Reply::Failed`.
pub fn spawn_worker(service: &'static str, replies: LoopSender<Reply>) -> mpsc::Sender<Request> {
    let (tx, rx) = mpsc::channel::<Request>();
    let spawned = std::thread::Builder::new().name("pam".into()).spawn({
        let replies = replies.clone();
        move || {
            let pam = match Pam::open() {
                Ok(p) => p,
                Err(e) => {
                    let _ = replies.send(Reply::Failed(format!("libpam: {e}")));
                    return;
                }
            };
            while let Ok(req) = rx.recv() {
                let answer = match req {
                    Request::CreateSession { username } => {
                        match authenticate(&pam, service, &username, &rx, &replies) {
                            Some(r) => r,
                            None => return,
                        }
                    }
                    Request::StartSession { .. } | Request::CancelSession => Response::Success,
                    // An answer with no question open: nothing to check.
                    other @ Request::PostAuthMessageResponse { .. } => {
                        wipe(other);
                        auth_error("Authentication failed")
                    }
                };
                if replies.send(Reply::Response(answer)).is_err() {
                    return;
                }
            }
        }
    });
    if let Err(err) = spawned {
        let _ = replies.send(Reply::Failed(format!("thread: {err}")));
    }
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::calloop::{EventLoop, channel};

    /// Real PAM, the current user, a wrong password: an AuthError, after
    /// the password question. Ignored: it touches the system (one failed
    /// try shows in faillock). Run with `--ignored` by hand.
    #[test]
    #[ignore]
    fn a_wrong_password_is_an_auth_error() {
        let user = std::env::var("USER").unwrap();
        let (tx, rx) = channel::channel();
        let mut lp: EventLoop<Vec<Reply>> = EventLoop::try_new().unwrap();
        lp.handle()
            .insert_source(rx, |e, _, got| {
                if let channel::Event::Msg(r) = e {
                    got.push(r)
                }
            })
            .unwrap();
        let requests = spawn_worker(service(), tx);
        let mut got = Vec::new();
        requests
            .send(Request::CreateSession { username: user })
            .unwrap();
        let wait = |lp: &mut EventLoop<Vec<Reply>>, got: &mut Vec<Reply>, n: usize| {
            for _ in 0..200 {
                if got.len() >= n {
                    return;
                }
                lp.dispatch(Some(std::time::Duration::from_millis(50)), got)
                    .unwrap();
            }
            panic!("no reply: {got:?}");
        };
        wait(&mut lp, &mut got, 1);
        assert!(
            matches!(
                got[0],
                Reply::Response(Response::AuthMessage {
                    auth_message_type: AuthMessageType::Secret,
                    ..
                })
            ),
            "{got:?}"
        );
        requests
            .send(Request::PostAuthMessageResponse {
                response: Some("definitely-not-the-password".into()),
            })
            .unwrap();
        wait(&mut lp, &mut got, 2);
        assert!(
            matches!(
                got[1],
                Reply::Response(Response::Error {
                    error_type: ErrorType::AuthError,
                    ..
                })
            ),
            "{got:?}"
        );
    }
}
