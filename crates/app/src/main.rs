// Hide the console window on Windows release builds (harmless on macOS).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod state;

use maxsweep_core::{disk, format, scan, Category, Progress, ScanOptions, ScanResult};
use slint::{Color, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use state::AppState;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

slint::include_modules!();

const MAP_COLUMNS: usize = 84;
const MAP_ROWS: usize = 7;
const LIST_LIMIT: usize = 400;

fn rgb(c: Category) -> Color {
    let (r, g, b) = c.rgb();
    Color::from_rgb_u8(r, g, b)
}

fn scan_root() -> PathBuf {
    // MAXSWEEP_ROOT lets you test on a smaller folder, e.g. MAXSWEEP_ROOT=~/Downloads
    match std::env::var("MAXSWEEP_ROOT") {
        Ok(p) if !p.is_empty() => {
            let p = if let Some(rest) = p.strip_prefix("~/") {
                dirs_home().join(rest)
            } else {
                PathBuf::from(p)
            };
            p
        }
        _ => PathBuf::from("/"),
    }
}

fn dirs_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn volume_name() -> String {
    let root = scan_root();
    if root != std::path::Path::new("/") {
        return format::tilde(&root);
    }
    if cfg!(target_os = "macos") {
        "Macintosh HD".into()
    } else {
        "/".into()
    }
}

#[cfg(target_os = "macos")]
fn select_backend() {
    use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
    // Real traffic lights over our own dark title bar.
    let result = slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(|attrs| {
            attrs
                .with_titlebar_transparent(true)
                .with_fullsize_content_view(true)
                .with_title_hidden(true)
                .with_movable_by_window_background(true)
        })
        .select();
    if let Err(e) = result {
        eprintln!("MaxSweep: falling back to default backend: {e}");
    }
}

#[cfg(not(target_os = "macos"))]
fn select_backend() {}

fn main() -> Result<(), slint::PlatformError> {
    select_backend();
    let ui = AppWindow::new()?;
    if !cfg!(target_os = "macos") {
        ui.set_titlebar_inset(30.0);
    }

    let state = Rc::new(RefCell::new(AppState::default()));
    refresh_disk(&ui);
    ui.set_status(
        format!("Ready to scan {} • read-only until you confirm a sweep", volume_name()).into(),
    );
    set_map(&ui, None);

    let pending: Arc<Mutex<Option<ScanResult>>> = Arc::new(Mutex::new(None));
    let progress: Rc<RefCell<Option<Arc<Progress>>>> = Rc::new(RefCell::new(None));
    let toast_timer = Rc::new(Timer::default());

    // Start scan
    {
        let ui_weak = ui.as_weak();
        let pending = pending.clone();
        let progress = progress.clone();
        let state = state.clone();
        let poll = Rc::new(Timer::default());
        ui.on_start_scan(move || {
            let ui = ui_weak.unwrap();
            let p = Arc::new(Progress::default());
            *progress.borrow_mut() = Some(p.clone());
            ui.set_scanning(true);
            ui.set_badge("[ SCANNING ]".into());
            ui.set_items(ModelRc::default());
            state.borrow_mut().items.clear();
            update_selection(&ui, &state.borrow());

            let root = scan_root();
            let pending_t = pending.clone();
            let p_t = p.clone();
            std::thread::Builder::new()
                .name("maxsweep-scan".into())
                .spawn(move || {
                    let r = scan(&root, &ScanOptions::default(), &p_t);
                    *pending_t.lock().unwrap() = Some(r);
                })
                .expect("spawn scan thread");

            let ui_weak = ui.as_weak();
            let pending = pending.clone();
            let state = state.clone();
            let progress = progress.clone();
            let poll_weak = Rc::downgrade(&poll);
            poll.start(TimerMode::Repeated, Duration::from_millis(120), move || {
                let Some(ui) = ui_weak.upgrade() else { return };
                if let Some(p) = progress.borrow().as_ref() {
                    let files = p.files.load(Ordering::Relaxed);
                    let bytes = p.bytes.load(Ordering::Relaxed);
                    ui.set_headline(format::size(bytes).into());
                    ui.set_status(
                        format!(
                            "Scanning {} • {} files indexed",
                            volume_name(),
                            format::count(files)
                        )
                        .into(),
                    );
                }
                if let Some(result) = pending.lock().unwrap().take() {
                    // Scan finished: stop polling so progress text can't overwrite the result.
                    progress.borrow_mut().take();
                    if let Some(t) = poll_weak.upgrade() {
                        t.stop();
                    }
                    ui.set_scanning(false);
                    show_result(&ui, &mut state.borrow_mut(), result);
                    devshot::after_scan(&ui);
                }
            });
        });
    }

    // Cancel
    {
        let progress = progress.clone();
        ui.on_cancel_scan(move || {
            if let Some(p) = progress.borrow().as_ref() {
                p.cancel.store(true, Ordering::Relaxed);
            }
        });
    }

    // Sort
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_cycle_sort(move || {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            st.sort = st.sort.next();
            st.apply_sort();
            ui.set_sort_label(st.sort.label().into());
            ui.set_items(build_rows(&st));
        });
    }

    // Toggle selection
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_toggle_item(move |i| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            if let Some(it) = st.items.get_mut(i as usize) {
                it.selected = !it.selected;
            }
            // Update just that row
            if let Some(model) = ui.get_items().as_any().downcast_ref::<VecModel<ItemRow>>() {
                if let Some(mut row) = model.row_data(i as usize) {
                    row.selected = st.items[i as usize].selected;
                    model.set_row_data(i as usize, row);
                }
            }
            update_selection(&ui, &st);
        });
    }

    // Reveal in Finder (double-click a name)
    {
        let state = state.clone();
        ui.on_reveal_item(move |i| {
            if let Some(it) = state.borrow().items.get(i as usize) {
                reveal(&it.item.path);
            }
        });
    }

    // Sweep: deletion arrives in step 3. Read-only for now.
    {
        let ui_weak = ui.as_weak();
        let toast_timer = toast_timer.clone();
        ui.on_sweep(move || {
            let ui = ui_weak.unwrap();
            ui.set_toast("Sweeping arrives in step 3. Nothing was deleted.".into());
            let ui_weak = ui.as_weak();
            toast_timer.start(TimerMode::SingleShot, Duration::from_millis(2800), move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_toast(SharedString::new());
                }
            });
        });
    }

    // Visualizer: open a folder tile, go up, reveal in Finder
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_viz_open(move |i| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            if let Some(Some(child)) = st.viz_targets.get(i as usize).copied() {
                st.viz_path.push(child);
                show_viz(&ui, &mut st);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_viz_up(move || {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            if st.viz_path.pop().is_some() {
                show_viz(&ui, &mut st);
            }
        });
    }
    {
        let state = state.clone();
        ui.on_viz_reveal(move || {
            if let Some((_, path)) = state.borrow().viz_node() {
                reveal(&path);
            }
        });
    }

    devshot::maybe_autoscan(&ui);
    ui.run()
}

