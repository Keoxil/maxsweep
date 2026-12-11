//! Visualizer tab: WizTree-style tree table on top, every file as a block below.
//! The map is painted by `maxsweep_core::tmap` into an image; Slint only draws
//! labels, the selection outline and the tooltip on top of it.

use crate::state::AppState;
use crate::{AppWindow, Area, TmLabel, TreeRow};
use maxsweep_core::tmap::{self, Kind, Ref, Style};
use maxsweep_core::{disk, format, Category, Node};
use slint::{ComponentHandle, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

/// What is selected: folder indices from the scan root, plus a file inside the last one.
#[derive(Clone, Debug, PartialEq)]
pub struct Sel {
    pub dirs: Vec<u32>,
    pub leaf: Option<u32>,
}

#[derive(Default)]
pub struct Viz {
    /// Folder shown by the map (child indices from the scan root).
    pub view: Vec<u32>,
    /// Laid-out blocks, in device pixels.
    pub items: Vec<tmap::Item>,
    /// Map area in logical pixels, and the screen scale factor.
    pub area: (f32, f32),
    pub scale: f32,
    /// Expanded folders in the tree table.
    pub expanded: HashSet<Vec<u32>>,
    /// Tree row on screen -> folder indices.
    pub rows: Vec<Vec<u32>>,
    pub selected: Option<Sel>,
    /// Paths ticked for purge: size and category.
    pub marked: BTreeMap<PathBuf, (u64, Category)>,
}

const ROW_H: f32 = 34.0;

/// The folder at `dirs` below `root`.
pub fn node_at<'a>(root: &'a Node, dirs: &[u32]) -> Option<&'a Node> {
    let mut n = root;
    for &i in dirs {
        n = n.children.get(i as usize)?;
    }
    Some(n)
}

/// Disk path, size, file count, category and "is a folder" for a selection.
fn describe(st: &AppState, sel: &Sel) -> Option<(PathBuf, u64, u64, Category, bool)> {
    let r = st.last.as_ref()?;
    let mut node = &r.root;
    let mut path = r.root_path.clone();
    for &i in &sel.dirs {
        node = node.children.get(i as usize)?;
        path.push(&*node.name);
    }
    match sel.leaf {
        Some(l) => {
            let leaf = node.leaves.get(l as usize)?;
            path.push(&*leaf.name);
            Some((path, leaf.size, 1, leaf.cat, false))
        }
        None => Some((path, node.size, node.files, Category::Other, true)),
    }
}

/// Turn a map block into a selection (None for merged/free blocks).
fn item_sel(v: &Viz, idx: usize) -> Option<Sel> {
    let mut dirs = v.view.clone();
    let mut leaf = None;
    for r in tmap::chain(&v.items, idx) {
        match r {
            Ref::Child(i) => dirs.push(i),
            Ref::Leaf(i) => leaf = Some(i),
            Ref::None => return None,
        }
    }
    Some(Sel { dirs, leaf })
}

/// The map block showing `sel`, if it is inside the current view and big enough to be drawn.
fn find_item(v: &Viz, sel: &Sel) -> Option<usize> {
    let rel = sel.dirs.strip_prefix(v.view.as_slice())?;
    let mut want: Vec<Ref> = rel.iter().map(|&i| Ref::Child(i)).collect();
    if let Some(l) = sel.leaf {
        want.push(Ref::Leaf(l));
    }
    let (mut i, mut end, mut found) = (0usize, v.items.len(), None);
    let mut depth = 0;
    while i < end && depth < want.len() {
        if v.items[i].r == want[depth] {
            found = Some(i);
            end = v.items[i].end as usize;
            i += 1;
            depth += 1;
        } else {
            i = v.items[i].end as usize;
        }
    }
    if depth == want.len() { found } else { None }
}

/// Lay out and paint the map for the current view and area.
pub fn redraw(ui: &AppWindow, st: &mut AppState) {
    let Some(r) = st.last.as_ref() else { return };
    let v = &st.viz;
    let (w, h) = v.area;
    if w < 10.0 || h < 10.0 {
        return;
    }
    let scale = ui.window().scale_factor().max(1.0);
    let Some(view) = node_at(&r.root, &v.view) else { return };
    // Only what was scanned: free space lives in the header meter and the Scan map.
    let free = None;
    let (pw, ph) = ((w * scale).round(), (h * scale).round());
    let st_px = Style::at(scale);
    let items = tmap::layout(view, free, pw, ph, st_px);
    let px = tmap::render(&items, pw as usize, ph as usize, st_px);
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&px, pw as u32, ph as u32);
    ui.set_vz_map(slint::Image::from_rgba8(buf));

    let total_disk = drive_total(st);
    let labels = make_labels(view, &items, scale, total_disk);
    ui.set_vz_labels(ModelRc::new(VecModel::from(labels)));
    st.viz.items = items;
    st.viz.scale = scale;
    show_selection(ui, st);
}

