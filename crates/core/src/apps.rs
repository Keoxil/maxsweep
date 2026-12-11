//! Installed apps, how big they are, when you last used them, and the files they
//! leave behind in ~/Library. Read-only: removing goes through `purge`.

use crate::scan::{Node, ScanResult};
use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A file or folder an app keeps outside its bundle.
#[derive(Debug, Clone)]
pub struct Leftover {
    pub path: PathBuf,
    /// What it is, e.g. "Config & Support Files".
    pub label: &'static str,
    pub size: u64,
    /// Named exactly after the app's bundle id. Looser matches (same name, same
    /// vendor prefix) may belong to other apps, so they are never pre-ticked.
    pub exact: bool,
}

#[derive(Debug, Clone)]
pub struct AppInfo {
    pub name: String,
    pub path: PathBuf,
    pub bundle_id: String,
    pub version: String,
    /// Size of the .app bundle itself.
    pub size: u64,
    pub last_used: Option<SystemTime>,
    /// The .icns file inside the bundle, if any.
    pub icon: Option<PathBuf>,
    pub leftovers: Vec<Leftover>,
}

impl AppInfo {
    /// Bundle plus everything it left behind.
    pub fn footprint(&self) -> u64 {
        self.size + self.leftovers.iter().map(|l| l.size).sum::<u64>()
    }
}

/// Where apps keep their data, and how we describe each place.
const LIBRARY_PLACES: &[(&str, &str)] = &[
    ("Library/Application Support", "Config & Support Files"),
    ("Library/Containers", "Sandbox Container Data"),
    ("Library/Group Containers", "Shared Group Data"),
    ("Library/Caches", "Temporary Cache Files"),
    ("Library/Preferences", "Preferences"),
    ("Library/Saved Application State", "Saved Window State"),
    ("Library/Logs", "Logs"),
    ("Library/HTTPStorages", "Web Storage"),
    ("Library/WebKit", "Web Data"),
    ("Library/LaunchAgents", "Background Helper"),  // never pre-ticked (may be loaded)
];

/// Every app in /Applications and ~/Applications (and one folder deep, e.g.
/// /Applications/Utilities), with its leftovers. Biggest footprint first.
pub fn list_apps(scan: Option<&ScanResult>, home: &Path) -> Vec<AppInfo> {
    let mut bundles: Vec<PathBuf> = Vec::new();
    for dir in [PathBuf::from("/Applications"), home.join("Applications")] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if is_app(&p) {
                bundles.push(p);
            } else if p.is_dir() && !p.is_symlink() {
                if let Ok(inner) = fs::read_dir(&p) {
                    bundles.extend(inner.flatten().map(|e| e.path()).filter(|p| is_app(p)));
                }
            }
        }
    }
    let places = library_listing(home);
    let mut apps: Vec<AppInfo> = bundles
        .par_iter()
        .filter_map(|p| read_app(p, scan, &places, home))
        .filter(removable_app)
        .collect();
    let used = last_used_dates(&apps.iter().map(|a| a.path.clone()).collect::<Vec<_>>());
    for (a, u) in apps.iter_mut().zip(used) {
        a.last_used = u;
    }
    apps.sort_by_key(|a| std::cmp::Reverse(a.footprint()));
    apps
}

/// Apps that are part of macOS are never offered: anything living on the system
/// volume, and Safari (part of the OS even though it shows in /Applications).
/// Apple apps you installed yourself (Xcode, iMovie, Pages…) are offered.
fn removable_app(a: &AppInfo) -> bool {
    let on_system = fs::canonicalize(&a.path).map_or(true, |p| p.starts_with("/System"));
    !on_system && a.bundle_id != "com.apple.Safari"
}

fn is_app(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "app") && p.is_dir()
}

/// Names inside each ~/Library place, read once and shared by all apps.
fn library_listing(home: &Path) -> Vec<(PathBuf, &'static str, Vec<String>)> {
    LIBRARY_PLACES
        .iter()
        .map(|(rel, label)| {
            let dir = home.join(rel);
            let names = fs::read_dir(&dir)
                .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            (dir, *label, names)
        })
        .collect()
}

