//! greetd's wire format (a native-endian u32 length, then UTF-8 JSON), a
//! blocking client, and a worker thread so the compositor never waits on PAM.

use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::mpsc,
};

use smithay::reexports::calloop::channel::Sender as LoopSender;

use crate::model::greeter::protocol::{Request, Response};

/// Largest reply we accept; greetd's own limit is far below this.
const MAX_LEN: usize = 65_536;

/// Overwrite `buf` in a way the optimiser may not drop.
fn wipe(buf: &mut [u8]) {
    buf.fill(0);
    std::hint::black_box(&*buf);
}

/// Vec writer that refuses to grow past its capacity, so it can never
/// reallocate (and leave an unwiped copy behind).
struct Capped<'a>(&'a mut Vec<u8>);

impl Write for Capped<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.0.len() + buf.len() > self.0.capacity() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "request too long",
            ));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn write_message<W: Write>(w: &mut W, req: &Request) -> io::Result<()> {
    // One buffer, big enough that serialising never reallocates (a realloc
    // would leave an unwiped copy of the password behind).
    let mut msg = Vec::with_capacity(MAX_LEN + 4);
    msg.extend_from_slice(&[0; 4]);
    let result = serde_json::to_writer(Capped(&mut msg), req)
        .map_err(io::Error::other)
        .and_then(|()| {
            let len = u32::try_from(msg.len() - 4)
                .ok()
                .filter(|&n| n as usize <= MAX_LEN)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "request too long"))?;
            msg[..4].copy_from_slice(&len.to_ne_bytes());
            w.write_all(&msg)?;
            w.flush()
        });
    wipe(&mut msg);
    result
}

/// Zero the typed password inside a request once it has been sent. Returns
/// the zeroed bytes' length (the buffer is then dropped).
fn wipe_request(req: Request) -> usize {
    if let Request::PostAuthMessageResponse { response: Some(s) } = req {
        let mut bytes = s.into_bytes();
        wipe(&mut bytes);
        return bytes.iter().filter(|&&b| b == 0).count();
    }
    0
}

pub fn read_message<R: Read>(r: &mut R) -> io::Result<Response> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "greetd reply too long",
        ));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub struct Client {
    stream: UnixStream,
}

impl Client {
    pub fn connect(path: &Path) -> io::Result<Client> {
        Ok(Client {
            stream: UnixStream::connect(path)?,
        })
    }

    pub fn request(&mut self, req: &Request) -> io::Result<Response> {
        write_message(&mut self.stream, req)?;
        read_message(&mut self.stream)
    }
}

#[derive(Debug)]
pub enum Reply {
    Response(Response),
    Failed(String),
}

