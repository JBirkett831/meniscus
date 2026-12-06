//! Command-line arguments.

/// Which backend draws meniscus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// A window inside the current desktop (Plasma). Safe for testing.
    Winit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub backend: BackendKind,
    /// A command to start once meniscus is running, given after `--`.
    pub startup: Vec<String>,
}

/// Parse arguments (without the program name).
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut backend = BackendKind::Winit;
    let mut startup = Vec::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--" => {
                startup.extend(iter);
                break;
            }
            "--backend" => match iter.next().as_deref() {
                Some("winit") => backend = BackendKind::Winit,
                Some(other) => return Err(format!("unknown backend: {other}")),
                None => return Err("--backend needs a value".into()),
            },
            "-h" | "--help" => return Err(usage()),
            other => return Err(format!("unknown argument: {other}\n{}", usage())),
        }
    }
    Ok(Args { backend, startup })
}

pub fn usage() -> String {
    "usage: meniscus [--backend winit] [-- <command to start>]".into()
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
    fn rejects_unknown_things() {
        assert!(p(&["--backend", "drm"]).is_err());
        assert!(p(&["--backend"]).is_err());
        assert!(p(&["--frobnicate"]).is_err());
    }
}