fn read_app(path: &Path, scan: Option<&ScanResult>, places: &[(PathBuf, &'static str, Vec<String>)], home: &Path) -> Option<AppInfo> {
    let info = plist::Value::from_file(path.join("Contents/Info.plist")).ok()?;
    let dict = info.as_dictionary()?;
    let get = |k: &str| dict.get(k).and_then(|v| v.as_string()).map(str::to_owned);
    let bundle_id = get("CFBundleIdentifier")?;
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let name = get("CFBundleDisplayName").or_else(|| get("CFBundleName")).unwrap_or(stem.clone());
    let version = get("CFBundleShortVersionString").unwrap_or_default();
    let icon = get("CFBundleIconFile").map(|f| {
        let f = if f.ends_with(".icns") { f } else { format!("{f}.icns") };
        path.join("Contents/Resources").join(f)
    });

    let mut leftovers = Vec::new();
    for (dir, label, names) in places {
        for n in names {
            if belongs_to(n, &bundle_id, &stem) {
                let p = dir.join(n);
                // never list what the removal layer would refuse (e.g. Apple apps' containers)
                if crate::purge::protected(&p, home, false).is_some() {
                    continue;
                }
                let size = size_of(&p, scan);
                // A background helper's plist may still be loaded: listed, never pre-ticked.
                let exact = is_exact(n, &bundle_id) && *label != "Background Helper";
                leftovers.push(Leftover { path: p, label, size, exact });
            }
        }
    }
    leftovers.sort_by_key(|a| std::cmp::Reverse(a.size));
    Some(AppInfo {
        size: size_of(path, scan),
        name,
        path: path.to_path_buf(),
        bundle_id,
        version,
        last_used: None,
        icon: icon.filter(|p| p.exists()),
        leftovers,
    })
}

/// `com.foo.App`, `com.foo.App.plist`, `com.foo.App.savedState` or `TEAMID.com.foo.App`.
fn is_exact(n: &str, bundle_id: &str) -> bool {
    let (n, id) = (n.to_ascii_lowercase(), bundle_id.to_ascii_lowercase());
    let stem = n.trim_end_matches(".plist").trim_end_matches(".savedstate");
    stem == id || stem.ends_with(&format!(".{id}"))
}

/// Does a ~/Library entry named `n` belong to this app?
fn belongs_to(n: &str, bundle_id: &str, app_name: &str) -> bool {
    let id = bundle_id.to_ascii_lowercase();
    let n_l = n.to_ascii_lowercase();
    // com.foo.App, com.foo.App.plist, com.foo.App.savedState, TEAMID.com.foo.App
    if n_l == id || n_l.starts_with(&format!("{id}.")) || n_l.ends_with(&format!(".{id}")) {
        return true;
    }
    // Plain folders named like the app ("Discord", "Spotify"), never very short names.
    app_name.len() >= 4 && n_l == app_name.to_ascii_lowercase()
}

/// Size of a path: from the scan tree when it covered it, otherwise measured now.
pub fn size_of(path: &Path, scan: Option<&ScanResult>) -> u64 {
    if let Some(n) = scan.and_then(|r| find_node(&r.root, &r.root_path, path)) {
        return n.size;
    }
    dir_size(path)
}

fn dir_size(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(md) = fs::symlink_metadata(path) else { return 0 };
    if !md.is_dir() {
        return md.blocks() * 512;
    }
    let Ok(rd) = fs::read_dir(path) else { return 0 };
    let children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.par_iter().map(|c| dir_size(c)).sum()
}

fn find_node<'a>(root: &'a Node, root_path: &Path, target: &Path) -> Option<&'a Node> {
    let rel = target.strip_prefix(root_path).ok()?;
    let mut node = root;
    for part in rel.components() {
        let name = part.as_os_str().to_string_lossy();
        node = node.children.iter().find(|c| *c.name == *name)?;
    }
    Some(node)
}

