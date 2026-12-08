//! Finding installed apps for the half-ring.

use std::{
    env,
    path::{Path, PathBuf},
};

use crate::model::desktop::{self, DesktopEntry};

/// At most this many desktop files are read...
const MAX_FILES: usize = 5000;
/// ...each at most this big.
const MAX_FILE_BYTES: u64 = 64 * 1024;

/// The `applications` directories to look in, most important first: the
/// user's own (`$XDG_DATA_HOME`), then the system's (`$XDG_DATA_DIRS`).
pub fn application_dirs() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let data_home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".local/share")));
    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    data_home
        .into_iter()
        .chain(
            data_dirs
                .split(':')
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
        )
        .map(|d| d.join("applications"))
        .collect()
}

/// Every visible app in `dirs` (most important first), merged by id and
/// sorted by name. Apps whose `TryExec` program isn't installed are left out.
pub fn scan(dirs: &[PathBuf]) -> Vec<DesktopEntry> {
    let mut found = Vec::new();
    let mut budget = MAX_FILES;
    // Terminal apps run in Safyre Terminal when it's installed.
    let terminal = desktop::terminal_here();
    for dir in dirs {
        collect(dir, dir, &terminal, &mut found, &mut budget, 0);
    }
    desktop::merge(found)
        .into_iter()
        .filter(|e| e.try_exec.as_deref().is_none_or(program_exists))
        .collect()
}

fn collect(
    root: &Path,
    dir: &Path,
    terminal: &str,
    found: &mut Vec<DesktopEntry>,
    budget: &mut usize,
    depth: usize,
) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if *budget == 0 {
            return;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < 4 {
                collect(root, &path, terminal, found, budget, depth + 1);
            }
            continue;
        }
        if path.extension().is_none_or(|e| e != "desktop") || meta.len() > MAX_FILE_BYTES {
            continue;
        }
        *budget -= 1;
        let (Ok(text), Some(relative)) = (
            std::fs::read_to_string(&path),
            path.strip_prefix(root).ok().and_then(|r| r.to_str()),
        ) else {
            continue;
        };
        if let Some(entry) =
            desktop::parse_with_terminal(&desktop::file_id(relative), &text, terminal)
        {
            found.push(entry);
        }
    }
}

/// Whether a program can be run: an absolute path that exists, or a name
/// found on `$PATH`.
pub(crate) fn program_exists(program: &str) -> bool {
    let program = Path::new(program);
    if program.is_absolute() {
        return program.is_file();
    }
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|d| d.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("meniscus-apps-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn app(name: &str, exec: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n")
    }

    #[test]
    fn scans_merges_and_filters() {
        let user = temp_dir("user");
        let system = temp_dir("system");
        write(&system, "editor.desktop", &app("Editor (system)", "ed"));
        write(&user, "editor.desktop", &app("Editor (mine)", "ed --mine"));
        write(&system, "kde/files.desktop", &app("Files", "dolphin"));
        write(&system, "readme.txt", &app("Not an app file", "x"));
        write(
            &system,
            "gone.desktop",
            "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\nTryExec=/nonexistent/gone\n",
        );
        write(&system, "huge.desktop", &"#".repeat(70 * 1024));
        let apps = scan(&[user.clone(), system.clone()]);
        let summary: Vec<_> = apps
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("editor.desktop", "Editor (mine)"),
                ("kde-files.desktop", "Files")
            ]
        );
        let _ = std::fs::remove_dir_all(user);
        let _ = std::fs::remove_dir_all(system);
    }

    #[test]
    fn missing_directories_are_fine() {
        assert!(scan(&[PathBuf::from("/nonexistent/meniscus/apps")]).is_empty());
    }
}

// ---- The open ring ----

use super::MeniscusState;
use crate::model::ring::{self, Ring, RingHit};

/// The ring while it is open: the apps found when it opened, and its state.
#[derive(Debug, Clone)]
pub struct OpenRing {
    pub ring: Ring,
    pub apps: Vec<DesktopEntry>,
}

