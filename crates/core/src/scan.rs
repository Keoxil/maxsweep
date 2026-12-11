use crate::category::{self, Category};
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::os::darwin::fs::MetadataExt as _;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// A directory in the scanned tree, with aggregated totals.
#[derive(Debug, Default)]
pub struct Node {
    pub name: Box<str>,
    /// Bytes actually allocated on disk (what deleting would free).
    pub size: u64,
    /// Apparent (logical) size.
    pub logical: u64,
    pub files: u64,
    pub dirs: u64,
    pub is_package: bool,
    pub children: Vec<Node>,
    /// Every file directly inside this folder, biggest first (for the treemap).
    pub leaves: Vec<Leaf>,
}

/// One file in the tree. Kept small: there can be millions of them.
#[derive(Debug, Clone)]
pub struct Leaf {
    pub name: Box<str>,
    /// Allocated bytes.
    pub size: u64,
    pub cat: Category,
    /// Index into `category::PALETTE` for the treemap.
    pub color: u8,
}

/// A large file or package worth showing in the list.
#[derive(Debug, Clone)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub kind: &'static str,
    pub category: Category,
    pub size: u64,
    pub is_dir: bool,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
}

#[derive(Debug)]
pub struct ScanResult {
    pub root_path: PathBuf,
    pub root: Node,
    pub items: Vec<Item>,
    /// Allocated bytes per category, indexed by `Category::index()`.
    pub categories: [u64; Category::ALL.len()],
    pub files: u64,
    pub dirs: u64,
    pub errors: u64,
    pub duration: Duration,
    pub cancelled: bool,
    /// Files that could have a twin somewhere: (path, size, modified).
    /// Only regular files ≥ `dup_min_size`, outside packages and /System.
    pub dup_candidates: Vec<(PathBuf, u64, Option<SystemTime>)>,
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Files (and packages) at least this big become `Item`s.
    pub item_threshold: u64,
    /// Keep at most this many items (the largest ones).
    pub max_items: usize,
    /// Absolute paths never entered.
    pub skip: Vec<PathBuf>,
    /// Files smaller than this are never checked for duplicates.
    pub dup_min_size: u64,
    /// Home folder to use instead of the real one (tests).
    pub home: Option<PathBuf>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            item_threshold: 50 * 1_000_000,
            max_items: 5_000,
            skip: [
                // APFS firmlinks: /System/Volumes/Data mirrors /Users, /Applications...
                "/System/Volumes",
                "/Volumes",
                "/dev",
                "/net",
                "/home",
                "/Network",
                "/private/var/folders/zz",
            ]
            .iter()
            .map(PathBuf::from)
            .collect(),
            dup_min_size: 1_000_000,
            home: None,
        }
    }
}

/// Live counters, readable from the UI thread while a scan runs.
#[derive(Debug, Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub cancel: AtomicBool,
    /// Bytes per category so far, so the UI can paint the map while scanning.
    pub cats: [AtomicU64; Category::ALL.len()],
}

#[derive(Clone, Copy)]
struct Ctx {
    cat: Category,
    /// When forced, file extensions don't override `cat`.
    forced: bool,
    in_package: bool,
}

struct Shared<'a> {
    opts: &'a ScanOptions,
    progress: &'a Progress,
    home: PathBuf,
    items: Mutex<Vec<Item>>,
    inodes: Mutex<HashSet<(u64, u64)>>,
    dups: Mutex<Vec<(PathBuf, u64, Option<SystemTime>)>>,
}

/// Scan `root` recursively using all CPU cores. Read-only.
pub fn scan(root: &Path, opts: &ScanOptions, progress: &Progress) -> ScanResult {
    let start = Instant::now();
    let shared = Shared {
        opts,
        progress,
        home: opts.home.clone().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/Users")),
        items: Mutex::new(Vec::new()),
        inodes: Mutex::new(HashSet::new()),
        dups: Mutex::new(Vec::new()),
    };
    let ctx = ctx_for_dir(
        root,
        &root.to_string_lossy(),
        Ctx { cat: Category::Other, forced: false, in_package: false },
        &shared.home,
    );
    let mut node = walk(root, ctx, &shared);
    node.name = root.to_string_lossy().into();

    let mut items = shared.items.into_inner().unwrap();
    items.sort_unstable_by_key(|a| std::cmp::Reverse(a.size));
    items.truncate(opts.max_items);

    let mut categories = [0u64; Category::ALL.len()];
    for (i, c) in progress.cats.iter().enumerate() {
        categories[i] = c.load(Ordering::Relaxed);
    }
    ScanResult {
        root_path: root.to_path_buf(),
        files: node.files,
        dirs: node.dirs,
        root: node,
        items,
        categories,
        errors: progress.errors.load(Ordering::Relaxed),
        duration: start.elapsed(),
        cancelled: progress.cancel.load(Ordering::Relaxed),
        dup_candidates: shared.dups.into_inner().unwrap(),
    }
}

