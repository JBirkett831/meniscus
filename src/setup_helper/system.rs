//! The real commands behind [`System`]: every one runs with an argument
//! list (never a shell), in the C locale, and every secret goes over stdin.
//!
//! - NetworkManager may still be starting at the earliest boot: before the
//!   first online check or network list of the process, `nm-online -s -q -t
//!   15` waits (at most 15 s) for its startup to finish. Its answer is
//!   ignored; this happens once per process.
//! - Online: `nmcli -t -f CONNECTIVITY general` says `full`.
//! - Networks: `nmcli -t -f SSID,SECURITY,SIGNAL device wifi list --rescan yes`.
//!   An empty list (or a failure) is tried again, up to 3 times in all, 3 s
//!   apart: the Wi-Fi device may not be up yet.
//! - Joining an open network: `nmcli --wait 20 device wifi connect <ssid>`.
//! - Joining a secured network: `nmcli --ask` needs a terminal, so the
//!   password can't go that way, and it must never be in argv (any local
//!   user can read another process's argv). Instead:
//!   1. `nmcli connection add type wifi con-name <ssid> ssid <ssid>
//!      wifi-sec.key-mgmt wpa-psk wifi-sec.psk-flags 0` makes the network
//!      without its password (flags 0: NetworkManager keeps the password
//!      once given). A network the last list showed as WPA3 without WPA2
//!      gets `wifi-sec.key-mgmt sae` instead;
//!   2. `nmcli --wait 20 connection up uuid <uuid> passwd-file /dev/stdin`
//!      with `802-11-wireless-security.psk:<password>` on stdin;
//!   3. if that fails, `nmcli connection delete uuid <uuid>` so no
//!      half-made network is left behind.
//!
//!   None of this can be tried on the build machine; the first real check is
//!   the VM test.
//! - Account: `useradd -m -G wheel -c <display> <account>`, then `chpasswd`
//!   with `account:password` on stdin. If `chpasswd` fails the account is
//!   removed again (`userdel -r <account>`), so no one is left with an
//!   account they can't log in to.
//! - Time zone: `curl -fsS --max-time 8 https://geoip.fedoraproject.org/city`
//!   (its JSON `time_zone`), `timedatectl set-timezone <tz>`.

use std::{
    collections::HashSet,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Mutex, Once},
    time::Duration,
};

use super::{System, check_ssid, valid_tz, wipe_bytes};
use crate::model::{
    greeter::users::{User, login_range, parse_passwd},
    setup::protocol::Network,
};

/// The location service (Fedora's own, the one Anaconda uses).
pub const GEOIP: &str = "https://geoip.fedoraproject.org/city";
/// Network list tries in all, and the wait between two of them.
const WIFI_TRIES: u32 = 3;
const WIFI_RETRY_EVERY: Duration = Duration::from_secs(3);

/// Runs a program. Tests replace it so nothing real runs.
pub trait Run: Send + Sync {
    /// Run `program` with `args`, feeding it `stdin` if given. Its stdout on
    /// success; otherwise why it failed (its last line of stderr).
    fn run(&self, program: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String>;
}

/// Runs the real program.
pub struct Host;

impl Run for Host {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C.UTF-8")
            .env_remove("LANGUAGE")
            .env_remove("LISTEN_PID")
            .env_remove("LISTEN_FDS")
            .env_remove("LISTEN_FDNAMES")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            // A failed write shows up as the program failing.
            let _ = pipe.write_all(input);
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("{program}: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().rev().find(|l| !l.trim().is_empty());
        Err(match last {
            Some(l) => format!("{program}: {}", l.trim()),
            None => format!("{program}: {}", out.status),
        })
    }
}

/// `prefix` + `secret` + `\n` in one buffer that never reallocates, for a
/// program's stdin. The caller wipes it.
fn secret_line(prefix: &str, secret: &str) -> Vec<u8> {
    let mut line = Vec::with_capacity(prefix.len() + secret.len() + 1);
    line.extend_from_slice(prefix.as_bytes());
    line.extend_from_slice(secret.as_bytes());
    line.push(b'\n');
    line
}

/// Waits; tests replace it so nothing really sleeps.
pub type Sleep = Box<dyn Fn(Duration) + Send + Sync>;

/// The computer as it is: files under `etc`/`zoneinfo`, programs through
/// `run`.
pub struct RealSystem {
    run: Box<dyn Run>,
    etc: PathBuf,
    zoneinfo: PathBuf,
    sleep: Sleep,
    /// `nm-online` has run (once per process, see the module notes).
    nm_started: Once,
    /// Names the last network list showed as WPA3 without WPA2.
    sae: Mutex<HashSet<String>>,
}

impl Default for RealSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl RealSystem {
    /// The real `/etc`, `/usr/share/zoneinfo` and programs.
    pub fn new() -> RealSystem {
        RealSystem::with(Box::new(Host), "/etc".into(), "/usr/share/zoneinfo".into())
    }

