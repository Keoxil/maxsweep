//! The only module that removes anything.
//!
//! Allowlist model: a target is accepted only if it is (a) a reviewed junk
//! location from `junk.rs` or (b) something the user picked by hand in a list.
//! On top of that every path must pass `protected()` (hard blocks), is re-checked
//! on its real location right before removal, must not have changed since the
//! scan, and removal never follows links or crosses into another disk.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How to remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Move to the macOS Trash (recoverable).
    Trash,
    /// Delete immediately (not recoverable).
    Permanent,
}

/// Why a target may be removed at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A reviewed junk location (Sweep tab). Re-validated against `junk.rs`.
    Junk,
    /// Something the user ticked by hand in a list (file, folder, app, leftover).
    Picked,
}

/// Something to remove.
#[derive(Debug, Clone)]
pub struct Target {
    pub origin: Origin,
    /// Last-modified time seen by the scan: if the item changed since, it is left alone.
    pub modified: Option<SystemTime>,
    pub path: PathBuf,
    /// Remove what is inside but keep the folder (e.g. ~/Library/Caches).
    pub contents_only: bool,
    /// Bytes we expect to free (from the scan).
    pub size: u64,
    /// With `contents_only`: paths inside that must survive (e.g. a cache the
    /// user unticked). Anything that is, or contains, one of them is left alone.
    pub keep: Vec<PathBuf>,
}

impl Target {
    /// Something the user picked by hand.
    pub fn picked(path: PathBuf, size: u64, modified: Option<SystemTime>) -> Self {
        Target { origin: Origin::Picked, modified, path, contents_only: false, size, keep: vec![] }
    }
    /// A junk location from the Sweep tab.
    pub fn junk(path: PathBuf, contents_only: bool, size: u64, keep: Vec<PathBuf>) -> Self {
        Target { origin: Origin::Junk, modified: None, path, contents_only, size, keep }
    }
}

