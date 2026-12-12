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

---

# Round 2 — 2026.12.0-beta.2

Goal: make it impossible for MaxSweep to remove something it shouldn't, or to break
macOS or an app. Every code path that ends in a removal was traced from each tab
(Scan, Visualizer, Large Files, Sweep, Apps) down to the single removal function, then an
independent code review pass ran over all crates.

**Result: 22 findings — 9 high, 8 medium, 5 low. All fixed.** 5 new end-to-end tests run on a
throwaway fake home folder, including a property test over 5,000 generated paths.

## Deletion model: allowlist

`purge()` now accepts a target only if it is (a) a reviewed junk location
(`junk::is_junk_location`, re-checked whatever the UI sent) or (b) an item you ticked by hand.
Then: hard blocks (`protected()`), real-path re-check, "unchanged since the scan" check,
no links followed, no crossing into another disk.

| # | Severity | Finding | Fix |
|---|----------|---------|-----|
| 1 | High | Credentials and macOS personal data were removable if picked by hand (`~/.ssh`, keychains, Mail, Messages, Safari, Calendars, privacy database…). | New `HOME_BLOCK` list: never removable, including everything inside. |
| 2 | High | Apple apps' own data (`~/Library/Containers/com.apple.*`, `group.com.apple.*`, `Preferences/com.apple.*`, `Application Support/com.apple.*`) was removable. | Blocked by prefix. |
| 3 | High | Emptying `~/Library/Caches` also emptied macOS's own caches (iCloud, CloudKit, Photos, Maps…), which causes re-downloads and broken sync. | Apple caches are always left in place when emptying a folder. |
| 4 | High | A junk target was trusted as such: a forged target could empty any non-blocked folder. | Allowlist: junk targets must match a reviewed rule (test with forged targets). |
| 5 | High | Duplicates were offered inside `.git`, `~/Library`, dependency folders, package internals and `/opt/homebrew`: removing one copy breaks a repo, app or tool. | Duplicates only in your own files: inside home, not `~/Library`, hidden, dependency/build folders or packages. |
| 6 | High | Cloud-only (dataless) iCloud/Dropbox files were read to compare duplicates, downloading them. | `SF_DATALESS` files are never hashed. |
| 7 | High | Ticking the original and every spare copy in Large Files removed all copies. | The original is always kept; the dialog says so. |
| 8 | High | (review) My own recursive delete re-opened the symlink race fixed by std (CVE-2022-21658). | Back to std `remove_dir_all`, after a read-only cross-disk check. |
| 9 | High | (review) RESTORE could put back a different item with the same name. | Items are matched by inode. |
| 10 | Medium | Permanent delete could descend into a disk or cloud drive mounted inside the folder. | Refused if any folder inside is on another device. |
| 11 | Medium | An item that changed after the scan could still be removed. | Picked items must have the same modification time as when scanned. |
| 12 | Medium | Running apps were only warned about. | Running apps are left out of an uninstall. |
| 13 | Medium | Background helpers (LaunchAgents) were pre-ticked although their plist may be loaded. | Listed, never pre-ticked. |
| 14 | Medium | Risky picks had no stronger confirmation. | Cloud drives, photo/music libraries, iPhone backups, VM disks, git repos (also inside a picked folder) and every "delete for good" require typing DELETE. |
| 15 | Medium | Items ticked under another Large Files filter were removed without being counted. | Totals cover every ticked item. |
| 16 | Medium | (review) The sweep log lived in `~/Library/Logs`, which the default sweep empties. | Moved to `~/Library/Application Support/MaxSweep/sweeps.log`. |
| 17 | Medium | (review) After emptying a cache folder, lists and Visualizer did not match what was removed. | Updated from the exact list of removed items. |
| 18 | Low | Defaults: several categories were ticked although costly to rebuild. | Off by default: Xcode Archives, Simulator caches, `~/.cache`, Safari cache, system logs/caches, deleted accounts, node_modules. Each rule documents why. |
| 19 | Low | No undo after a Trash sweep. | Every action is logged; RESTORE LAST SWEEP puts the last Trash sweep back. |
| 20 | Low | (review) Xcode and other Apple apps installed by you vanished from the uninstaller. | Only apps on the system volume and Safari are hidden. |
| 21 | Low | (review) Apple apps showed leftovers that can never be removed. | Leftovers the removal layer would refuse are not listed. |
| 22 | Low | (review) Toast that never cleared; every skip called "protected". | Timer always runs; skips grouped ("changed since the scan, RESCAN"). |

