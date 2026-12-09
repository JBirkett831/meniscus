//! Command-line arguments.

/// Which backend draws meniscus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// A window inside the current desktop (Plasma). Safe for testing.
    Winit,
    /// No window: draw a test scene to a PNG (or time it with `--bench`).
    Offscreen,
    /// The real screen: run from a text console or as the login session.
    Tty,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub backend: BackendKind,
    /// A command to start once meniscus is running: everything from the first
    /// word that isn't an option, or everything after `--`.
    pub startup: Vec<String>,
    /// Offscreen only: which scene, where to save it, at what scale, and how
    /// many frames to time instead of saving.
    pub scene: String,
    pub out: String,
    pub scale: f64,
    pub bench: Option<usize>,
    /// Offscreen only: run for real (apps can connect) and save a PNG of the
    /// page after this many seconds.
    pub shot_after: Option<f64>,
    /// Offscreen only: for a motion scene, the moment to draw (ms).
    pub at: u64,
    /// Be the whole login session (X11, notifications, idle locking...).
    /// Only on the hardware backend.
    pub session: bool,
    /// Print the shortcuts (`keys<TAB>what it does`) and stop.
    pub list_bindings: bool,
    /// Ask the running meniscus to lock the screen, and wait until it has.
    pub lock: bool,
    /// Be the login screen, run by greetd (see `shell::greeter`).
    pub greeter: bool,
    /// Greeter only: write `ready` and `started` lines to this file (a FIFO
    /// the greeter wrapper reads).
    pub ready: Option<String>,
}

/// Parse arguments (without the program name).
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut backend = BackendKind::Winit;
    let mut startup = Vec::new();
    let mut scene = "one".to_string();
    let mut out = "meniscus.png".to_string();
    let mut scale = 1.0;
    let mut bench = None;
    let mut shot_after = None;
    let mut at = 300;
    let mut session = false;
    let mut list_bindings = false;
    let mut lock = false;
    let mut greeter = false;
    let mut ready = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--" => {
                startup.extend(iter);
                break;
            }
            "--backend" => match iter.next().as_deref() {
                Some("winit") => backend = BackendKind::Winit,
                Some("offscreen") => backend = BackendKind::Offscreen,
                Some("tty") => backend = BackendKind::Tty,
                Some(other) => return Err(format!("unknown backend: {other}")),
                None => return Err("--backend needs a value".into()),
            },
            "--scene" => scene = iter.next().ok_or("--scene needs a name")?,
            "--out" => out = iter.next().ok_or("--out needs a path")?,
            "--scale" => {
                scale = iter
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v: &f64| *v > 0.0)
                    .ok_or("--scale needs a positive number")?
            }
            "--session" => session = true,
            "--list-bindings" => list_bindings = true,
            "--lock" => lock = true,
            "--greeter" => greeter = true,
            "--ready" => ready = Some(iter.next().ok_or("--ready needs a path")?),
            "--at" => {
                at = iter
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--at needs a number of milliseconds")?
            }
            "--bench" => {
                bench = Some(
                    iter.next()
                        .and_then(|v| v.parse().ok())
                        .ok_or("--bench needs a frame count")?,
                )
            }
            "--shot-after" => {
                shot_after = Some(
                    iter.next()
                        .and_then(|v| v.parse().ok())
                        .filter(|v: &f64| *v >= 0.0)
                        .ok_or("--shot-after needs a number of seconds")?,
                )
            }
            "-h" | "--help" => return Err(usage()),
            // The first word that isn't an option starts the command, so
            // `meniscus kitty` works as well as `meniscus -- kitty`.
            other if !other.starts_with('-') => {
                startup.push(arg);
                startup.extend(iter);
                break;
            }
            other => return Err(format!("unknown argument: {other}\n{}", usage())),
        }
    }
    if greeter && (session || !startup.is_empty()) {
        return Err(format!(
            "--greeter starts no session and no command\n{}",
            usage()
        ));
    }
    if ready.is_some() && !greeter {
        return Err(format!("--ready is only for --greeter\n{}", usage()));
    }
    Ok(Args {
        backend,
        startup,
        scene,
        out,
        scale,
        bench,
        shot_after,
        at,
        session,
        list_bindings,
        lock,
        greeter,
        ready,
    })
}

pub fn usage() -> String {
    "usage: meniscus [--backend winit|tty] [--session] [[--] <command to start>]\n       \
     meniscus [--backend tty|winit|offscreen] --greeter [--ready PATH]\n       \
     meniscus --list-bindings\n       \
     meniscus --lock\n       \
     meniscus --backend offscreen [--scene NAME] [--out FILE.png] [--scale N] [--bench FRAMES] [--at MS]\n       \
     meniscus --backend offscreen --shot-after SECONDS [--out FILE.png] [--scale N] [-- <command>]"
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn defaults_to_winit_with_nothing_to_start() {
        let a = p(&[]).unwrap();
        assert_eq!(a.backend, BackendKind::Winit);
        assert!(a.startup.is_empty());
    }

    #[test]
    fn everything_after_double_dash_is_the_startup_command() {
        let a = p(&["--backend", "winit", "--", "kitty", "--hold"]).unwrap();
        assert_eq!(a.startup, vec!["kitty", "--hold"]);
    }

    #[test]
    fn offscreen_options() {
        let a = p(&[
            "--backend",
            "offscreen",
            "--scene",
            "stack",
            "--out",
            "x.png",
            "--scale",
            "2",
            "--bench",
            "50",
        ])
        .unwrap();
        assert_eq!(a.backend, BackendKind::Offscreen);
        assert_eq!(
            (a.scene.as_str(), a.out.as_str(), a.scale, a.bench),
            ("stack", "x.png", 2.0, Some(50))
        );
        assert!(p(&["--scale", "0"]).is_err());
        assert!(p(&["--bench", "lots"]).is_err());
    }

    #[test]
    fn list_bindings_is_a_flag() {
        assert!(p(&["--list-bindings"]).unwrap().list_bindings);
        assert!(p(&["--lock"]).unwrap().lock);
        assert!(!p(&[]).unwrap().list_bindings);
    }

    #[test]
    fn rejects_unknown_things() {
        assert!(p(&["--backend", "drm"]).is_err());
        assert!(p(&["--backend"]).is_err());
        assert!(p(&["--frobnicate"]).is_err());
    }

    #[test]
    fn greeter_options_parse() {
        let a = p(&["--greeter", "--ready", "/x"]).unwrap();
        assert!(a.greeter);
        assert_eq!(a.ready.as_deref(), Some("/x"));
        let a = p(&["--backend", "tty", "--greeter"]).unwrap();
        assert!(a.greeter && a.ready.is_none());
        assert!(!p(&[]).unwrap().greeter);
        assert!(p(&["--greeter", "--session"]).is_err());
        assert!(p(&["--greeter", "kitty"]).is_err());
        assert!(p(&["--greeter", "--", "kitty"]).is_err());
        assert!(p(&["--ready", "/x"]).is_err());
        assert!(p(&["--greeter", "--ready"]).is_err());
        assert!(usage().contains("--greeter [--ready PATH]"));
    }

    #[test]
    fn a_bare_command_needs_no_double_dash() {
        let args = parse(["kitty", "--hold"].map(String::from)).unwrap();
        assert_eq!(args.startup, vec!["kitty", "--hold"]);
        let args = parse(["--backend", "winit", "kitty"].map(String::from)).unwrap();
        assert_eq!(args.startup, vec!["kitty"]);
        assert!(parse(["--nope"].map(String::from)).is_err());
    }
}