/// What happened.
#[derive(Debug, Default)]
pub struct Report {
    pub removed: Vec<PathBuf>,
    pub freed: u64,
    pub failed: Vec<(PathBuf, String)>,
    pub skipped: Vec<(PathBuf, &'static str)>,
    /// Every single item actually moved or deleted, with its inode (for the undo
    /// log, and so RESTORE puts back exactly that item and not a namesake).
    pub moved: Vec<(PathBuf, u64)>,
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

/// Inside your home, these and everything below them are never removed:
/// credentials, the keychain, privacy databases and Apple apps' own data.
const HOME_BLOCK: &[&str] = &[
    ".ssh", ".gnupg", ".aws", ".azure", ".kube", ".password-store", ".config/gh",
    "Library/Keychains", "Library/Accounts", "Library/Security", "Library/Sharing",
    "Library/Application Support/com.apple.TCC", "Library/Application Support/com.apple.sharedfilelist",
    "Library/Application Support/AddressBook", "Library/Application Support/CallHistoryDB",
    "Library/Mail", "Library/Messages", "Library/Safari", "Library/Calendars", "Library/Reminders",
    "Library/Cookies", "Library/IdentityServices", "Library/Suggestions", "Library/Biome",
    "Library/Daemon Containers", "Library/Autosave Information", "Library/Mobile Documents/com~apple~CloudDocs",
];

/// Under these folders, entries named with Apple's own prefix belong to macOS.
const APPLE_OWNED_IN: &[(&str, &str)] = &[
    ("Library/Containers", "com.apple."),
    ("Library/Group Containers", "group.com.apple."),
    ("Library/Preferences", "com.apple."),
    ("Library/Application Support", "com.apple."),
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
        if HOME_BLOCK.iter().any(|p| rel.starts_with(p)) {
            return Some("passwords, keys or personal data macOS relies on");
        }
        for (dir, prefix) in APPLE_OWNED_IN {
            if let Ok(inner) = rel.strip_prefix(dir) {
                if inner.components().next().is_some_and(|c| c.as_os_str().to_string_lossy().starts_with(prefix)) {
                    return Some("belongs to macOS or an Apple app");
                }
            }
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
        // Allowlist: junk targets must still be a reviewed junk location.
        if t.origin == Origin::Junk && !crate::junk::is_junk_location(&t.path, home) {
            report.skipped.push((t.path.clone(), "not a known junk location"));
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
        // Never act on something that changed after the scan looked at it.
        if let (Some(seen), false) = (t.modified, t.contents_only) {
            let now = fs::symlink_metadata(&t.path).and_then(|m| m.modified()).ok();
            if now != Some(seen) {
                report.skipped.push((t.path.clone(), "changed since the scan"));
                continue;
            }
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
                    // macOS's own caches (iCloud, CloudKit, Photos, Maps…) stay: removing
                    // them triggers re-downloads or breaks sync until the next login.
                    .filter(|v| !is_apple_cache(v))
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
            let ino = fs::symlink_metadata(v).map(|m| m.ino()).unwrap_or(0);
            match remove_one(v, mode) {
                Ok(()) => report.moved.push((v.clone(), ino)),
                Err(e) => {
                    ok = false;
                    report.failed.push((v.clone(), e));
                }
            }
        }
        if ok {
            report.removed.push(t.path.clone());
            report.freed += t.size;
        }
    }
    report
}

fn is_apple_cache(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    n.starts_with("com.apple.") || n == "CloudKit" || n == "FamilyCircle" || n == "GeoServices"
}

/// Put items moved to the Trash back where they were. Each item is found in
/// ~/.Trash by its inode (a moved file keeps it), so a namesake already in the
/// Trash is never restored by mistake. Needs Full Disk Access to read ~/.Trash.
/// Returns (restored, not found).
pub fn restore_from_trash(items: &[(PathBuf, u64)], home: &Path) -> (usize, usize) {
    let trash = home.join(".Trash");
    let in_trash: Vec<(PathBuf, u64)> = fs::read_dir(&trash)
        .map(|rd| rd.flatten().filter_map(|e| Some((e.path(), fs::symlink_metadata(e.path()).ok()?.ino()))).collect())
        .unwrap_or_default();
    let (mut ok, mut missing) = (0, 0);
    for (orig, ino) in items {
        let found = in_trash.iter().find(|(_, i)| *i == *ino && *ino != 0);
        let parent_ok = orig.parent().is_some_and(|p| p.is_dir());
        match found {
            Some((p, _)) if parent_ok && fs::symlink_metadata(orig).is_err() && fs::rename(p, orig).is_ok() => ok += 1,
            _ => missing += 1,
        }
    }
    (ok, missing)
}

/// Things worth a second look before removing, shown in the confirmation.
/// Returns (warning, needs a typed confirmation).
pub fn warnings(path: &Path, home: &Path) -> Vec<(&'static str, bool)> {
    let mut out = Vec::new();
    let s = path.to_string_lossy();
    let rel = path.strip_prefix(home).ok();
    let under = |p: &str| rel.is_some_and(|r| r.starts_with(p));
    if path.starts_with(DELETED_USERS) {
        out.push(("another account's personal files (documents, photos…)", true));
    }
    if under("Library/Mobile Documents") || under("Library/CloudStorage") {
        out.push(("in iCloud / a cloud drive: it is removed on every device", true));
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ["photoslibrary", "photolibrary", "musiclibrary", "tvlibrary", "imovielibrary", "fcpbundle", "lrlibrary"].contains(&ext.as_str()) {
        out.push(("a whole photo / music / video library", true));
    }
    if s.contains("/MobileSync/Backup") {
        out.push(("an iPhone / iPad backup", true));
    }
    if ["utm", "vmwarevm", "pvm", "vdi", "vmdk", "qcow2"].contains(&ext.as_str()) || s.contains("/.tart/") || s.ends_with("Docker.raw") {
        out.push(("a virtual machine disk: everything inside that VM is lost", true));
    }
    if ext == "app" {
        out.push(("an application", false));
    } else if under("Library") {
        out.push(("app data in ~/Library: the app may lose settings or documents", false));
    }
    // A folder can hold any of the above deeper down: look inside (bounded).
    let inner = markers_inside(path);
    if inner.git || path.join(".git").exists() {
        out.push(("contains a git repository: unpushed work would be lost", true));
    }
    if inner.library && !out.iter().any(|w| w.0.contains("library")) {
        out.push(("contains a photo / music / video library", true));
    }
    if (inner.vm || s.ends_with("/.tart")) && !out.iter().any(|w| w.0.contains("virtual")) {
        out.push(("contains virtual machine disks", true));
    }
    out
}

#[derive(Default)]
struct Markers {
    git: bool,
    library: bool,
    vm: bool,
}

/// Look up to 4 levels / 20 000 entries inside a folder for risky contents.
fn markers_inside(dir: &Path) -> Markers {
    let mut m = Markers::default();
    if !fs::symlink_metadata(dir).map(|md| md.is_dir()).unwrap_or(false) {
        return m;
    }
    let mut stack = vec![(dir.to_path_buf(), 0)];
    let mut seen = 0;
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 20_000 {
                return m;
            }
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let ext = name.rsplit_once('.').map(|x| x.1.to_string()).unwrap_or_default();
            m.git |= name == ".git";
            m.library |= ["photoslibrary", "musiclibrary", "tvlibrary", "imovielibrary", "fcpbundle", "lrlibrary"].contains(&ext.as_str());
            m.vm |= ["utm", "vmwarevm", "pvm", "vdi", "vmdk", "qcow2"].contains(&ext.as_str()) || name == ".tart" || name == "docker.raw";
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir && depth < 4 && name != ".git" {
                stack.push((e.path(), depth + 1));
            }
        }
    }
    m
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
/// removed with std's remove_dir_all (link-safe) after a cross-disk check.
fn remove_one(path: &Path, mode: Mode) -> Result<(), String> {
    if is_deleted_user_item(path) {
        return remove_deleted_user(path, mode);
    }
    match mode {
        Mode::Trash => to_trash(path),
        Mode::Permanent => {
            let md = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if md.is_dir() {
                // Check no folder inside sits on another disk, then let std remove the
                // tree: its remove_dir_all never follows links, even if one is swapped in.
                if let Some(other) = other_disk_inside(path, md.dev()) {
                    return Err(format!("{} is on another disk; nothing removed", other.display()));
                }
                fs::remove_dir_all(path).map_err(|e| e.to_string())
            } else {
                fs::remove_file(path).map_err(|e| e.to_string())
            }
        }
    }
}

/// macOS keeps the files of a removed account in this folder.
pub const DELETED_USERS: &str = "/Users/Deleted Users";

/// A direct child of /Users/Deleted Users (folder or disk image), never a link,
/// never "." / ".." and never with a slash or newline in its name.
pub fn is_deleted_user_item(p: &Path) -> bool {
    let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
    p.parent() == Some(Path::new(DELETED_USERS))
        && !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('\n')
        && fs::symlink_metadata(p).map(|m| !m.file_type().is_symlink()).unwrap_or(false)
}

/// Does a macOS account with this short name still exist? (then its data stays)
fn account_exists(name: &str) -> bool {
    let short = name.trim_end_matches(".dmg").trim_end_matches(".sparseimage");
    std::process::Command::new("/usr/bin/dscl")
        .args([".", "-read", &format!("/Users/{short}"), "UniqueID"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(true) // if we can't tell, assume it exists and leave it alone
}

/// Removed account data: home folders carry "everyone: deny delete" rules on
/// Desktop, Documents, Library…, so Finder refuses. Moving the whole folder in one
/// rename is allowed; afterwards the copy in the Trash loses those rules so the
/// Trash can be emptied. Delete for good falls back to one admin operation.
fn remove_deleted_user(path: &Path, mode: Mode) -> Result<(), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if account_exists(&name) {
        return Err(format!("the account '{name}' still exists: remove it in System Settings → Users & Groups"));
    }
    let home = dirs::home_dir().ok_or("no home folder")?;
    match mode {
        Mode::Trash => {
            let trash = home.join(".Trash");
            let mut dest = trash.join(&name);
            let mut n = 2;
            while fs::symlink_metadata(&dest).is_ok() {
                dest = trash.join(format!("{name} ({n})"));
                n += 1;
            }
            match fs::rename(path, &dest) {
                Ok(()) => {
                    strip_acls(&dest);
                    Ok(())
                }
                Err(_) => run_privileged(path, mode, &home),
            }
        }
        Mode::Permanent => {
            strip_acls(path);
            if fs::remove_dir_all(path).is_ok() || fs::remove_file(path).is_ok() {
                Ok(())
            } else {
                run_privileged(path, mode, &home)
            }
        }
    }
}

/// Remove the "deny delete" access rules from everything inside (our own files).
fn strip_acls(p: &Path) {
    let _ = std::process::Command::new("/bin/chmod").arg("-R").arg("-N").arg(p).output();
}

/// The fixed script run as root. It takes no path from the command line: paths
/// come NUL-separated from a list file, and each one is re-validated here.
pub const PRIVILEGED_SCRIPT: &str = r#"#!/bin/bash
set -u
uid="$1"; trash="$2"; mode="$3"; list="$4"
case "$uid" in ''|*[!0-9]*) echo "bad uid"; exit 1;; esac
case "$trash" in /Users/*/.Trash) ;; *) echo "bad trash"; exit 1;; esac
case "$mode" in trash|delete) ;; *) echo "bad mode"; exit 1;; esac
while IFS= read -r -d '' p; do
  case "$p" in "/Users/Deleted Users/"*) ;; *) echo "refused: $p"; continue;; esac
  rest="${p#/Users/Deleted Users/}"
  case "$rest" in ''|.|..|*/*) echo "refused: $p"; continue;; esac
  if [ -L "$p" ] || [ ! -e "$p" ]; then echo "refused: $p"; continue; fi
  chflags -R nouchg,noschg "$p" 2>/dev/null
  chmod -R -N "$p" 2>/dev/null
  if [ "$mode" = trash ]; then
    dest="$trash/$rest $(date +%s)"
    mv -n "$p" "$dest" && chown -R "$uid":staff "$dest" && echo "ok: $p"
  else
    rm -rf -- "$p" && echo "ok: $p"
  fi
done < "$list"
"#;

/// Run PRIVILEGED_SCRIPT for one path through macOS's own admin prompt
/// (we never see the password). Returns Ok only if the script reports "ok".
fn run_privileged(path: &Path, mode: Mode, home: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("maxsweep-admin-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let script = dir.join("run.sh");
    let list = dir.join("paths");
    fs::write(&script, PRIVILEGED_SCRIPT).map_err(|e| e.to_string())?;
    let mut bytes = path.as_os_str().as_encoded_bytes().to_vec();
    bytes.push(0);
    fs::write(&list, bytes).map_err(|e| e.to_string())?;
    let uid = fs::metadata(home).map(|m| m.uid()).map_err(|e| e.to_string())?;
    let how = if mode == Mode::Trash { "trash" } else { "delete" };
    let applescript = privileged_applescript(&script, uid, &home.join(".Trash"), how, &list);
    let out = std::process::Command::new("/usr/bin/osascript").arg("-e").arg(applescript).output();
    let _ = fs::remove_dir_all(&dir);
    let out = out.map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    if out.status.success() && text.contains("ok: ") {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!("{NEEDS_PERMISSION}: admin operation did not finish ({}{})", text.trim(), err.trim()))
    }
}

/// AppleScript for the admin run. Every value is quoted with AppleScript's own
/// `quoted form of`, and the only values are our temp files, a number and a word.
pub fn privileged_applescript(script: &Path, uid: u32, trash: &Path, mode: &str, list: &Path) -> String {
    let q = |s: &str| format!("quoted form of \"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    format!(
        "do shell script \"/bin/bash \" & {} & \" \" & {} & \" \" & {} & \" \" & {} & \" \" & {} with administrator privileges",
        q(&script.to_string_lossy()),
        q(&uid.to_string()),
        q(&trash.to_string_lossy()),
        q(mode),
        q(&list.to_string_lossy())
    )
}

/// A folder inside `dir` that is on another disk (a mounted drive or cloud
/// drive), if any. Read-only walk; links are not followed.
fn other_disk_inside(dir: &Path, dev: u64) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            let Ok(md) = fs::symlink_metadata(&p) else { continue };
            if md.is_dir() {
                if md.dev() != dev {
                    return Some(p);
                }
                stack.push(p);
            }
        }
    }
    None
}

