use maxsweep_core::apps::{AppInfo, Leftover};
use maxsweep_core::dupes::DupGroup;
use maxsweep_core::junk::{JunkEntry, JunkGroup};
use maxsweep_core::purge::{Mode, Target};
use maxsweep_core::{Category, Item, Node, ScanResult};
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortMode {
    #[default]
    Size,
    Oldest,
    Name,
}

impl SortMode {
    pub fn next(self) -> Self {
        match self {
            SortMode::Size => SortMode::Oldest,
            SortMode::Oldest => SortMode::Name,
            SortMode::Name => SortMode::Size,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SortMode::Size => "Sort: Size ↓",
            SortMode::Oldest => "Sort: Oldest ↓",
            SortMode::Name => "Sort: Name ↓",
        }
    }
}

pub struct Entry {
    pub item: Item,
    pub selected: bool,
}

/// One line of the Large Files tab: a big file, or a spare copy of a duplicate.
pub struct LargeEntry {
    pub path: PathBuf,
    pub name: String,
    pub kind: &'static str,
    pub category: Category,
    pub size: u64,
    /// Most recent of last access / last change.
    pub used: Option<SystemTime>,
    /// For a duplicate: the copy we suggest keeping.
    pub original: Option<PathBuf>,
    pub selected: bool,
}

/// Large Files filters, in chip order.
pub const LF_FILTERS: [&str; 5] =
    ["All", "Videos & Screenflows", "AI Models & Weights", "Disk Images & Archives", "Duplicates"];

impl LargeEntry {
    pub fn in_filter(&self, f: usize) -> bool {
        match f {
            0 => self.original.is_none(),
            1 => self.original.is_none() && (self.category == Category::Video || self.kind == "Project"),
            2 => self.original.is_none() && self.category == Category::AiModels,
            3 => self.original.is_none()
                && matches!(self.kind, "Disk Image" | "Archive" | "Virtual Machine"),
            _ => self.original.is_some(),
        }
    }
}

#[derive(Default)]
pub struct AppState {
    pub items: Vec<Entry>,
    pub sort: SortMode,
    pub last: Option<ScanResult>,
    /// Visualizer: child indices from the scan root down to the folder on screen.
    pub viz_path: Vec<usize>,
    /// Visualizer: which child each tile/row opens (None = not a folder).
    pub viz_targets: Vec<Option<usize>>,
    /// Large Files: every big file plus spare duplicate copies.
    pub large: Vec<LargeEntry>,
    pub lf_filter: usize,
    /// Large Files: row on screen -> index in `large`.
    pub lf_view: Vec<usize>,
    /// Sweep: reclaimable folders and whether each is ticked.
    pub junk: Vec<(JunkEntry, bool)>,
    /// Sweep: what each row on screen is.
    pub sw_rows: Vec<SweepTarget>,
    /// A removal waiting for the user to confirm it.
    pub pending: Option<PendingPurge>,
    /// Apps tab
    pub apps: Vec<AppEntry>,
    pub orphans: Vec<(Leftover, bool)>,
    pub ap_filter: usize,
    /// Row on screen -> index in `apps` (or in `orphans` for the orphan filter).
    pub ap_view: Vec<usize>,
    /// Row shown in the inspector.
    pub ap_inspected: usize,
}

/// An installed app and which of its files are ticked.
pub struct AppEntry {
    pub info: AppInfo,
    pub selected: bool,
    /// [bundle, leftover 0, leftover 1, …]
    pub files_on: Vec<bool>,
    pub icon_png: Option<PathBuf>,
}