fn ctx_for_dir(path: &Path, name: &str, parent: Ctx, home: &Path) -> Ctx {
    let mut ctx = parent;
    if let Some(cat) = category::package_category(name) {
        return Ctx { cat, forced: true, in_package: true };
    }
    if parent.forced {
        return ctx;
    }
    if category::is_dev_dir_name(name) {
        return Ctx { cat: Category::Development, forced: true, ..ctx };
    }
    if category::is_ai_dir_name(name) {
        return Ctx { cat: Category::AiModels, forced: true, ..ctx };
    }
    let rel_home = path.strip_prefix(home).ok();
    if let Some(rel) = rel_home {
        let s = rel.to_string_lossy();
        match s.as_ref() {
            "Downloads" => return Ctx { cat: Category::Downloads, forced: true, ..ctx },
            "Library" => ctx.cat = Category::AppData,
            "Developer" | "Library/Developer" => {
                return Ctx { cat: Category::Development, forced: true, ..ctx }
            }
            "Applications" => ctx.cat = Category::Apps,
            _ => {}
        }
        return ctx;
    }
    match path.to_str().unwrap_or("") {
        "/System" | "/usr" | "/bin" | "/sbin" | "/private" | "/cores" | "/Library/Apple" => {
            Ctx { cat: Category::System, forced: true, ..ctx }
        }
        "/opt/homebrew" | "/usr/local" | "/Library/Developer" => {
            Ctx { cat: Category::Development, forced: true, ..ctx }
        }
        "/Library" => Ctx { cat: Category::AppData, ..ctx },
        "/Applications" => Ctx { cat: Category::Apps, ..ctx },
        "/Users" => Ctx { cat: Category::Other, ..ctx },
        _ => ctx,
    }
}

/// Folders where a duplicate copy is the user's own file: inside home, not in
/// ~/Library, hidden folders (.git…), dependency or build output folders.
fn dup_area(dir: &Path, home: &Path) -> bool {
    const SKIP: &[&str] = &["node_modules", "target", "build", "dist", "Pods", "DerivedData", "vendor", "venv", "__pycache__", "site-packages"];
    let Ok(rel) = dir.strip_prefix(home) else { return false };
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
    if parts.clone().next().is_some_and(|f| f == "Library") {
        return false;
    }
    !parts.any(|c| c.starts_with('.') || SKIP.contains(&c.as_ref()) || c.contains('.') && crate::category::is_package_dir(&c))
}

fn walk(dir: &Path, ctx: Ctx, sh: &Shared) -> Node {
    let mut node = Node {
        name: dir.file_name().map(|n| n.to_string_lossy().into()).unwrap_or_default(),
        is_package: ctx.in_package && category::package_category(
            &dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        ).is_some(),
        ..Default::default()
    };
    if sh.progress.cancel.load(Ordering::Relaxed) {
        return node;
    }
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => {
            sh.progress.errors.fetch_add(1, Ordering::Relaxed);
            return node;
        }
    };

    let mut subdirs: Vec<(PathBuf, Ctx)> = Vec::new();
    let mut local_cats = [0u64; Category::ALL.len()];
    // Duplicates are only offered where removing a copy can't break anything.
    let dup_ok = !ctx.in_package && ctx.cat != Category::System && dup_area(dir, &sh.home);
    let mut local_dups = Vec::new();
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            if sh.opts.skip.iter().any(|s| s == &path) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            subdirs.push((path.clone(), ctx_for_dir(&path, &name, ctx, &sh.home)));
            continue;
        }
        if ft.is_symlink() {
            continue;
        }
        // Regular (or special) file. entry.metadata() is an lstat on unix.
        let Ok(md) = entry.metadata() else {
            sh.progress.errors.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        if md.nlink() > 1 {
            let key = (md.dev(), md.ino());
            if !sh.inodes.lock().unwrap().insert(key) {
                continue; // hard link already counted
            }
        }
        let alloc = md.blocks() * 512;
        let name = entry.file_name().to_string_lossy().into_owned();
        node.size += alloc;
        node.logical += md.len();
        node.files += 1;

        let cat = if ctx.forced {
            ctx.cat
        } else {
            category::extension(&name)
                .and_then(|e| category::category_for_extension(&e))
                .unwrap_or(ctx.cat)
        };
        local_cats[cat.index()] += alloc;
        node.leaves.push(Leaf { name: name.as_str().into(), size: alloc, cat, color: category::leaf_color(&name, cat) });
        // Cloud-only ("dataless") files would be downloaded just to compare them.
        const SF_DATALESS: u32 = 0x4000_0000;
        if dup_ok && ft.is_file() && md.len() >= sh.opts.dup_min_size && md.st_flags() & SF_DATALESS == 0 {
            local_dups.push((path.clone(), md.len(), md.modified().ok()));
        }

        if !ctx.in_package && alloc >= sh.opts.item_threshold {
            sh.items.lock().unwrap().push(Item {
                kind: category::kind_label(&name, false),
                name,
                path,
                category: cat,
                size: alloc,
                is_dir: false,
                modified: md.modified().ok(),
                accessed: md.accessed().ok(),
            });
        }
    }
    if !local_dups.is_empty() {
        sh.dups.lock().unwrap().append(&mut local_dups);
    }
    for (i, v) in local_cats.iter().enumerate() {
        if *v > 0 {
            sh.progress.cats[i].fetch_add(*v, Ordering::Relaxed);
        }
    }
    sh.progress.files.fetch_add(node.files, Ordering::Relaxed);
    sh.progress.dirs.fetch_add(1, Ordering::Relaxed);
    sh.progress.bytes.fetch_add(node.size, Ordering::Relaxed);

    let children: Vec<Node> = subdirs
        .into_par_iter()
        .map(|(p, c)| {
            let child = walk(&p, c, sh);
            // A package (photos library, screenflow, app...) is one item in the list.
            if c.in_package && !ctx.in_package && child.size >= sh.opts.item_threshold {
                let md = fs::symlink_metadata(&p).ok();
                sh.items.lock().unwrap().push(Item {
                    kind: category::kind_label(&child.name, true),
                    name: child.name.to_string(),
                    path: p.clone(),
                    category: c.cat,
                    size: child.size,
                    is_dir: true,
                    modified: md.as_ref().and_then(|m| m.modified().ok()),
                    accessed: md.as_ref().and_then(|m| m.accessed().ok()),
                });
            }
            child
        })
        .collect();

    for c in &children {
        node.size += c.size;
        node.logical += c.logical;
        node.files += c.files;
        node.dirs += c.dirs + 1;
    }
    node.children = children;
    node.children.sort_unstable_by_key(|a| std::cmp::Reverse(a.size));
    node.leaves.sort_unstable_by_key(|a| std::cmp::Reverse(a.size));
    node.leaves.shrink_to_fit();
    node
}

