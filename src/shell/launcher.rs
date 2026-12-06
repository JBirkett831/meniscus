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
    for dir in dirs {
        collect(dir, dir, &mut found, &mut budget, 0);
    }
    desktop::merge(found)
        .into_iter()
        .filter(|e| e.try_exec.as_deref().is_none_or(program_exists))
        .collect()
}

fn collect(
    root: &Path,
    dir: &Path,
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
                collect(root, &path, found, budget, depth + 1);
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
        if let Some(entry) = desktop::parse(&desktop::file_id(relative), &text) {
            found.push(entry);
        }
    }
}

/// Whether a program can be run: an absolute path that exists, or a name
/// found on `$PATH`.
fn program_exists(program: &str) -> bool {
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
