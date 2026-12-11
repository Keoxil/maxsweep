# Changelog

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
