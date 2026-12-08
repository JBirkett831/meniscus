//! `--session`: meniscus as the whole login session (on the hardware only).
//!
//! It starts X11 support (xwayland-satellite), tells D-Bus and the systemd
//! user manager where meniscus is (so portals and services find it), starts
//! notifications (mako), idle locking and sleep (swayidle, restarted when
//! the power settings change), login apps (`~/.config/autostart`) and the polkit agent (the
//! password window for `pkexec`, e.g. installing an RPM), and undoes all of that
//! when it stops. Nested inside another desktop it must not run: the
//! environment it exports would point that desktop's services at meniscus.

use std::{
    path::Path,
    process::{Child, Command, Stdio},
};

use super::MeniscusState;

/// What the session starts and exports. Built by `plan` (pure, tested).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPlan {
    /// The X display xwayland-satellite serves, if there is a free one.
    pub x_display: Option<u32>,
    /// Programs to run alongside meniscus, in order.
    pub helpers: Vec<Vec<String>>,
    /// `NAME=value` pairs exported to D-Bus and systemd.
    pub export: Vec<String>,
    /// Names to remove from systemd again on exit.
    pub unset: Vec<String>,
    /// Commands run once the environment is exported.
    pub after_export: Vec<Vec<String>>,
    /// Commands run when the session stops.
    pub on_stop: Vec<Vec<String>>,
}

/// Portal services that may still be running from an earlier session (niri,
/// Plasma): xdg-desktop-portal reads XDG_CURRENT_DESKTOP (which portals to
/// use) only when it starts, and the backends stay on the old display.
/// Restarted only if running (`try-restart`); D-Bus starts them otherwise.
pub const PORTALS: &[&str] = &[
    "xdg-desktop-portal.service",
    "xdg-desktop-portal-gtk.service",
    "xdg-desktop-portal-wlr.service",
];

/// The transient unit that holds `graphical-session.target` up while
/// meniscus runs (niri gets it from niri.service). Fedora's portals have
/// `Requisite=graphical-session.target`: without it none start, and apps
/// fall back to their own file dialogs.
pub const SESSION_UNIT: &str = "meniscus-session.service";

/// How the screen locks: black, Safyre-style, with the password ring always
/// showing (a plain black lock screen looks like a crash).
const LOCK: &str = "swaylock -f -c 000000 --indicator-idle-visible -F";

/// Safyre's mako config, if installed.
pub const MAKO_CONFIG: &str = "/usr/share/safyre/mako/config";

/// The polkit authentication agent (asks for the password when an app
/// needs to do something as root). KDE's: Qt, so it works on Wayland, and
/// already on Safyre (safyre-session requires polkit-kde).
pub const POLKIT_AGENT: &str = "/usr/libexec/kf6/polkit-kde-authentication-agent-1";