impl AppEntry {
    pub fn new(info: AppInfo) -> Self {
        let n = info.leftovers.len() + 1;
        AppEntry { info, selected: false, files_on: vec![true; n], icon_png: None }
    }
    /// (path, size, label) for the bundle and each leftover.
    pub fn files(&self) -> Vec<(PathBuf, u64, &'static str)> {
        let mut v = vec![(self.info.path.clone(), self.info.size, "Binary App Bundle")];
        v.extend(self.info.leftovers.iter().map(|l| (l.path.clone(), l.size, l.label)));
        v
    }
    /// Bytes that uninstalling would remove (ticked files only).
    pub fn chosen_size(&self) -> u64 {
        self.files().iter().zip(&self.files_on).filter(|(_, on)| **on).map(|(f, _)| f.1).sum()
    }
    pub fn unused_days(&self) -> Option<u64> {
        self.info.last_used.and_then(|t| t.elapsed().ok()).map(|d| d.as_secs() / 86_400)
    }
}

/// Apps filters (0 = all apps).
pub const AP_UNUSED: usize = 1;
pub const AP_ORPHANS: usize = 2;
pub const AP_HEAVY: usize = 3;

/// What the confirmation dialog will run if the user says yes.
pub struct PendingPurge {
    pub targets: Vec<Target>,
    /// Category of each target, to update the map afterwards.
    pub cats: Vec<Category>,
    pub mode: Mode,
}

#[derive(Clone, Copy)]
pub enum SweepTarget {
    Group(JunkGroup),
    Entry(usize),
}

impl AppState {
    pub fn load(&mut self, mut r: ScanResult, limit: usize) {
        let items: Vec<Item> = r.items.drain(..).take(limit).collect();
        self.items = items.into_iter().map(|item| Entry { item, selected: false }).collect();
        self.last = Some(r);
        self.viz_path.clear();
        self.apply_sort();
    }

    /// Fill the Large Files list from the scan items and the duplicate groups.
    pub fn load_large(&mut self, items: &[Item], dups: &[DupGroup]) {
        let used = |a: Option<SystemTime>, b: Option<SystemTime>| a.max(b);
        let mut large: Vec<LargeEntry> = items
            .iter()
            .map(|it| LargeEntry {
                path: it.path.clone(),
                name: it.name.clone(),
                kind: it.kind,
                category: it.category,
                size: it.size,
                used: used(it.accessed, it.modified),
                original: None,
                selected: false,
            })
            .collect();
        for g in dups {
            let keep = g.files[0].0.clone();
            for (p, m) in &g.files[1..] {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                large.push(LargeEntry {
                    kind: "Duplicate",
                    category: maxsweep_core::category::category_for_extension(
                        &maxsweep_core::category::extension(&name).unwrap_or_default(),
                    )
                    .unwrap_or(Category::Other),
                    name,
                    path: p.clone(),
                    size: g.size,
                    used: *m,
                    original: Some(keep.clone()),
                    selected: false,
                });
            }
        }
        large.sort_by(|a, b| b.size.cmp(&a.size));
        self.large = large;
        self.lf_filter = 0;
    }

    /// Load Sweep entries. Everything is ticked except node_modules, which may
    /// belong to projects you are working on right now.
    pub fn load_junk(&mut self, junk: Vec<JunkEntry>) {
        self.junk = junk
            .into_iter()
            .map(|e| {
                let on = !e.path.ends_with("node_modules");
                (e, on)
            })
            .collect();
    }

    /// Drop removed paths from every list. When space was really freed
    /// (`freed_by_cat`), take it off the map totals too.
    pub fn forget(&mut self, removed: &[PathBuf], freed_by_cat: &[(Category, u64)]) {
        let gone = |p: &PathBuf| removed.iter().any(|r| p.starts_with(r));
        self.items.retain(|e| !gone(&e.item.path));
        self.large.retain(|e| !gone(&e.path));
        // A duplicate whose original was removed is no longer a spare copy.
        self.large.retain(|e| e.original.as_ref().map_or(true, |o| !gone(o)));
        self.junk.retain(|e| !removed.contains(&e.0.path));
        self.apps.retain(|a| !gone(&a.info.path));
        for a in &mut self.apps {
            // Leftovers removed on their own (app kept): drop them from the inspector.
            let keep: Vec<bool> = a.info.leftovers.iter().map(|l| !gone(&l.path)).collect();
            let mut on = vec![a.files_on[0]];
            let mut k = keep.iter();
            a.info.leftovers.retain(|_| *k.next().unwrap());
            on.extend(a.files_on[1..].iter().zip(&keep).filter(|(_, k)| **k).map(|(o, _)| *o));
            a.files_on = on;
        }
        self.orphans.retain(|o| !gone(&o.0.path));
        if let Some(r) = self.last.as_mut() {
            for &(c, b) in freed_by_cat {
                let v = &mut r.categories[c.index()];
                *v = v.saturating_sub(b);
            }
        }
    }

