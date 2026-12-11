use maxsweep_core::{Item, Node, ScanResult};
use std::path::PathBuf;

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

#[derive(Default)]
pub struct AppState {
    pub items: Vec<Entry>,
    pub sort: SortMode,
    pub last: Option<ScanResult>,
    /// Visualizer: child indices from the scan root down to the folder on screen.
    pub viz_path: Vec<usize>,
    /// Visualizer: which child each tile/row opens (None = not a folder).
    pub viz_targets: Vec<Option<usize>>,
}

impl AppState {
    pub fn load(&mut self, mut r: ScanResult, limit: usize) {
        let items: Vec<Item> = r.items.drain(..).take(limit).collect();
        self.items = items.into_iter().map(|item| Entry { item, selected: false }).collect();
        self.last = Some(r);
        self.viz_path.clear();
        self.apply_sort();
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