/// Developer helpers for checking the layout without touching the mouse:
///   MAXSWEEP_AUTOSCAN=1          start a scan as soon as the window opens
///   MAXSWEEP_SNAPSHOT=out.png    save a picture of the window after the scan, then quit
mod devshot {
    use super::AppWindow;
    use slint::{ComponentHandle, Timer};
    use std::time::Duration;

    pub fn maybe_autoscan(ui: &AppWindow) {
        if std::env::var_os("MAXSWEEP_AUTOSCAN").is_none() {
            return;
        }
        let ui_weak = ui.as_weak();
        Timer::single_shot(Duration::from_millis(400), move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.invoke_start_scan();
            }
        });
    }

    pub fn after_scan(ui: &AppWindow) {
        let Some(out) = std::env::var_os("MAXSWEEP_SNAPSHOT") else { return };
        // MAXSWEEP_TAB=1 photographs the Visualizer instead of the Scan tab.
        if let Some(tab) = std::env::var("MAXSWEEP_TAB").ok().and_then(|t| t.parse().ok()) {
            ui.set_active_tab(tab);
        }
        let ui_weak = ui.as_weak();
        // Give the renderer a moment to paint the results first.
        Timer::single_shot(Duration::from_millis(700), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            match ui.window().take_snapshot() {
                Ok(buf) => {
                    let out = std::path::PathBuf::from(&out);
                    let bmp = out.with_extension("bmp");
                    if let Err(e) = write_bmp(&bmp, buf.width(), buf.height(), buf.as_bytes()) {
                        eprintln!("MaxSweep: snapshot failed: {e}");
                    } else {
                        let _ = std::process::Command::new("sips")
                            .args(["-s", "format", "png"])
                            .arg(&bmp)
                            .arg("--out")
                            .arg(&out)
                            .output();
                        let _ = std::fs::remove_file(&bmp);
                        eprintln!("MaxSweep: snapshot saved to {}", out.display());
                    }
                }
                Err(e) => eprintln!("MaxSweep: take_snapshot not supported: {e}"),
            }
            let _ = slint::quit_event_loop();
        });
    }

    /// Minimal 32-bit BMP writer (top-down, BGRA) so we need no image crate.
    fn write_bmp(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
        let data_len = w * h * 4;
        let mut f = Vec::with_capacity(54 + data_len as usize);
        f.extend_from_slice(b"BM");
        f.extend_from_slice(&(54 + data_len).to_le_bytes());
        f.extend_from_slice(&0u32.to_le_bytes());
        f.extend_from_slice(&54u32.to_le_bytes());
        f.extend_from_slice(&40u32.to_le_bytes());
        f.extend_from_slice(&(w as i32).to_le_bytes());
        f.extend_from_slice(&(-(h as i32)).to_le_bytes()); // negative = top-down
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&32u16.to_le_bytes());
        f.extend_from_slice(&[0u8; 24]); // no compression, default sizes/palette
        for px in rgba.chunks_exact(4) {
            f.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
        std::fs::write(path, f)
    }
}

