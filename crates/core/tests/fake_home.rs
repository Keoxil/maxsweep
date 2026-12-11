//! End-to-end safety tests on a throwaway fake home folder.
//! Worst case on purpose: every junk entry ticked, deleted for good.

use maxsweep_core::junk::find_junk;
use maxsweep_core::purge::{protected, purge, warnings, Mode, Target};
use maxsweep_core::{scan, Progress, ScanOptions};
use std::fs;
use std::path::{Path, PathBuf};

fn put(p: &Path, bytes: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
}

fn fake_home(tag: &str) -> PathBuf {
    let h = std::env::temp_dir().join(format!("maxsweep-e2e-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&h);
    fs::create_dir_all(&h).unwrap();
    fs::canonicalize(&h).unwrap()
}

#[test]
fn ticking_every_junk_entry_never_touches_anything_else() {
    let h = fake_home("junk");
    let outside = h.with_extension("outside");
    let _ = fs::remove_dir_all(&outside);
    put(&outside.join("precious.txt"), b"outside home");

    // junk that may go
    // (junk under 1 MB is not listed, so make these a bit bigger)
    put(&h.join("Library/Caches/com.example.app/blob.bin"), &vec![1; 1_500_000]);
    put(&h.join("Projects/web/node_modules/react/index.js"), &vec![2; 1_500_000]);
    // things that must survive
    let must_stay = [
        "Library/Caches/com.apple.bird/session.db", // iCloud: no rule, inside ~/Library/Caches
        "Library/Caches/CloudKit/state.db",
        "Library/Keychains/login.keychain-db",
        ".ssh/id_ed25519",
        "Library/Containers/com.apple.mail/Data/msg.emlx",
        "Library/Mail/V10/inbox.mbox",
        "Applications/Tool.app/Contents/Resources/node_modules/dep/index.js",
        ".vscode/extensions/ext/node_modules/dep/index.js",
        "Library/Application Support/Code/node_modules/dep/index.js",
        "Documents/report.pdf",
        "Projects/web/src/main.ts",
    ];
    for f in must_stay {
        put(&h.join(f), &vec![3; 1_200_000]);
    }
    // a link inside the caches pointing outside home
    std::os::unix::fs::symlink(&outside, h.join("Library/Caches/escape")).unwrap();

    let opts = ScanOptions { home: Some(h.clone()), ..Default::default() };
    let r = scan(&h, &opts, &Progress::default());
    let junk = find_junk(&r, &h);
    let offered: Vec<String> = junk.iter().map(|e| e.path.strip_prefix(&h).unwrap().display().to_string()).collect();
    assert!(offered.contains(&"Library/Caches".to_string()), "{offered:?}");
    assert!(offered.contains(&"Projects/web/node_modules".to_string()), "{offered:?}");
    for bad in [".vscode", "Applications/Tool.app", "Library/Application Support/Code"] {
        assert!(!offered.iter().any(|o| o.starts_with(bad)), "{bad} offered: {offered:?}");
    }

    // tick everything, the way the Sweep tab builds targets
    let targets: Vec<Target> = junk
        .iter()
        .map(|e| {
            let whole = e.path.ends_with("node_modules");
            let keep = junk.iter().map(|o| o.path.clone()).filter(|p| p != &e.path && p.starts_with(&e.path)).collect();
            Target::junk(e.path.clone(), !whole, e.size, keep)
        })
        // and some forged junk targets the UI would never send
        .chain([
            Target::junk(h.join("Documents"), true, 1, vec![]),
            Target::junk(h.join("Applications/Tool.app/Contents/Resources/node_modules"), false, 1, vec![]),
            Target::junk(h.join(".ssh"), true, 1, vec![]),
        ])
        .collect();
    let report = purge(&targets, Mode::Permanent, &h);

    assert!(!h.join("Library/Caches/com.example.app").exists(), "regular cache emptied");
    assert!(!h.join("Projects/web/node_modules").exists(), "project node_modules removed");
    for f in must_stay {
        assert!(h.join(f).exists(), "{f} must survive; report: {report:?}");
    }
    assert!(outside.join("precious.txt").exists(), "link target outside home survives");
    assert!(h.join("Library/Caches").is_dir(), "the cache folder itself stays");
    assert!(report.skipped.len() >= 3, "forged targets refused: {:?}", report.skipped);

    fs::remove_dir_all(&h).unwrap();
    fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn duplicates_only_where_removing_a_copy_is_safe() {
    let h = fake_home("dups");
    let data = vec![7u8; 1_200_000];
    for f in [
        "Photos/a.jpg", "Photos/b.jpg",                       // offered
        "code/.git/objects/x", "code/.git/objects/y",         // never (.git)
        "Library/App/x.bin", "Library/App/y.bin",             // never (~/Library)
        "proj/node_modules/m/x", "proj/node_modules/n/x",     // never (dependencies)
        "Music/My.musiclibrary/a", "Music/My.musiclibrary/b", // never (inside a library)
    ] {
        put(&h.join(f), &data);
    }
    let opts = ScanOptions { home: Some(h.clone()), ..Default::default() };
    let r = scan(&h, &opts, &Progress::default());
    let cands: Vec<String> = r.dup_candidates.iter().map(|c| c.0.strip_prefix(&h).unwrap().display().to_string()).collect();
    assert_eq!(cands.len(), 2, "{cands:?}");
    assert!(cands.iter().all(|c| c.starts_with("Photos/")), "{cands:?}");
    fs::remove_dir_all(&h).unwrap();
}

#[test]
fn risky_picks_need_a_typed_confirmation() {
    let h = Path::new("/Users/me");
    let typed = |p: &str| warnings(Path::new(p), h).iter().any(|w| w.1);
    assert!(typed("/Users/me/Library/Mobile Documents/com~apple~Pages/a.pages"));
    assert!(typed("/Users/me/Pictures/Photos Library.photoslibrary"));
    assert!(typed("/Users/me/.tart/vms/sandbox/disk.img"));
    assert!(typed("/Users/me/Library/Application Support/MobileSync/Backup/0000"));
    assert!(!typed("/Users/me/Downloads/installer.dmg"));
}

/// Property check: thousands of generated paths, the guard never lets a blocked one through.
#[test]
fn guard_holds_for_generated_paths() {
    let home = Path::new("/Users/me");
    let heads = ["", "Library/Keychains", ".ssh", "Library/Mail", "Library/Containers/com.apple.x", "Library/Preferences/com.apple.y", "Library/Messages", "Library/Group Containers/group.com.apple.z"];
    let tails = ["", "a", "a/b", "../x", "c.db", "d/e/f.plist"];
    let roots = ["/", "/System/x", "/usr/lib/a", "/bin/sh", "/Library/Apple/x", "/private/etc/hosts", "/Users/other/x", "/opt/homebrew/bin/x", "/Volumes/Disk/x"];
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed as usize) % n
    };
    for _ in 0..5000 {
        let head = heads[rnd(heads.len())];
        let tail = tails[rnd(tails.len())];
        let p = home.join(head).join(tail);
        if !head.is_empty() || tail.contains("..") {
            assert!(protected(&p, home, false).is_some(), "let through: {}", p.display());
        }
        let r = Path::new(roots[rnd(roots.len())]).join(tail);
        assert!(protected(&r, home, false).is_some() || r.starts_with("/Applications"), "let through: {}", r.display());
    }
}

#[test]
fn a_parent_folder_of_a_repo_needs_typed_confirmation() {
    let h = fake_home("parent");
    put(&h.join("Code/app/.git/HEAD"), b"ref: refs/heads/main");
    put(&h.join("Pictures/Photos Library.photoslibrary/database/x.db"), b"x");
    let typed = |p: &Path| warnings(p, &h).iter().any(|w| w.1);
    assert!(typed(&h.join("Code")), "a folder holding a repo");
    assert!(typed(&h.join("Pictures")), "a folder holding a photo library");
    fs::remove_dir_all(&h).unwrap();
}
