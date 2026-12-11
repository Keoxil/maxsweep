use maxsweep_core::{Item, ScanResult};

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
}

impl AppState {
    pub fn load(&mut self, mut r: ScanResult, limit: usize) {
        let items: Vec<Item> = r.items.drain(..).take(limit).collect();
        self.items = items.into_iter().map(|item| Entry { item, selected: false }).collect();
        self.last = Some(r);
        self.apply_sort();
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