impl OpenRing {
    /// Indexes into `apps` that match the filter, best first.
    pub fn matches(&self) -> Vec<usize> {
        let names: Vec<&str> = self.apps.iter().map(|a| a.name.as_str()).collect();
        ring::matches(&names, &self.ring.filter)
    }
}

/// keysyms the ring reacts to.
mod keysym {
    pub const ESCAPE: u32 = 0xff1b;
    pub const RETURN: u32 = 0xff0d;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const BACKSPACE: u32 = 0xff08;
    pub const UP: u32 = 0xff52;
    pub const DOWN: u32 = 0xff54;
    pub const PAGE_UP: u32 = 0xff55;
    pub const PAGE_DOWN: u32 = 0xff56;
}

/// A window that shows this long after a launch from the wheel may still be
/// that launch's (apps can be slow to start).
pub const WHEEL_LAUNCH_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Longest filter kept (characters).
const MAX_FILTER: usize = 64;

impl MeniscusState {
    pub fn toggle_ring(&mut self) {
        if self.launcher.is_some() {
            self.close_ring();
        } else {
            self.open_ring();
        }
    }

    /// Open the ring, looking for installed apps afresh.
    pub fn open_ring(&mut self) {
        let apps = scan(&self.app_dirs);
        tracing::info!(apps = apps.len(), "half-ring opened");
        self.launcher = Some(OpenRing {
            ring: Ring::default(),
            apps,
        });
        self.needs_redraw = true;
        let time = self.now_ms();
        self.refresh_pointer_focus(time);
    }

    pub fn close_ring(&mut self) {
        if self.launcher.take().is_some() {
            self.needs_redraw = true;
            let time = self.now_ms();
            self.refresh_pointer_focus(time);
        }
    }

    /// Start the app at `index` in the ring's list and close the ring.
    fn launch(&mut self, index: usize) {
        let Some(app) = self
            .launcher
            .as_ref()
            .and_then(|l| l.apps.get(index).cloned())
        else {
            return;
        };
        tracing::info!(app = app.name, "launching");
        self.close_ring();
        // Its window will hang from the wheel (see `link_to_wheel`).
        if let Some(pid) = self.spawn(&app.argv) {
            self.wheel_launches
                .retain(|(_, at)| at.elapsed() < WHEEL_LAUNCH_WAIT);
            if self.wheel_launches.len() >= 16 {
                self.wheel_launches.remove(0);
            }
            self.wheel_launches.push((pid, std::time::Instant::now()));
        }
    }

    /// A key while the ring is open.
    pub(crate) fn ring_key(&mut self, sym: u32, text: Option<char>) {
        let Some(open) = self.launcher.as_mut() else {
            return;
        };
        let count = open.matches().len();
        let page_rows = ring::visible_rows() as i64;
        match sym {
            keysym::ESCAPE => return self.close_ring(),
            keysym::RETURN | keysym::KP_ENTER => {
                let pick = open.matches().get(open.ring.selected).copied();
                if let Some(index) = pick {
                    self.launch(index);
                }
                return;
            }
            keysym::BACKSPACE => {
                let mut filter = open.ring.filter.clone();
                filter.pop();
                open.ring.set_filter(filter);
            }
            keysym::UP => open.ring.step(-1, count),
            keysym::DOWN => open.ring.step(1, count),
            keysym::PAGE_UP => open.ring.step(-page_rows, count),
            keysym::PAGE_DOWN => open.ring.step(page_rows, count),
            _ => {
                if let Some(c) = text.filter(|c| !c.is_control())
                    && open.ring.filter.chars().count() < MAX_FILTER
                {
                    let filter = format!("{}{c}", open.ring.filter);
                    open.ring.set_filter(filter);
                }
            }
        }
        self.needs_redraw = true;
    }

    /// What a point is over in the open ring.
    fn ring_hit(&self, p: crate::model::Point) -> Option<(RingHit, Vec<usize>)> {
        let open = self.launcher.as_ref()?;
        let matches = open.matches();
        Some((
            open.ring.hit(p, matches.len(), self.desk.primary_size()),
            matches,
        ))
    }

