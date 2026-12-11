//! The only module that removes anything. Every path goes through `protected()`
//! first, so system folders and your top-level folders can never be removed.

use std::fs;
use std::path::{Path, PathBuf};

/// How to remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Move to the macOS Trash (recoverable).
    Trash,
    /// Delete immediately (not recoverable).
    Permanent,
}

/// Something to remove.
#[derive(Debug, Clone)]
pub struct Target {
    pub path: PathBuf,
    /// Remove what is inside but keep the folder (e.g. ~/Library/Caches).
    pub contents_only: bool,
    /// Bytes we expect to free (from the scan).
    pub size: u64,
    /// With `contents_only`: paths inside that must survive (e.g. a cache the
    /// user unticked). Anything that is, or contains, one of them is left alone.
    pub keep: Vec<PathBuf>,
}

/// What happened.
#[derive(Debug, Default)]
pub struct Report {
    pub removed: Vec<PathBuf>,
    pub freed: u64,
    pub failed: Vec<(PathBuf, String)>,
    pub skipped: Vec<(PathBuf, &'static str)>,
}

/// Folders that must never be removed themselves (their contents may be,
/// for the few cache folders the Sweep tab lists).
const NEVER: &[&str] = &[
    "/", "/System", "/Library", "/Applications", "/Users", "/usr", "/bin", "/sbin", "/etc",
    "/var", "/private", "/private/var", "/private/etc", "/opt", "/cores", "/Volumes",
    "/Library/Caches", "/Library/Logs", "/private/var/log",
];

/// Top-level folders inside your home that must never be removed themselves.
const HOME_NEVER: &[&str] = &[
    "", "Library", "Desktop", "Documents", "Downloads", "Pictures", "Movies", "Music",
    "Applications", "Public", ".Trash", "Library/Application Support", "Library/Containers",
    "Library/Group Containers", "Library/Preferences", "Library/Mobile Documents",
    "Library/Caches", "Library/Logs", "Library/Developer",
];

/// Outside your home, only these trees may be touched at all.
const SYSTEM_ALLOWED: &[&str] =
    &["/Library/Caches", "/Library/Logs", "/private/var/log", "/Applications", "/Users/Deleted Users"];

/// Why `path` can't be removed, or None if it may be.
pub fn protected(path: &Path, home: &Path, contents_only: bool) -> Option<&'static str> {
    if !path.is_absolute() || path.components().any(|c| c.as_os_str() == "..") {
        return Some("not a plain absolute path");
    }
    if NEVER.iter().any(|p| path == Path::new(p)) && !contents_only {
        return Some("system folder");
    }
    if let Ok(rel) = path.strip_prefix(home) {
        if HOME_NEVER.iter().any(|p| rel == Path::new(p)) && !contents_only {
            return Some("one of your main folders");
        }
        if rel.as_os_str().is_empty() {
            return Some("your home folder");
        }
        return None;
    }
    if ["/System", "/usr", "/bin", "/sbin", "/Library/Apple", "/private/var/db"].iter().any(|p| path.starts_with(p)) {
        return Some("protected by macOS");
    }
    if let Some(app) = own_bundle() {
        if path.starts_with(&app) || app.starts_with(path) {
            return Some("MaxSweep itself");
        }
    }
    if SYSTEM_ALLOWED.iter().any(|p| path.starts_with(p)) {
        return None;
    }
    Some("outside your home folder")
}