## Tests added (`crates/core/tests/fake_home.rs`)

- `ticking_every_junk_entry_never_touches_anything_else`: worst case, every junk entry
  ticked plus forged targets, deleted for good; keychain, `.ssh`, Mail, Apple caches, app and
  VS Code `node_modules`, documents and a link's target outside home all survive.
- `duplicates_only_where_removing_a_copy_is_safe`
- `risky_picks_need_a_typed_confirmation`, `a_parent_folder_of_a_repo_needs_typed_confirmation`
- `guard_holds_for_generated_paths` (5,000 generated paths)

Totals: 22 tests passing, `cargo clippy --all-targets -- -D warnings` clean, `cargo audit`
0 vulnerabilities.

---

# Fix — 2026.12.0-beta.3

**Bug:** uninstalling apps did nothing; the log showed `trashItemAtURL failed: … you don't have
permission` for every app and for their `~/Library/Containers` folders.

**Root cause:** not MaxSweep's guards (they allow `/Applications/*.app`), but macOS: since macOS 13
an app needs the *App Management* permission to remove other apps, sandbox containers are
protected, and 32 of the 51 apps on the test Mac are owned by `root` (installed with a .pkg or
the App Store), which needs an administrator.

**Fix:** if the quiet `NSFileManager` call is refused for permissions, the item is moved to the
Trash through Finder (`DeleteMethod::Finder`). Finder has those rights, shows macOS's own admin
password prompt when needed (MaxSweep never sees the password) and keeps "Put Back". If macOS
still refuses, the user gets a dialog naming the missing permission with a button to App
Management. Tests: `apps_in_applications_are_removable_but_not_the_folder_or_system_apps`,
`macos_permission_refusals_are_recognised`; end-to-end uninstall of a throwaway test app.

---

# Fix — 2026.12.0-beta.4

**Deleted accounts.** `/Users/Deleted Users/<name>` is owned by the user, but Desktop, Documents,
Downloads, Library… carry the standard home-folder ACL `group:everyone deny delete`, and two files
belong to another user. Finder (and NSFileManager) refuse to trash such a tree. Fix: a single
`rename(2)` of the whole folder into `~/.Trash` is allowed (it removes nothing inside), then
`chmod -R -N` strips the ACLs from the copy in the Trash so it can be emptied. Only direct children
of `/Users/Deleted Users` qualify (no links, no `..`, no newline), and an account that still exists
(`dscl . -read /Users/<name>`) is refused. Delete-for-good, or a failed rename, runs one fixed
script as root through `osascript … with administrator privileges` (macOS's own prompt): the
script takes paths NUL-separated from a 0700 temp file, re-validates each one, and every
AppleScript value is passed through `quoted form of`. Tests: hostile paths (`..`, `$(…)`, quotes,
newlines, nested, outside) are all refused by the real script without privileges; AppleScript
quoting; path shape.

**Full Disk Access banner.** Detection now tries TCC.db, then `~/Library/Safari` and `~/Library/Mail`,
re-checks every 3 s and has "don't show again". **Root cause of lost grants:** ad-hoc signatures
change with every build, and TCC keys grants to the code signature. Builds are now signed with one
self-signed certificate kept in a dedicated keychain (`.signing/`, not in the login keychain or its
search list), giving a stable designated requirement
(`identifier "app.maxsweep.MaxSweep" and certificate leaf = H"…"`).