fn reveal(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}

fn refresh_disk(ui: &AppWindow) -> Option<(u64, u64)> {
    let space = disk::disk_space(std::path::Path::new("/"));
    if let Some((total, avail)) = space {
        ui.set_free_text(format!("{} free", format::size(avail)).into());
        ui.set_used_fraction(if total > 0 { (total - avail) as f32 / total as f32 } else { 0.0 });
    }
    space
}

fn show_result(ui: &AppWindow, st: &mut AppState, r: ScanResult) {
    refresh_disk(ui);
    let scanned: u64 = r.categories.iter().sum();
    ui.set_scanned(true);
    ui.set_headline(format::size(scanned).into());
    ui.set_badge(if r.cancelled { "[ SCAN CANCELLED ]" } else { "[ CLUTTER FOUND ]" }.into());
    let pct = if r.cancelled { "PARTIAL SCAN" } else { "100% SCAN COMPLETE" };
    let mut status = format!(
        "{} • {} files • {} — REVIEW REQUIRED",
        volume_name(),
        format::count(r.files),
        pct
    );
    if r.errors > 0 && cfg!(target_os = "macos") {
        status.push_str(&format!(
            " • {} folders need Full Disk Access",
            format::count(r.errors)
        ));
    }
    ui.set_status(status.into());
    set_map(ui, Some(&r));
    st.load(r, LIST_LIMIT);
    show_viz(ui, st);
    ui.set_sort_label(st.sort.label().into());
    ui.set_items(build_rows(st));
    update_selection(ui, st);
}