/// Remove `targets`. Protected paths are skipped, never touched.
/// Files already in the Trash are deleted for good only in `Permanent` mode.
pub fn purge(targets: &[Target], mode: Mode, home: &Path) -> Report {
    let mut report = Report::default();
    let trash_dir = home.join(".Trash");
    let real_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    for t in drop_nested(targets) {
        if let Some(why) = protected(&t.path, home, t.contents_only) {
            report.skipped.push((t.path.clone(), why));
            continue;
        }
        // Re-check right before removing, on the real path: a folder on the way
        // could be a link pointing somewhere else (a protected place, another disk).
        match real_path(&t.path) {
            Some(real) if real != t.path => {
                if let Some(why) = protected(&real, &real_home, t.contents_only) {
                    report.skipped.push((t.path.clone(), why));
                    continue;
                }
            }
            Some(_) => {}
            None => {
                report.failed.push((t.path.clone(), "no longer exists".into()));
                continue;
            }
        }
        // A folder we empty must be a real folder, never a link to one.
        if t.contents_only && !fs::symlink_metadata(&t.path).map(|m| m.is_dir()).unwrap_or(false) {
            report.skipped.push((t.path.clone(), "not a plain folder (link?)"));
            continue;
        }
        if mode == Mode::Trash && t.path.starts_with(&trash_dir) {
            report.skipped.push((t.path.clone(), "already in the Trash"));
            continue;
        }
        // The things to remove: the path itself, or what is inside it.
        let victims: Vec<PathBuf> = if t.contents_only {
            match fs::read_dir(&t.path) {
                Ok(rd) => rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|v| !t.keep.iter().any(|k| k.starts_with(v)))
                    .collect(),
                Err(e) => {
                    report.failed.push((t.path.clone(), e.to_string()));
                    continue;
                }
            }
        } else {
            vec![t.path.clone()]
        };
        let mut ok = true;
        for v in &victims {
            if let Err(e) = remove_one(v, mode) {
                ok = false;
                report.failed.push((v.clone(), e));
            }
        }
        if ok {
            report.removed.push(t.path.clone());
            report.freed += t.size;
        }
    }
    report
}

/// Targets inside another target are already covered by it: keep only the outer one.
fn drop_nested(targets: &[Target]) -> Vec<&Target> {
    targets
        .iter()
        .filter(|t| {
            !targets.iter().any(|o| !o.contents_only && o.path != t.path && t.path.starts_with(&o.path))
        })
        .collect()
}

/// The path with every link on the way resolved (the item itself is not followed).
fn real_path(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    let name = path.file_name()?;
    fs::symlink_metadata(path).ok()?;
    Some(fs::canonicalize(parent).ok()?.join(name))
}

/// The MaxSweep.app this binary runs from, if any.
fn own_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

