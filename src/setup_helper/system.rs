//! The real commands behind [`System`]: every one runs with an argument
//! list (never a shell), in the C locale, and every secret goes over stdin.
//!
//! - Online: `nmcli -t -f CONNECTIVITY general` says `full`.
//! - Networks: `nmcli -t -f SSID,SECURITY,SIGNAL device wifi list --rescan yes`.
//! - Joining an open network: `nmcli --wait 20 device wifi connect <ssid>`.
//! - Joining a secured network: `nmcli --ask` needs a terminal, so the
//!   password can't go that way, and it must never be in argv (any local
//!   user can read another process's argv). Instead:
//!   1. `nmcli connection add type wifi con-name <ssid> ssid <ssid>
//!      wifi-sec.key-mgmt wpa-psk wifi-sec.psk-flags 0` makes the network
//!      without its password (flags 0: NetworkManager keeps the password
//!      once given);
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
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

use super::{System, check_ssid, valid_tz};
use crate::model::{
    greeter::users::{User, login_range, parse_passwd},
    setup::protocol::Network,
};

/// The location service (Fedora's own, the one Anaconda uses).
pub const GEOIP: &str = "https://geoip.fedoraproject.org/city";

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

fn wipe_bytes(mut b: Vec<u8>) {
    b.fill(0);
    std::hint::black_box(&b);
}

/// The computer as it is: files under `etc`/`zoneinfo`, programs through
/// `run`.
pub struct RealSystem {
    run: Box<dyn Run>,
    etc: PathBuf,
    zoneinfo: PathBuf,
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
        RealSystem { run, etc, zoneinfo }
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
            "wpa-psk",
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
        self.nmcli(&["-t", "-f", "CONNECTIVITY", "general"])
            .is_ok_and(|o| o.trim() == "full")
    }

    fn wifi_list(&self) -> Result<Vec<Network>, String> {
        self.nmcli(&[
            "-t",
            "-f",
            "SSID,SECURITY,SIGNAL",
            "device",
            "wifi",
            "list",
            "--rescan",
            "yes",
        ])
        .map(|o| parse_wifi_list(&o))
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

    fn sys(
        answer: impl Fn(&str, &[&str]) -> Result<String, String> + Send + Sync + 'static,
    ) -> (RealSystem, Calls) {
        let calls: Calls = Arc::default();
        let run = FakeRun {
            calls: calls.clone(),
            answer: Box::new(answer),
        };
        let s = RealSystem::with(Box::new(run), "/nonexistent".into(), "/nonexistent".into());
        (s, calls)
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
