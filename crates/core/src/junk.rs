//! Finds space that can be reclaimed safely: caches, logs, build leftovers, trash.
//! Works on the tree the scanner already built, so it costs no extra disk reads.
//! Read-only: it only reports paths and sizes.

use crate::scan::{Node, ScanResult};
use std::path::{Path, PathBuf};

/// The groups shown in the Sweep tab, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JunkGroup {
    SystemCaches,
    Developer,
    Browser,
    PackageManagers,
    Trash,
}

impl JunkGroup {
    pub const ALL: [JunkGroup; 5] = [
        JunkGroup::SystemCaches,
        JunkGroup::Developer,
        JunkGroup::Browser,
        JunkGroup::PackageManagers,
        JunkGroup::Trash,
    ];

    pub fn label(self) -> &'static str {
        match self {
            JunkGroup::SystemCaches => "System Caches & Logs",
            JunkGroup::Developer => "Xcode & Developer Data",
            JunkGroup::Browser => "Browser & App Caches",
            JunkGroup::PackageManagers => "Package Managers & Build Output",
            JunkGroup::Trash => "Trash",
        }
    }

    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            JunkGroup::SystemCaches => (0x8B, 0x3D, 0xFF),
            JunkGroup::Developer => (0x3D, 0xD6, 0x5A),
            JunkGroup::Browser => (0xFF, 0xD6, 0x2E),
            JunkGroup::PackageManagers => (0x22, 0xC7, 0xE0),
            JunkGroup::Trash => (0xFF, 0x5A, 0x6E),
        }
    }
}

/// One folder that can be cleaned.
#[derive(Debug, Clone)]
pub struct JunkEntry {
    pub group: JunkGroup,
    pub path: PathBuf,
    pub note: &'static str,
    pub size: u64,
}

use JunkGroup::*;

/// Known locations. "~/" means the user's home folder.
/// More specific paths win: a parent only counts what its listed children don't.
const RULES: &[(JunkGroup, &str, &str)] = &[
    (SystemCaches, "~/Library/Caches", "App caches, rebuilt automatically"),
    (SystemCaches, "~/Library/Logs", "App logs & crash reports"),
    (SystemCaches, "/Library/Caches", "Shared caches"),
    (SystemCaches, "/Library/Logs", "System logs & diagnostics"),
    (SystemCaches, "/private/var/log", "System logs"),
    (Developer, "~/Library/Developer/Xcode/DerivedData", "Build cache"),
    (Developer, "~/Library/Developer/Xcode/Archives", "Old app archives"),
    (Developer, "~/Library/Developer/Xcode/iOS DeviceSupport", "Symbols for old iOS versions"),
    (Developer, "~/Library/Developer/CoreSimulator/Caches", "Simulator caches"),
    (Developer, "~/Library/Caches/com.apple.dt.Xcode", "Xcode cache"),
    (Browser, "~/Library/Caches/Google/Chrome", "Browser cache"),
    (Browser, "~/Library/Caches/com.apple.Safari", "Browser cache"),
    (Browser, "~/Library/Caches/Firefox", "Browser cache"),
    (Browser, "~/Library/Caches/com.spotify.client", "Offline audio cache"),
    (Browser, "~/Library/Application Support/discord/Cache", "Discord cache"),
    (Browser, "~/Library/Application Support/Code/Cache", "VS Code cache"),
    (Browser, "~/Library/Application Support/Code/CachedData", "VS Code cache"),
    (PackageManagers, "~/.npm/_cacache", "npm download cache"),
    (PackageManagers, "~/Library/Caches/Homebrew", "Old Homebrew downloads"),
    (PackageManagers, "~/Library/Caches/pip", "pip download cache"),
    (PackageManagers, "~/Library/Caches/Yarn", "Yarn cache"),
    (PackageManagers, "~/Library/pnpm/store", "pnpm store"),
    (PackageManagers, "~/.cargo/registry/cache", "Rust crate downloads"),
    (PackageManagers, "~/.gradle/caches", "Gradle cache"),
    (PackageManagers, "~/.cache", "Command-line tool caches"),
    (Trash, "~/.Trash", "Files already in the Trash"),
];

/// Folder names that are always rebuildable output, wherever they appear.
const REBUILDABLE_DIRS: &[(&str, &str)] = &[("node_modules", "Reinstall with npm install")];

/// Nothing smaller than this is worth a line.
const MIN_SIZE: u64 = 1_000_000;