/// Remove one thing. Links are removed themselves, never followed; folders are
/// removed with std's remove_dir_all, which does not follow links inside them.
fn remove_one(path: &Path, mode: Mode) -> Result<(), String> {
    match mode {
        Mode::Trash => to_trash(path),
        Mode::Permanent => {
            let md = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if md.is_dir() {
                fs::remove_dir_all(path).map_err(|e| e.to_string())
            } else {
                fs::remove_file(path).map_err(|e| e.to_string())
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn to_trash(path: &Path) -> Result<(), String> {
    use trash::macos::{DeleteMethod, TrashContextExtMacos};
    let mut ctx = trash::TrashContext::default();
    // The system call: no Finder automation prompt, no sound.
    ctx.set_delete_method(DeleteMethod::NsFileManager);
    ctx.delete(path).map_err(|e| e.to_string())
}

#[cfg(not(target_os = "macos"))]
fn to_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_system_and_main_folders() {
        let home = Path::new("/Users/me");
        assert!(protected(Path::new("/"), home, false).is_some());
        assert!(protected(Path::new("/System/Library"), home, false).is_some());
        assert!(protected(Path::new("/usr/bin/ls"), home, false).is_some());
        assert!(protected(Path::new("/Users/me"), home, false).is_some());
        assert!(protected(Path::new("/Users/me/Documents"), home, false).is_some());
        assert!(protected(Path::new("/Users/me/Library/Caches"), home, false).is_some());
        assert!(protected(Path::new("/Users/other/file.mov"), home, false).is_some());
        assert!(protected(Path::new("/Users/me/../other"), home, false).is_some());
        // Allowed
        assert!(protected(Path::new("/Users/me/Library/Caches"), home, true).is_none());
        assert!(protected(Path::new("/Users/me/Downloads/big.dmg"), home, false).is_none());
        assert!(protected(Path::new("/Library/Caches"), home, true).is_none());
        assert!(protected(Path::new("/Applications/Foo.app"), home, false).is_none());
    }

    #[test]
    fn permanent_delete_on_throwaway_files() {
        let home = std::env::temp_dir().join(format!("maxsweep-purge-{}", std::process::id()));
        let cache = home.join("Library/Caches");
        fs::create_dir_all(cache.join("com.example/sub")).unwrap();
        fs::write(cache.join("com.example/sub/a.bin"), [0u8; 10]).unwrap();
        fs::create_dir_all(cache.join("kept")).unwrap(); // an unticked cache inside
        fs::write(home.join("big.dmg"), [0u8; 10]).unwrap();
        let targets = vec![
            Target { path: cache.clone(), contents_only: true, size: 10, keep: vec![cache.join("kept")] },
            Target { path: home.join("big.dmg"), contents_only: false, size: 10, keep: vec![] },
            Target { path: home.join("Documents"), contents_only: false, size: 0, keep: vec![] },
        ];
        let r = purge(&targets, Mode::Permanent, &home);
        assert_eq!(r.freed, 20);
        assert_eq!(r.skipped.len(), 1, "Documents must be skipped");
        assert!(cache.exists(), "the cache folder itself stays");
        assert!(!cache.join("com.example").exists(), "its contents are gone");
        assert!(cache.join("kept").exists(), "unticked caches inside survive");
        assert!(!home.join("big.dmg").exists());
        fs::remove_dir_all(&home).unwrap();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod trash_test {
    use super::*;

    /// Moves one throwaway file it creates itself to the real Trash.
    /// Run on purpose with: cargo test -p maxsweep-core -- --ignored
    #[test]
    #[ignore]
    fn moves_own_test_file_to_trash() {
        let home = dirs::home_dir().unwrap();
        let f = home.join(format!("maxsweep-trash-test-{}.txt", std::process::id()));
        fs::write(&f, b"MaxSweep test file, safe to delete").unwrap();
        let r = purge(&[Target { path: f.clone(), contents_only: false, size: 1, keep: vec![] }], Mode::Trash, &home);
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        assert!(!f.exists());
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    fn home() -> PathBuf {
        let h = std::env::temp_dir().join(format!("maxsweep-guard-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = fs::remove_dir_all(&h);
        fs::create_dir_all(&h).unwrap();
        h
    }

    #[test]
    fn never_empties_a_linked_folder() {
        let h = home();
        let outside = h.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("precious.txt"), b"keep").unwrap();
        fs::create_dir_all(h.join("Library")).unwrap();
        std::os::unix::fs::symlink(&outside, h.join("Library/Caches")).unwrap();
        let t = Target { path: h.join("Library/Caches"), contents_only: true, size: 4, keep: vec![] };
        let r = purge(&[t], Mode::Permanent, &h);
        assert!(outside.join("precious.txt").exists(), "the link's target must survive");
        assert_eq!(r.freed, 0);
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn a_link_is_removed_not_followed() {
        let h = home();
        let real = h.join("real");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("a.txt"), b"keep").unwrap();
        std::os::unix::fs::symlink(&real, h.join("link")).unwrap();
        let t = Target { path: h.join("link"), contents_only: false, size: 1, keep: vec![] };
        purge(&[t], Mode::Permanent, &h);
        assert!(!h.join("link").exists());
        assert!(real.join("a.txt").exists(), "only the link goes, not what it points to");
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn a_linked_parent_pointing_outside_home_is_refused() {
        let h = home();
        let elsewhere = std::env::temp_dir().join(format!("maxsweep-elsewhere-{}", std::process::id()));
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("f.bin"), b"keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, h.join("door")).unwrap();
        let t = Target { path: h.join("door/f.bin"), contents_only: false, size: 4, keep: vec![] };
        let r = purge(&[t], Mode::Permanent, &h);
        assert!(elsewhere.join("f.bin").exists(), "files reached through a link outside home stay");
        assert_eq!(r.skipped.len(), 1);
        fs::remove_dir_all(&h).unwrap();
        fs::remove_dir_all(&elsewhere).unwrap();
    }

    #[test]
    fn nested_targets_count_once() {
        let h = home();
        fs::create_dir_all(h.join("proj/sub")).unwrap();
        fs::write(h.join("proj/sub/x"), b"1").unwrap();
        let ts = vec![
            Target { path: h.join("proj"), contents_only: false, size: 10, keep: vec![] },
            Target { path: h.join("proj/sub"), contents_only: false, size: 4, keep: vec![] },
        ];
        let r = purge(&ts, Mode::Permanent, &h);
        assert_eq!(r.freed, 10);
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn empty_and_relative_paths_are_refused() {
        let h = Path::new("/Users/me");
        assert!(protected(Path::new(""), h, false).is_some());
        assert!(protected(Path::new("Documents/x"), h, false).is_some());
        assert!(protected(Path::new("/Library/Apple/x"), h, false).is_some());
        assert!(protected(Path::new("/Users/Deleted Users/old"), h, false).is_none());
    }
}