    pub fn with(run: Box<dyn Run>, etc: PathBuf, zoneinfo: PathBuf) -> RealSystem {
        RealSystem {
            run,
            etc,
            zoneinfo,
            sleep: Box::new(std::thread::sleep),
            nm_started: Once::new(),
            sae: Mutex::default(),
        }
    }

    /// Replace how it waits (for tests).
    pub fn with_sleep(mut self, sleep: Sleep) -> RealSystem {
        self.sleep = sleep;
        self
    }

    /// Wait (at most 15 s) for NetworkManager to finish starting, the first
    /// time only. Every other caller waits for that first one to finish.
    fn nm_startup(&self) {
        self.nm_started.call_once(|| {
            let _ = self.run.run("nm-online", &["-s", "-q", "-t", "15"], None);
        });
    }

    fn sae_names(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.sae.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self, name: &str) -> std::io::Result<String> {
        std::fs::read_to_string(self.etc.join(name))
    }

    /// The `greetd` user's uid, if there is one.
    pub fn greetd_uid(&self) -> Option<u32> {
        uid_of(&self.read("passwd").ok()?, "greetd")
    }

    fn nmcli(&self, args: &[&str]) -> Result<String, String> {
        self.run.run("nmcli", args, None)
    }

    fn join_secured(&self, ssid: &str, password: &str) -> Result<(), String> {
        let key_mgmt = if self.sae_names().contains(ssid) {
            "sae"
        } else {
            "wpa-psk"
        };
        let added = self.nmcli(&[
            "connection",
            "add",
            "type",
            "wifi",
            "con-name",
            ssid,
            "ssid",
            ssid,
            "wifi-sec.key-mgmt",
            key_mgmt,
            "wifi-sec.psk-flags",
            "0",
        ])?;
        let uuid =
            added_uuid(&added).ok_or_else(|| format!("nmcli: no uuid in {:?}", added.trim()))?;
        let input = secret_line("802-11-wireless-security.psk:", password);
        let up = self.run.run(
            "nmcli",
            &[
                "--wait",
                "20",
                "connection",
                "up",
                "uuid",
                &uuid,
                "passwd-file",
                "/dev/stdin",
            ],
            Some(&input),
        );
        wipe_bytes(input);
        if let Err(e) = up {
            let _ = self.nmcli(&["connection", "delete", "uuid", &uuid]);
            return Err(e);
        }
        Ok(())
    }
}

/// The uid of `name` in a passwd file.
pub fn uid_of(passwd: &str, name: &str) -> Option<u32> {
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 3 && f[0] == name).then(|| f[2].parse().ok())?
    })
}

/// The first field of every line of a passwd or group file.
pub fn first_fields(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter_map(|l| l.split(':').next())
        .map(str::trim)
        .filter(|n| !n.is_empty() && !n.starts_with('#'))
}

/// Split one line of `nmcli -t` output: `:` separates, `\` escapes the next
/// character.
pub fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.last_mut().expect("never empty").push(n);
                }
            }
            ':' => out.push(String::new()),
            c => out.last_mut().expect("never empty").push(c),
        }
    }
    out
}