/// Size of the whole drive (for "% of drive").
fn drive_total(st: &AppState) -> u64 {
    match st.last.as_ref() {
        Some(r) if r.root_path == std::path::Path::new("/") => {
            disk::disk_space(std::path::Path::new("/")).map(|(t, _)| t).unwrap_or(r.root.size)
        }
        Some(r) => r.root.size,
        None => 1,
    }
    .max(1)
}

/// Name of a map block (folder or file), resolved inside `view`.
fn item_name<'a>(view: &'a Node, items: &[tmap::Item], idx: usize) -> Option<&'a str> {
    let mut node = view;
    let mut name: Option<&str> = None;
    for r in tmap::chain(items, idx) {
        match r {
            Ref::Child(i) => {
                node = node.children.get(i as usize)?;
                name = Some(&node.name);
            }
            Ref::Leaf(i) => name = Some(&node.leaves.get(i as usize)?.name),
            Ref::None => return None,
        }
    }
    name
}

/// "Users / alex": the card's name plus the folders it passes straight through.
fn card_title(view: &Node, items: &[tmap::Item], i: usize) -> String {
    let mut parts = vec![item_name(view, items, i).unwrap_or("").to_string()];
    let mut j = i + 1;
    while j < items.len() && items[j].kind == Kind::Pass && items[j].parent as usize == (j - 1).max(i) {
        parts.push(item_name(view, items, j).unwrap_or("").to_string());
        j += 1;
    }
    parts.join(" / ")
}

/// Text labels: card headers, folder name strips, and files with room for text.
/// kind 1 = card header, 2 = folder strip, 0 = file tile.
fn make_labels(view: &Node, items: &[tmap::Item], scale: f32, total: u64) -> Vec<TmLabel> {
    let st = Style::at(scale);
    let mut out = Vec::new();
    let mut strips: Vec<(f32, usize)> = Vec::new();
    let mut files: Vec<(f32, usize)> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let (w, h) = (it.w / scale, it.h / scale);
        match it.kind {
            Kind::Group => {
                let pct = it.size as f64 * 100.0 / total as f64;
                out.push(TmLabel {
                    x: it.x / scale, y: it.y / scale, w, h: st.header / scale,
                    title: card_title(view, items, i).into(),
                    sub: format!("{} • ~{pct:.1}%", format::size(it.size)).into(),
                    kind: 1,
                });
            }
            Kind::Dir if st.has_strip(it.w, it.h) && w >= 70.0 => strips.push((w * h, i)),
            Kind::File(_) | Kind::Folder(_) if w >= 86.0 && h >= 40.0 => files.push((w * h, i)),
            _ => {}
        }
    }
    strips.sort_by(|a, b| b.0.total_cmp(&a.0));
    for &(_, i) in strips.iter().take(220) {
        let it = &items[i];
        out.push(TmLabel {
            x: it.x / scale, y: it.y / scale, w: it.w / scale, h: st.strip / scale,
            title: item_name(view, items, i).unwrap_or("").into(),
            sub: format::size(it.size).into(),
            kind: 2,
        });
    }
    files.sort_by(|a, b| b.0.total_cmp(&a.0));
    for &(_, i) in files.iter().take(160) {
        let it = &items[i];
        out.push(TmLabel {
            x: it.x / scale, y: it.y / scale, w: it.w / scale, h: it.h / scale,
            title: item_name(view, items, i).unwrap_or("").into(),
            sub: format::size(it.size).into(),
            kind: 0,
        });
    }
    out
}