/// What to start for a session on Wayland socket `socket`, with X display
/// `x_display` free for X11 apps, whether Safyre's mako config exists, and
/// whether the polkit agent is installed.
pub fn plan(
    socket: &str,
    x_display: Option<u32>,
    mako_config: bool,
    polkit_agent: bool,
) -> SessionPlan {
    let mut helpers = Vec::new();
    let mut export = vec![
        format!("WAYLAND_DISPLAY={socket}"),
        "XDG_CURRENT_DESKTOP=meniscus".to_string(),
        "XDG_SESSION_TYPE=wayland".to_string(),
    ];
    let mut unset = vec!["WAYLAND_DISPLAY".to_string()];
    if let Some(n) = x_display {
        helpers.push(vec!["xwayland-satellite".to_string(), format!(":{n}")]);
        export.push(format!("DISPLAY=:{n}"));
        unset.push("DISPLAY".to_string());
    }
    let mut mako = vec!["mako".to_string()];
    if mako_config {
        mako.extend(["-c".to_string(), MAKO_CONFIG.to_string()]);
    }
    helpers.push(mako);
    if polkit_agent {
        helpers.push(vec![POLKIT_AGENT.to_string()]);
    }
    // Hold logind's power-key lock while the session runs; meniscus answers
    // the key itself (sleep). Without it logind powers the Mac off on a
    // touch of the Touch ID key.
    helpers.push(
        [
            "systemd-inhibit",
            "--what=handle-power-key",
            "--who=meniscus",
            "--why=meniscus puts the computer to sleep instead",
            "--mode=block",
            "sleep",
            "infinity",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
    );
    let mut restart = vec![
        "systemctl".to_string(),
        "--user".to_string(),
        "try-restart".to_string(),
    ];
    restart.extend(PORTALS.iter().map(|s| s.to_string()));
    let stop_unit: Vec<String> = ["systemctl", "--user", "stop", SESSION_UNIT]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let start_unit: Vec<String> = [
        "systemd-run",
        "--user",
        "--collect",
        &format!("--unit={SESSION_UNIT}"),
        "--description=meniscus session",
        "--property=BindsTo=graphical-session.target",
        "--property=Before=graphical-session.target",
        "--property=Wants=graphical-session-pre.target",
        "--property=After=graphical-session-pre.target",
        // Login apps (~/.config/autostart, via systemd's xdg-autostart
        // generator). The target refuses `systemctl start`; it must be
        // wanted, and stops by itself when the session unit goes.
        "--property=Wants=xdg-desktop-autostart.target",
        "sleep",
        "infinity",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    SessionPlan {
        x_display,
        helpers,
        export,
        unset,
        // A unit left by a meniscus that crashed is stopped first.
        after_export: vec![stop_unit.clone(), start_unit, restart],
        on_stop: vec![stop_unit],
    }
}

/// The idle helper for `power`: lock after `lock_after` s and sleep after
/// `sleep_after` s without input (0 = never), and always lock before
/// sleeping.
pub fn swayidle(power: crate::model::settings::Power) -> Vec<String> {
    let mut argv = vec!["swayidle".to_string(), "-w".to_string()];
    if power.lock_after > 0 {
        argv.extend(["timeout".into(), power.lock_after.to_string(), LOCK.into()]);
    }
    if power.sleep_after > 0 {
        argv.extend([
            "timeout".into(),
            power.sleep_after.to_string(),
            "systemctl suspend".into(),
        ]);
    }
    argv.extend(["before-sleep".into(), LOCK.into()]);
    argv
}

/// The lowest X display number with no lock file or socket in `tmp`
/// (normally `/tmp`), from :1 (:0 is usually taken by an X server).
pub fn free_x_display(tmp: &Path) -> Option<u32> {
    (1..64).find(|n| {
        !tmp.join(format!(".X{n}-lock")).exists()
            && !tmp.join(".X11-unix").join(format!("X{n}")).exists()
    })
}

impl MeniscusState {
    /// Become the login session: see the module comment. Refuses when nested
    /// (`nested`), and does nothing without a socket.
    pub fn start_session(&mut self, nested: bool) {
        if nested {
            tracing::warn!("--session is ignored when meniscus runs inside another desktop");
            return;
        }
        let Some(socket) = self.socket_name.clone() else {
            return;
        };
        let x = free_x_display(Path::new("/tmp"));
        let plan = plan(
            &socket.to_string_lossy(),
            x,
            Path::new(MAKO_CONFIG).is_file(),
            Path::new(POLKIT_AGENT).is_file(),
        );
        tracing::info!(?plan.x_display, "starting the session");
        self.x_display = plan.x_display;
        run_quietly(
            Command::new("dbus-update-activation-environment")
                .arg("--systemd")
                .args(&plan.export),
        );
        for argv in &plan.after_export {
            run_quietly(Command::new(&argv[0]).args(&argv[1..]));
        }
        for argv in &plan.helpers {
            if let Some(child) = self.spawn_helper(argv) {
                self.helpers.push(child);
            }
        }
        self.session = Some(plan);
        self.restart_idle();
    }

    /// (Re)start swayidle with the power settings' times. Only in a session.
    pub(crate) fn restart_idle(&mut self) {
        if self.session.is_none() {
            return;
        }
        if let Some(mut old) = self.idle_helper.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        let argv = swayidle(self.settings.power);
        self.idle_helper = self.spawn_helper(&argv);
    }

    /// Stop the helpers and take meniscus out of the systemd environment.
    pub fn stop_session(&mut self) {
        let Some(plan) = self.session.take() else {
            return;
        };
        tracing::info!("stopping the session");
        let idle = self.idle_helper.take();
        for mut child in self.helpers.drain(..).chain(idle) {
            let _ = child.kill();
            let _ = child.wait();
        }
        for argv in &plan.on_stop {
            run_quietly(Command::new(&argv[0]).args(&argv[1..]));
        }
        run_quietly(
            Command::new("systemctl")
                .args(["--user", "unset-environment"])
                .args(&plan.unset),
        );
    }

    /// Start a helper (with the apps' environment) and keep hold of it.
    fn spawn_helper(&mut self, argv: &[String]) -> Option<Child> {
        let (program, args) = argv.split_first()?;
        if self.spawned.len() >= 64 {
            self.spawned.remove(0);
        }
        self.spawned.push(argv.to_vec());
        let socket = self.socket_name.clone()?;
        let env = super::spawn::child_env(&socket, self.x_display);
        let mut cmd = Command::new(program);
        cmd.args(args).stdin(Stdio::null());
        for name in &env.remove {
            cmd.env_remove(name);
        }
        cmd.envs(env.set.iter().map(|(k, v)| (*k, v)));
        match cmd.spawn() {
            Ok(child) => {
                tracing::info!(program, pid = child.id(), "helper started");
                Some(child)
            }
            Err(err) => {
                tracing::warn!(program, %err, "could not start helper");
                None
            }
        }
    }
}

fn run_quietly(cmd: &mut Command) {
    match cmd.stdin(Stdio::null()).status() {
        Ok(s) if s.success() => {}
        Ok(s) => tracing::warn!(?cmd, ?s, "failed"),
        Err(err) => tracing::warn!(?cmd, %err, "could not run"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_starts_x11_notifications_and_idle_locking() {
        let p = plan("wayland-1", Some(2), true, false);
        assert_eq!(p.helpers[0], vec!["xwayland-satellite", ":2"]);
        assert_eq!(p.helpers[1], vec!["mako", "-c", MAKO_CONFIG]);
        assert_eq!(p.helpers[2][0], "systemd-inhibit");
        assert!(p.helpers[2].contains(&"--what=handle-power-key".to_string()));
        assert!(p.export.contains(&"WAYLAND_DISPLAY=wayland-1".to_string()));
        assert!(p.export.contains(&"DISPLAY=:2".to_string()));
        assert!(
            p.export
                .contains(&"XDG_CURRENT_DESKTOP=meniscus".to_string())
        );
        assert_eq!(p.unset, vec!["WAYLAND_DISPLAY", "DISPLAY"]);
    }

    #[test]
    fn portals_from_an_earlier_session_are_restarted_after_the_export() {
        let p = plan("wayland-1", None, false, false);
        assert_eq!(
            p.after_export.last().unwrap(),
            &vec![
                "systemctl",
                "--user",
                "try-restart",
                "xdg-desktop-portal.service",
                "xdg-desktop-portal-gtk.service",
                "xdg-desktop-portal-wlr.service",
            ]
        );
    }

    #[test]
    fn the_graphical_session_starts_after_the_export_and_stops_on_exit() {
        // Fedora's portals have Requisite=graphical-session.target: without
        // it, Firefox falls back to GTK's own file dialog.
        let p = plan("wayland-1", None, false, false);
        let start = &p.after_export[1];
        assert_eq!(start[..3], ["systemd-run", "--user", "--collect"]);
        assert!(start.contains(&format!("--unit={SESSION_UNIT}")));
        assert!(start.contains(&"--property=BindsTo=graphical-session.target".to_string()));
        assert!(start.contains(&"--property=Before=graphical-session.target".to_string()));
        // A unit left by a crashed meniscus is stopped first.
        assert_eq!(
            p.after_export[0],
            vec!["systemctl", "--user", "stop", SESSION_UNIT]
        );
        assert_eq!(
            p.on_stop,
            vec![vec!["systemctl", "--user", "stop", SESSION_UNIT]]
        );
    }

    #[test]
    fn without_a_free_x_display_there_is_no_x11_and_no_display() {
        let p = plan("wayland-1", None, false, false);
        assert!(p.helpers.iter().all(|h| h[0] != "xwayland-satellite"));
        assert!(p.export.iter().all(|e| !e.starts_with("DISPLAY=")));
        assert_eq!(
            p.helpers[0],
            vec!["mako"],
            "plain mako without Safyre's config"
        );
    }

    #[test]
    fn the_polkit_agent_starts_when_installed() {
        let p = plan("wayland-1", None, true, true);
        assert_eq!(p.helpers[1], vec![POLKIT_AGENT]);
        assert_eq!(p.helpers[2][0], "systemd-inhibit");
        let p = plan("wayland-1", None, true, false);
        assert!(p.helpers.iter().all(|h| h[0] != POLKIT_AGENT));
    }

    #[test]
    fn idle_locks_and_sleeps_after_the_settings_times() {
        use crate::model::settings::{Power, Settings};
        let default = swayidle(Settings::default().power);
        assert_eq!(default[..4], ["swayidle", "-w", "timeout", "600"]);
        assert_eq!(default[4], LOCK);
        assert_eq!(default[5..], ["before-sleep", LOCK]);
        let both = swayidle(Power {
            lock_after: 120,
            sleep_after: 900,
        });
        assert_eq!(
            both[5..],
            ["timeout", "900", "systemctl suspend", "before-sleep", LOCK]
        );
        let never = swayidle(Power {
            lock_after: 0,
            sleep_after: 0,
        });
        assert_eq!(never, ["swayidle", "-w", "before-sleep", LOCK]);
    }

    #[test]
    fn login_apps_start_with_the_session() {
        let p = plan("wayland-1", None, false, false);
        assert!(
            p.after_export[1]
                .contains(&"--property=Wants=xdg-desktop-autostart.target".to_string())
        );
    }

    #[test]
    fn finds_a_free_x_display() {
        let tmp = std::env::temp_dir().join(format!("meniscus-x-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join(".X11-unix")).unwrap();
        assert_eq!(free_x_display(&tmp), Some(1));
        std::fs::write(tmp.join(".X1-lock"), "").unwrap();
        std::fs::write(tmp.join(".X11-unix").join("X2"), "").unwrap();
        assert_eq!(free_x_display(&tmp), Some(3));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn x11_apps_get_the_sessions_display() {
        let env = crate::shell::spawn::child_env(std::ffi::OsStr::new("wayland-1"), Some(3));
        assert!(env.set.contains(&("DISPLAY", ":3".into())));
        assert!(!env.remove.contains(&"DISPLAY"));
    }
}
