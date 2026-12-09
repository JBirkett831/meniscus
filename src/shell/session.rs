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
    path::{Path, PathBuf},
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
    /// The installed polkit agents, best first: the first is started and
    /// kept running, the next takes over if it keeps failing.
    pub polkit_agents: Vec<String>,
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

/// Safyre's mako config, if installed.
pub const MAKO_CONFIG: &str = "/usr/share/safyre/mako/config";

/// The polkit authentication agents (they ask for the password when an app
/// needs to do something as root), best first: the first one installed is
/// started, and the next installed one if it keeps failing (see
/// `polkit_agent`). Safyre's own, then KDE's as a fallback.
pub const POLKIT_AGENTS: &[&str] = &[
    "/usr/libexec/safyre-polkit-agent",
    "/usr/libexec/kf6/polkit-kde-authentication-agent-1",
];

/// What to start for a session on Wayland socket `socket`, with X display
/// `x_display` free for X11 apps, the mako config to use (see
/// [`mako_config`]), and the installed polkit agents (see [`POLKIT_AGENTS`]).
pub fn plan(
    socket: &str,
    x_display: Option<u32>,
    mako_config: Option<&str>,
    polkit_agents: &[&str],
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
    if let Some(config) = mako_config {
        mako.extend(["-c".to_string(), config.to_string()]);
    }
    helpers.push(mako);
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
        polkit_agents: polkit_agents.iter().map(|s| s.to_string()).collect(),
    }
}

/// The idle helper for `power`: lock after `lock_after` s and sleep after
/// `sleep_after` s without input (0 = never), and always lock before
/// sleeping.
pub fn swayidle(power: crate::model::settings::Power) -> Vec<String> {
    // meniscus's own lock screen (the login screen's look), else swaylock.
    let lock = super::greeter::lock::lock_command();
    let mut argv = vec!["swayidle".to_string(), "-w".to_string()];
    if power.lock_after > 0 {
        argv.extend(["timeout".into(), power.lock_after.to_string(), lock.clone()]);
    }
    if power.sleep_after > 0 {
        argv.extend([
            "timeout".into(),
            power.sleep_after.to_string(),
            "systemctl suspend".into(),
        ]);
    }
    // `loginctl lock-session` locks too.
    argv.extend(["before-sleep".into(), lock.clone(), "lock".into(), lock]);
    argv
}

/// The user's own mako config (`$XDG_CONFIG_HOME/mako/config`), where
/// Safyre Settings keeps do-not-disturb and silenced apps.
pub fn user_mako_config() -> Option<PathBuf> {
    config_home().map(|d| d.join("mako/config"))
}

/// `$XDG_CONFIG_HOME`, else `~/.config`.
fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// Which config mako starts with. The user's own when there is one (it
/// includes Safyre's, so the look stays); with only Safyre's installed, a
/// user config holding just `include=<Safyre's>` is made first, so Safyre
/// Settings can add to it and `makoctl reload` picks that up. `user_exists`
/// and `system_exists` say what is on disk; returns the path and whether the
/// user file must be created.
pub fn mako_config(
    user: Option<&Path>,
    user_exists: bool,
    system_exists: bool,
) -> (Option<String>, bool) {
    match user {
        Some(u) if user_exists => (Some(u.to_string_lossy().into_owned()), false),
        Some(u) if system_exists => (Some(u.to_string_lossy().into_owned()), true),
        _ if system_exists => (Some(MAKO_CONFIG.to_string()), false),
        _ => (None, false),
    }
}