/// Outline + text of the selected block, and the purge bar numbers.
pub fn show_selection(ui: &AppWindow, st: &AppState) {
    let v = &st.viz;
    match v.selected.as_ref().and_then(|s| describe(st, s).map(|d| (s, d))) {
        Some((sel, (path, size, files, _, is_dir))) => {
            let pct = size as f64 * 100.0 / drive_total(st) as f64;
            let marked = v.marked.contains_key(&path);
            ui.set_vz_sel_text(
                format!(
                    "SELECTED: {} • {} • {:.1}% of drive • {} {}",
                    format::tilde(&path),
                    format::size(size),
                    pct,
                    format::count(files),
                    if files == 1 { "file" } else { "files" }
                )
                .into(),
            );
            ui.set_vz_sel_marked(marked);
            ui.set_vz_sel_is_dir(is_dir);
            ui.set_vz_sel_show(true);
            match find_item(v, sel) {
                Some(i) => {
                    let it = &v.items[i];
                    let s = v.scale.max(1.0);
                    ui.set_vz_sel_x(it.x / s);
                    ui.set_vz_sel_y(it.y / s);
                    ui.set_vz_sel_w(it.w / s);
                    ui.set_vz_sel_h(it.h / s);
                }
                None => ui.set_vz_sel_w(0.0), // not visible in this view
            }
        }
        None => ui.set_vz_sel_show(false),
    }
    let marked: u64 = v.marked.values().map(|m| m.0).sum();
    let all = st.last.as_ref().map(|r| r.root.size).unwrap_or(0);
    ui.set_vz_selected_text(format!("{} SELECTED FOR PURGE", format::size(marked).to_uppercase()).into());
    ui.set_vz_safe_text(format!("{} SAFE", format::size(all.saturating_sub(marked)).to_uppercase()).into());
    ui.set_vz_has_selection(marked > 0);
}

