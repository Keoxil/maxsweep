# MaxSweep

A fast, native disk cleaner for macOS, written entirely in Rust with a [Slint](https://slint.dev) UI.
It scans your whole drive in under a minute, shows where the space went, and helps you
remove what you don't need — safely, with everything going to the Trash first.

![Visualizer](docs/images/visualizer.png)

## Features

- **Scan** — reads the entire drive (`/`) in parallel on every core and paints a live block
  map by category as it goes. Lists the biggest files and packages.
- **Visualizer** — a tree table (% of drive, size, allocated, files, folders) and a treemap:
  one panel per main folder, big tiles per sub-folder, small items as mini grids.
  Click to select, double-click to open a folder or reveal a file in Finder.
- **Large Files** — big files with filters (videos, AI models, disk images & archives) and
  **duplicates** found across the whole disk (size → first/last 64 KB → full BLAKE3 hash).
- **Sweep** — caches, logs, Xcode data, browser caches, package-manager caches, your
  projects' `node_modules`, the Trash and data left by deleted macOS accounts.
- **Apps** — every installed app with its size, last-used date and the files it keeps in
  `~/Library`; uninstall the app and its leftovers in one go. Also finds data of apps you
  already removed.

| Scan | Large Files | Sweep |
|------|-------------|-------|
| ![Scan](docs/images/scan.png) | ![Large Files](docs/images/large-files.png) | ![Sweep](docs/images/sweep.png) |

## Safety model

- Scanning is read-only. Nothing is removed until you confirm a dialog that lists what will go.
- **Move to Trash** is the default (you can put things back). **Delete for good** is a
  separate choice and always asks again.
- Never removable: `/`, `/System`, `/usr`, `/bin`, `/sbin`, `/Library/Apple`, `/Applications`
  itself, your home folder and its main folders (Desktop, Documents, Downloads, Library…),
  anything outside your home except a few cache/log folders and apps, and MaxSweep itself.
- Links are never followed when removing, and every path is re-checked on its real
  location right before it is removed.
- Uninstaller leftovers are pre-ticked only when named exactly after the app's bundle id.
- See [docs/AUDIT.md](docs/AUDIT.md) for the full audit.

## Install

1. Download `MaxSweep-<version>.dmg` from [Releases](../../releases) and drag MaxSweep to Applications.
2. The app is ad-hoc signed, not notarized by Apple. On first open macOS will refuse it:
   open **System Settings → Privacy & Security** and click **Open Anyway** (or right-click
   the app → Open).
3. To scan absolutely everything, give it **Full Disk Access** (the app shows a button that
   opens the right settings page).

Requires macOS 13 or later, Apple Silicon or Intel.

## Build from source

```bash
cargo build --release          # the app
cargo test --workspace         # tests
scripts/build-app.sh           # dist/MaxSweep.app (icon, Info.plist, ad-hoc signature)
scripts/make-dmg.sh            # dist/MaxSweep-<version>.dmg
```

The DMG step uses [`dmgbuild`](https://github.com/dmgbuild/dmgbuild), installed into
`.venv-tools/` on first run. The layered app icon needs Xcode's `actool` (falls back to a
plain `.icns` without it).

Developer switches (never remove anything): `MAXSWEEP_ROOT=~/folder` scans a folder instead
of the whole drive, `MAXSWEEP_AUTOSCAN=1` starts a scan on launch, `MAXSWEEP_TAB=n` opens a
tab, `MAXSWEEP_SNAPSHOT=out.png` saves a picture of the window after the scan.

## Project layout

```
crates/core   scanning, duplicates, junk finder, apps, treemap, removal (no UI)
crates/app    Slint UI (ui/*.slint) and the glue in src/
scripts/      icon, .app bundle, DMG
```

## License

MIT — see [LICENSE](LICENSE).
