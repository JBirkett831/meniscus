//! The owner's settings, live: settings.toml is read at start and again
//! whenever it changes (checked every second), and what it says is applied
//! at once. The keyboard, pointer size, page look and idle times are applied
//! here; the hardware backend picks up input devices and monitors by
//! watching `settings_version`. Also writes `outputs.json` for the
//! Settings app (on the hardware only: a nested meniscus must not overwrite
//! the real session's).

use std::{
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use smithay::{
    input::keyboard::XkbConfig,
    reexports::calloop::timer::{TimeoutAction, Timer},
};

use super::MeniscusState;
use crate::model::{
    outputs::{OutputReport, to_json},
    settings::Settings,
};

/// `$XDG_CONFIG_HOME/safyre/settings.toml`, else `~/.config/safyre/settings.toml`.
pub fn settings_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("safyre").join("settings.toml"))
}

/// `$XDG_RUNTIME_DIR/meniscus/outputs.json`.
pub fn outputs_path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())?;
    Some(dir.join("meniscus").join("outputs.json"))
}

/// What tells a changed file apart: modified time, size and inode (the app
/// replaces the file by renaming a new one over it).
type Stamp = (SystemTime, u64, u64);

/// The settings file being watched.
pub(crate) struct Watched {
    pub(crate) path: PathBuf,
    /// `None`: there was no file last time.
    stamp: Option<Stamp>,
    /// Read at least once.
    read: bool,
}

/// A monitor on the hardware, for outputs.json: what the backend knows,
/// and the name of its output while it is lit.
#[derive(Debug, Clone)]
pub struct HardwareOutput {
    pub report: OutputReport,
    pub output: Option<String>,
}

/// Write `text` to `path` so readers never see half of it.
fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}

impl MeniscusState {
    /// Read the settings file now, and again whenever it changes.
    pub fn watch_settings(&mut self) {
        let Some(path) = settings_path() else {
            tracing::warn!("no home directory: settings are not read");
            return;
        };
        self.watch_settings_at(path);
    }

    /// The same, for the file at `path`.
    pub fn watch_settings_at(&mut self, path: PathBuf) {
        tracing::info!(path = %path.display(), "reading settings");
        self.settings_file = Some(Watched {
            path,
            stamp: None,
            read: false,
        });
        self.reload_settings();
        let timer = Timer::from_duration(Duration::from_secs(1));
        if let Err(err) = self.loop_handle.insert_source(timer, |_, _, state| {
            state.reload_settings();
            TimeoutAction::ToDuration(Duration::from_secs(1))
        }) {
            tracing::warn!(%err, "could not watch the settings file");
        }
    }