/// `nmcli -t -f SSID,SECURITY,SIGNAL device wifi list`: one entry per name
/// (its strongest), hidden and unjoinable names left out, strongest first.
pub fn parse_wifi_list(text: &str) -> Vec<Network> {
    let mut out: Vec<Network> = Vec::new();
    for line in text.lines() {
        let f = fields(line);
        if f.len() < 3 || check_ssid(&f[0]).is_err() {
            continue;
        }
        let security = f[1].trim();
        let net = Network {
            ssid: f[0].clone(),
            secured: !security.is_empty() && security != "--",
            signal: f[2].trim().parse::<u8>().unwrap_or(0).min(100),
        };
        match out.iter_mut().find(|n| n.ssid == net.ssid) {
            Some(n) if n.signal < net.signal => *n = net,
            Some(_) => {}
            None => out.push(net),
        }
    }
    out.sort_by_key(|n| std::cmp::Reverse(n.signal));
    out
}

/// Names in an `nmcli -t -f SSID,SECURITY,...` list that offer WPA3 but not
/// WPA2 on any of their entries: those need `sae`, `wpa-psk` can't join them.
pub fn wpa3_only(text: &str) -> HashSet<String> {
    let (mut wpa3, mut wpa2) = (HashSet::new(), HashSet::new());
    for line in text.lines() {
        let f = fields(line);
        if f.len() < 2 {
            continue;
        }
        let words: Vec<&str> = f[1].split_whitespace().collect();
        if words.contains(&"WPA2") {
            wpa2.insert(f[0].clone());
        } else if words.contains(&"WPA3") {
            wpa3.insert(f[0].clone());
        }
    }
    wpa3.retain(|n| !wpa2.contains(n));
    wpa3
}

