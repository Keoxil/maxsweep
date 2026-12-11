# MaxSweep security & reliability audit — 2026.12.0-beta.1

Scope: the whole workspace (`crates/core`, `crates/app`, `scripts/`), with deletion
safety first. Method: manual review of every file, `cargo clippy --all-targets -- -D warnings`,
`cargo test --workspace`, `cargo audit`, and full-disk runs of every tab.

**Result: 16 findings — 4 high, 5 medium, 5 low, 2 informational. All fixed or documented.**
Regression tests were added for every deletion guard (`crates/core/src/purge.rs`, `guard_tests`).

| # | Severity | Where | Finding | Fix |
|---|----------|-------|---------|-----|
| 1 | High | `core/src/purge.rs` `purge` | Emptying a cache folder (`contents_only`) followed the folder if it was a symlink, so the contents of the link's target (anywhere) would be removed. | Folders to empty must be real directories (`symlink_metadata`), links are refused. Test `never_empties_a_linked_folder`. |
| 2 | High | `core/src/purge.rs` `purge` | A path inside the home folder could reach another place through a symlinked parent (`~/door/f` with `~/door → /elsewhere`); the guard only checked the written path. | Right before removing, the parent is canonicalised and the real path is re-checked against the guards (TOCTOU window narrowed to one syscall). Test `a_linked_parent_pointing_outside_home_is_refused`. |
| 3 | High | `app/src/main.rs` devshot | The release binary still contained the `MAXSWEEP_DEMO_PURGE` test hook, which ticked every large file and moved it to the Trash without a confirmation (guarded only by a folder name). | Hook removed. The remaining developer hooks never remove anything. |
| 4 | High | `app/src/main.rs` `icon_png` | The icon cache file name came from the app's own `Info.plist` (`CFBundleIdentifier`), so a crafted id like `../../x` made `sips` write outside the cache folder. | Bundle ids are reduced to `[A-Za-z0-9._-]` before being used as a file name. |
| 5 | Medium | `core/src/apps.rs`, `app/src/state.rs` | The uninstaller pre-ticked every leftover, including loose matches (folder named like the app, same vendor prefix) that can belong to other apps (e.g. a shared `Google` folder). | Only leftovers named exactly after the bundle id are pre-ticked; looser matches are listed but unticked. Test in `matches_leftover_names`. |
| 6 | Medium | `core/src/junk.rs` | `node_modules` folders were offered everywhere, including inside `.app` bundles, `~/Library` and dot-folders (VS Code extensions, tool installs) where removing them breaks the program. | Only folders in your own project area are offered (in home, outside `~/Library`, apps and hidden folders). Test extended in `no_double_counting`. |
| 7 | Medium | `core/src/purge.rs`, Visualizer | Ticking a folder and something inside it counted the bytes twice and reported a failure for the inner item. | `drop_nested` keeps only the outermost target. Test `nested_targets_count_once`. |
| 8 | Medium | `app/src/main.rs` scan thread | A panic in the scan or duplicate pass left the UI on "Scanning…" forever, and a poisoned mutex could crash the app. | The worker runs under `catch_unwind` and reports "SCAN FAILED"; mutexes are locked with poison recovery (`lock()`). |
| 9 | Medium | Apps tab | Uninstalling an app that is still running was allowed without warning. | The confirmation shows "Still open: …, quit it first". |
| 10 | Low | `core/src/purge.rs` `protected` | Block list missed `/sbin`, `/Library/Apple`, `/private/var/db` and the MaxSweep bundle itself. | Added; the running bundle is never removable. Test `empty_and_relative_paths_are_refused`. |
| 11 | Low | Visualizer | After a purge the tree kept expanded-folder indices that now pointed to other folders. | The tree resets to the root after every purge. |
| 12 | Low | `core/src/apps.rs` | `mdls` was called even with no apps (prints usage, wastes a process). | Early return. |
| 13 | Low | Sweep | `/Users/Deleted Users` (data of removed accounts, 35 GB on the test Mac) was not surfaced. | New "Deleted User Accounts" group, never pre-ticked. |
| 14 | Low | Visualizer | The panel grouping the smallest top-level folders had no title. | Header "N more ~x%". |
| 15 | Info | Repository | Early screenshots in `docs/` showed personal file names from the developer's disk. | Removed from the repository and its history; README uses screenshots of a synthetic demo folder. |
| 16 | Info | Code quality | 18 clippy warnings. | `cargo clippy --all-targets -- -D warnings` is clean. |

## Verified, no change needed

- Removal never follows links: links are removed themselves (`symlink_metadata`), and
  `std::fs::remove_dir_all` does not follow links inside folders.
- "Move to Trash" uses `NSFileManager` (no Finder automation prompt). A Trash failure is
  reported; it never falls back to deleting for good.
- Every removal needs the confirmation dialog listing count, size and paths; "Delete for
  good" is a separate, explicit choice.
- Partial failures are reported ("N could not be removed", "N protected, skipped").
- Duplicates are confirmed with a full BLAKE3 hash after size and first/last-64 KB checks;
  hard links are counted once; files inside app bundles and `/System` are never offered.
- No heavy work runs on the UI thread except treemap layout/painting of the visible area.
- Size sums use `u64` and `saturating_sub`; layouts guard zero sizes and zero areas.

## Dependencies (`cargo audit`)

0 vulnerabilities in 576 crates. 7 "unmaintained" notices for transitive crates of the UI
toolkit (`bincode`, `chrono`, `pin-utils`, `ttf-parser`, and `zbus`/`zvariant` which are
Linux-only and not built on macOS). None has a fixed replacement yet; they will be picked
up with future Slint releases.

## Known limitations

- Not notarized by Apple (ad-hoc signed): Gatekeeper asks for confirmation on first open.
- APFS clones share blocks: removing one copy may free less than its size.
- Without Full Disk Access, macOS hides Mail, Safari, Messages and the Trash from the scan.
- System caches under `/Library` and `/private/var/log` usually need admin rights; MaxSweep
  reports them as "could not be removed" instead of asking for a password.