/// Start the "greetd" thread: connect once, then answer each request, in
/// order, with one reply. Any I/O error sends `Reply::Failed` and ends it.
pub fn spawn_worker(path: PathBuf, replies: LoopSender<Reply>) -> mpsc::Sender<Request> {
    let (tx, rx) = mpsc::channel::<Request>();
    let spawned = std::thread::Builder::new().name("greetd".into()).spawn({
        let replies = replies.clone();
        move || {
            let mut client = match Client::connect(&path) {
                Ok(c) => c,
                Err(e) => {
                    let _ = replies.send(Reply::Failed(format!("connect: {e}")));
                    return;
                }
            };
            while let Ok(req) = rx.recv() {
                let result = client.request(&req);
                wipe_request(req);
                match result {
                    Ok(resp) => {
                        if replies.send(Reply::Response(resp)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = replies.send(Reply::Failed(e.to_string()));
                        return;
                    }
                }
            }
        }
    });
    if let Err(e) = spawned {
        let _ = replies.send(Reply::Failed(format!("thread: {e}")));
    }
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::greeter::protocol::{AuthMessageType, ErrorType};
    use serde_json::{Value, json};
    use std::os::unix::net::UnixListener;

    fn encoded(req: &Request) -> (u32, Value) {
        let mut buf = Vec::new();
        write_message(&mut buf, req).unwrap();
        let len = u32::from_ne_bytes(buf[..4].try_into().unwrap());
        (len, serde_json::from_slice(&buf[4..]).unwrap())
    }

    #[test]
    fn requests_encode_as_greetd_expects() {
        let (len, v) = encoded(&Request::CreateSession {
            username: "me".into(),
        });
        assert_eq!(len, 41);
        assert_eq!(v, json!({"type":"create_session","username":"me"}));
        assert_eq!(
            encoded(&Request::CancelSession).1,
            json!({"type":"cancel_session"})
        );
        assert_eq!(
            encoded(&Request::PostAuthMessageResponse { response: None }).1,
            json!({"type":"post_auth_message_response","response":null})
        );
        assert_eq!(
            encoded(&Request::StartSession {
                cmd: vec!["a".into(), "b".into()],
                env: vec![]
            })
            .1,
            json!({"type":"start_session","cmd":["a","b"],"env":[]})
        );
    }

    fn frame(v: Value) -> Vec<u8> {
        let body = serde_json::to_vec(&v).unwrap();
        let mut out = (body.len() as u32).to_ne_bytes().to_vec();
        out.extend(body);
        out
    }

    fn decode(v: Value) -> Response {
        read_message(&mut frame(v).as_slice()).unwrap()
    }

    #[test]
    fn every_reply_kind_decodes() {
        assert_eq!(decode(json!({"type":"success"})), Response::Success);
        assert_eq!(
            decode(json!({"type":"error","error_type":"auth_error","description":"no"})),
            Response::Error {
                error_type: ErrorType::AuthError,
                description: "no".into()
            }
        );
        for (name, kind) in [
            ("secret", AuthMessageType::Secret),
            ("visible", AuthMessageType::Visible),
            ("info", AuthMessageType::Info),
            ("error", AuthMessageType::Error),
        ] {
            assert_eq!(
                decode(json!({"type":"auth_message","auth_message_type":name,"auth_message":"hi"})),
                Response::AuthMessage {
                    auth_message_type: kind,
                    auth_message: "hi".into()
                }
            );
        }
    }

    #[test]
    fn an_oversized_or_cut_reply_is_an_error() {
        let big = 1_000_000u32.to_ne_bytes();
        let e = read_message(&mut big.as_slice()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        let mut cut = 10u32.to_ne_bytes().to_vec();
        cut.extend_from_slice(b"{\"ty");
        let e = read_message(&mut cut.as_slice()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn wiping_a_request_zeroes_the_password() {
        let req = Request::PostAuthMessageResponse {
            response: Some("pä ss".into()),
        };
        assert_eq!(wipe_request(req), "pä ss".len());
        assert_eq!(wipe_request(Request::CancelSession), 0);
    }

    #[test]
    fn an_oversized_request_is_refused_without_growing() {
        let req = Request::PostAuthMessageResponse {
            response: Some("x".repeat(MAX_LEN + 10)),
        };
        let mut out = Vec::new();
        assert!(write_message(&mut out, &req).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn request_debug_hides_the_password() {
        let s = format!(
            "{:?}",
            Request::PostAuthMessageResponse {
                response: Some("pä ss".into())
            }
        );
        assert!(!s.contains("pä"));
        assert!(s.contains("<hidden>"));
    }

    #[test]
    fn the_worker_answers_in_order_and_reports_a_lost_socket() {
        let dir = std::env::temp_dir().join(format!("meniscus-ipc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("greetd.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            for _ in 0..2 {
                let mut len = [0u8; 4];
                s.read_exact(&mut len).unwrap();
                let mut body = vec![0u8; u32::from_ne_bytes(len) as usize];
                s.read_exact(&mut body).unwrap();
                s.write_all(&frame(json!({"type":"success"}))).unwrap();
            }
        });
        let (tx, rx) = smithay::reexports::calloop::channel::channel();
        let requests = spawn_worker(path.clone(), tx);
        let recv = || {
            let t = std::time::Instant::now();
            loop {
                match rx.try_recv() {
                    Ok(r) => return r,
                    Err(_) if t.elapsed().as_secs() < 5 => {
                        std::thread::sleep(std::time::Duration::from_millis(5))
                    }
                    Err(e) => panic!("no reply: {e:?}"),
                }
            }
        };
        for _ in 0..2 {
            requests.send(Request::CancelSession).unwrap();
            assert!(matches!(recv(), Reply::Response(Response::Success)));
        }
        server.join().unwrap();
        requests.send(Request::CancelSession).unwrap();
        assert!(matches!(recv(), Reply::Failed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