/// The uuid in `nmcli connection add`'s "Connection 'x' (uuid) successfully
/// added."
pub fn added_uuid(out: &str) -> Option<String> {
    let start = out.rfind('(')? + 1;
    let end = start + out[start..].find(')')?;
    let uuid = &out[start..end];
    (uuid.len() == 36 && uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        .then(|| uuid.to_string())
}

/// `time_zone` from the location service's JSON.
pub fn parse_time_zone(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v.get("time_zone")?.as_str().map(str::to_string)
}

impl System for RealSystem {
    /// Fails closed: if `/etc/passwd` can't be read, a stand-in person is
    /// returned so every request is refused.
    fn people(&self) -> Vec<User> {
        let passwd = match self.read("passwd") {
            Ok(p) => p,
            Err(e) => {
                return vec![User {
                    name: "?".into(),
                    display: format!("unreadable passwd: {e}"),
                    uid: 0,
                }];
            }
        };
        let defs = self.read("login.defs").unwrap_or_default();
        parse_passwd(&passwd, login_range(&defs))
    }

    /// Every user and group name: `useradd` also makes a group named after
    /// the account, and fails if one exists.
    fn passwd_names(&self) -> Vec<String> {
        ["passwd", "group"]
            .iter()
            .filter_map(|f| self.read(f).ok())
            .flat_map(|t| first_fields(&t).map(str::to_string).collect::<Vec<_>>())
            .collect()
    }

    fn online(&self) -> bool {
        self.nm_startup();
        self.nmcli(&["-t", "-f", "CONNECTIVITY", "general"])
            .is_ok_and(|o| o.trim() == "full")
    }

    /// Tried again while empty or failing (the Wi-Fi device may still be
    /// coming up), [`WIFI_TRIES`] times in all; then the last answer.
    fn wifi_list(&self) -> Result<Vec<Network>, String> {
        self.nm_startup();
        let mut last = Ok(Vec::new());
        for n in 0..WIFI_TRIES {
            if n > 0 {
                (self.sleep)(WIFI_RETRY_EVERY);
            }
            last = self
                .nmcli(&[
                    "-t",
                    "-f",
                    "SSID,SECURITY,SIGNAL",
                    "device",
                    "wifi",
                    "list",
                    "--rescan",
                    "yes",
                ])
                .map(|o| {
                    *self.sae_names() = wpa3_only(&o);
                    parse_wifi_list(&o)
                });
            if last.as_ref().is_ok_and(|l| !l.is_empty()) {
                break;
            }
        }
        last
    }

    fn wifi_join(&self, ssid: &str, password: Option<&str>) -> Result<(), String> {
        match password {
            Some(pw) => self.join_secured(ssid, pw),
            None => self
                .nmcli(&["--wait", "20", "device", "wifi", "connect", ssid])
                .map(drop),
        }
    }

    fn add_account(&self, account: &str, display: &str, password: &str) -> Result<(), String> {
        self.run.run(
            "useradd",
            &["-m", "-G", "wheel", "-c", display, account],
            None,
        )?;
        let input = secret_line(&format!("{account}:"), password);
        let set = self.run.run("chpasswd", &[], Some(&input));
        wipe_bytes(input);
        if let Err(e) = set {
            return Err(match self.run.run("userdel", &["-r", account], None) {
                Ok(_) => format!("{e} (account removed again)"),
                Err(e2) => format!("{e}; removing the account failed too: {e2}"),
            });
        }
        Ok(())
    }

    fn timezone_lookup(&self) -> Option<String> {
        let json = self
            .run
            .run("curl", &["-fsS", "--max-time", "8", GEOIP], None)
            .ok()?;
        parse_time_zone(&json)
    }

    fn set_timezone(&self, tz: &str) -> Result<(), String> {
        self.run
            .run("timedatectl", &["set-timezone", tz], None)
            .map(drop)
    }

    fn zone_exists(&self, tz: &str) -> bool {
        valid_tz(tz) && std::fs::metadata(self.zoneinfo.join(tz)).is_ok_and(|m| m.is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Calls = Arc<Mutex<Vec<(String, Vec<String>, Option<String>)>>>;
    type Answer = Box<dyn Fn(&str, &[&str]) -> Result<String, String> + Send + Sync>;

    /// Records every call; answers with `answer(program, args)`.
    struct FakeRun {
        calls: Calls,
        answer: Answer,
    }

    impl Run for FakeRun {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            stdin: Option<&[u8]>,
        ) -> Result<String, String> {
            self.calls.lock().unwrap().push((
                program.into(),
                args.iter().map(|a| a.to_string()).collect(),
                stdin.map(|s| String::from_utf8_lossy(s).into_owned()),
            ));
            (self.answer)(program, args)
        }
    }

    const UUID: &str = "0f5c4a1e-8d2b-4c39-9a51-2b7e6d3f1a90";

    type Slept = Arc<Mutex<Vec<Duration>>>;

    /// A system whose programs answer with `answer` and whose waits are
    /// only recorded.
    fn sys_slept(
        answer: impl Fn(&str, &[&str]) -> Result<String, String> + Send + Sync + 'static,
    ) -> (RealSystem, Calls, Slept) {
        let calls: Calls = Arc::default();
        let slept: Slept = Arc::default();
        let run = FakeRun {
            calls: calls.clone(),
            answer: Box::new(answer),
        };
        let record = slept.clone();
        let s = RealSystem::with(Box::new(run), "/nonexistent".into(), "/nonexistent".into())
            .with_sleep(Box::new(move |d| record.lock().unwrap().push(d)));
        (s, calls, slept)
    }

    fn sys(
        answer: impl Fn(&str, &[&str]) -> Result<String, String> + Send + Sync + 'static,
    ) -> (RealSystem, Calls) {
        let (s, calls, _) = sys_slept(answer);
        (s, calls)
    }

    const LIST: &str = "nmcli -t -f SSID,SECURITY,SIGNAL device wifi list --rescan yes";

    fn add_line(key_mgmt: &str) -> String {
        format!(
            "nmcli connection add type wifi con-name home ssid home \
             wifi-sec.key-mgmt {key_mgmt} wifi-sec.psk-flags 0"
        )
    }

    fn argv(calls: &Calls) -> Vec<String> {
        calls
            .lock()
            .unwrap()
            .iter()
            .map(|(p, a, _)| [&[p.clone()][..], a].concat().join(" "))
            .collect()
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("meniscus-helper-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn account_is_useradd_then_chpasswd_on_stdin() {
        let (s, calls) = sys(|_, _| Ok(String::new()));
        s.add_account("ada", "Ada Lovelace", "pw:1").unwrap();
        assert_eq!(
            argv(&calls),
            vec!["useradd -m -G wheel -c Ada Lovelace ada", "chpasswd"]
        );
        let c = calls.lock().unwrap();
        assert_eq!(c[1].2.as_deref(), Some("ada:pw:1\n"));
        assert_eq!(c[0].1[4], "Ada Lovelace");
        assert!(
            c.iter()
                .all(|(_, a, _)| !a.iter().any(|x| x.contains("pw:1")))
        );
    }

    #[test]
    fn failed_chpasswd_removes_the_account_again() {
        let (s, calls) = sys(|p, _| {
            if p == "chpasswd" {
                Err("chpasswd: pam_chauthtok() failed".into())
            } else {
                Ok(String::new())
            }
        });
        let e = s.add_account("ada", "Ada", "pw").unwrap_err();
        assert!(e.contains("chpasswd"), "{e}");
        assert_eq!(
            argv(&calls),
            vec![
                "useradd -m -G wheel -c Ada ada",
                "chpasswd",
                "userdel -r ada"
            ]
        );
    }

    #[test]
    fn failed_useradd_stops_there() {
        let (s, calls) = sys(|p, _| {
            if p == "useradd" {
                Err("useradd: user 'ada' already exists".into())
            } else {
                Ok(String::new())
            }
        });
        assert!(s.add_account("ada", "Ada", "pw").is_err());
        assert_eq!(argv(&calls), vec!["useradd -m -G wheel -c Ada ada"]);
    }

    #[test]
    fn secured_wifi_password_goes_over_stdin_only() {
        let (s, calls) = sys(|_, a| {
            Ok(if a.get(1) == Some(&"add") {
                format!("Connection 'home:1' ({UUID}) successfully added.\n")
            } else {
                String::new()
            })
        });
        s.wifi_join("home:1", Some("hunter22")).unwrap();
        assert_eq!(
            argv(&calls),
            vec![
                "nmcli connection add type wifi con-name home:1 ssid home:1 \
                 wifi-sec.key-mgmt wpa-psk wifi-sec.psk-flags 0"
                    .to_string(),
                format!("nmcli --wait 20 connection up uuid {UUID} passwd-file /dev/stdin"),
            ]
        );
        let c = calls.lock().unwrap();
        assert_eq!(
            c[1].2.as_deref(),
            Some("802-11-wireless-security.psk:hunter22\n")
        );
        assert!(
            c.iter()
                .all(|(_, a, _)| !a.iter().any(|x| x.contains("hunter22")))
        );
    }

    #[test]
    fn failed_secured_join_deletes_the_half_made_network() {
        let (s, calls) = sys(|_, a| {
            if a.contains(&"add") {
                Ok(format!("Connection 'home' ({UUID}) successfully added."))
            } else if a.contains(&"up") {
                Err("nmcli: Secrets were required".into())
            } else {
                Ok(String::new())
            }
        });
        let e = s.wifi_join("home", Some("wrong")).unwrap_err();
        assert!(e.contains("Secrets"), "{e}");
        assert_eq!(
            argv(&calls).last().unwrap(),
            &format!("nmcli connection delete uuid {UUID}")
        );
    }

    #[test]
    fn open_wifi_is_one_connect() {
        let (s, calls) = sys(|_, _| Ok(String::new()));
        s.wifi_join("cafe", None).unwrap();
        assert_eq!(
            argv(&calls),
            vec!["nmcli --wait 20 device wifi connect cafe"]
        );
    }

    #[test]
    fn online_list_and_time_zone_commands() {
        let (s, calls) = sys(|p, a| {
            Ok(match (p, a.get(2)) {
                ("nmcli", Some(&"CONNECTIVITY")) => "full\n".into(),
                ("nmcli", _) => "home:WPA2:80\nhome:WPA2:40\n:WPA2:90\ncafe\\:1:--:55\n".into(),
                ("curl", _) => r#"{"time_zone": "Europe/London", "city": "x"}"#.into(),
                _ => String::new(),
            })
        });
        assert!(s.online());
        let list = s.wifi_list().unwrap();
        assert_eq!(
            list,
            vec![
                Network {
                    ssid: "home".into(),
                    secured: true,
                    signal: 80
                },
                Network {
                    ssid: "cafe:1".into(),
                    secured: false,
                    signal: 55
                },
            ]
        );
        assert_eq!(s.timezone_lookup().as_deref(), Some("Europe/London"));
        s.set_timezone("Europe/London").unwrap();
        assert_eq!(
            argv(&calls),
            vec![
                "nm-online -s -q -t 15",
                "nmcli -t -f CONNECTIVITY general",
                "nmcli -t -f SSID,SECURITY,SIGNAL device wifi list --rescan yes",
                "curl -fsS --max-time 8 https://geoip.fedoraproject.org/city",
                "timedatectl set-timezone Europe/London",
            ]
        );

        let (s, _) = sys(|_, _| Ok("limited\n".into()));
        assert!(!s.online());
        let (s, _) = sys(|_, _| Err("nmcli: not running".into()));
        assert!(!s.online());
        assert!(s.timezone_lookup().is_none());
    }

    #[test]
    fn network_manager_startup_is_waited_for_once() {
        let (s, calls) = sys(|p, _| {
            if p == "nm-online" {
                Err("nm-online: timed out".into())
            } else {
                Ok("full\n".into())
            }
        });
        assert!(s.online(), "nm-online's answer is ignored");
        assert!(s.online());
        s.wifi_list().unwrap();
        let all = argv(&calls);
        assert_eq!(all[0], "nm-online -s -q -t 15");
        assert_eq!(all.iter().filter(|c| c.starts_with("nm-online")).count(), 1);
    }

    #[test]
    fn empty_network_list_is_tried_again() {
        let lists = Arc::new(Mutex::new(0));
        let seen = lists.clone();
        let (s, calls, slept) = sys_slept(move |p, _| {
            if p != "nmcli" {
                return Ok(String::new());
            }
            let mut n = seen.lock().unwrap();
            *n += 1;
            match *n {
                1 => Err("nmcli: no Wi-Fi device".into()),
                2 => Ok(String::new()),
                _ => Ok("home:WPA2:70\n".into()),
            }
        });
        let list = s.wifi_list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(argv(&calls).iter().filter(|c| *c == LIST).count(), 3);
        assert_eq!(*slept.lock().unwrap(), vec![WIFI_RETRY_EVERY; 2]);
        assert!((6..=10).contains(&(WIFI_RETRY_EVERY * (WIFI_TRIES - 1)).as_secs()));
    }

    #[test]
    fn network_list_still_empty_after_the_tries_is_empty() {
        let (s, calls, slept) = sys_slept(|_, _| Ok(String::new()));
        assert_eq!(s.wifi_list(), Ok(vec![]));
        assert_eq!(argv(&calls).iter().filter(|c| *c == LIST).count(), 3);
        assert_eq!(slept.lock().unwrap().len(), 2);

        // A list on the first try: no wait, no second try.
        let (s, calls, slept) = sys_slept(|_, _| Ok("home:WPA2:70\n".into()));
        assert_eq!(s.wifi_list().unwrap().len(), 1);
        assert_eq!(argv(&calls).iter().filter(|c| *c == LIST).count(), 1);
        assert!(slept.lock().unwrap().is_empty());
    }

    /// A list with `list`, then join `home` with a password; the `add` call.
    fn join_after_list(list: &'static str) -> String {
        let (s, calls) = sys(move |_, a| {
            Ok(if a.contains(&"list") {
                list.into()
            } else if a.contains(&"add") {
                format!("Connection 'home' ({UUID}) successfully added.\n")
            } else {
                String::new()
            })
        });
        s.wifi_list().unwrap();
        s.wifi_join("home", Some("hunter22")).unwrap();
        argv(&calls)
            .into_iter()
            .find(|c| c.starts_with("nmcli connection add"))
            .unwrap()
    }

    #[test]
    fn wpa3_only_network_is_joined_with_sae() {
        assert_eq!(join_after_list("home:WPA3:70\n"), add_line("sae"));
        // WPA2 too (transition mode, on this or another access point): wpa-psk.
        assert_eq!(join_after_list("home:WPA2 WPA3:70\n"), add_line("wpa-psk"));
        assert_eq!(
            join_after_list("home:WPA3:70\nhome:WPA2:40\n"),
            add_line("wpa-psk")
        );
        assert_eq!(join_after_list("home:WPA1 WPA2:70\n"), add_line("wpa-psk"));
        // Not in the last list: wpa-psk, as before.
        assert_eq!(join_after_list("cafe:WPA3:70\n"), add_line("wpa-psk"));
        assert_eq!(
            wpa3_only("a:WPA3:1\nb\\:c:WPA3:1\nd:WPA2 WPA3:1\ne::1\n"),
            HashSet::from(["a".to_string(), "b:c".to_string()])
        );
    }

    #[test]
    fn parsers() {
        assert_eq!(parse_time_zone(r#"{"time_zone":null}"#), None);
        assert_eq!(parse_time_zone("<html>"), None);
        assert_eq!(
            added_uuid("Connection 'a (b)' (nope) successfully added."),
            None
        );
        assert_eq!(
            added_uuid(&format!("Connection 'a (b)' ({UUID}) successfully added.")),
            Some(UUID.to_string())
        );
        assert_eq!(fields(r"a\:b:c\\:d"), vec!["a:b", r"c\", "d"]);
        let passwd =
            "root:x:0:0:root:/root:/bin/bash\ngreetd:x:965:965::/var/lib/greetd:/sbin/nologin\n";
        assert_eq!(uid_of(passwd, "greetd"), Some(965));
        assert_eq!(uid_of(passwd, "greet"), None);
    }

    #[test]
    fn reads_people_names_and_zones_from_files() {
        let etc = temp("etc");
        let zones = temp("zones");
        std::fs::write(
            etc.join("passwd"),
            "root:x:0:0:root:/root:/bin/bash\ngreetd:x:965:965::/var/lib/greetd:/sbin/nologin\n",
        )
        .unwrap();
        std::fs::write(etc.join("group"), "wheel:x:10:\nvideo:x:39:\n").unwrap();
        std::fs::write(etc.join("login.defs"), "UID_MIN 1000\n").unwrap();
        std::fs::create_dir_all(zones.join("Europe")).unwrap();
        std::fs::write(zones.join("Europe/London"), "TZif").unwrap();
        let never = FakeRun {
            calls: Arc::default(),
            answer: Box::new(|p, _| panic!("{p} must not run")),
        };
        let s = RealSystem::with(Box::new(never), etc.clone(), zones.clone());

        assert!(s.people().is_empty());
        assert_eq!(s.greetd_uid(), Some(965));
        let names = s.passwd_names();
        for n in ["root", "greetd", "wheel", "video"] {
            assert!(names.iter().any(|x| x == n), "{n}");
        }
        assert!(s.zone_exists("Europe/London"));
        assert!(!s.zone_exists("Europe"));
        assert!(!s.zone_exists("Europe/Paris"));
        assert!(!s.zone_exists("../zones/Europe/London"));

        std::fs::write(
            etc.join("passwd"),
            "ada:x:1000:1000:Ada:/home/ada:/bin/bash\n",
        )
        .unwrap();
        assert_eq!(s.people().len(), 1);

        // No passwd at all: fail closed (someone "exists"), no greetd.
        std::fs::remove_file(etc.join("passwd")).unwrap();
        assert_eq!(s.people().len(), 1);
        assert_eq!(s.greetd_uid(), None);

        let _ = std::fs::remove_dir_all(etc);
        let _ = std::fs::remove_dir_all(zones);
    }
}
