//! Prints installed apps and their leftovers. Read-only.
//! cargo run -p maxsweep-core --example apps --release
fn main() {
    let home = dirs::home_dir().unwrap();
    let t = std::time::Instant::now();
    let apps = maxsweep_core::apps::list_apps(None, &home);
    let orphans = maxsweep_core::apps::find_orphans(&apps, None, &home);
    println!("{} apps, {} orphans in {:?}", apps.len(), orphans.len(), t.elapsed());
    for a in apps.iter().take(8) {
        println!(
            "{:<28} {:>9}  bundle {:>9}  used {:<14} leftovers {}",
            a.name,
            maxsweep_core::format::size(a.footprint()),
            maxsweep_core::format::size(a.size),
            maxsweep_core::format::age(a.last_used),
            a.leftovers.len()
        );
    }
    for o in orphans.iter().take(5) {
        println!("orphan {:>9}  {}", maxsweep_core::format::size(o.size), maxsweep_core::format::tilde(&o.path));
    }
}
