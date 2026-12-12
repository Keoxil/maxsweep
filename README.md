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
- **Allowlist**: MaxSweep only removes reviewed junk locations or items you tick by hand.
- **Move to Trash** is the default. Every action is logged and **RESTORE LAST SWEEP** puts the
  last Trash sweep back. **Delete for good** always needs DELETE typed.
- Never removable: `/`, `/System`, `/usr`, `/bin`, `/sbin`, `/Library/Apple`, `/Applications`
  itself, your home folder and its main folders, credentials (`~/.ssh`, keychains…), Mail,
  Messages, Safari, Calendars, Apple apps' data, macOS's own caches, and MaxSweep itself.
- Cloud drives, photo/music libraries, iPhone backups, VM disks and git repositories need
  DELETE typed even when moving to the Trash.
- Links are never followed, paths are re-checked on their real location, items that changed
  since the scan are left alone, and permanent delete never enters another disk.
- Duplicates are only offered among your own files, and one copy always stays.
- Running apps are never uninstalled; leftovers are pre-ticked only on an exact bundle-id match.
- Full audit (two rounds): [docs/AUDIT.md](docs/AUDIT.md).

## Install

1. Download `MaxSweep-<version>.dmg` from [Releases](../../releases) and drag MaxSweep to Applications.
2. The app is ad-hoc signed, not notarized by Apple. On first open macOS will refuse it:
   open **System Settings → Privacy & Security** and click **Open Anyway** (or right-click
   the app → Open).
3. To scan absolutely everything, give it **Full Disk Access** (the app shows a button that
   opens the right settings page).

After installing a new version you should not need to grant permissions again: since beta 4
every build is signed with the same certificate (from beta 3 or earlier, grant them once more).

Requires macOS 13 or later, Apple Silicon or Intel.

## Build from source

```bash
cargo build --release          # the app
cargo test --workspace         # tests
scripts/build-app.sh           # dist/MaxSweep.app (icon, Info.plist, ad-hoc signature)
scripts/make-dmg.sh            # dist/MaxSweep-<version>.dmg
```

`build-app.sh` signs with a self-signed "MaxSweep Local Signing" certificate kept in its own
keychain file under `.signing/` (created on first build, not in git, not in your login
keychain), so macOS keeps permissions across builds. A Developer ID certificate and
notarization would be the definitive fix for distribution.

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