/// "Last opened" dates from Spotlight, one `mdls` call for all apps.
fn last_used_dates(paths: &[PathBuf]) -> Vec<Option<SystemTime>> {
    if paths.is_empty() {
        return Vec::new(); // mdls with no file would just print its usage
    }
    let out = std::process::Command::new("mdls")
        .args(["-name", "kMDItemLastUsedDate", "-raw", "-nullMarker", "-"])
        .args(paths)
        .output();
    let Ok(out) = out else { return vec![None; paths.len()] };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut dates: Vec<Option<SystemTime>> = text.split('\0').map(parse_mdls_date).collect();
    dates.resize(paths.len(), None);
    dates
}

/// Parse "2026-12-09 10:11:12 +0000" (always UTC from mdls).
fn parse_mdls_date(s: &str) -> Option<SystemTime> {
    let s = s.trim();
    let (date, rest) = s.split_once(' ')?;
    let time = rest.split(' ').next()?;
    let d: Vec<i64> = date.split('-').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let t: Vec<i64> = time.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if d.len() != 3 || t.len() != 3 {
        return None;
    }
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let (y, m, day) = (if d[1] <= 2 { d[0] - 1 } else { d[0] }, d[1], d[2]);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + t[0] * 3600 + t[1] * 60 + t[2];
    Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64))
}

/// Data folders of apps that are no longer installed: reverse-DNS names
/// (com.vendor.app) that no installed app claims. Apple's own are never listed.
pub fn find_orphans(apps: &[AppInfo], scan: Option<&ScanResult>, home: &Path) -> Vec<Leftover> {
    const PLACES: &[(&str, &str)] = &[
        ("Library/Containers", "Orphaned Container"),
        ("Library/Application Support", "Orphaned Support Files"),
        ("Library/Caches", "Orphaned Cache"),
        ("Library/Saved Application State", "Orphaned Window State"),
    ];
    let ids: Vec<String> = apps.iter().map(|a| a.bundle_id.to_ascii_lowercase()).collect();
    let mut out = Vec::new();
    for (rel, label) in PLACES {
        let dir = home.join(rel);
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let id = name.trim_end_matches(".savedstate");
            let looks_like_id = id.matches('.').count() >= 2
                && id.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
            if !looks_like_id || id.starts_with("com.apple.") || id.starts_with("group.") {
                continue;
            }
            let claimed = ids.iter().any(|i| id == i || id.starts_with(&format!("{i}.")) || i.starts_with(&format!("{id}.")));
            if claimed {
                continue;
            }
            let p = e.path();
            let size = size_of(&p, scan);
            if size >= 1_000_000 {
                out.push(Leftover { path: p, label, size, exact: true });
            }
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.size));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_leftover_names() {
        assert!(belongs_to("com.docker.docker", "com.docker.docker", "Docker"));
        assert!(belongs_to("com.docker.docker.plist", "com.docker.docker", "Docker"));
        assert!(belongs_to("9BNSXJN65R.com.docker.docker", "com.docker.docker", "Docker"));
        assert!(belongs_to("Docker", "com.docker.docker", "Docker"));
        assert!(!belongs_to("com.docker.dockerx", "com.docker.docker", "Docker"));
        assert!(!belongs_to("Zoom", "com.example.zo", "Zo")); // short names never match by name
        assert!(is_exact("com.docker.docker.plist", "com.docker.docker"));
        assert!(is_exact("9BNSXJN65R.com.docker.docker", "com.docker.docker"));
        assert!(!is_exact("com.docker.docker.helper", "com.docker.docker"));
        assert!(!is_exact("Docker", "com.docker.docker"));
    }

    #[test]
    fn parses_spotlight_dates() {
        let t = parse_mdls_date("1970-01-02 00:00:10 +0000").unwrap();
        assert_eq!(t.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs(), 86_410);
        assert!(parse_mdls_date("-").is_none());
    }
}