    /// Rows of the current Apps filter.
    pub fn ap_rebuild_view(&mut self) {
        self.ap_view = match self.ap_filter {
            AP_ORPHANS => (0..self.orphans.len()).collect(),
            AP_UNUSED => (0..self.apps.len())
                .filter(|&i| self.apps[i].unused_days().map_or(false, |d| d > 90))
                .collect(),
            AP_HEAVY => (0..self.apps.len())
                .filter(|&i| self.apps[i].info.footprint() >= 1_000_000_000)
                .collect(),
            _ => (0..self.apps.len()).collect(),
        };
        if self.ap_inspected >= self.ap_view.len() {
            self.ap_inspected = 0;
        }
    }

    /// (selected, unselected) bytes in the Apps tab.
    pub fn ap_totals(&self) -> (u64, u64) {
        let mut sel = 0;
        let mut all = 0;
        for a in &self.apps {
            all += a.info.footprint();
            if a.selected {
                sel += a.chosen_size();
            }
        }
        for (o, on) in &self.orphans {
            all += o.size;
            if *on {
                sel += o.size;
            }
        }
        (sel, all.saturating_sub(sel))
    }

    /// Toggle a Sweep row: a group header ticks/unticks all its folders.
    pub fn toggle_sweep(&mut self, row: usize) {
        match self.sw_rows.get(row).copied() {
            Some(SweepTarget::Entry(i)) => self.junk[i].1 = !self.junk[i].1,
            Some(SweepTarget::Group(g)) => {
                let all_on = self.junk.iter().filter(|e| e.0.group == g).all(|e| e.1);
                for e in self.junk.iter_mut().filter(|e| e.0.group == g) {
                    e.1 = !all_on;
                }
            }
            None => {}
        }
    }

    /// (selected bytes, unselected bytes) in the Large Files list (current filter).
    pub fn lf_totals(&self) -> (u64, u64) {
        self.lf_view.iter().map(|&i| &self.large[i]).fold((0, 0), |(s, k), e| {
            if e.selected { (s + e.size, k) } else { (s, k + e.size) }
        })
    }

    /// The folder the Visualizer is showing, and its path on disk.
    pub fn viz_node(&self) -> Option<(&Node, PathBuf)> {
        let r = self.last.as_ref()?;
        let mut node = &r.root;
        let mut path = r.root_path.clone();
        for &i in &self.viz_path {
            node = node.children.get(i)?;
            path.push(&*node.name);
        }
        Some((node, path))
    }

    pub fn apply_sort(&mut self) {
        match self.sort {
            SortMode::Size => self.items.sort_by(|a, b| b.item.size.cmp(&a.item.size)),
            SortMode::Oldest => self.items.sort_by(|a, b| a.item.modified.cmp(&b.item.modified)),
            SortMode::Name => self
                .items
                .sort_by(|a, b| a.item.name.to_lowercase().cmp(&b.item.name.to_lowercase())),
        }
    }

    /// (selected bytes, unselected bytes) among listed items.
    pub fn totals(&self) -> (u64, u64) {
        self.items.iter().fold((0, 0), |(s, k), e| {
            if e.selected { (s + e.item.size, k) } else { (s, k + e.item.size) }
        })
    }
}
