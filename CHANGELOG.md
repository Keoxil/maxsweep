# Changelog

## 2026.12.0-beta.4 — deleted accounts and permissions

- Fixed: data of a removed macOS account (`/Users/Deleted Users/…`) could not be removed.
  Home folders carry "everyone: deny delete" rules, so Finder refused. MaxSweep now moves the
  whole folder to your Trash in one step (no password needed), then removes those rules from
  the copy in the Trash so it can be emptied. Delete-for-good falls back to one operation
  through macOS's own admin prompt, with a fixed, self-validating script. An account that
  still exists is never touched. Typed DELETE is required.
- Fixed: the Full Disk Access banner kept showing. Access is checked for real, re-checked every
  few seconds (it disappears as soon as you grant it) and can be hidden for good.
- Root cause of lost permissions: every build was ad-hoc signed, so macOS treated each beta as a
  new app. Builds are now signed with one stable local certificate, so Full Disk Access, App
  Management and Automation grants survive updates (grant them once more after installing beta 4).

## 2026.12.0-beta.3 — app uninstall fix

- Fixed: uninstalling apps failed with "you don't have permission". macOS protects apps
  (App Management) and many apps are owned by an administrator; when the quiet trash call
  is refused, MaxSweep now asks Finder, which shows the standard admin password prompt and
  keeps "Put Back" working.
- If macOS still blocks an item, a dialog explains the missing permission and opens
  System Settings → Privacy & Security → App Management.
- The summary names an example of what could not be removed.

## 2026.12.0-beta.2 — safety release

- Allowlist removal model: only reviewed junk locations or items you tick by hand.
- Never removable: credentials (`~/.ssh`, keychains…), Mail, Messages, Safari, Calendars,
  Apple apps' data and macOS's own caches.
- Typed DELETE for cloud drives, photo/music libraries, iPhone backups, VM disks, git repos
  and every delete-for-good.
- Duplicates only among your own files; the last copy is always kept; cloud-only files
  are never downloaded.
- Permanent delete never crosses into another disk; items changed since the scan are left alone.
- Running apps are never uninstalled; background helpers never pre-ticked.
- Sweep log and RESTORE LAST SWEEP.
- Safer defaults in Sweep (costly-to-rebuild caches off).
- See docs/AUDIT.md, Round 2.

## 2026.12.0-beta.1 — first public beta

- Whole-drive scan with a live block map by category.
- Visualizer: tree table and mockup-style treemap (panels, big tiles, mini grids);
  select, open folders, reveal in Finder, mark for purge.
- Large Files with filters and whole-disk duplicate finder (BLAKE3).
- Sweep: caches, logs, Xcode, browsers, package managers, project `node_modules`,
  Trash, deleted user accounts.
- Apps: uninstaller with leftovers, orphaned app data, real app icons.
- Removal: Trash by default, delete-for-good with confirmation, protected paths,
  link-safe removal (see docs/AUDIT.md).
- Native `.app` with layered icon and a dark DMG installer.
