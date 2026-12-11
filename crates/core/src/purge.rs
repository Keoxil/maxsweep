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
const SYSTEM_ALLOWED: &[&str] = &["/Library/Caches", "/Library/Logs", "/private/var/log", "/Applications"];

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
    if path.starts_with("/System") || path.starts_with("/usr") || path.starts_with("/bin") {
        return Some("protected by macOS");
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
    for t in targets {
        if let Some(why) = protected(&t.path, home, t.contents_only) {
            report.skipped.push((t.path.clone(), why));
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