    /// A button while the ring is open: a name launches, the band does
    /// nothing, anywhere else closes the ring. Nothing reaches the apps.
    pub(crate) fn ring_button(&mut self, button: u32, pressed: bool) {
        if !pressed || button != super::input::BTN_LEFT {
            return;
        }
        let p = crate::model::Point::new(self.input.pointer.x, self.input.pointer.y);
        match self.ring_hit(p) {
            Some((RingHit::Entry(i), matches)) => {
                if let Some(&index) = matches.get(i) {
                    self.launch(index);
                }
            }
            Some((RingHit::Band, _)) => {}
            _ => self.close_ring(),
        }
    }

    /// The pointer moved while the ring is open: the row under it is picked.
    pub(crate) fn ring_motion(&mut self) {
        let p = crate::model::Point::new(self.input.pointer.x, self.input.pointer.y);
        if let Some((RingHit::Entry(i), _)) = self.ring_hit(p)
            && let Some(open) = self.launcher.as_mut()
            && open.ring.selected != i
        {
            open.ring.selected = i;
            self.needs_redraw = true;
        }
    }

    /// Scrolling while the ring is open turns it.
    pub(crate) fn ring_scroll(&mut self, notches: f64) {
        if let Some(open) = self.launcher.as_mut() {
            let count = open.matches().len();
            // Scrolling the content down moves on.
            open.ring.turn(notches.round() as i64, count);
            self.needs_redraw = true;
        }
    }
}

// ---- Drawing ----

use smithay::backend::renderer::gles::GlesRenderer;

use super::{
    drops::{DropShaders, MeniscusElement},
    text::Text,
};
use crate::model::Size;

/// Name size and greys.
const NAME_SIZE: f64 = 15.0;
const NAME_GREY: f32 = 0.22;
const PICKED_GREY: f32 = 0.04;
const HINT_GREY: f32 = 0.58;
/// Space around a picked name inside its pill.
const PILL_PAD: f64 = 12.0;
const PILL_HEIGHT: f64 = 28.0;

/// The open ring's elements, topmost first: names, then the band.
pub fn ring_elements(
    open: &OpenRing,
    shaders: &DropShaders,
    text: &mut Text,
    renderer: &mut GlesRenderer,
    page: Size,
    scale: f64,
) -> Vec<MeniscusElement> {
    let matches = open.matches();
    let rows = open.ring.rows(matches.len(), page);
    let mut out = Vec::new();
    let mut pill = (0.0, 0.0, 0.0, 0.0);
    let at = |p: crate::model::Point| smithay::utils::Point::from((p.x, p.y));
    for row in &rows {
        let Some(app) = matches.get(row.index).and_then(|&i| open.apps.get(i)) else {
            continue;
        };
        let picked = row.index == open.ring.selected;
        if picked {
            pill = (
                row.start.x - PILL_PAD,
                page.h - row.start.y - PILL_HEIGHT / 2.0,
                text.width(&app.name, NAME_SIZE) + 2.0 * PILL_PAD,
                PILL_HEIGHT,
            );
        }
        let grey = if picked { PICKED_GREY } else { NAME_GREY };
        if let Some(e) = text.element(renderer, &app.name, NAME_SIZE, grey, at(row.start), scale) {
            out.push(MeniscusElement::Text(e));
        }
    }
    // The filter line above the list: what's typed, or a hint.
    let (line, grey) = if open.ring.filter.is_empty() {
        ("Type to search".to_string(), HINT_GREY)
    } else {
        (open.ring.filter.clone(), PICKED_GREY)
    };
    if let Some(e) = text.element(
        renderer,
        &line,
        NAME_SIZE,
        grey,
        at(open.ring.filter_start(page)),
        scale,
    ) {
        out.push(MeniscusElement::Text(e));
    }
    if matches.is_empty() {
        let first = Ring::default().rows(1, page);
        if let Some(row) = first.first()
            && let Some(e) = text.element(
                renderer,
                "No matches",
                NAME_SIZE,
                HINT_GREY,
                at(row.start),
                scale,
            )
        {
            out.push(MeniscusElement::Text(e));
        }
    }
    out.push(MeniscusElement::Shader(shaders.ring(page.h, pill, scale)));
    out
}