fn build_rows(st: &AppState) -> ModelRc<ItemRow> {
    let max = st.items.iter().map(|i| i.item.size).max().unwrap_or(1).max(1);
    let rows: Vec<ItemRow> = st
        .items
        .iter()
        .map(|e| {
            let it = &e.item;
            let folder = it.path.parent().map(format::tilde).unwrap_or_default();
            ItemRow {
                name: it.name.clone().into(),
                kind: it.kind.into(),
                folder: folder.into(),
                age: format::age(it.modified).into(),
                size: format::size(it.size).into(),
                fraction: it.size as f32 / max as f32,
                selected: e.selected,
                icon: icon_for(it.kind, it.category).into(),
            }
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

fn icon_for(kind: &str, cat: Category) -> &'static str {
    match kind {
        "Library" => "library",
        "Project" => "film",
        "Video" => "clapper",
        "AI Model" => "brain",
        "Archive" => "archive",
        "Disk Image" | "Virtual Machine" => "disk",
        "App" => "app",
        "Image" => "image",
        _ => match cat {
            Category::Video => "clapper",
            Category::Images => "image",
            Category::AiModels => "brain",
            _ => "file",
        },
    }
}

fn update_selection(ui: &AppWindow, st: &AppState) {
    let (sel, safe) = st.totals();
    ui.set_selected_text(format!("{} SELECTED FOR PURGE", format::size(sel).to_uppercase()).into());
    ui.set_safe_text(format!("{} SAFE", format::size(safe).to_uppercase()).into());
    ui.set_has_selection(sel > 0);
}

/// Block map + legend. Each cell is one slice of the whole disk.
fn set_map(ui: &AppWindow, r: Option<&ScanResult>) {
    let n = MAP_COLUMNS * MAP_ROWS;
    let (total, avail) = disk::disk_space(std::path::Path::new("/")).unwrap_or((1, 0));
    let total = total.max(1);
    let used = total.saturating_sub(avail);
    let mut cells: Vec<Cell> = Vec::with_capacity(n);
    let mut top: Vec<LegendEntry> = Vec::new();
    let mut bottom: Vec<LegendEntry> = Vec::new();

    let to_cells = |bytes: u64| ((bytes as f64 / total as f64) * n as f64).round() as usize;
    let mut scanned = 0u64;
    if let Some(r) = r {
        for c in Category::ALL {
            let b = r.categories[c.index()];
            if b == 0 {
                continue;
            }
            scanned += b;
            let k = to_cells(b).min(n - cells.len());
            cells.extend(std::iter::repeat_n(Cell { color: rgb(c), kind: 0 }, k));
            let entry = LegendEntry {
                label: c.label().into(),
                value: format::size(b).into(),
                color: rgb(c),
                outline: false,
            };
            if top.len() < 7 { top.push(entry) } else { bottom.push(entry) }
        }
    }
    let used_cells = to_cells(used).min(n);
    while cells.len() < used_cells {
        cells.push(Cell { color: Color::from_rgb_u8(0x26, 0x26, 0x2c), kind: 1 });
    }
    while cells.len() < n {
        cells.push(Cell { color: Color::from_argb_u8(0, 0, 0, 0), kind: 2 });
    }
    let unscanned = used.saturating_sub(scanned);
    bottom.push(LegendEntry {
        label: if r.is_some() { "System & Purgeable" } else { "Used" }.into(),
        value: format::size(if r.is_some() { unscanned } else { used }).into(),
        color: Color::from_rgb_u8(0x3a, 0x3a, 0x42),
        outline: false,
    });
    bottom.push(LegendEntry {
        label: "Free Space".into(),
        value: format::size(avail).into(),
        color: Color::from_argb_u8(0, 0, 0, 0),
        outline: true,
    });
    ui.set_cells(ModelRc::new(VecModel::from(cells)));
    ui.set_legend_top(ModelRc::new(VecModel::from(top)));
    ui.set_legend_bottom(ModelRc::new(VecModel::from(bottom)));
}


// ---------------------------------------------------------------- Visualizer

const VIZ_MAX_TILES: usize = 40;

const VIZ_PALETTE: [(u8, u8, u8); 8] = [
    (0x3e, 0xc6, 0xe0), // cyan
    (0xf2, 0xc9, 0x4c), // yellow
    (0xff, 0x3f, 0xd8), // magenta
    (0x5e, 0xd3, 0x9a), // green
    (0xff, 0x8a, 0x4c), // orange
    (0x9b, 0x7b, 0xff), // violet
    (0x5b, 0x8c, 0xff), // blue
    (0xff, 0x5a, 0x6e), // red
];

/// Fill the Visualizer tab with the folder at `st.viz_path`.
fn show_viz(ui: &AppWindow, st: &mut AppState) {
    let Some((node, path)) = st.viz_node() else { return };
    let grey = Color::from_rgb_u8(0x8a, 0x8a, 0x95);

    // Biggest sub-folders get their own tile; the rest are grouped.
    let mut entries: Vec<(String, u64, Color, Option<usize>)> = Vec::new();
    for (i, c) in node.children.iter().take(VIZ_MAX_TILES).enumerate() {
        if c.size == 0 {
            continue;
        }
        let (r, g, b) = VIZ_PALETTE[i % VIZ_PALETTE.len()];
        // Folders with sub-folders can be opened; leaves are shown but not entered.
        let open = if c.children.is_empty() { None } else { Some(i) };
        entries.push((c.name.to_string(), c.size, Color::from_rgb_u8(r, g, b), open));
    }
    let rest: u64 = node.children.iter().skip(VIZ_MAX_TILES).map(|c| c.size).sum();
    if rest > 0 {
        let n = node.children.len() - VIZ_MAX_TILES;
        entries.push((format!("{n} smaller folders"), rest, grey, None));
    }
    let in_dirs: u64 = node.children.iter().map(|c| c.size).sum();
    let loose = node.size.saturating_sub(in_dirs);
    if loose > 0 {
        entries.push(("Files in this folder".into(), loose, grey, None));
    }
    entries.sort_by(|a, b| b.1.cmp(&a.1));

    let sizes: Vec<u64> = entries.iter().map(|e| e.1).collect();
    let rects = maxsweep_core::treemap::squarify(&sizes, 1.0, 1.0);
    let total = node.size.max(1) as f32;

    let tiles: Vec<Tile> = entries
        .iter()
        .zip(&rects)
        .map(|(e, r)| Tile {
            x: r.x as f32,
            y: r.y as f32,
            w: r.w as f32,
            h: r.h as f32,
            name: e.0.clone().into(),
            size: format::size(e.1).into(),
            color: e.2,
            can_open: e.3.is_some(),
        })
        .collect();
    let dirs: Vec<DirRow> = entries
        .iter()
        .map(|e| DirRow {
            name: e.0.clone().into(),
            size: format::size(e.1).into(),
            percent: e.1 as f32 / total,
            color: e.2,
            can_open: e.3.is_some(),
        })
        .collect();

    let name = if st.viz_path.is_empty() { volume_name() } else { node.name.to_string() };
    ui.set_viz_name(name.into());
    ui.set_viz_size(format!("[ {} ]", format::size(node.size)).into());
    ui.set_viz_path(format::tilde(&path).into());
    ui.set_viz_can_up(!st.viz_path.is_empty());
    ui.set_viz_tiles(ModelRc::new(VecModel::from(tiles)));
    ui.set_viz_dirs(ModelRc::new(VecModel::from(dirs)));
    st.viz_targets = entries.iter().map(|e| e.3).collect();
}