/// Tooltip for the block under the pointer (x, y in logical pixels).
pub fn hover(ui: &AppWindow, st: &AppState, x: f32, y: f32) {
    let v = &st.viz;
    let s = v.scale.max(1.0);
    let text = if x < 0.0 {
        String::new()
    } else {
        match tmap::hit(&v.items, x * s, y * s) {
            None => String::new(),
            Some(i) => match v.items[i].kind {
                Kind::Free => format!("Free Space • {}", format::size(v.items[i].size)),
                Kind::Rest(_) => format!(
                    "{} small items • {} together\nDouble-click the folder around them to see each one",
                    format::count(v.items[i].n as u64),
                    format::size(v.items[i].size)
                ),
                _ => match item_sel(v, i).and_then(|sel| describe(st, &sel)) {
                    Some((path, size, files, _, _)) => {
                        let pct = size as f64 * 100.0 / drive_total(st) as f64;
                        let mut t = format!(
                            "{}\nSize: {} • {:.1}% of drive • {} {}",
                            path.display(),
                            format::size(size),
                            pct,
                            format::count(files),
                            if files == 1 { "file" } else { "files" }
                        );
                        if v.marked.contains_key(&path) {
                            t.push_str(" • ✓ Selected for purge");
                        }
                        t
                    }
                    None => String::new(),
                },
            },
        }
    };
    if ui.get_vz_tip() != text.as_str() {
        ui.set_vz_tip(text.into());
    }
    // Outline what is under the pointer, and light up its folder.
    let hit = if x < 0.0 { None } else { tmap::hit(&v.items, x * s, y * s) };
    match hit.filter(|&i| v.items[i].kind != Kind::Pass) {
        Some(i) => {
            let it = &v.items[i];
            ui.set_vz_hov_rect(Area { x: it.x / s, y: it.y / s, w: it.w / s, h: it.h / s });
            let p = it.parent;
            if p != u32::MAX {
                let pi = &v.items[p as usize];
                ui.set_vz_hov_parent(Area { x: pi.x / s, y: pi.y / s, w: pi.w / s, h: pi.h / s });
            } else {
                ui.set_vz_hov_parent(Area { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
            }
        }
        None => {
            ui.set_vz_hov_rect(Area { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
            ui.set_vz_hov_parent(Area { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
        }
    }
}

/// Rebuild the tree table: the scan root, and the folders inside every expanded folder.
pub fn show_tree(ui: &AppWindow, st: &mut AppState) {
    let Some(r) = st.last.as_ref() else { return };
    let total = drive_total(st) as f64;
    let mut rows = Vec::new();
    let mut paths = Vec::new();
    let root_name = if r.root_path == std::path::Path::new("/") {
        "Macintosh HD (Root)".to_string()
    } else {
        format!("{} (Root)", format::tilde(&r.root_path))
    };
    fn walk(
        n: &Node, name: &str, dirs: Vec<u32>, depth: i32, v: &Viz, base: &std::path::Path,
        total: f64, rows: &mut Vec<TreeRow>, paths: &mut Vec<Vec<u32>>,
    ) {
        let open = v.expanded.contains(&dirs);
        let biggest = match (n.children.first(), n.leaves.first()) {
            (Some(d), Some(f)) if f.size > d.size => f.name.to_string(),
            (Some(d), _) => d.name.to_string(),
            (None, Some(f)) => f.name.to_string(),
            _ => String::new(),
        };
        let mut path = base.to_path_buf();
        if depth > 0 {
            path.push(name);
        }
        rows.push(TreeRow {
            indent: depth,
            expandable: !n.children.is_empty(),
            expanded: open,
            name: name.into(),
            pct: format!("{:.1}%", n.size as f64 * 100.0 / total).into(),
            size: format::size(n.logical).into(),
            alloc: format::size(n.size).into(),
            files: format::count(n.files).into(),
            folders: format::count(n.dirs).into(),
            marked: v.marked.contains_key(&path),
            biggest: biggest.into(),
            // a selected file highlights the folder it lives in
            selected: v.selected.as_ref().map_or(false, |s| s.dirs == dirs),
        });
        paths.push(dirs.clone());
        if open {
            for (i, c) in n.children.iter().enumerate().take(400) {
                let mut d = dirs.clone();
                d.push(i as u32);
                walk(c, &c.name, d, depth + 1, v, &path, total, rows, paths);
            }
        }
    }
    let v = &st.viz;
    walk(&r.root, &root_name, Vec::new(), 0, v, &r.root_path, total, &mut rows, &mut paths);
    ui.set_vz_rows(ModelRc::new(VecModel::from(rows)));
    st.viz.rows = paths;
}

/// Header: total, status line and breadcrumb of the current view.
pub fn show_header(ui: &AppWindow, st: &AppState) {
    let Some(r) = st.last.as_ref() else { return };
    let mut crumbs = vec![if r.root_path == std::path::Path::new("/") { "Macintosh HD".to_string() } else { format::tilde(&r.root_path) }];
    let mut n = &r.root;
    for &i in &st.viz.view {
        if let Some(c) = n.children.get(i as usize) {
            crumbs.push(c.name.to_string());
            n = c;
        }
    }
    ui.set_vz_headline(format::size(n.size).into());
    ui.set_vz_status(
        format!("{} • {} files indexed • 100% Drive Mapped", crumbs[0], format::count(r.files)).into(),
    );
    ui.set_vz_breadcrumb(crumbs.join(" > ").into());
    ui.set_vz_can_up(!st.viz.view.is_empty());
}

/// Everything after a new scan: fresh state, tree with the root open, map.
pub fn refresh_after_scan(ui: &AppWindow, st: &mut AppState) {
    st.viz.view.clear();
    st.viz.selected = None;
    st.viz.marked.clear();
    st.viz.expanded.clear();
    st.viz.expanded.insert(Vec::new());
    show_header(ui, st);
    show_tree(ui, st);
    redraw(ui, st);
}

/// Select something, open the tree down to it and scroll it into view.
pub fn select(ui: &AppWindow, st: &mut AppState, sel: Sel) {
    for k in 0..=sel.dirs.len() {
        // open every ancestor; for a folder, not the folder itself
        if k < sel.dirs.len() || sel.leaf.is_some() {
            st.viz.expanded.insert(sel.dirs[..k].to_vec());
        }
    }
    st.viz.selected = Some(sel.clone());
    show_tree(ui, st);
    if let Some(row) = st.viz.rows.iter().position(|d| *d == sel.dirs) {
        let y = (row as f32 * ROW_H - 2.0 * ROW_H).max(0.0);
        ui.set_vz_tree_scroll(-y);
    }
    show_selection(ui, st);
}

pub fn click(ui: &AppWindow, st: &mut AppState, x: f32, y: f32) {
    let s = st.viz.scale.max(1.0);
    let Some(i) = tmap::hit(&st.viz.items, x * s, y * s) else { return };
    let it = &st.viz.items[i];
    let style = Style::at(s);
    // Clicking a folder's name strip (or a card header) opens that folder.
    let strip = match it.kind {
        Kind::Group | Kind::Pass => Some(style.header),
        Kind::Dir if style.has_strip(it.w, it.h) => Some(style.strip),
        _ => None,
    };
    if let Some(hh) = strip {
        if y * s < it.y + hh {
            if let Some(sel) = item_sel(&st.viz, i) {
                zoom_to(ui, st, sel.dirs);
                return;
            }
        }
    }
    if let Some(sel) = item_sel(&st.viz, i) {
        select(ui, st, sel);
    }
}

/// Double-click: open a folder in the map, or show a file in Finder.
pub fn double(ui: &AppWindow, st: &mut AppState, x: f32, y: f32) {
    let s = st.viz.scale.max(1.0);
    let Some(sel) = tmap::hit(&st.viz.items, x * s, y * s).and_then(|i| item_sel(&st.viz, i)) else { return };
    if sel.leaf.is_some() {
        if let Some((p, ..)) = describe(st, &sel) {
            crate::reveal(&p);
        }
    } else {
        zoom_to(ui, st, sel.dirs);
    }
}

pub fn zoom_to(ui: &AppWindow, st: &mut AppState, dirs: Vec<u32>) {
    let ok = st.last.as_ref().and_then(|r| node_at(&r.root, &dirs)).map_or(false, |n| !n.children.is_empty() || !n.leaves.is_empty());
    if ok {
        st.viz.view = dirs;
        show_header(ui, st);
        redraw(ui, st);
    }
}

pub fn up(ui: &AppWindow, st: &mut AppState) {
    if st.viz.view.pop().is_some() {
        show_header(ui, st);
        redraw(ui, st);
    }
}

pub fn row_open(ui: &AppWindow, st: &mut AppState, row: usize) {
    if let Some(d) = st.viz.rows.get(row).cloned() {
        if !st.viz.expanded.remove(&d) {
            st.viz.expanded.insert(d);
        }
        show_tree(ui, st);
    }
}

pub fn row_pick(ui: &AppWindow, st: &mut AppState, row: usize) {
    if let Some(d) = st.viz.rows.get(row).cloned() {
        st.viz.selected = Some(Sel { dirs: d, leaf: None });
        show_tree(ui, st);
        show_selection(ui, st);
    }
}

pub fn row_zoom(ui: &AppWindow, st: &mut AppState, row: usize) {
    if let Some(d) = st.viz.rows.get(row).cloned() {
        zoom_to(ui, st, d);
    }
}

/// Tick/untick something for purge.
pub fn toggle_mark(ui: &AppWindow, st: &mut AppState, sel: &Sel) {
    let Some((path, size, _, cat, _)) = describe(st, sel) else { return };
    if path == std::path::Path::new("/") || st.last.as_ref().map_or(false, |r| r.root_path == path) {
        return; // never offer the whole drive
    }
    if st.viz.marked.remove(&path).is_none() {
        st.viz.marked.insert(path, (size, cat));
    }
    show_tree(ui, st);
    show_selection(ui, st);
}

pub fn row_mark(ui: &AppWindow, st: &mut AppState, row: usize) {
    if let Some(d) = st.viz.rows.get(row).cloned() {
        toggle_mark(ui, st, &Sel { dirs: d, leaf: None });
    }
}

pub fn sel_mark(ui: &AppWindow, st: &mut AppState) {
    if let Some(sel) = st.viz.selected.clone() {
        toggle_mark(ui, st, &sel);
    }
}

pub fn sel_reveal(st: &AppState) {
    if let Some((p, ..)) = st.viz.selected.as_ref().and_then(|s| describe(st, s)) {
        crate::reveal(&p);
    }
}

/// What the purge bar removes on this tab.
pub fn marked_targets(st: &AppState) -> Vec<(PathBuf, u64, Category)> {
    st.viz.marked.iter().map(|(p, (s, c))| (p.clone(), *s, *c)).collect()
}

/// After a purge: the tree changed shape, so indices are stale. Start clean.
pub fn after_purge(ui: &AppWindow, st: &mut AppState) {
    let view_ok = st.last.as_ref().and_then(|r| node_at(&r.root, &st.viz.view)).is_some();
    if !view_ok {
        st.viz.view.clear();
    }
    st.viz.selected = None;
    st.viz.marked.retain(|p, _| p.exists());
    show_header(ui, st);
    show_tree(ui, st);
    redraw(ui, st);
}

/// Map area changed size.
pub fn resized(st: &mut AppState, w: f32, h: f32) -> bool {
    let changed = (st.viz.area.0 - w).abs() > 0.5 || (st.viz.area.1 - h).abs() > 0.5;
    st.viz.area = (w, h);
    changed
}