/// Everything reclaimable found in `r`, biggest first.
pub fn find_junk(r: &ScanResult, home: &Path) -> Vec<JunkEntry> {
    let mut out: Vec<JunkEntry> = Vec::new();
    for &(group, raw, note) in RULES {
        let path = match raw.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(raw),
        };
        if let Some(node) = find_node(&r.root, &r.root_path, &path) {
            out.push(JunkEntry { group, path, note, size: node.size });
        }
    }
    // node_modules & co. anywhere (only the outermost one of a nest).
    let mut stack: Vec<(&Node, PathBuf)> = vec![(&r.root, r.root_path.clone())];
    while let Some((node, path)) = stack.pop() {
        for c in &node.children {
            let p = path.join(&*c.name);
            if let Some(&(_, note)) = REBUILDABLE_DIRS.iter().find(|(n, _)| **n == *c.name) {
                out.push(JunkEntry { group: PackageManagers, path: p, note, size: c.size });
            } else {
                stack.push((c, p));
            }
        }
    }
    // A parent only keeps what its more specific children don't already claim.
    let claimed: Vec<(PathBuf, u64)> = out.iter().map(|e| (e.path.clone(), e.size)).collect();
    for e in &mut out {
        let inner: u64 = claimed
            .iter()
            .filter(|(p, _)| p != &e.path && p.starts_with(&e.path))
            .filter(|(p, _)| !has_listed_parent_between(&claimed, &e.path, p))
            .map(|(_, s)| *s)
            .sum();
        e.size = e.size.saturating_sub(inner);
    }
    out.retain(|e| e.size >= MIN_SIZE);
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

/// True if another listed path sits between `outer` and `inner` (so it was
/// already subtracted from that middle entry, not from `outer` directly).
fn has_listed_parent_between(all: &[(PathBuf, u64)], outer: &Path, inner: &Path) -> bool {
    all.iter().any(|(m, _)| {
        m != outer && m != inner && m.starts_with(outer) && inner.starts_with(m)
    })
}

/// Walk the scan tree down to `target`. None if it wasn't scanned.
fn find_node<'a>(root: &'a Node, root_path: &Path, target: &Path) -> Option<&'a Node> {
    let rel = target.strip_prefix(root_path).ok()?;
    let mut node = root;
    for part in rel.components() {
        let name = part.as_os_str().to_string_lossy();
        node = node.children.iter().find(|c| *c.name == *name)?;
    }
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Category;
    use std::time::Duration;

    fn dir(name: &str, own: u64, children: Vec<Node>) -> Node {
        let size = own + children.iter().map(|c| c.size).sum::<u64>();
        Node { name: name.into(), size, children, ..Default::default() }
    }

    #[test]
    fn no_double_counting() {
        let mb = 1_000_000;
        // /Users/me/Library/Caches (5 MB own) > Google/Chrome (20 MB)
        // /Users/me/code/app/node_modules (30 MB) > pkg/node_modules (ignored, nested)
        let caches = dir("Caches", 5 * mb, vec![dir("Google", 0, vec![dir("Chrome", 20 * mb, vec![])])]);
        let nm = dir("node_modules", 30 * mb, vec![dir("pkg", 0, vec![dir("node_modules", 4 * mb, vec![])])]);
        let me = dir("me", 0, vec![
            dir("Library", 0, vec![caches]),
            dir("code", 0, vec![dir("app", 0, vec![nm])]),
        ]);
        let root = dir("/", 0, vec![dir("Users", 0, vec![me])]);
        let r = ScanResult {
            root_path: PathBuf::from("/"),
            root,
            items: vec![],
            categories: [0; Category::ALL.len()],
            files: 0,
            dirs: 0,
            errors: 0,
            duration: Duration::ZERO,
            cancelled: false,
            dup_candidates: vec![],
        };
        let junk = find_junk(&r, Path::new("/Users/me"));
        let size_of = |p: &str| junk.iter().find(|e| e.path == Path::new(p)).map(|e| e.size);
        assert_eq!(size_of("/Users/me/code/app/node_modules"), Some(34 * mb));
        assert_eq!(size_of("/Users/me/Library/Caches/Google/Chrome"), Some(20 * mb));
        assert_eq!(size_of("/Users/me/Library/Caches"), Some(5 * mb));
        let total: u64 = junk.iter().map(|e| e.size).sum();
        assert_eq!(total, 59 * mb);
    }
}
