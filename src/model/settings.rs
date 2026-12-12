//! The owner's settings (`~/.config/safyre/settings.toml`, written by the
//! Settings app): what they say, checked. Every key is optional: a missing
//! key means meniscus's own default, a bad one keeps the value it had before
//! (with a warning for the log). No Wayland here; the shell applies them.

use std::{collections::BTreeMap, fmt, str::FromStr};

use super::system_keyboard::SystemLayout;

/// A monitor mode: `WxH@refresh` with the refresh in mHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mode {
    pub w: u32,
    pub h: u32,
    pub refresh_mhz: u32,
}

impl fmt::Display for Mode {
    /// `2560x1600@60.000`: the spelling in settings.toml and outputs.json.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}x{}@{}.{:03}",
            self.w,
            self.h,
            self.refresh_mhz / 1000,
            self.refresh_mhz % 1000
        )
    }
}

impl FromStr for Mode {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let (size, refresh) = s.split_once('@').ok_or(())?;
        let (w, h) = size.split_once('x').ok_or(())?;
        let (hz, frac) = refresh.split_once('.').ok_or(())?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !(digits(w) && digits(h) && digits(hz) && digits(frac) && frac.len() == 3) {
            return Err(());
        }
        let n = |s: &str| s.parse::<u32>().map_err(|_| ());
        let mode = Mode {
            w: n(w)?,
            h: n(h)?,
            refresh_mhz: n(hz)?
                .checked_mul(1000)
                .and_then(|m| m.checked_add(n(frac).ok()?))
                .ok_or(())?,
        };
        (mode.w > 0 && mode.h > 0).then_some(mode).ok_or(())
    }
}

impl Mode {
    /// A mode from its timings: `clock_khz` pixel clock over `htotal` x
    /// `vtotal` pixels a frame (interlaced frames come twice as often,
    /// double-scanned ones half as often).
    pub fn from_timings(
        (w, h): (u32, u32),
        clock_khz: u32,
        htotal: u32,
        vtotal: u32,
        interlace: bool,
        double_scan: bool,
    ) -> Mode {
        let pixels = htotal as u64 * vtotal as u64;
        let mut mhz = (clock_khz as u64 * 1_000_000 + pixels / 2)
            .checked_div(pixels)
            .unwrap_or(0);
        if interlace {
            mhz *= 2;
        }
        if double_scan {
            mhz /= 2;
        }
        Mode {
            w,
            h,
            refresh_mhz: mhz.min(u32::MAX as u64) as u32,
        }
    }
}

/// One monitor's section (`[display."eDP-1"]`). `None`: meniscus decides.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Display {
    pub enabled: Option<bool>,
    pub mode: Option<Mode>,
    pub scale: Option<f64>,
    pub position: Option<(i32, i32)>,
}