impl Node {
    /// Remove the entry at `rel` (path components below this folder) from the
    /// tree and take its size off every folder above it. Returns (bytes, files).
    pub fn remove_rel(&mut self, rel: &[String]) -> Option<(u64, u64)> {
        let (first, rest) = rel.split_first()?;
        let removed = if rest.is_empty() {
            if let Some(i) = self.children.iter().position(|c| *c.name == **first) {
                let c = self.children.remove(i);
                Some((c.size, c.files))
            } else if let Some(i) = self.leaves.iter().position(|l| *l.name == **first) {
                let l = self.leaves.remove(i);
                Some((l.size, 1))
            } else {
                None
            }
        } else {
            let child = self.children.iter_mut().find(|c| *c.name == **first)?;
            let r = child.remove_rel(rest);
            // keep children sorted after a folder shrank
            self.children.sort_unstable_by_key(|a| std::cmp::Reverse(a.size));
            r
        };
        if let Some((bytes, files)) = removed {
            self.size = self.size.saturating_sub(bytes);
            self.logical = self.logical.saturating_sub(bytes);
            self.files = self.files.saturating_sub(files);
        }
        removed
    }
}

impl ScanResult {
    /// Forget `path` (and everything inside it) after it was removed from disk.
    pub fn remove_path(&mut self, path: &Path) -> Option<(u64, u64)> {
        let rel = path.strip_prefix(&self.root_path).ok()?;
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        if parts.is_empty() {
            return None;
        }
        let r = self.root.remove_rel(&parts);
        if let Some((_, f)) = r {
            self.files = self.files.saturating_sub(f);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_a_temp_tree() {
        let base = std::env::temp_dir().join(format!("maxsweep-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a/node_modules/x")).unwrap();
        fs::create_dir_all(base.join("b/Movie.screenflow")).unwrap();
        fs::write(base.join("a/node_modules/x/big.js"), vec![1u8; 200_000]).unwrap();
        fs::write(base.join("b/Movie.screenflow/media.mov"), vec![1u8; 300_000]).unwrap();
        fs::write(base.join("clip.mp4"), vec![1u8; 150_000]).unwrap();

        let opts = ScanOptions { item_threshold: 100_000, ..Default::default() };
        let p = Progress::default();
        let r = scan(&base, &opts, &p);
        assert_eq!(r.files, 3);
        assert!(r.categories[Category::Development.index()] >= 200_000);
        assert!(r.categories[Category::Video.index()] >= 450_000);
        // screenflow listed as one package item, the mov inside it is not listed
        assert!(r.items.iter().any(|i| i.name == "Movie.screenflow" && i.is_dir));
        assert!(!r.items.iter().any(|i| i.name == "media.mov"));
        assert!(r.items.iter().any(|i| i.name == "clip.mp4"));
        fs::remove_dir_all(&base).unwrap();
    }
}
