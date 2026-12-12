// Hide the console window on Windows release builds (harmless on macOS).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod state;
mod viz;

use maxsweep_core::dupes::{find_duplicates, DupGroup, DupProgress};
use maxsweep_core::junk::JunkGroup;
use maxsweep_core::purge::{purge, Mode, Report, Target};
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

/// Something ticked by hand: path, size, category, last change seen by the scan.
pub type Picked = (PathBuf, u64, Category, Option<std::time::SystemTime>);

/// What the scan thread hands back: the result, or why it crashed.
type ScanOutcome = Result<(ScanResult, Vec<DupGroup>), String>;
/// Shows a short message at the top of the window.
type Toast = dyn Fn(&AppWindow, String);

/// Lock a mutex even if a worker thread panicked while holding it.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Live counters of a running analysis: the scan, then the duplicate search.
#[derive(Default)]
struct Live {
    scan: Progress,
    dupes: DupProgress,
}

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
    set_map(&ui, None, MapStage::Idle);
    play_reveal(&ui);
    // Full Disk Access banner: shown only while access really is missing, re-checked
    // every few seconds (granting it in Settings makes it go away without a restart).
    let fda_poll = Rc::new(Timer::default());
    {
        let show = || !has_full_disk_access() && !fda_banner_dismissed_file().exists();
        ui.set_needs_fda(show());
        let ui_weak = ui.as_weak();
        fda_poll.start(TimerMode::Repeated, Duration::from_secs(3), move || {
            if let Some(ui) = ui_weak.upgrade() {
                if ui.get_needs_fda() && !show() {
                    ui.set_needs_fda(false);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_dismiss_fda(move || {
            let f = fda_banner_dismissed_file();
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&f, b"1");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_needs_fda(false);
            }
        });
    }
    ui.on_open_fda(|| {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
            .spawn();
    });

    // Ok(result) when a scan finishes, Err(message) if it crashed.
    let pending: Arc<Mutex<Option<ScanOutcome>>> = Arc::new(Mutex::new(None));
    let progress: Rc<RefCell<Option<Arc<Live>>>> = Rc::new(RefCell::new(None));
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
            let p = Arc::new(Live::default());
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
                    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let mut r = scan(&root, &ScanOptions::default(), &p_t.scan);
                        // Second pass over the whole result: identical files anywhere on disk.
                        let candidates = std::mem::take(&mut r.dup_candidates);
                        let dups = if r.cancelled { Vec::new() } else { find_duplicates(candidates, &p_t.dupes) };
                        (r, dups)
                    }));
                    let out = run.map_err(|e| {
                        e.downcast_ref::<&str>().map(|s| s.to_string())
                            .or_else(|| e.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "unknown error".into())
                    });
                    *lock(&pending_t) = Some(out);
                })
                .expect("spawn scan thread");

            let ui_weak = ui.as_weak();
            let pending = pending.clone();
            let state = state.clone();
            let progress = progress.clone();
            let poll_weak = Rc::downgrade(&poll);
            let tick = std::cell::Cell::new(0u32);
            poll.start(TimerMode::Repeated, Duration::from_millis(120), move || {
                let Some(ui) = ui_weak.upgrade() else { return };
                if let Some(p) = progress.borrow().as_ref() {
                    let to_hash = p.dupes.to_hash.load(Ordering::Relaxed);
                    if to_hash > 0 {
                        let done = p.dupes.hashed.load(Ordering::Relaxed);
                        ui.set_status(
                            format!(
                                "Finding duplicates • {} / {} files compared",
                                format::count(done),
                                format::count(to_hash)
                            )
                            .into(),
                        );
                    } else {
                        // Paint the map with what has been counted so far (~3 times a second).
                        tick.set(tick.get() + 1);
                        if tick.get().is_multiple_of(3) {
                            let cats: [u64; Category::ALL.len()] =
                                std::array::from_fn(|i| p.scan.cats[i].load(Ordering::Relaxed));
                            set_map(&ui, Some(&cats), MapStage::Scanning);
                        }
                        let files = p.scan.files.load(Ordering::Relaxed);
                        let bytes = p.scan.bytes.load(Ordering::Relaxed);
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
                }
                let finished = lock(&pending).take();
                if let Some(outcome) = finished {
                    // Scan finished: stop polling so progress text can't overwrite the result.
                    progress.borrow_mut().take();
                    if let Some(t) = poll_weak.upgrade() {
                        t.stop();
                    }
                    ui.set_scanning(false);
                    match outcome {
                        Ok((result, dups)) => {
                            show_result(&ui, &mut state.borrow_mut(), result, &dups);
                            devshot::after_scan(&ui);
                        }
                        Err(e) => {
                            ui.set_badge("[ SCAN FAILED ]".into());
                            ui.set_status(format!("The scan stopped with an error: {e}. Nothing was changed. Try RESCAN.").into());
                        }
                    }
                }
            });
        });
    }

    // Cancel
    {
        let progress = progress.clone();
        ui.on_cancel_scan(move || {
            if let Some(p) = progress.borrow().as_ref() {
                p.scan.cancel.store(true, Ordering::Relaxed);
                p.dupes.cancel.store(true, Ordering::Relaxed);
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

    // Removing things: build the list, ask, then run it in the background.
    let toast: Rc<Toast> = {
        let toast_timer = toast_timer.clone();
        Rc::new(move |ui: &AppWindow, msg: String| {
            ui.set_toast(msg.into());
            let ui_weak = ui.as_weak();
            toast_timer.start(TimerMode::SingleShot, Duration::from_millis(4200), move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_toast(SharedString::new());
                }
            });
        })
    };
    {
        // Purge bar on the Scan and Large Files tabs: always to the Trash.
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let toast = toast.clone();
        ui.on_sweep(move || {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            let mut notes = Vec::new();
            let mut picked: Vec<Picked> = if ui.get_active_tab() == 1 {
                viz::marked_targets(&st)
            } else if ui.get_active_tab() == 2 {
                st.large.iter().filter(|e| e.selected).map(|e| (e.path.clone(), e.size, e.category, e.modified)).collect()
            } else {
                st.items.iter().filter(|e| e.selected).map(|e| (e.item.path.clone(), e.item.size, e.item.category, e.item.modified)).collect()
            };
            if ui.get_active_tab() == 2 {
                // Never remove every copy of a duplicate: if the original and all its
                // spare copies are ticked, the original stays.
                let originals: Vec<PathBuf> = st.large.iter().filter_map(|e| e.original.clone()).collect();
                let all_spares_ticked = |o: &PathBuf| {
                    st.large.iter().filter(|e| e.original.as_ref() == Some(o)).all(|e| e.selected)
                };
                let before = picked.len();
                picked.retain(|p| !(originals.contains(&p.0) && all_spares_ticked(&p.0)));
                if picked.len() < before {
                    notes.push(format!("✓ Kept the original of {} duplicate group(s): every copy was ticked.", before - picked.len()));
                }
            }
            let targets = picked.iter().map(|(p, size, _, m)| Target::picked(p.clone(), *size, *m)).collect();
            let cats = picked.iter().map(|x| x.2).collect();
            ask(&ui, &mut st, targets, cats, Mode::Trash, notes, &*toast);
        });
    }
    {
        // EXECUTE PURGE on the Sweep tab: Trash or delete for good, as chosen.
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let toast = toast.clone();
        ui.on_sw_execute(move || {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            let mode = if ui.get_sw_mode() == 1 { Mode::Permanent } else { Mode::Trash };
            let mut targets = Vec::new();
            let mut cats = Vec::new();
            for (e, _) in st.junk.iter().filter(|e| e.1) {
                // Cache folders are emptied; node_modules folders go as a whole.
                let whole = e.path.ends_with("node_modules");
                // Every other listed folder inside this one is handled on its own
                // (or was unticked), so emptying this one must not touch it.
                let keep = st
                    .junk
                    .iter()
                    .map(|(o, _)| o.path.clone())
                    .filter(|p| p != &e.path && p.starts_with(&e.path))
                    .collect();
                targets.push(Target::junk(e.path.clone(), !whole, e.size, keep));
                cats.push(if whole || e.group == JunkGroup::PackageManagers || e.group == JunkGroup::Developer {
                    Category::Development
                } else {
                    Category::AppData
                });
            }
            ask(&ui, &mut st, targets, cats, mode, Vec::new(), &*toast);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_confirm_no(move || {
            ui_weak.unwrap().set_confirm_open(false);
            let mut st = state.borrow_mut();
            st.pending = None;
            st.settings_offer = false;
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let toast = toast.clone();
        let poll = Rc::new(Timer::default());
        ui.on_confirm_yes(move || {
            let ui = ui_weak.unwrap();
            ui.set_confirm_open(false);
            if std::mem::take(&mut state.borrow_mut().settings_offer) {
                let _ = std::process::Command::new("open")
                    .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AppBundles")
                    .spawn();
                return;
            }
            let Some(job) = state.borrow_mut().pending.take() else { return };
            let n = job.targets.len();
            toast(
                &ui,
                match job.mode {
                    Mode::Trash => format!("Moving {n} items to the Trash…"),
                    Mode::Permanent => format!("Deleting {n} items…"),
                },
            );
            let done: Arc<Mutex<Option<Report>>> = Arc::new(Mutex::new(None));
            let done_t = done.clone();
            let targets = job.targets.clone();
            let mode = job.mode;
            std::thread::spawn(move || {
                let r = purge(&targets, mode, &dirs_home());
                *lock(&done_t) = Some(r);
            });
            let ui_weak = ui.as_weak();
            let state = state.clone();
            let toast = toast.clone();
            let poll_weak = Rc::downgrade(&poll);
            poll.start(TimerMode::Repeated, Duration::from_millis(100), move || {
                let Some(report) = lock(&done).take() else { return };
                if let Some(t) = poll_weak.upgrade() {
                    t.stop();
                }
                let Some(ui) = ui_weak.upgrade() else { return };
                finish_purge(&ui, &mut state.borrow_mut(), &job, &report, &*toast);
            });
        });
    }

    // RESTORE LAST SWEEP: move the last Trash sweep back where it was.
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let toast = toast.clone();
        ui.on_sw_restore(move || {
            let ui = ui_weak.unwrap();
            let items = std::mem::take(&mut state.borrow_mut().last_sweep);
            let (ok, missing) = maxsweep_core::purge::restore_from_trash(&items, &dirs_home());
            ui.set_sw_can_restore(false);
            let msg = if missing == 0 {
                format!("Put back {ok} items. Run RESCAN to update the lists.")
            } else {
                format!("Put back {ok} items; {missing} not found in the Trash (open it in Finder to put them back).")
            };
            toast(&ui, msg);
        });
    }

    // Visualizer: tree table + WizTree-style map
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let debounce = Rc::new(Timer::default());
        ui.on_vz_map_resized(move |w, h| {
            if !viz::resized(&mut state.borrow_mut(), w, h) {
                return;
            }
            let ui_weak = ui_weak.clone();
            let state = state.clone();
            debounce.start(TimerMode::SingleShot, Duration::from_millis(90), move || {
                if let Some(ui) = ui_weak.upgrade() {
                    viz::redraw(&ui, &mut state.borrow_mut());
                }
            });
        });
    }
    macro_rules! viz_handler {
        ($setter:ident, |$ui:ident, $st:ident $(, $arg:ident)*| $body:expr) => {{
            let ui_weak = ui.as_weak();
            let state = state.clone();
            ui.$setter(move |$($arg),*| {
                let $ui = ui_weak.unwrap();
                let $st = &mut *state.borrow_mut();
                $body;
            });
        }};
    }
    viz_handler!(on_vz_map_hover, |ui, st, x, y| viz::hover(&ui, st, x, y));
    viz_handler!(on_vz_map_click, |ui, st, x, y| viz::click(&ui, st, x, y));
    viz_handler!(on_vz_map_double, |ui, st, x, y| viz::double(&ui, st, x, y));
    viz_handler!(on_vz_up, |ui, st| viz::up(&ui, st));
    viz_handler!(on_vz_row_open, |ui, st, i| viz::row_open(&ui, st, i as usize));
    viz_handler!(on_vz_row_pick, |ui, st, i| viz::row_pick(&ui, st, i as usize));
    viz_handler!(on_vz_row_zoom, |ui, st, i| viz::row_zoom(&ui, st, i as usize));
    viz_handler!(on_vz_row_mark, |ui, st, i| viz::row_mark(&ui, st, i as usize));
    viz_handler!(on_vz_sel_mark, |ui, st| viz::sel_mark(&ui, st));
    viz_handler!(on_vz_sel_reveal, |_ui, st| viz::sel_reveal(st));
    viz_handler!(on_vz_sel_zoom, |ui, st| {
        if let Some(sel) = st.viz.selected.clone() {
            viz::zoom_to(&ui, st, sel.dirs);
        }
    });

    // Large Files: filter chips, select rows, reveal in Finder
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_lf_pick(move |f| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            st.lf_filter = f as usize;
            show_large(&ui, &mut st);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_lf_toggle(move |row| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            let Some(&i) = st.lf_view.get(row as usize) else { return };
            st.large[i].selected = !st.large[i].selected;
            let fresh = large_row(&st.large[i]);
            if let Some(model) = ui.get_lf_rows().as_any().downcast_ref::<VecModel<LargeRow>>() {
                model.set_row_data(row as usize, fresh);
            }
            update_lf_selection(&ui, &st);
        });
    }
    {
        let state = state.clone();
        ui.on_lf_reveal(move |row| {
            let st = state.borrow();
            if let Some(&i) = st.lf_view.get(row as usize) {
                reveal(&st.large[i].path);
            }
        });
    }

    // Sweep: tick groups/folders, reveal in Finder
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_sw_toggle(move |row| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            st.toggle_sweep(row as usize);
            show_sweep(&ui, &mut st);
        });
    }
    {
        let state = state.clone();
        ui.on_sw_reveal(move |row| {
            let st = state.borrow();
            if let Some(state::SweepTarget::Entry(i)) = st.sw_rows.get(row as usize).copied() {
                reveal(&st.junk[i].0.path);
            }
        });
    }

    // Apps tab: load installed apps in the background right away.
    let _apps_poll = {
        type Loaded = (Vec<maxsweep_core::apps::AppInfo>, Vec<maxsweep_core::apps::Leftover>, Vec<Option<PathBuf>>);
        let done: Arc<Mutex<Option<Loaded>>> = Arc::new(Mutex::new(None));
        let done_t = done.clone();
        std::thread::spawn(move || {
            let home = dirs_home();
            let apps = maxsweep_core::apps::list_apps(None, &home);
            let orphans = maxsweep_core::apps::find_orphans(&apps, None, &home);
            let icons = apps.iter().map(icon_png).collect();
            *lock(&done_t) = Some((apps, orphans, icons));
        });
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let poll = Rc::new(Timer::default());
        let poll_weak = Rc::downgrade(&poll);
        poll.start(TimerMode::Repeated, Duration::from_millis(150), move || {
            let Some((apps, orphans, icons)) = lock(&done).take() else { return };
            if let Some(t) = poll_weak.upgrade() {
                t.stop();
            }
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut st = state.borrow_mut();
            st.apps = apps
                .into_iter()
                .zip(icons)
                .map(|(a, icon)| {
                    let mut e = state::AppEntry::new(a);
                    e.icon_png = icon;
                    e
                })
                .collect();
            st.orphans = orphans.into_iter().map(|o| (o, false)).collect();
            show_apps(&ui, &mut st);
            ui.set_ap_loading(false);
        });
        poll // kept alive until the window closes
    };
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_ap_pick(move |f| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            st.ap_filter = f as usize;
            st.ap_inspected = 0;
            show_apps(&ui, &mut st);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_ap_inspect(move |row| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            st.ap_inspected = row as usize;
            show_apps(&ui, &mut st);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_ap_toggle(move |row| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            let Some(&i) = st.ap_view.get(row as usize) else { return };
            if st.ap_filter == state::AP_ORPHANS {
                st.orphans[i].1 = !st.orphans[i].1;
            } else {
                st.apps[i].selected = !st.apps[i].selected;
            }
            st.ap_inspected = row as usize;
            show_apps(&ui, &mut st);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_ap_toggle_file(move |f| {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            let row = st.ap_inspected;
            let Some(&i) = st.ap_view.get(row) else { return };
            if st.ap_filter == state::AP_ORPHANS {
                st.orphans[i].1 = !st.orphans[i].1;
            } else if let Some(on) = st.apps[i].files_on.get_mut(f as usize) {
                *on = !*on;
            }
            show_apps(&ui, &mut st);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let toast = toast.clone();
        ui.on_ap_uninstall(move || {
            let ui = ui_weak.unwrap();
            let mut st = state.borrow_mut();
            // An app that is running is never uninstalled: quit it first.
            let running = running_apps(st.apps.iter().filter(|a| a.selected).map(|a| a.info.path.clone()));
            let mut notes = Vec::new();
            if !running.is_empty() {
                let names: Vec<String> = running.iter().filter_map(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned()).collect();
                notes.push(format!("⚠ Left out because they are open: {}. Quit them and try again.", names.join(", ")));
            }
            let mut targets = Vec::new();
            for a in st.apps.iter().filter(|a| a.selected && !running.contains(&a.info.path)) {
                for (f, on) in a.files().into_iter().zip(&a.files_on) {
                    if *on {
                        targets.push(Target::picked(f.0, f.1, None));
                    }
                }
            }
            for (o, _) in st.orphans.iter().filter(|o| o.1) {
                targets.push(Target::picked(o.path.clone(), o.size, None));
            }
            if st.orphans.iter().any(|o| o.1) {
                notes.push("Orphaned data may belong to a helper or an app installed elsewhere.".into());
            }
            let cats = vec![Category::Apps; targets.len()];
            ask(&ui, &mut st, targets, cats, Mode::Trash, notes, &*toast);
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
        // MAXSWEEP_SNAPSHOT_MID=out.png also photographs the map 6 s into the scan.
        if let Some(mid) = std::env::var_os("MAXSWEEP_SNAPSHOT_MID") {
            let ui_weak = ui.as_weak();
            Timer::single_shot(Duration::from_millis(6400), move || {
                if let Some(ui) = ui_weak.upgrade() {
                    save(&ui, std::path::Path::new(&mid));
                }
            });
        }
    }

    pub fn after_scan(ui: &AppWindow) {
        // MAXSWEEP_TAB=1 jumps to the Visualizer once the scan is done.
        if let Some(tab) = std::env::var("MAXSWEEP_TAB").ok().and_then(|t| t.parse().ok()) {
            ui.set_active_tab(tab);
        }
        // MAXSWEEP_DEMO_CLICK=x,y simulates a click on the Visualizer map (selection only).
        if let Ok(pt) = std::env::var("MAXSWEEP_DEMO_CLICK") {
            let v: Vec<f32> = pt.split(',').filter_map(|n| n.trim().parse().ok()).collect();
            if v.len() == 2 {
                // after the map has been laid out (it redraws ~90 ms after the tab opens)
                let ui_weak = ui.as_weak();
                Timer::single_shot(Duration::from_millis(500), move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.invoke_vz_map_click(v[0], v[1]);
                    }
                });
            }
        }
        // MAXSWEEP_DEMO_CONFIRM=1 opens the "delete for good" dialog (never answers it).
        if std::env::var_os("MAXSWEEP_DEMO_CONFIRM").is_some() {
            ui.set_sw_mode(1);
            ui.invoke_sw_execute();
        }
        let Some(out) = std::env::var_os("MAXSWEEP_SNAPSHOT") else { return };
        let ui_weak = ui.as_weak();
        // Give the renderer a moment to paint the results first.
        Timer::single_shot(Duration::from_millis(1800), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            save(&ui, std::path::Path::new(&out));
            let _ = slint::quit_event_loop();
        });
    }

    /// Save a PNG picture of the window.
    fn save(ui: &AppWindow, out: &std::path::Path) {
            match ui.window().take_snapshot() {
                Ok(buf) => {
                    let out = out.to_path_buf();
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
        for px in rgba.as_chunks::<4>().0 {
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

fn show_result(ui: &AppWindow, st: &mut AppState, r: ScanResult, dups: &[DupGroup]) {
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
    set_map(ui, Some(&r.categories), MapStage::Done);
    st.load_large(&r.items, dups);
    st.load_junk(maxsweep_core::junk::find_junk(&r, &dirs_home()));
    st.load(r, LIST_LIMIT);
    viz::refresh_after_scan(ui, st);
    show_large(ui, st);
    show_sweep(ui, st);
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

/// macOS only lets apps with Full Disk Access open the privacy database.
/// Real check: try to read places macOS only opens with Full Disk Access.
/// Any one that works means access is granted.
fn has_full_disk_access() -> bool {
    if !cfg!(target_os = "macos") {
        return true;
    }
    let home = dirs_home();
    std::fs::File::open(home.join("Library/Application Support/com.apple.TCC/TCC.db")).is_ok()
        || std::fs::read_dir(home.join("Library/Safari")).is_ok()
        || std::fs::read_dir(home.join("Library/Mail")).is_ok()
}

/// The user chose "don't show again" for the Full Disk Access banner.
fn fda_banner_dismissed_file() -> PathBuf {
    dirs_home().join("Library/Application Support/MaxSweep/hide-full-disk-access-banner")
}

/// Hide the squares, then let them sweep in from the left.
fn play_reveal(ui: &AppWindow) {
    ui.set_map_reveal(false);
    let ui_weak = ui.as_weak();
    Timer::single_shot(Duration::from_millis(80), move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_map_reveal(true);
        }
    });
}

/// Block map + legend. Each cell is one slice of the whole disk.
/// How the map was reached: before any scan, while scanning, or finished.
#[derive(Clone, Copy, PartialEq)]
enum MapStage {
    Idle,
    Scanning,
    Done,
}

/// Block map + legend. Each square is one slice of the whole disk, filled
/// column by column from the left: categories, then unscanned space, then free.
fn set_map(ui: &AppWindow, cats: Option<&[u64; Category::ALL.len()]>, stage: MapStage) {
    let n = MAP_COLUMNS * MAP_ROWS;
    let (total, avail) = disk::disk_space(std::path::Path::new("/")).unwrap_or((1, 0));
    let total = total.max(1);
    let used = total.saturating_sub(avail);
    let mut cells: Vec<Cell> = Vec::with_capacity(n);
    let mut top: Vec<LegendEntry> = Vec::new();
    let mut bottom: Vec<LegendEntry> = Vec::new();

    let to_cells = |bytes: u64| ((bytes as f64 / total as f64) * n as f64).round() as usize;
    let mut scanned = 0u64;
    for c in Category::ALL {
        let b = cats.map(|a| a[c.index()]).unwrap_or(0);
        if b == 0 {
            continue;
        }
        scanned += b;
        let k = to_cells(b).min(n - cells.len());
        let label = format!("{} • {}", c.label(), format::size(b));
        cells.extend(std::iter::repeat_n(Cell { color: rgb(c), kind: 0, label: label.into() }, k));
        let entry = LegendEntry {
            label: c.label().into(),
            value: format::size(b).into(),
            color: rgb(c),
            outline: false,
            hatch: false,
        };
        if top.len() < 6 { top.push(entry) } else { bottom.push(entry) }
    }

    let unscanned = used.saturating_sub(scanned);
    let (grey_name, grey_tip) = match stage {
        MapStage::Done => ("System & Purgeable", "snapshots, purgeable space and protected folders"),
        MapStage::Scanning => ("Not scanned yet", "being read right now"),
        MapStage::Idle => ("Used", "press START SCAN to see what it is"),
    };
    let grey_label: SharedString =
        format!("{} • {} — {}", grey_name, format::size(unscanned), grey_tip).into();
    let used_cells = to_cells(used).min(n);
    while cells.len() < used_cells {
        cells.push(Cell { color: Color::from_rgb_u8(0x1c, 0x1c, 0x22), kind: 1, label: grey_label.clone() });
    }
    let free_label: SharedString =
        format!("Free Space • {} — available right now", format::size(avail)).into();
    while cells.len() < n {
        cells.push(Cell { color: Color::from_argb_u8(0, 0, 0, 0), kind: 2, label: free_label.clone() });
    }

    bottom.push(LegendEntry {
        label: grey_name.into(),
        value: format::size(unscanned).into(),
        color: Color::from_rgb_u8(0x16, 0x16, 0x1b),
        outline: false,
        hatch: true,
    });
    bottom.push(LegendEntry {
        label: "Free Space".into(),
        value: format::size(avail).into(),
        color: Color::from_rgb_u8(0x16, 0x16, 0x1b),
        outline: true,
        hatch: false,
    });
    // Replace the model in place when the size matches, so squares animate their
    // colour change (scanning, deleting) instead of being rebuilt.
    let current = ui.get_cells();
    match current.as_any().downcast_ref::<VecModel<Cell>>() {
        Some(model) if model.row_count() == cells.len() => {
            for (i, c) in cells.into_iter().enumerate() {
                if model.row_data(i).as_ref() != Some(&c) {
                    model.set_row_data(i, c);
                }
            }
        }
        _ => ui.set_cells(ModelRc::new(VecModel::from(cells))),
    }
    ui.set_legend_top(ModelRc::new(VecModel::from(top)));
    ui.set_legend_bottom(ModelRc::new(VecModel::from(bottom)));
}

// ---------------------------------------------------------------- Large Files

/// Fill the Large Files tab: chip totals, the rows of the current filter, purge bar.
fn show_large(ui: &AppWindow, st: &mut AppState) {
    let chip_colors = [None, Some(Category::Video), Some(Category::AiModels), Some(Category::AppData), Some(Category::Images)];
    let chips: Vec<Chip> = state::LF_FILTERS
        .iter()
        .enumerate()
        .map(|(f, label)| {
            let total: u64 = st.large.iter().filter(|e| e.in_filter(f)).map(|e| e.size).sum();
            Chip {
                label: (*label).into(),
                total: format::size(total).into(),
                color: chip_colors[f].map(rgb).unwrap_or_default(),
                dot: chip_colors[f].is_some(),
            }
        })
        .collect();

    let f = st.lf_filter;
    st.lf_view = (0..st.large.len()).filter(|&i| st.large[i].in_filter(f)).collect();
    let rows: Vec<LargeRow> = st.lf_view.iter().map(|&i| large_row(&st.large[i])).collect();

    let shown: u64 = st.lf_view.iter().map(|&i| st.large[i].size).sum();
    let dup_groups = st.large.iter().filter(|e| e.original.is_some()).count();
    ui.set_lf_headline(format::size(shown).into());
    ui.set_lf_badge(if f == 4 { "[ DUPLICATES FOUND ]" } else { "[ LARGE FILES DETECTED ]" }.into());
    ui.set_lf_status(
        if f == 4 {
            format!(
                "{} spare copies • keeping the oldest copy of each • APFS clones may free less",
                format::count(dup_groups as u64)
            )
        } else {
            format!(
                "{} files over 50 MB • Filter: {} • Select files to purge",
                format::count(rows.len() as u64),
                state::LF_FILTERS[f]
            )
        }
        .into(),
    );
    ui.set_lf_chips(ModelRc::new(VecModel::from(chips)));
    ui.set_lf_chip(f as i32);
    ui.set_lf_rows(ModelRc::new(VecModel::from(rows)));
    update_lf_selection(ui, st);
}

fn large_row(e: &state::LargeEntry) -> LargeRow {
    let days = e
        .used
        .and_then(|t| t.elapsed().ok())
        .map(|d| d.as_secs_f32() / 86_400.0)
        .unwrap_or(365.0);
    let folder = match &e.original {
        Some(orig) => format!("copy of {}", format::tilde(orig)),
        None => e.path.parent().map(format::tilde).unwrap_or_default(),
    };
    LargeRow {
        name: e.name.clone().into(),
        kind: e.kind.into(),
        folder: folder.into(),
        age: format::age(e.used).into(),
        size: format::size(e.size).into(),
        recency: (1.0 - days / 365.0).clamp(0.0, 1.0),
        color: rgb(e.category),
        selected: e.selected,
        icon: icon_for(e.kind, e.category).into(),
    }
}

fn update_lf_selection(ui: &AppWindow, st: &AppState) {
    let (sel, safe) = st.lf_totals();
    ui.set_lf_selected_text(format!("{} SELECTED FOR PURGE", format::size(sel).to_uppercase()).into());
    ui.set_lf_safe_text(format!("{} SAFE", format::size(safe).to_uppercase()).into());
    ui.set_lf_has_selection(sel > 0);
}

// ---------------------------------------------------------------- Sweep

fn jrgb(g: maxsweep_core::junk::JunkGroup) -> Color {
    let (r, gg, b) = g.rgb();
    Color::from_rgb_u8(r, gg, b)
}

/// Fill the Sweep tab: groups with their folders, the summary console.
fn show_sweep(ui: &AppWindow, st: &mut AppState) {
    use maxsweep_core::junk::JunkGroup;
    use state::SweepTarget;

    let mut rows: Vec<SweepRow> = Vec::new();
    let mut targets: Vec<SweepTarget> = Vec::new();
    let mut pieces: Vec<BarPiece> = Vec::new();
    let selected: u64 = st.junk.iter().filter(|e| e.1).map(|e| e.0.size).sum();
    let found: u64 = st.junk.iter().map(|e| e.0.size).sum();

    for g in JunkGroup::ALL {
        let idx: Vec<usize> = (0..st.junk.len()).filter(|&i| st.junk[i].0.group == g).collect();
        if idx.is_empty() {
            continue;
        }
        let total: u64 = idx.iter().map(|&i| st.junk[i].0.size).sum();
        let on: u64 = idx.iter().filter(|&&i| st.junk[i].1).map(|&i| st.junk[i].0.size).sum();
        rows.push(SweepRow {
            is_group: true,
            label: g.label().into(),
            note: SharedString::new(),
            size: format::size(total).into(),
            color: jrgb(g),
            selected: idx.iter().all(|&i| st.junk[i].1),
        });
        targets.push(SweepTarget::Group(g));
        for &i in &idx {
            let (e, sel) = &st.junk[i];
            rows.push(SweepRow {
                is_group: false,
                label: format::tilde(&e.path).into(),
                note: e.note.into(),
                size: format::size(e.size).into(),
                color: jrgb(g),
                selected: *sel,
            });
            targets.push(SweepTarget::Entry(i));
        }
        if on > 0 {
            pieces.push(BarPiece {
                fraction: on as f32 / selected.max(1) as f32,
                color: jrgb(g),
                label: format!("{}  {}", g.label(), format::size(on)).into(),
            });
        }
    }
    st.sw_rows = targets;

    let free = disk::disk_space(std::path::Path::new("/")).map(|(_, a)| a).unwrap_or(0);
    let n_sel = st.junk.iter().filter(|e| e.1).count();
    ui.set_sw_headline(format::size(selected).into());
    ui.set_sw_badge(format!("[ {} LOCATIONS STAGED ]", n_sel).into());
    ui.set_sw_status(
        format!(
            "{} reclaimable across {} locations • Nothing is deleted until you confirm • {}",
            format::size(found),
            st.junk.len(),
            volume_name()
        )
        .into(),
    );
    ui.set_sw_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_sw_pieces(ModelRc::new(VecModel::from(pieces)));
    ui.set_sw_total(format::size(selected).into());
    ui.set_sw_new_free(format::size(free + selected).into());
    ui.set_sw_new_free_note(format!("Current {} + {}", format::size(free), format::size(selected)).into());
    ui.set_sw_count_text(format!("{} OF {} LOCATIONS SELECTED", n_sel, st.junk.len()).into());
    ui.set_sw_keep_text(format!("{} of caches & junk left untouched", format::size(found - selected)).into());
    ui.set_sw_has_selection(selected > 0);
}

// ---------------------------------------------------------------- Removing

/// Open the confirmation dialog for `targets`. Nothing happens until "yes".
/// Risky items are called out, and the riskiest need DELETE typed to go on.
fn ask(ui: &AppWindow, st: &mut AppState, targets: Vec<Target>, cats: Vec<Category>, mode: Mode, mut notes: Vec<String>, toast: &Toast) {
    if targets.is_empty() {
        if !notes.is_empty() {
            toast(ui, notes.join(" "));
        }
        return;
    }
    let home = dirs_home();
    let blocked = targets.iter().filter(|t| maxsweep_core::purge::protected(&t.path, &home, t.contents_only).is_some()).count();
    if blocked > 0 {
        notes.push(format!("{blocked} protected item(s) will be skipped (system or personal data)."));
    }
    // Collect warnings once per kind, with an example.
    let mut typed = mode == Mode::Permanent;
    let mut kinds: Vec<(&str, String)> = Vec::new();
    for t in &targets {
        for (w, needs_typing) in maxsweep_core::purge::warnings(&t.path, &home) {
            typed |= needs_typing;
            if !kinds.iter().any(|k| k.0 == w) {
                kinds.push((w, format::tilde(&t.path)));
            }
        }
    }
    for (w, example) in &kinds {
        notes.push(format!("⚠ {example}: {w}"));
    }
    let total: u64 = targets.iter().map(|t| t.size).sum();
    let n = targets.len();
    let sample: Vec<String> = targets.iter().take(4).map(|t| format::tilde(&t.path)).collect();
    let more = if n > 4 { format!("\n…and {} more", n - 4) } else { String::new() };
    let list = format!("{}{}", sample.join("\n"), more);
    let notes_text = if notes.is_empty() { String::new() } else { format!("{}\n\n", notes.join("\n")) };
    match mode {
        Mode::Trash => {
            ui.set_confirm_title(format!("Move {n} items ({}) to the Trash?", format::size(total)).into());
            ui.set_confirm_body(
                format!("{notes_text}{list}\n\nYou can put them back from the Trash (or with RESTORE LAST SWEEP). The space is freed when you empty it.").into(),
            );
            ui.set_confirm_yes_text("MOVE TO TRASH".into());
            ui.set_confirm_danger(typed);
        }
        Mode::Permanent => {
            ui.set_confirm_title(format!("Delete {n} items ({}) for good?", format::size(total)).into());
            ui.set_confirm_body(format!("{notes_text}{list}\n\nThis cannot be undone.").into());
            ui.set_confirm_yes_text("DELETE FOR GOOD".into());
            ui.set_confirm_danger(true);
        }
    }
    ui.set_confirm_typed(typed);
    st.pending = Some(state::PendingPurge { targets, cats, mode });
    ui.set_confirm_open(true);
}

/// Append every moved/deleted item to ~/Library/Application Support/MaxSweep/sweeps.log.
fn write_log(mode: Mode, r: &Report) {
    use std::io::Write;
    // Not in ~/Library/Logs: that folder is itself a junk location and gets emptied.
    let dir = dirs_home().join("Library/Application Support/MaxSweep");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("sweeps.log")) else { return };
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let how = if mode == Mode::Trash { "trash" } else { "deleted" };
    for (p, _) in &r.moved {
        let _ = writeln!(f, "{when}\t{how}\t{}", p.display());
    }
    for (p, e) in &r.failed {
        let _ = writeln!(f, "{when}\tfailed\t{}\t{e}", p.display());
    }
}

/// After a purge: update lists, map and totals, and say what happened.
fn finish_purge(
    ui: &AppWindow,
    st: &mut AppState,
    job: &state::PendingPurge,
    r: &Report,
    toast: &dyn Fn(&AppWindow, String),
) {
    // Only deleting for good frees space right away; the Trash keeps it until emptied.
    let freed_by_cat: Vec<(Category, u64)> = if job.mode == Mode::Permanent {
        job.targets
            .iter()
            .zip(&job.cats)
            .filter(|(t, _)| r.removed.contains(&t.path))
            .map(|(t, c)| (*c, t.size))
            .collect()
    } else {
        Vec::new()
    };
    let moved: Vec<PathBuf> = r.moved.iter().map(|m| m.0.clone()).collect();
    st.forget(&r.removed, &moved, &freed_by_cat);
    write_log(job.mode, r);
    if job.mode == Mode::Trash && !r.moved.is_empty() {
        st.last_sweep = r.moved.clone();
        ui.set_sw_can_restore(true);
    }
    if let Some(res) = st.last.as_ref() {
        let cats = res.categories;
        set_map(ui, Some(&cats), MapStage::Done);
    }
    refresh_disk(ui);
    st.apply_sort();
    ui.set_items(build_rows(st));
    update_selection(ui, st);
    show_large(ui, st);
    show_sweep(ui, st);
    show_apps(ui, st);
    viz::after_purge(ui, st);

    let n = r.removed.len();
    let mut msg = match job.mode {
        Mode::Trash => format!("Moved {n} items ({}) to the Trash", format::size(r.freed)),
        Mode::Permanent => format!("Deleted {n} items • {} freed", format::size(r.freed)),
    };
    if !r.failed.is_empty() {
        let first = r.failed[0].0.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        msg.push_str(&format!(" • {} could not be removed (e.g. {first})", r.failed.len()));
    }
    let changed = r.skipped.iter().filter(|s| s.1 == "changed since the scan").count();
    let other = r.skipped.len() - changed;
    if changed > 0 {
        msg.push_str(&format!(" • {changed} changed since the scan (RESCAN to remove)"));
    }
    if other > 0 {
        msg.push_str(&format!(" • {other} protected, skipped"));
    }
    for (p, e) in &r.failed {
        eprintln!("MaxSweep: could not remove {}: {e}", p.display());
    }
    toast(ui, msg);

    // macOS still refused some items: explain which permission is missing.
    let blocked = r.failed.iter().filter(|f| f.1.starts_with(maxsweep_core::purge::NEEDS_PERMISSION)).count();
    if blocked > 0 {
        ui.set_confirm_title(format!("macOS blocked {blocked} item(s)").into());
        ui.set_confirm_body(
            "Removing apps and their data needs your permission:\n\n\
             1. System Settings → Privacy & Security → App Management: turn on MaxSweep.\n\
             2. If macOS asks whether MaxSweep may control Finder, choose Allow \
             (or turn it on in Privacy & Security → Automation).\n\
             3. Apps installed by an administrator ask for your password: that prompt comes from macOS.\n\n\
             Then select the apps again and press UNINSTALL. Nothing else was changed."
                .into(),
        );
        ui.set_confirm_yes_text("OPEN APP MANAGEMENT".into());
        ui.set_confirm_danger(false);
        ui.set_confirm_typed(false);
        st.settings_offer = true;
        ui.set_confirm_open(true);
    }
}

// ---------------------------------------------------------------- Apps

/// Which of these app bundles have a process running from inside them.
fn running_apps(apps: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let out = std::process::Command::new("ps").args(["-axo", "comm="]).output();
    let Ok(out) = out else { return Vec::new() };
    let procs = String::from_utf8_lossy(&out.stdout);
    apps.filter(|a| {
        let prefix = format!("{}/", a.display());
        procs.lines().any(|l| l.starts_with(&prefix))
    })
    .collect()
}

/// Convert an app's .icns to a small PNG in our own cache, once.
fn icon_png(a: &maxsweep_core::apps::AppInfo) -> Option<PathBuf> {
    let icns = a.icon.as_ref()?;
    let dir = dirs_home().join("Library/Caches/MaxSweep/icons");
    let _ = std::fs::create_dir_all(&dir);
    // The id comes from the app's own Info.plist: keep only safe characters so a
    // crafted id like "../../x" can never write outside our cache folder.
    let safe: String = a
        .bundle_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let safe = safe.trim_start_matches('.');
    if safe.is_empty() {
        return None;
    }
    let out = dir.join(format!("{safe}.png"));
    if !out.exists() {
        let ok = std::process::Command::new("sips")
            .args(["-s", "format", "png", "--resampleHeightWidthMax", "128"])
            .arg(icns)
            .arg("--out")
            .arg(&out)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !ok {
            return None;
        }
    }
    Some(out)
}

fn app_image(p: &Option<PathBuf>) -> (slint::Image, bool) {
    match p.as_ref().and_then(|p| slint::Image::load_from_path(p).ok()) {
        Some(img) => (img, true),
        None => (slint::Image::default(), false),
    }
}

fn used_text(e: &state::AppEntry) -> String {
    match e.info.last_used {
        Some(_) => format!("LAST USED: {}", format::age(e.info.last_used)),
        None => "LAST USED: UNKNOWN".into(),
    }
}

/// Fill the Apps tab: filters, list, inspector, uninstall bar.
fn show_apps(ui: &AppWindow, st: &mut AppState) {
    st.ap_rebuild_view();
    let unused = st.apps.iter().filter(|a| a.unused_days().is_some_and(|d| d > 90)).count();
    let heavy = st.apps.iter().filter(|a| a.info.footprint() >= 1_000_000_000).count();
    let orphan_bytes: u64 = st.orphans.iter().map(|o| o.0.size).sum();
    let filters: Vec<SharedString> = vec![
        format!("ALL APPS ({})", st.apps.len()).into(),
        format!("UNUSED > 90 DAYS ({unused})").into(),
        format!("ORPHANED LEFTOVERS ({})", format::size(orphan_bytes)).into(),
        format!("HEAVY APPS ({heavy})").into(),
    ];
    let total: u64 = st.apps.iter().map(|a| a.info.footprint()).sum::<u64>() + orphan_bytes;
    ui.set_ap_headline(format::size(total).into());
    ui.set_ap_badge(format!("[ {} TOTAL APP FOOTPRINT ]", format::size(total)).into());
    ui.set_ap_status(
        format!(
            "{} applications indexed • {} unused apps • {} orphaned support files detected",
            st.apps.len(),
            unused,
            format::size(orphan_bytes)
        )
        .into(),
    );
    ui.set_ap_filters(ModelRc::new(VecModel::from(filters)));
    ui.set_ap_filter(st.ap_filter as i32);

    let orphans_mode = st.ap_filter == state::AP_ORPHANS;
    let rows: Vec<AppRow> = st
        .ap_view
        .iter()
        .enumerate()
        .map(|(row, &i)| {
            if orphans_mode {
                let (o, on) = &st.orphans[i];
                AppRow {
                    name: o.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into(),
                    tag: "orphaned".into(),
                    path: format::tilde(o.path.parent().unwrap_or(&o.path)).into(),
                    used: o.label.to_uppercase().into(),
                    size: format::size(o.size).into(),
                    selected: *on,
                    inspected: row == st.ap_inspected,
                    icon: slint::Image::default(),
                    has_icon: false,
                }
            } else {
                let a = &st.apps[i];
                let (icon, has_icon) = app_image(&a.icon_png);
                AppRow {
                    name: a.info.name.clone().into(),
                    tag: if a.info.version.is_empty() { SharedString::new() } else { format!("v{}", a.info.version).into() },
                    path: format::tilde(&a.info.path).into(),
                    used: used_text(a).into(),
                    size: format::size(a.info.footprint()).into(),
                    selected: a.selected,
                    inspected: row == st.ap_inspected,
                    icon,
                    has_icon,
                }
            }
        })
        .collect();
    ui.set_ap_rows(ModelRc::new(VecModel::from(rows)));

    // Inspector
    let mut files: Vec<AppFile> = Vec::new();
    match st.ap_view.get(st.ap_inspected).copied() {
        Some(i) if orphans_mode => {
            let (o, on) = &st.orphans[i];
            ui.set_ap_inspect_name(o.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into());
            ui.set_ap_inspect_sub("No app installed for this data".into());
            ui.set_ap_inspect_note(format!("{} • SAFE TO PURGE", o.label.to_uppercase()).into());
            ui.set_ap_inspect_has_icon(false);
            files.push(AppFile { path: format::tilde(&o.path).into(), label: o.label.into(), size: format::size(o.size).into(), selected: *on });
            ui.set_ap_files_title("LEFTOVER FOLDER (1 ITEM)".into());
            ui.set_ap_warning("Left behind by an app that is no longer installed.".into());
        }
        Some(i) => {
            let a = &st.apps[i];
            ui.set_ap_inspect_name(a.info.name.clone().into());
            ui.set_ap_inspect_sub(format!("Version: {} • {}", if a.info.version.is_empty() { "?" } else { &a.info.version }, a.info.bundle_id).into());
            let note = match a.unused_days() {
                Some(d) if d > 90 => format!("UNUSED FOR {d} DAYS • SAFE TO PURGE"),
                Some(_) => used_text(a),
                None => "LAST USED: UNKNOWN".into(),
            };
            ui.set_ap_inspect_note(note.into());
            let (icon, has) = app_image(&a.icon_png);
            ui.set_ap_inspect_icon(icon);
            ui.set_ap_inspect_has_icon(has);
            for (f, on) in a.files().iter().zip(&a.files_on) {
                files.push(AppFile { path: format::tilde(&f.0).into(), label: f.2.into(), size: format::size(f.1).into(), selected: *on });
            }
            let n_on = a.files_on.iter().filter(|x| **x).count();
            ui.set_ap_files_title(format!("ASSOCIATED FILES & LEFTOVERS ({n_on} OF {} SELECTED)", files.len()).into());
            // The biggest leftover is usually the app's own data: say whether it goes too.
            let big_data = a.info.leftovers.iter().enumerate().find(|(_, l)| l.size > 1_000_000_000);
            ui.set_ap_warning(
                match big_data {
                    Some((i, l)) if a.files_on.get(i + 1).copied().unwrap_or(false) => format!(
                        "{} ({}) holds this app's data and is ticked: it goes to the Trash with the app.",
                        format::tilde(&l.path), format::size(l.size)
                    ),
                    Some((_, l)) => format!(
                        "{} ({}) may hold this app's data. It is not ticked: tick it to remove it too.",
                        format::tilde(&l.path), format::size(l.size)
                    ),
                    None => "Everything goes to the Trash, so you can still get it back.".into(),
                }
                .into(),
            );
        }
        None => {
            ui.set_ap_inspect_name("—".into());
            ui.set_ap_inspect_sub(SharedString::new());
            ui.set_ap_inspect_note(SharedString::new());
            ui.set_ap_inspect_has_icon(false);
            ui.set_ap_files_title(SharedString::new());
            ui.set_ap_warning(SharedString::new());
        }
    }
    ui.set_ap_files(ModelRc::new(VecModel::from(files)));

    let (sel, safe) = st.ap_totals();
    ui.set_ap_selected_text(format!("{} SELECTED PURGE", format::size(sel).to_uppercase()).into());
    ui.set_ap_safe_text(format!("{} SAFE", format::size(safe).to_uppercase()).into());
    ui.set_ap_has_selection(sel > 0);
}