impl Display {
    /// Shown, unless the file says otherwise.
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schedule {
    Manual,
    /// 19:00–07:00 local time.
    Sunset,
    /// `from`–`to`, minutes after midnight.
    Custom {
        from: u32,
        to: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NightLight {
    pub enabled: bool,
    pub temperature: u32,
    pub schedule: Schedule,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keyboard {
    /// xkb layouts, first = default. Empty: the system's default.
    pub layouts: Vec<String>,
    /// One per layout ("" = none).
    pub variants: Vec<String>,
    pub options: String,
    /// ms
    pub repeat_delay: u32,
    /// keys per second
    pub repeat_rate: u32,
}

impl Keyboard {
    /// The comma-separated `layout`, `variant` and `options` xkb wants.
    pub fn xkb(&self) -> (String, String, Option<String>) {
        (
            self.layouts.join(","),
            self.variants.join(","),
            (!self.options.is_empty()).then(|| self.options.clone()),
        )
    }

    /// Like `xkb`, but with no layouts of the owner's own the system's layout
    /// is used, and with neither, xkb's default.
    pub fn xkb_with(&self, system: Option<&SystemLayout>) -> (String, String, Option<String>) {
        if !self.layouts.is_empty() {
            return self.xkb();
        }
        match system {
            Some(s) => (
                s.layouts.join(","),
                s.variants.join(","),
                (!s.options.is_empty()).then(|| s.options.clone()),
            ),
            None => (String::new(), String::new(), None),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touchpad {
    pub tap_to_click: bool,
    /// false: fingers down scroll the page down (the owner's choice).
    pub natural_scroll: bool,
    /// libinput pointer acceleration, -1 … 1.
    pub speed: f64,
    pub disable_while_typing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mouse {
    pub natural_scroll: bool,
    pub speed: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// An image drawn as the page; `None`: the plain `background` colour.
    pub wallpaper: Option<String>,
    /// The page colour, RGB.
    pub background: [u8; 3],
    /// Pointer size in logical px.
    pub cursor_size: u32,
}

impl Look {
    /// The page colour as 0…1 RGBA.
    pub fn background_rgba(&self) -> [f32; 4] {
        let [r, g, b] = self.background;
        [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Power {
    /// Seconds without input before the screen locks; 0 = never.
    pub lock_after: u32,
    /// Seconds without input before the computer sleeps; 0 = never.
    pub sleep_after: u32,
}

/// Everything meniscus takes from settings.toml.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// By connector name (`eDP-1`).
    pub displays: BTreeMap<String, Display>,
    pub night_light: NightLight,
    pub keyboard: Keyboard,
    pub touchpad: Touchpad,
    pub mouse: Mouse,
    pub look: Look,
    pub power: Power,
}

impl Default for Settings {
    /// meniscus as it is with no settings file.
    fn default() -> Self {
        Settings {
            displays: BTreeMap::new(),
            night_light: NightLight {
                enabled: false,
                temperature: 4000,
                schedule: Schedule::Manual,
            },
            keyboard: Keyboard {
                layouts: Vec::new(),
                variants: Vec::new(),
                options: String::new(),
                repeat_delay: 400,
                repeat_rate: 30,
            },
            touchpad: Touchpad {
                tap_to_click: true,
                natural_scroll: false,
                speed: 0.0,
                disable_while_typing: true,
            },
            mouse: Mouse {
                natural_scroll: false,
                speed: 0.0,
            },
            look: Look {
                wallpaper: None,
                background: [0xfb, 0xfb, 0xfa],
                cursor_size: 24,
            },
            power: Power {
                lock_after: 600,
                sleep_after: 0,
            },
        }
    }
}

/// Reads one file, remembering what was wrong with it.
struct Reader<'a> {
    root: &'a toml::Table,
    warnings: Vec<String>,
}

impl Reader<'_> {
    /// `[section].key` (or `[display."name"].key` with `section` =
    /// `display."name"`): the default when missing, `previous` when it can't
    /// be read by `read`.
    fn get<T>(
        &mut self,
        table: Option<&toml::Table>,
        section: &str,
        key: &str,
        default: T,
        previous: T,
        read: impl FnOnce(&toml::Value) -> Option<T>,
    ) -> T {
        let Some(value) = table.and_then(|t| t.get(key)) else {
            return default;
        };
        match read(value) {
            Some(v) => v,
            None => {
                self.warnings.push(format!(
                    "settings: [{section}] {key} = {value} is not valid; keeping the previous value"
                ));
                previous
            }
        }
    }

    fn section(&mut self, name: &str) -> Option<&toml::Table> {
        match self.root.get(name) {
            None => None,
            Some(toml::Value::Table(t)) => Some(t),
            Some(_) => {
                self.warnings
                    .push(format!("settings: {name} should be a [{name}] section"));
                None
            }
        }
    }
}

fn boolean(v: &toml::Value) -> Option<bool> {
    v.as_bool()
}

/// A number (integer or float) in `range`.
fn number(range: std::ops::RangeInclusive<f64>) -> impl FnOnce(&toml::Value) -> Option<f64> {
    move |v| {
        let n = v.as_float().or_else(|| v.as_integer().map(|i| i as f64))?;
        range.contains(&n).then_some(n)
    }
}

/// A whole number in `range`.
fn whole(range: std::ops::RangeInclusive<i64>) -> impl FnOnce(&toml::Value) -> Option<u32> {
    move |v| {
        let n = v.as_integer()?;
        (range.contains(&n)).then(|| u32::try_from(n).ok())?
    }
}

/// `HH:MM` as minutes after midnight.
pub fn parse_clock(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// `#rrggbb` as RGB.
pub fn parse_colour(s: &str) -> Option<[u8; 3]> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// A list of xkb names: strings with no commas or spaces.
fn names(allow_empty: bool) -> impl Fn(&toml::Value) -> Option<Vec<String>> {
    move |v| {
        v.as_array()?
            .iter()
            .map(|n| {
                let n = n.as_str()?;
                let ok = (allow_empty || !n.is_empty())
                    && n.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_-()".contains(c));
                ok.then(|| n.to_string())
            })
            .collect()
    }
}

impl Settings {
    /// Read settings.toml's text. Missing keys get meniscus's defaults; a
    /// key that can't be used keeps its value from `previous`. If the file
    /// isn't TOML at all, everything stays as in `previous`. Returns the
    /// settings and a line for the log about each problem.
    pub fn parse(text: &str, previous: &Settings) -> (Settings, Vec<String>) {
        let root: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(err) => {
                let first = err.to_string().lines().next().unwrap_or("").to_string();
                return (
                    previous.clone(),
                    vec![format!(
                        "settings: the file can't be read ({first}); nothing changed"
                    )],
                );
            }
        };
        let mut r = Reader {
            root: &root,
            warnings: Vec::new(),
        };
        let d = Settings::default();
        let p = previous;

        // Monitors.
        let mut displays = BTreeMap::new();
        if let Some(all) = r.section("display").cloned() {
            for (name, table) in &all {
                let Some(t) = table.as_table() else {
                    r.warnings
                        .push(format!("settings: display.\"{name}\" should be a section"));
                    continue;
                };
                let s = format!("display.\"{name}\"");
                let was = p.displays.get(name).cloned().unwrap_or_default();
                let display = Display {
                    enabled: r.get(Some(t), &s, "enabled", None, was.enabled, |v| {
                        v.as_bool().map(Some)
                    }),
                    mode: r.get(Some(t), &s, "mode", None, was.mode, |v| {
                        v.as_str()?.parse().ok().map(Some)
                    }),
                    scale: r.get(Some(t), &s, "scale", None, was.scale, |v| {
                        let n = number(1.0..=3.0)(v)?;
                        ((n * 4.0).fract() == 0.0).then_some(Some(n))
                    }),
                    position: r.get(Some(t), &s, "position", None, was.position, |v| {
                        let a = v.as_array()?;
                        let n = |i: usize| -> Option<i32> {
                            let v = a.get(i)?;
                            let f = v.as_integer().map(|i| i as f64).or(v.as_float())?;
                            (f.fract() == 0.0 && f.abs() <= 1e6).then_some(f as i32)
                        };
                        if a.len() != 2 {
                            return None;
                        }
                        Some(Some((n(0)?, n(1)?)))
                    }),
                };
                displays.insert(name.clone(), display);
            }
        }

        let t = r.section("night_light").cloned();
        let t = t.as_ref();
        let s = "night_light";
        let enabled = r.get(t, s, "enabled", false, p.night_light.enabled, boolean);
        let temperature = r.get(
            t,
            s,
            "temperature",
            d.night_light.temperature,
            p.night_light.temperature,
            whole(2500..=6500),
        );
        let (pf, pt) = match p.night_light.schedule {
            Schedule::Custom { from, to } => (from, to),
            _ => (19 * 60, 7 * 60),
        };
        let from = r.get(t, s, "from", 19 * 60, pf, |v| parse_clock(v.as_str()?));
        let to = r.get(t, s, "to", 7 * 60, pt, |v| parse_clock(v.as_str()?));
        let schedule = r.get(
            t,
            s,
            "schedule",
            Schedule::Manual,
            p.night_light.schedule,
            |v| match v.as_str()? {
                "manual" => Some(Schedule::Manual),
                "sunset" => Some(Schedule::Sunset),
                "custom" => Some(Schedule::Custom { from, to }),
                _ => None,
            },
        );
        let night_light = NightLight {
            enabled,
            temperature,
            schedule,
        };

        let t = r.section("keyboard").cloned();
        let t = t.as_ref();
        let s = "keyboard";
        let (dk, pk) = (&d.keyboard, &p.keyboard);
        let layouts = r.get(
            t,
            s,
            "layouts",
            dk.layouts.clone(),
            pk.layouts.clone(),
            |v| names(false)(v).filter(|l| !l.is_empty()),
        );
        let mut variants = r.get(
            t,
            s,
            "variants",
            Vec::new(),
            pk.variants.clone(),
            names(true),
        );
        if !variants.is_empty() && variants.len() != layouts.len() {
            r.warnings.push(format!(
                "settings: [keyboard] has {} variants for {} layouts; using them in order",
                variants.len(),
                layouts.len()
            ));
        }
        if variants.iter().all(|v| v.is_empty()) {
            variants.clear();
        } else {
            variants.resize(layouts.len(), String::new());
        }
        let keyboard = Keyboard {
            layouts,
            variants,
            options: r.get(
                t,
                s,
                "options",
                dk.options.clone(),
                pk.options.clone(),
                |v| {
                    let o = v.as_str()?;
                    o.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_-:,()".contains(c))
                        .then(|| o.to_string())
                },
            ),
            repeat_delay: r.get(
                t,
                s,
                "repeat_delay",
                dk.repeat_delay,
                pk.repeat_delay,
                whole(150..=1000),
            ),
            repeat_rate: r.get(
                t,
                s,
                "repeat_rate",
                dk.repeat_rate,
                pk.repeat_rate,
                whole(5..=60),
            ),
        };

        let t = r.section("touchpad").cloned();
        let t = t.as_ref();
        let s = "touchpad";
        let (dt, pt) = (d.touchpad, p.touchpad);
        let touchpad = Touchpad {
            tap_to_click: r.get(
                t,
                s,
                "tap_to_click",
                dt.tap_to_click,
                pt.tap_to_click,
                boolean,
            ),
            natural_scroll: r.get(
                t,
                s,
                "natural_scroll",
                dt.natural_scroll,
                pt.natural_scroll,
                boolean,
            ),
            speed: r.get(t, s, "speed", dt.speed, pt.speed, number(-1.0..=1.0)),
            disable_while_typing: r.get(
                t,
                s,
                "disable_while_typing",
                dt.disable_while_typing,
                pt.disable_while_typing,
                boolean,
            ),
        };

        let t = r.section("mouse").cloned();
        let t = t.as_ref();
        let s = "mouse";
        let mouse = Mouse {
            natural_scroll: r.get(
                t,
                s,
                "natural_scroll",
                d.mouse.natural_scroll,
                p.mouse.natural_scroll,
                boolean,
            ),
            speed: r.get(
                t,
                s,
                "speed",
                d.mouse.speed,
                p.mouse.speed,
                number(-1.0..=1.0),
            ),
        };

        let t = r.section("look").cloned();
        let t = t.as_ref();
        let s = "look";
        let look = Look {
            wallpaper: r.get(
                t,
                s,
                "wallpaper",
                None,
                p.look.wallpaper.clone(),
                |v| match v.as_str()? {
                    "" => Some(None),
                    path if path.starts_with('/') => Some(Some(path.to_string())),
                    _ => None,
                },
            ),
            background: r.get(
                t,
                s,
                "background",
                d.look.background,
                p.look.background,
                |v| parse_colour(v.as_str()?),
            ),
            cursor_size: r.get(
                t,
                s,
                "cursor_size",
                d.look.cursor_size,
                p.look.cursor_size,
                whole(8..=256),
            ),
        };

        let t = r.section("power").cloned();
        let t = t.as_ref();
        let s = "power";
        let seconds = || whole(0..=i64::from(u32::MAX));
        let power = Power {
            lock_after: r.get(
                t,
                s,
                "lock_after",
                d.power.lock_after,
                p.power.lock_after,
                seconds(),
            ),
            sleep_after: r.get(
                t,
                s,
                "sleep_after",
                d.power.sleep_after,
                p.power.sleep_after,
                seconds(),
            ),
        };

        (
            Settings {
                displays,
                night_light,
                keyboard,
                touchpad,
                mouse,
                look,
                power,
            },
            r.warnings,
        )
    }

    /// The section for connector `name` (all defaults if there is none).
    pub fn display(&self, name: &str) -> Display {
        self.displays.get(name).cloned().unwrap_or_default()
    }
}

/// Where each monitor goes on the desk (logical px, top-left corners), in
/// the order given: `(connector, logical size)`. Monitors with a
/// `position` in `settings` go there; the rest follow left to right after
/// the rightmost edge so far, tops at 0 (meniscus's own layout when there
/// are no settings).
pub fn arrange(monitors: &[(String, (f64, f64))], settings: &Settings) -> Vec<(f64, f64)> {
    let placed: Vec<Option<(f64, f64)>> = monitors
        .iter()
        .map(|(name, _)| {
            settings
                .display(name)
                .position
                .map(|(x, y)| (x as f64, y as f64))
        })
        .collect();
    let mut right = monitors
        .iter()
        .zip(&placed)
        .filter_map(|((_, (w, _)), p)| p.map(|(x, _)| x + w))
        .fold(0.0, f64::max);
    monitors
        .iter()
        .zip(placed)
        .map(|((_, (w, _)), p)| {
            p.unwrap_or_else(|| {
                let at = (right, 0.0);
                right += w;
                at
            })
        })
        .collect()
}

/// The part of an image `image` px big to show on a page `page` big so it
/// covers all of it, keeping its shape (cut evenly at the sides or top and
/// bottom): `(x, y, w, h)` in image px.
pub fn cover(image: (f64, f64), page: (f64, f64)) -> (f64, f64, f64, f64) {
    let (iw, ih) = image;
    let (pw, ph) = page;
    if iw <= 0.0 || ih <= 0.0 || pw <= 0.0 || ph <= 0.0 {
        return (0.0, 0.0, iw.max(0.0), ih.max(0.0));
    }
    if iw / ih > pw / ph {
        let w = ih * pw / ph;
        ((iw - w) / 2.0, 0.0, w, ih)
    } else {
        let h = iw * ph / pw;
        (0.0, (ih - h) / 2.0, iw, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> (Settings, Vec<String>) {
        Settings::parse(text, &Settings::default())
    }

    #[test]
    fn modes_are_spelled_with_three_decimals() {
        let m: Mode = "2560x1600@60.000".parse().unwrap();
        assert_eq!(
            m,
            Mode {
                w: 2560,
                h: 1600,
                refresh_mhz: 60_000
            }
        );
        assert_eq!(m.to_string(), "2560x1600@60.000");
        let odd = Mode {
            w: 1920,
            h: 1080,
            refresh_mhz: 59_940,
        };
        assert_eq!(odd.to_string(), "1920x1080@59.940");
        assert_eq!(odd.to_string().parse::<Mode>(), Ok(odd));
        for bad in [
            "",
            "2560x1600",
            "2560x1600@60",
            "2560x1600@60.0",
            "x1600@60.000",
            "0x0@60.000",
            "axb@60.000",
            "2560x1600@-60.000",
            "1x1@4294967.999",
        ] {
            assert!(bad.parse::<Mode>().is_err(), "{bad}");
        }
    }

    #[test]
    fn refresh_comes_from_the_timings() {
        // CEA 1080p60: 148.5 MHz over 2200 x 1125.
        let m = Mode::from_timings((1920, 1080), 148_500, 2200, 1125, false, false);
        assert_eq!(m.to_string(), "1920x1080@60.000");
        // The 59.94 Hz version.
        let m = Mode::from_timings((1920, 1080), 148_352, 2200, 1125, false, false);
        assert_eq!(m.to_string(), "1920x1080@59.940");
        let i = Mode::from_timings((1920, 1080), 74_250, 2200, 1125, true, false);
        assert_eq!(i.refresh_mhz, 60_000);
        assert_eq!(
            Mode::from_timings((1, 1), 1, 0, 0, false, false).refresh_mhz,
            0
        );
    }

    #[test]
    fn no_file_is_meniscus_as_it_was() {
        let (s, w) = parse("");
        assert_eq!(s, Settings::default());
        assert!(w.is_empty());
        assert!(!s.touchpad.natural_scroll, "fingers down = page down");
        assert_eq!(s.power.lock_after, 600);
        assert_eq!(s.look.background, [0xfb, 0xfb, 0xfa]);
        assert_eq!((s.keyboard.repeat_delay, s.keyboard.repeat_rate), (400, 30));
    }

    #[test]
    fn reads_the_contracts_example() {
        let text = r##"
[display."eDP-1"]
enabled = true
mode = "2560x1600@60.000"
scale = 2.0
position = [0, 0]

[night_light]
enabled = false
temperature = 4000
schedule = "custom"
from = "19:00"
to = "07:00"

[keyboard]
layouts = ["us", "de"]
variants = ["", "nodeadkeys"]
options = "grp:alt_shift_toggle"
repeat_delay = 250
repeat_rate = 40

[touchpad]
tap_to_click = false
natural_scroll = true
speed = 0.5
disable_while_typing = false

[mouse]
natural_scroll = true
speed = -1

[look]
wallpaper = "/usr/share/backgrounds/safyre.png"
background = "#102030"
cursor_size = 32

[power]
lock_after = 300
sleep_after = 1800

[clock]
format_24h = true

[something_new]
x = 1
"##;
        let (s, w) = parse(text);
        assert!(w.is_empty(), "{w:?}");
        let e = s.display("eDP-1");
        assert_eq!(e.enabled, Some(true));
        assert_eq!(e.mode.unwrap().to_string(), "2560x1600@60.000");
        assert_eq!((e.scale, e.position), (Some(2.0), Some((0, 0))));
        assert_eq!(
            s.night_light.schedule,
            Schedule::Custom {
                from: 19 * 60,
                to: 7 * 60
            }
        );
        assert_eq!(
            s.keyboard.xkb(),
            (
                "us,de".into(),
                ",nodeadkeys".into(),
                Some("grp:alt_shift_toggle".into())
            )
        );
        assert_eq!((s.keyboard.repeat_delay, s.keyboard.repeat_rate), (250, 40));
        assert_eq!(
            s.touchpad,
            Touchpad {
                tap_to_click: false,
                natural_scroll: true,
                speed: 0.5,
                disable_while_typing: false
            }
        );
        assert_eq!(
            s.mouse,
            Mouse {
                natural_scroll: true,
                speed: -1.0
            }
        );
        assert_eq!(
            s.look.wallpaper.as_deref(),
            Some("/usr/share/backgrounds/safyre.png")
        );
        assert_eq!(s.look.background, [0x10, 0x20, 0x30]);
        assert_eq!(s.look.cursor_size, 32);
        assert_eq!(
            s.power,
            Power {
                lock_after: 300,
                sleep_after: 1800
            }
        );
    }

    #[test]
    fn a_bad_value_keeps_the_previous_one_for_that_key_only() {
        let (before, _) = parse("[keyboard]\nrepeat_delay = 250\nrepeat_rate = 40\n");
        let (after, w) = Settings::parse(
            "[keyboard]\nrepeat_delay = 5000\nrepeat_rate = 20\n",
            &before,
        );
        assert_eq!(after.keyboard.repeat_delay, 250, "kept");
        assert_eq!(after.keyboard.repeat_rate, 20, "the good key still changes");
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("repeat_delay"), "{w:?}");
    }

    #[test]
    fn out_of_range_and_wrongly_typed_values_are_refused() {
        let cases = [
            "[keyboard]\nrepeat_rate = 61",
            "[keyboard]\nrepeat_rate = \"fast\"",
            "[keyboard]\nlayouts = []",
            "[keyboard]\nlayouts = [\"us,de\"]",
            "[touchpad]\nspeed = 1.5",
            "[touchpad]\ntap_to_click = 1",
            "[mouse]\nspeed = \"slow\"",
            "[look]\nbackground = \"red\"",
            "[look]\nbackground = \"#12345\"",
            "[look]\nwallpaper = \"relative.png\"",
            "[look]\ncursor_size = 0",
            "[power]\nlock_after = -1",
            "[night_light]\ntemperature = 9000",
            "[night_light]\nschedule = \"always\"",
            "[night_light]\nfrom = \"25:00\"",
            "[display.\"DP-1\"]\nscale = 1.1",
            "[display.\"DP-1\"]\nscale = 4.0",
            "[display.\"DP-1\"]\nmode = \"big\"",
            "[display.\"DP-1\"]\nposition = [1, 2, 3]",
            "[display.\"DP-1\"]\nposition = [1.5, 0]",
            "[display.\"DP-1\"]\nenabled = \"yes\"",
        ];
        for text in cases {
            let (s, w) = parse(text);
            assert_eq!(w.len(), 1, "{text}: {w:?}");
            let mut expected = Settings::default();
            if text.contains("DP-1") {
                expected.displays.insert("DP-1".into(), Display::default());
            }
            assert_eq!(s, expected, "{text}");
        }
    }

    #[test]
    fn a_removed_key_goes_back_to_the_default() {
        let (before, _) = parse("[power]\nlock_after = 60\n");
        let (after, w) = Settings::parse("[power]\n", &before);
        assert!(w.is_empty());
        assert_eq!(after.power.lock_after, 600);
    }

    #[test]
    fn a_broken_file_changes_nothing() {
        let (before, _) = parse("[power]\nlock_after = 60\n");
        let (after, w) = Settings::parse("[power\nlock_after = ", &before);
        assert_eq!(after, before);
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn xkb_with_prefers_the_owner_then_the_system() {
        let system = SystemLayout {
            layouts: vec!["us".into(), "de".into()],
            variants: vec!["".into(), "nodeadkeys".into()],
            options: "grp:alt_shift_toggle".into(),
            model: String::new(),
        };
        let (mut s, _) = parse("");
        assert_eq!(s.keyboard.xkb_with(None), ("".into(), "".into(), None));
        assert_eq!(
            s.keyboard.xkb_with(Some(&system)),
            (
                "us,de".into(),
                ",nodeadkeys".into(),
                Some("grp:alt_shift_toggle".into())
            )
        );
        s.keyboard.layouts = vec!["fr".into()];
        assert_eq!(
            s.keyboard.xkb_with(Some(&system)),
            ("fr".into(), "".into(), None)
        );
    }

    #[test]
    fn variants_follow_the_layouts() {
        let (s, w) = parse("[keyboard]\nlayouts = [\"us\", \"de\"]\nvariants = [\"\"]\n");
        assert_eq!(w.len(), 1, "mismatch is logged");
        assert!(s.keyboard.variants.is_empty(), "all empty: no variants");
        let (s, _) = parse("[keyboard]\nlayouts = [\"us\", \"de\"]\nvariants = [\"intl\"]\n");
        assert_eq!(s.keyboard.variants, vec!["intl", ""]);
        assert_eq!(s.keyboard.xkb().1, "intl,");
        let (s, _) = parse("[keyboard]\nlayouts = [\"us\"]\noptions = \"\"\n");
        assert_eq!(s.keyboard.xkb(), ("us".into(), "".into(), None));
    }

    #[test]
    fn a_bad_display_value_keeps_that_monitors_previous_one() {
        let (before, _) = parse("[display.\"DP-1\"]\nscale = 1.5\nenabled = false\n");
        let (after, w) =
            Settings::parse("[display.\"DP-1\"]\nscale = 9\nenabled = true\n", &before);
        assert_eq!(w.len(), 1);
        let d = after.display("DP-1");
        assert_eq!((d.scale, d.enabled), (Some(1.5), Some(true)));
        assert!(after.display("HDMI-A-1").is_enabled(), "unknown: shown");
    }

    #[test]
    fn integers_are_fine_where_numbers_are_wanted() {
        let (s, w) = parse("[display.\"DP-1\"]\nscale = 2\n[touchpad]\nspeed = 1\n");
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(s.display("DP-1").scale, Some(2.0));
        assert_eq!(s.touchpad.speed, 1.0);
    }

    #[test]
    fn clock_and_colour_spellings() {
        assert_eq!(parse_clock("07:00"), Some(420));
        assert_eq!(parse_clock("7:05"), Some(425));
        assert_eq!(parse_clock("23:59"), Some(23 * 60 + 59));
        assert_eq!(parse_clock("24:00"), None);
        assert_eq!(parse_clock("12:5"), None);
        assert_eq!(parse_colour("#fbfbfa"), Some([0xfb, 0xfb, 0xfa]));
        assert_eq!(parse_colour("#FFFFFF"), Some([255, 255, 255]));
        assert_eq!(parse_colour("fbfbfa"), None);
        assert_eq!(parse_colour("#fbfbfg"), None);
        let look = Settings::default().look;
        assert!((look.background_rgba()[0] - 0xfb as f32 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn monitors_go_where_the_settings_put_them_and_the_rest_follow() {
        let mons = vec![
            ("eDP-1".to_string(), (1280.0, 800.0)),
            ("DP-1".to_string(), (1920.0, 1080.0)),
            ("HDMI-A-1".to_string(), (1000.0, 500.0)),
        ];
        let none = Settings::default();
        assert_eq!(
            arrange(&mons, &none),
            vec![(0.0, 0.0), (1280.0, 0.0), (3200.0, 0.0)],
            "left to right without settings"
        );
        let (s, _) = parse(
            "[display.\"DP-1\"]\nposition = [0, 0]\n[display.\"eDP-1\"]\nposition = [1920, 280]\n",
        );
        assert_eq!(
            arrange(&mons, &s),
            vec![(1920.0, 280.0), (0.0, 0.0), (3200.0, 0.0)]
        );
    }

    #[test]
    fn a_wallpaper_covers_the_page_cut_evenly() {
        // A wide image on a 16:10 page: cut at the sides.
        assert_eq!(
            cover((4000.0, 1600.0), (1600.0, 1000.0)),
            (720.0, 0.0, 2560.0, 1600.0)
        );
        // A tall one: cut top and bottom.
        assert_eq!(
            cover((1000.0, 1000.0), (2000.0, 1000.0)),
            (0.0, 250.0, 1000.0, 500.0)
        );
        assert_eq!(
            cover((1600.0, 1000.0), (1600.0, 1000.0)),
            (0.0, 0.0, 1600.0, 1000.0)
        );
    }
}
