//! Starting apps inside meniscus.

use std::{
    ffi::{OsStr, OsString},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
};

use super::MeniscusState;

/// Variables an app started by meniscus gets, and ones it must not inherit.
#[derive(Debug, PartialEq, Eq)]
pub struct ChildEnv {
    pub set: Vec<(&'static str, OsString)>,
    pub remove: Vec<&'static str>,
}

/// The environment for apps started inside meniscus. Anything that would point
/// them back at the desktop meniscus runs inside (Plasma) is removed, so they
/// can never open there by accident. With `x_display` (the session's own X11
/// support, xwayland-satellite), X11 apps get `DISPLAY` pointing at it.
pub fn child_env(socket_name: &OsStr, x_display: Option<u32>) -> ChildEnv {
    let mut env = ChildEnv {
        set: vec![
            ("WAYLAND_DISPLAY", socket_name.to_os_string()),
            ("XDG_CURRENT_DESKTOP", "meniscus".into()),
            ("XDG_SESSION_TYPE", "wayland".into()),
            ("MOZ_ENABLE_WAYLAND", "1".into()),
            ("ELECTRON_OZONE_PLATFORM_HINT", "wayland".into()),
        ],
        // DISPLAY would send X11 apps to the host's Xwayland, unless it is
        // meniscus's own (below).
        remove: vec![
            "DISPLAY",
            "WAYLAND_SOCKET",
            "XDG_ACTIVATION_TOKEN",
            "DESKTOP_STARTUP_ID",
        ],
    };
    if let Some(n) = x_display {
        env.remove.retain(|v| *v != "DISPLAY");
        env.set.push(("DISPLAY", format!(":{n}").into()));
    }
    env
}

impl MeniscusState {
    /// Start a program (`argv[0]` plus arguments) inside meniscus. Returns
    /// its process id.
    pub fn spawn(&mut self, argv: &[String]) -> Option<u32> {
        let (program, args) = argv.split_first()?;
        if self.spawned.len() >= 64 {
            self.spawned.remove(0);
        }
        self.spawned.push(argv.to_vec());
        let Some(socket) = self.socket_name.clone() else {
            tracing::warn!(program, "no socket to start apps on");
            return None;
        };
        let env = child_env(&socket, self.x_display);
        let mut cmd = Command::new(program);
        cmd.args(args).stdin(Stdio::null());
        for name in &env.remove {
            cmd.env_remove(name);
        }
        cmd.envs(env.set.iter().map(|(k, v)| (*k, v)));
        cmd.envs(self.locale.iter().map(|(k, v)| (k, v)));
        // Own process group: Ctrl+C in the terminal that started meniscus
        // doesn't kill every app, and apps outlive a crash cleanly.
        cmd.process_group(0);
        match cmd.spawn() {
            Ok(mut child) => {
                let pid = child.id();
                tracing::info!(program, pid, "started");
                // Wait for it in the background so it doesn't linger as a zombie.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                Some(pid)
            }
            Err(err) => {
                tracing::warn!(program, %err, "could not start");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_go_to_meniscus_never_to_the_host() {
        let env = child_env(OsStr::new("wayland-7"), None);
        assert!(env.set.contains(&("WAYLAND_DISPLAY", "wayland-7".into())));
        for name in ["DISPLAY", "WAYLAND_SOCKET", "XDG_ACTIVATION_TOKEN"] {
            assert!(env.remove.contains(&name), "{name} must be removed");
        }
    }

    #[test]
    fn firefox_and_electron_use_wayland() {
        let env = child_env(OsStr::new("wayland-7"), None);
        assert!(env.set.contains(&("MOZ_ENABLE_WAYLAND", "1".into())));
        assert!(
            env.set
                .contains(&("ELECTRON_OZONE_PLATFORM_HINT", "wayland".into()))
        );
        assert!(
            env.set
                .contains(&("XDG_CURRENT_DESKTOP", "meniscus".into()))
        );
    }

    #[test]
    fn spawned_process_really_gets_the_environment() {
        let env = child_env(OsStr::new("wayland-test"), None);
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "printf '%s|%s' \"$WAYLAND_DISPLAY\" \"${DISPLAY-unset}\"",
        ]);
        for name in &env.remove {
            cmd.env_remove(name);
        }
        cmd.env("DISPLAY", ":0").env_remove("DISPLAY");
        cmd.envs(env.set.iter().map(|(k, v)| (*k, v)));
        let out = cmd.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "wayland-test|unset");
    }
}