/// The language and format variables in a `locale.conf` (`KEY=value`
/// lines, values maybe quoted): only `LANG`, `LANGUAGE` and `LC_*`.
pub fn locale_vars(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (k, v) = line.trim().split_once('=')?;
            let k = k.trim();
            let ok = k == "LANG"
                || k == "LANGUAGE"
                || (k.starts_with("LC_") && k[3..].chars().all(|c| c.is_ascii_uppercase()));
            let v = v.trim().trim_matches('"').trim_matches('\'');
            (ok && !v.is_empty() && !v.contains(char::is_whitespace))
                .then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// The user's `~/.config/locale.conf` (written by Safyre Settings'
/// Language & Region page), read once when the session starts.
pub fn user_locale() -> Vec<(String, String)> {
    config_home()
        .and_then(|d| std::fs::read_to_string(d.join("locale.conf")).ok())
        .map(|t| locale_vars(&t))
        .unwrap_or_default()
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
        self.serve_lock_socket();
        let x = free_x_display(Path::new("/tmp"));
        let user_mako = user_mako_config();
        let (mako, create) = mako_config(
            user_mako.as_deref(),
            user_mako.as_deref().is_some_and(Path::is_file),
            Path::new(MAKO_CONFIG).is_file(),
        );
        if create && let Some(path) = &user_mako {
            let made = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(path, format!("include={MAKO_CONFIG}\n")));
            if let Err(err) = made {
                tracing::warn!(%err, ?path, "could not make the user mako config");
            }
        }
        let mut plan = plan(
            &socket.to_string_lossy(),
            x,
            mako.as_deref(),
            &POLKIT_AGENTS
                .iter()
                .copied()
                .filter(|a| Path::new(a).is_file())
                .collect::<Vec<_>>(),
        );
        // Language and formats for D-Bus/systemd-started apps, and (below)
        // for apps meniscus starts.
        self.locale = user_locale();
        plan.export
            .extend(self.locale.iter().map(|(k, v)| format!("{k}={v}")));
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
        self.start_polkit_agent(plan.polkit_agents.clone());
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
        self.stop_polkit_agent();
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
    pub(crate) fn spawn_helper(&mut self, argv: &[String]) -> Option<Child> {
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
    fn mako_uses_the_users_config_making_it_from_safyres_when_missing() {
        let u = Path::new("/h/.config/mako/config");
        assert_eq!(
            mako_config(Some(u), true, true),
            (Some(u.display().to_string()), false)
        );
        assert_eq!(
            mako_config(Some(u), false, true),
            (Some(u.display().to_string()), true)
        );
        assert_eq!(
            mako_config(Some(u), true, false),
            (Some(u.display().to_string()), false)
        );
        assert_eq!(mako_config(Some(u), false, false), (None, false));
        assert_eq!(
            mako_config(None, false, true),
            (Some(MAKO_CONFIG.to_string()), false)
        );
    }

    #[test]
    fn locale_conf_gives_only_language_and_format_variables() {
        let t = "# made by Safyre Settings\nLANG=en_US.UTF-8\nLC_TIME=\"en_GB.UTF-8\"\nPATH=/evil\nLC_paper=x\nLC_PAPER=\n";
        assert_eq!(
            locale_vars(t),
            vec![
                ("LANG".to_string(), "en_US.UTF-8".to_string()),
                ("LC_TIME".to_string(), "en_GB.UTF-8".to_string()),
            ]
        );
    }

    #[test]
    fn a_session_starts_x11_notifications_and_idle_locking() {
        let p = plan("wayland-1", Some(2), Some(MAKO_CONFIG), &[]);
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
        let p = plan("wayland-1", None, None, &[]);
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
        let p = plan("wayland-1", None, None, &[]);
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
        let p = plan("wayland-1", None, None, &[]);
        assert!(p.helpers.iter().all(|h| h[0] != "xwayland-satellite"));
        assert!(p.export.iter().all(|e| !e.starts_with("DISPLAY=")));
        assert_eq!(
            p.helpers[0],
            vec!["mako"],
            "plain mako without Safyre's config"
        );
    }

    #[test]
    fn the_safyre_agent_comes_first_and_kde_s_is_the_fallback() {
        assert!(POLKIT_AGENTS[0].ends_with("safyre-polkit-agent"));
        let p = plan("wayland-1", None, Some(MAKO_CONFIG), POLKIT_AGENTS);
        assert_eq!(p.polkit_agents, POLKIT_AGENTS);
        // Watched on their own, not started as plain helpers.
        assert!(
            p.helpers
                .iter()
                .all(|h| !POLKIT_AGENTS.contains(&h[0].as_str()))
        );
        let p = plan("wayland-1", None, Some(MAKO_CONFIG), &[]);
        assert!(p.polkit_agents.is_empty());
    }

    #[test]
    fn idle_locks_and_sleeps_after_the_settings_times() {
        use crate::model::settings::{Power, Settings};
        let lock = crate::shell::greeter::lock::lock_command();
        let lock = lock.as_str();
        let default = swayidle(Settings::default().power);
        assert_eq!(default[..4], ["swayidle", "-w", "timeout", "600"]);
        assert_eq!(default[4], lock);
        assert_eq!(default[5..], ["before-sleep", lock, "lock", lock]);
        let both = swayidle(Power {
            lock_after: 120,
            sleep_after: 900,
        });
        assert_eq!(
            both[5..],
            [
                "timeout",
                "900",
                "systemctl suspend",
                "before-sleep",
                lock,
                "lock",
                lock
            ]
        );
        let never = swayidle(Power {
            lock_after: 0,
            sleep_after: 0,
        });
        assert_eq!(
            never,
            ["swayidle", "-w", "before-sleep", lock, "lock", lock]
        );
    }

    #[test]
    fn login_apps_start_with_the_session() {
        let p = plan("wayland-1", None, None, &[]);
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