/// Error text when macOS refused because of permissions (App Management, admin rights).
pub const NEEDS_PERMISSION: &str = "macOS needs your permission";

#[cfg(target_os = "macos")]
fn to_trash(path: &Path) -> Result<(), String> {
    use trash::macos::{DeleteMethod, TrashContextExtMacos};
    // 1) The quiet system call: no prompt, no sound.
    let mut quiet = trash::TrashContext::default();
    quiet.set_delete_method(DeleteMethod::NsFileManager);
    let first = match quiet.delete(path) {
        Ok(()) => return Ok(()),
        Err(e) => e.to_string(),
    };
    if !is_permission_error(&first) {
        return Err(first);
    }
    // 2) macOS refused (apps need "App Management", root-owned apps need an admin):
    //    ask Finder, which has those rights, shows the standard admin password prompt
    //    when needed, and keeps "Put Back" working. We never see the password.
    let mut finder = trash::TrashContext::default();
    finder.set_delete_method(DeleteMethod::Finder);
    finder.delete(path).map_err(|e| {
        let e = e.to_string();
        if is_permission_error(&e) || e.contains("-1743") || e.contains("-128") {
            format!("{NEEDS_PERMISSION}: {e}")
        } else {
            e
        }
    })
}

/// Did macOS refuse for lack of permission (not because the item is missing)?
fn is_permission_error(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    e.contains("permission") || e.contains("not permitted") || e.contains("-1743") || e.contains("access")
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
            Target::junk(cache.clone(), true, 10, vec![cache.join("kept")]),
            Target::picked(home.join("big.dmg"), 10, None),
            Target::picked(home.join("Documents"), 0, None),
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
        let r = purge(&[Target::picked(f.clone(), 1, None)], Mode::Trash, &home);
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
        let t = Target::junk(h.join("Library/Caches"), true, 4, vec![]);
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
        let t = Target::picked(h.join("link"), 1, None);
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
        let t = Target::picked(h.join("door/f.bin"), 4, None);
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
            Target::picked(h.join("proj"), 10, None),
            Target::picked(h.join("proj/sub"), 4, None),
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

#[cfg(test)]
mod uninstall_tests {
    use super::*;

    #[test]
    fn apps_in_applications_are_removable_but_not_the_folder_or_system_apps() {
        let home = Path::new("/Users/me");
        assert!(protected(Path::new("/Applications/Zoom.app"), home, false).is_none());
        assert!(protected(Path::new("/Applications/DaVinci Resolve/Fairlight Studio Utility.app"), home, false).is_none());
        assert!(protected(Path::new("/Applications"), home, false).is_some());
        assert!(protected(Path::new("/System/Applications/Mail.app"), home, false).is_some());
        assert!(protected(Path::new("/Users/me/Applications/Tool.app"), home, false).is_none());
    }

    #[test]
    fn macos_permission_refusals_are_recognised() {
        assert!(is_permission_error("“Zoom.app” couldn’t be moved to the trash because you don’t have permission to access it."));
        assert!(is_permission_error("Operation not permitted"));
        assert!(is_permission_error("execution error: Not authorized to send Apple events to Finder. (-1743)"));
        assert!(!is_permission_error("No such file or directory"));
    }
}

#[cfg(test)]
mod deleted_user_tests {
    use super::*;

    #[test]
    fn only_direct_children_of_deleted_users_qualify() {
        // these don't exist, so the link check fails closed: shape only
        for bad in ["/Users/Deleted Users", "/Users/Deleted Users/a/b", "/Users/keoxil", "/Users/Deleted Users/..", "/etc/passwd", "/Users/Deleted Users/x\ny"] {
            assert!(!is_deleted_user_item(Path::new(bad)), "{bad}");
        }
    }

    #[test]
    fn applescript_quotes_everything() {
        let s = privileged_applescript(
            Path::new("/tmp/a \"b\" $(rm -rf ~)/run.sh"),
            501,
            Path::new("/Users/me/.Trash"),
            "trash",
            Path::new("/tmp/x\\y/paths"),
        );
        assert!(s.starts_with("do shell script \"/bin/bash \" & quoted form of \""));
        assert!(s.ends_with("with administrator privileges"));
        assert!(s.contains(r#"a \"b\" $(rm -rf ~)"#), "double quotes escaped: {s}");
        assert!(s.contains(r"x\\y"), "backslashes escaped: {s}");
        assert_eq!(s.matches("quoted form of").count(), 5);
    }

    /// Run the real root script as a normal user with hostile input: it must refuse
    /// every path before touching anything (refusals need no privileges).
    #[test]
    fn privileged_script_refuses_hostile_paths() {
        let dir = std::env::temp_dir().join(format!("maxsweep-script-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("run.sh");
        fs::write(&script, PRIVILEGED_SCRIPT).unwrap();
        let hostile = [
            "/etc/passwd",
            "/Users/Deleted Users/../keoxil",
            "/Users/Deleted Users/a/b",
            "/Users/Deleted Users/",
            "/Users/Deleted Users/does-not-exist-$(touch /tmp/pwned)",
            "/Users/Deleted Users/nope\"; rm -rf ~; \"",
        ];
        let mut list = Vec::new();
        for h in hostile {
            list.extend_from_slice(h.as_bytes());
            list.push(0);
        }
        fs::write(dir.join("paths"), list).unwrap();
        let out = std::process::Command::new("/bin/bash")
            .arg(&script).arg("501").arg("/Users/me/.Trash").arg("delete").arg(dir.join("paths"))
            .output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(text.matches("refused: ").count(), hostile.len(), "{text}");
        assert!(!text.contains("ok: "), "{text}");
        assert!(!Path::new("/tmp/pwned").exists(), "no command injection");
        // bad parameters stop the script before reading any path
        for (uid, trash, mode) in [("5o1", "/Users/me/.Trash", "trash"), ("501", "/etc", "trash"), ("501", "/Users/me/.Trash", "rm")] {
            let o = std::process::Command::new("/bin/bash").arg(&script).arg(uid).arg(trash).arg(mode).arg(dir.join("paths")).output().unwrap();
            assert!(!o.status.success(), "{uid} {trash} {mode}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