    /// Read the settings file again if it changed since last time.
    pub fn reload_settings(&mut self) {
        let Some(watched) = &mut self.settings_file else {
            return;
        };
        let stamp = std::fs::metadata(&watched.path).ok().map(|m| {
            (
                m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                m.len(),
                m.ino(),
            )
        });
        if watched.read && stamp == watched.stamp {
            return;
        }
        watched.stamp = stamp;
        watched.read = true;
        let text = match std::fs::read_to_string(&watched.path) {
            Ok(text) => text,
            // No file: meniscus's defaults.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => {
                tracing::warn!(%err, "could not read the settings file; nothing changed");
                return;
            }
        };
        let (new, warnings) = Settings::parse(&text, &self.settings);
        for warning in warnings {
            tracing::warn!("{warning}");
        }
        self.apply_settings(new);
    }

    /// Use `new` from now on: what changed is applied at once.
    pub fn apply_settings(&mut self, mut new: Settings) {
        let old = self.settings.clone();
        if new == old {
            return;
        }
        tracing::info!("settings changed");
        let (k, was) = (&new.keyboard, &old.keyboard);
        let wanted = k.xkb_with(self.system_keyboard.as_ref());
        if wanted != was.xkb_with(self.system_keyboard.as_ref())
            && let Some(keyboard) = self.seat.get_keyboard()
        {
            let (layout, variant, options) = wanted;
            let config = XkbConfig {
                layout: &layout,
                variant: &variant,
                options,
                ..XkbConfig::default()
            };
            match keyboard.set_xkb_config(self, config) {
                Ok(()) => tracing::info!(layout, variant, "keyboard layout"),
                Err(err) => {
                    tracing::warn!(
                        ?err,
                        layout,
                        variant,
                        "xkb can't make this keyboard layout; keeping the previous one"
                    );
                    new.keyboard.layouts = was.layouts.clone();
                    new.keyboard.variants = was.variants.clone();
                    new.keyboard.options = was.options.clone();
                }
            }
        }
        let k = &new.keyboard;
        if (k.repeat_delay, k.repeat_rate) != (was.repeat_delay, was.repeat_rate)
            && let Some(keyboard) = self.seat.get_keyboard()
        {
            keyboard.change_repeat_info(k.repeat_rate as i32, k.repeat_delay as i32);
        }
        if new.look != old.look {
            self.cursors.set_size(new.look.cursor_size);
            // The login screen always shows a wallpaper.
            let path = self
                .greeter_wallpaper(new.look.wallpaper.as_deref())
                .or_else(|| new.look.wallpaper.clone());
            self.set_wallpaper(path.as_deref());
            // The frosted glass shows the page: draw it again.
            self.backdrops.clear();
            self.needs_redraw = true;
        }
        if new.night_light.enabled && !old.night_light.enabled {
            tracing::info!("night light is not supported by meniscus yet");
        }
        let hardware =
            (&new.displays, new.touchpad, new.mouse) != (&old.displays, old.touchpad, old.mouse);
        let power = new.power != old.power;
        self.settings = new;
        if hardware {
            self.settings_version += 1;
            self.layout_monitors();
        }
        if power {
            self.restart_idle();
        }
    }

    /// The page colour (drawn under everything when there is no wallpaper).
    pub fn page_colour(&self) -> smithay::backend::renderer::Color32F {
        self.settings.look.background_rgba().into()
    }

    /// Write outputs.json to `path` from now on (the hardware backend).
    pub fn publish_outputs_to(&mut self, path: PathBuf) {
        self.outputs_file = Some(path);
        self.publish_outputs();
    }

    /// The hardware's monitors changed (plugged, lit, turned off).
    pub fn set_hardware_outputs(&mut self, outputs: Vec<HardwareOutput>) {
        self.hardware_outputs = outputs;
        self.layout_monitors();
    }

    /// The connector a meniscus output shows (its own name when nested).
    pub(crate) fn connector_of(&self, output: &str) -> String {
        self.hardware_outputs
            .iter()
            .find(|h| h.output.as_deref() == Some(output))
            .map_or_else(|| output.to_string(), |h| h.report.name.clone())
    }

    /// Write outputs.json if anything in it changed.
    pub(crate) fn publish_outputs(&mut self) {
        let Some(path) = self.outputs_file.clone() else {
            return;
        };
        let outputs = self.outputs();
        let reports: Vec<OutputReport> = self
            .hardware_outputs
            .iter()
            .map(|h| {
                let mut r = h.report.clone();
                if let Some(o) = h
                    .output
                    .as_ref()
                    .and_then(|n| outputs.iter().find(|o| o.name() == *n))
                {
                    let p = o.current_location();
                    r.position = (p.x, p.y);
                    r.scale = o.current_scale().fractional_scale();
                }
                r
            })
            .collect();
        let json = to_json(&reports);
        if json == self.outputs_written {
            return;
        }
        match write_atomically(&path, &json) {
            Ok(()) => self.outputs_written = json,
            Err(err) => {
                tracing::warn!(%err, path = %path.display(), "could not write outputs.json")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_whole_files_only() {
        let dir = std::env::temp_dir().join(format!("meniscus-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("meniscus").join("outputs.json");
        write_atomically(&path, "one").unwrap();
        write_atomically(&path, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(left.len(), 1, "no temporary files left");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
