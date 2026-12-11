//! The Visualizer map, in the style of the MaxSweep mockup: one panel per main
//! folder, big single-colour tiles inside, and in each big tile its own largest
//! items as smaller tiles plus a tidy grid of mini squares for the rest.
//! `layout` makes the rectangles, `render` paints them, `hit` finds what is under a point.
//! Pure maths and pixels: nothing here touches the disk.

use crate::category::PALETTE;
use crate::scan::Node;
use crate::treemap::squarify;

/// What a rectangle stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A top-level folder of the view: drawn with a header strip.
    Group,
    /// A folder tile, filled with the colour of what it mostly holds.
    Folder(u8),
    /// A file tile, with its palette colour.
    File(u8),
    /// Several small entries shown as a grid of mini squares.
    Rest(u8),
    /// A folder that fills almost all of its card ("Users / alex"): not drawn,
    /// its contents are shown straight inside the card.
    Pass,
}

/// Where an item comes from inside its parent folder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ref {
    Child(u32),
    Leaf(u32),
    None,
}

/// One laid-out rectangle, in device pixels. Items are stored depth-first:
/// the children of item `i` are the items `i+1 .. end`.
#[derive(Debug, Clone)]
pub struct Item {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub kind: Kind,
    pub depth: u16,
    /// Index of the parent item, or u32::MAX for top-level items.
    pub parent: u32,
    pub r: Ref,
    pub end: u32,
    pub size: u64,
    /// For `Rest`: how many entries were packed into it.
    pub n: u32,
}

/// Sizes that control the look, in device pixels.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    /// Height of a panel's header line.
    pub header: f32,
    /// Room for a tile's name and size before its sub-tiles start.
    pub label: f32,
    pub panel_gap: f32,
    pub tile_gap: f32,
    pub panel_radius: f32,
    pub radius: f32,
    /// Smallest side a tile or sub-tile may have; smaller ones join the mini grid.
    pub min_side: f32,
    /// Side of one mini square in the grids.
    pub cell: f32,
}

impl Style {
    /// The MaxSweep look at a given screen scale.
    pub fn at(scale: f32) -> Self {
        Style {
            header: 30.0 * scale,
            label: 48.0 * scale,
            panel_gap: 8.0 * scale,
            tile_gap: 4.0 * scale,
            panel_radius: 8.0 * scale,
            radius: 5.0 * scale,
            min_side: 44.0 * scale,
            cell: 13.0 * scale,
        }
    }
}

/// Most panels on screen, and most tiles in one panel; the rest are grouped.
const MAX_PANELS: usize = 7;
const MAX_TILES: usize = 14;
const MAX_SUBS: usize = 5;

/// An entry waiting to be placed: size, where it comes from, is it free space.
type Entry = (u64, Ref, bool);

/// Folders and files of `node`, biggest first (both lists are already sorted).
fn entries_of(node: &Node) -> Vec<Entry> {
    let mut out = Vec::with_capacity(node.children.len() + node.leaves.len());
    let (mut a, mut b) = (0, 0);
    while a < node.children.len() || b < node.leaves.len() {
        let take_dir = match (node.children.get(a), node.leaves.get(b)) {
            (Some(d), Some(f)) => d.size >= f.size,
            (Some(_), None) => true,
            _ => false,
        };
        if take_dir {
            out.push((node.children[a].size, Ref::Child(a as u32), false));
            a += 1;
        } else {
            out.push((node.leaves[b].size, Ref::Leaf(b as u32), false));
            b += 1;
        }
    }
    out.retain(|e| e.0 > 0);
    out
}

/// Colour of the biggest thing inside a folder (follows the biggest entry down).
pub fn dominant_color(node: &Node) -> u8 {
    let mut n = node;
    for _ in 0..24 {
        match (n.children.first(), n.leaves.first()) {
            (Some(d), Some(f)) if f.size >= d.size => return f.color,
            (Some(d), _) => n = d,
            (None, Some(f)) => return f.color,
            (None, None) => break,
        }
    }
    8
}

/// Lay out `view` (the folder on screen) in a `w` x `h` pixel box.
pub fn layout(view: &Node, w: f32, h: f32, st: Style) -> Vec<Item> {
    let mut items = Vec::new();
    let entries = capped(entries_of(view), MAX_PANELS);
    let sizes: Vec<u64> = entries.iter().map(|e| e.0).collect();
    let g = st.panel_gap / 2.0;
    for (e, rc) in entries.iter().zip(squarify(&sizes, w as f64, h as f64)) {
        let (x, y, pw, ph) = (rc.x as f32 + g, rc.y as f32 + g, rc.w as f32 - 2.0 * g, rc.h as f32 - 2.0 * g);
        if pw < 2.0 || ph < 2.0 {
            continue;
        }
        let idx = items.len();
        let base = Item { x, y, w: pw, h: ph, kind: Kind::Group, depth: 1, parent: u32::MAX, r: e.1, end: 0, size: e.0, n: 0 };
        match e.1 {
            Ref::Child(i) => {
                items.push(base.clone());
                // "Users / alex": walk through folders that fill almost the whole panel.
                let (mut shown, mut holder) = (&view.children[i as usize], idx as u32);
                let mut passes = Vec::new();
                while passes.len() < 3 {
                    match shown.children.first() {
                        Some(d) if d.size as f64 >= shown.size as f64 * 0.8 && !d.children.is_empty() => {
                            let pi = items.len();
                            items.push(Item { kind: Kind::Pass, parent: holder, r: Ref::Child(0), ..base.clone() });
                            passes.push(pi);
                            holder = pi as u32;
                            shown = d;
                        }
                        _ => break,
                    }
                }
                let pad = st.tile_gap * 2.0;
                let inner = (x + pad, y + st.header, pw - 2.0 * pad, ph - st.header - pad);
                if inner.2 > 8.0 && inner.3 > 8.0 {
                    tiles(shown, inner, holder, &mut items, st);
                }
                for pi in passes {
                    items[pi].end = items.len() as u32;
                }
                items[idx].end = items.len() as u32;
            }
            // a big file straight at this level is a panel-sized tile of its own
            Ref::Leaf(i) => items.push(Item { kind: Kind::File(view.leaves[i as usize].color), end: idx as u32 + 1, ..base }),
            Ref::None => {
                // a panel for the smallest folders: its grid sits below a header line
                let n = (view.children.len() + view.leaves.len()).saturating_sub(MAX_PANELS - 1) as u32;
                items.push(Item { kind: Kind::Group, r: Ref::None, end: idx as u32 + 2, n, ..base.clone() });
                let pad = st.tile_gap * 2.0;
                items.push(Item {
                    x: x + pad, y: y + st.header, w: (pw - 2.0 * pad).max(1.0), h: (ph - st.header - pad).max(1.0),
                    kind: Kind::Rest(9), depth: 2, parent: idx as u32, end: idx as u32 + 2, n, ..base
                });
            }
        }
    }
    items
}

/// Keep the `max` biggest entries; the rest become one grouped entry.
fn capped(mut entries: Vec<Entry>, max: usize) -> Vec<Entry> {
    if entries.len() > max {
        let rest: u64 = entries[max - 1..].iter().map(|e| e.0).sum();
        entries.truncate(max - 1);
        entries.push((rest, Ref::None, false));
    }
    entries
}

/// The big tiles inside a panel.
fn tiles(node: &Node, r: (f32, f32, f32, f32), parent: u32, items: &mut Vec<Item>, st: Style) {
    let mut entries = capped(entries_of(node), MAX_TILES);
    // tiles that would be too small go into the grouped entry
    let total: u64 = entries.iter().map(|e| e.0).sum();
    let scale = (r.2 * r.3) as f64 / total.max(1) as f64;
    let min_area = (st.min_side * st.min_side) as f64;
    if let Some(cut) = entries.iter().position(|e| e.1 != Ref::None && (e.0 as f64 * scale) < min_area) {
        let rest: u64 = entries[cut..].iter().map(|e| e.0).sum();
        entries.truncate(cut);
        entries.push((rest, Ref::None, false));
    }
    let hidden = (node.children.len() + node.leaves.len()).saturating_sub(entries.len() - 1) as u32;
    let sizes: Vec<u64> = entries.iter().map(|e| e.0).collect();
    let g = st.tile_gap / 2.0;
    for (e, rc) in entries.iter().zip(squarify(&sizes, r.2 as f64, r.3 as f64)) {
        let (x, y, w, h) = (r.0 + rc.x as f32 + g, r.1 + rc.y as f32 + g, rc.w as f32 - 2.0 * g, rc.h as f32 - 2.0 * g);
        if w < 2.0 || h < 2.0 {
            continue;
        }
        let idx = items.len();
        let base = Item { x, y, w, h, kind: Kind::Rest(9), depth: 2, parent, r: e.1, end: idx as u32 + 1, size: e.0, n: 0 };
        match e.1 {
            Ref::Child(i) => {
                let child = &node.children[i as usize];
                let color = dominant_color(child);
                items.push(Item { kind: Kind::Folder(color), ..base });
                // room for sub-tiles below the name?
                let inner = (x + st.tile_gap * 2.0, y + st.label, w - st.tile_gap * 4.0, h - st.label - st.tile_gap * 2.0);
                if inner.2 >= st.cell * 3.0 && inner.3 >= st.cell * 2.0 {
                    subs(child, inner, idx as u32, color, items, st);
                }
                items[idx].end = items.len() as u32;
            }
            Ref::Leaf(i) => items.push(Item { kind: Kind::File(node.leaves[i as usize].color), ..base }),
            Ref::None => items.push(Item { kind: Kind::Rest(dominant_color(node)), n: hidden, ..base }),
        }
    }
}

/// Inside a big tile: its largest items as smaller tiles, the rest as a mini grid.
/// Everything takes the tile's own colour so the tile reads as one thing.
fn subs(node: &Node, r: (f32, f32, f32, f32), parent: u32, color: u8, items: &mut Vec<Item>, st: Style) {
    let entries = entries_of(node);
    if entries.is_empty() {
        return;
    }
    let total: u64 = entries.iter().map(|e| e.0).sum();
    let scale = (r.2 * r.3) as f64 / total.max(1) as f64;
    let min_area = (st.min_side * st.min_side) as f64 * 0.8;
    let keep = entries.iter().take(MAX_SUBS).take_while(|e| (e.0 as f64 * scale) >= min_area).count();
    let mut list: Vec<Entry> = entries[..keep].to_vec();
    let rest: u64 = entries[keep..].iter().map(|e| e.0).sum();
    if rest > 0 {
        list.push((rest, Ref::None, false));
    }
    let sizes: Vec<u64> = list.iter().map(|e| e.0).collect();
    let g = st.tile_gap / 2.0;
    for (e, rc) in list.iter().zip(squarify(&sizes, r.2 as f64, r.3 as f64)) {
        let (x, y, w, h) = (r.0 + rc.x as f32 + g, r.1 + rc.y as f32 + g, rc.w as f32 - 2.0 * g, rc.h as f32 - 2.0 * g);
        if w < 2.0 || h < 2.0 {
            continue;
        }
        let end = items.len() as u32 + 1;
        let n = (entries.len() - keep) as u32;
        let kind = match e.1 {
            Ref::Child(_) => Kind::Folder(color),
            Ref::Leaf(_) => Kind::File(color),
            Ref::None => Kind::Rest(color),
        };
        items.push(Item { x, y, w, h, kind, depth: 3, parent, r: e.1, end, size: e.0, n: if e.1 == Ref::None { n } else { 0 } });
    }
}

/// The deepest item under (x, y), walking down the tree instead of the whole list.
pub fn hit(items: &[Item], x: f32, y: f32) -> Option<usize> {
    let (mut i, mut end, mut found) = (0usize, items.len(), None);
    while i < end {
        let it = &items[i];
        if x >= it.x && x < it.x + it.w && y >= it.y && y < it.y + it.h {
            found = Some(i);
            end = it.end as usize;
            i += 1;
        } else {
            i = it.end as usize;
        }
    }
    found
}

/// Child indices from the view folder down to `item`'s folder entry, plus the
/// final reference (folder or file). Lets the app turn an item into a path.
pub fn chain(items: &[Item], mut item: usize) -> Vec<Ref> {
    let mut refs = Vec::new();
    loop {
        refs.push(items[item].r);
        let p = items[item].parent;
        if p == u32::MAX {
            break;
        }
        item = p as usize;
    }
    refs.reverse();
    refs
}

/// Paint the map into a `w` x `h` RGBA buffer (opaque).
pub fn render(items: &[Item], w: usize, h: usize, st: Style) -> Vec<u8> {
    let mut px = vec![0u8; w * h * 4];
    rrect(&mut px, w, h, (0.0, 0.0, w as f32, h as f32), 0.0, |_, _| [10, 10, 13]);
    for it in items {
        let r = (it.x, it.y, it.w, it.h);
        // sub-tiles are a deeper shade of their tile: reads as one thing, white text stays clear
        let tone = if it.depth >= 3 { 0.82 } else { 1.0 };
        match it.kind {
            Kind::Group => {
                rrect(&mut px, w, h, r, st.panel_radius, |_, _| [18, 19, 24]);
                ring(&mut px, w, h, r, st.panel_radius, [36, 37, 44]);
            }
            Kind::Pass => {}
            Kind::Folder(c) | Kind::File(c) => tile(&mut px, w, h, r, st.radius, shade(PALETTE[c as usize], tone)),
            Kind::Rest(c) => {
                let base = PALETTE[c as usize];
                if it.depth <= 2 {
                    // a tile of its own: dark tint of the colour behind the grid
                    rrect(&mut px, w, h, r, st.radius, |_, _| shade(base, 0.32));
                }
                minigrid(&mut px, w, h, r, st, shade(base, tone * 0.92));
            }
        }
    }
    px
}

/// A tidy grid of mini rounded squares; every few squares carry a faint "+".
fn minigrid(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), st: Style, c: [u8; 3]) {
    let cell = st.cell.min(r.2).min(r.3).max(3.0);
    let gap = (cell * 0.3).max(1.5);
    let cols = ((r.2 + gap) / (cell + gap)).floor().max(1.0) as usize;
    let rows = ((r.3 + gap) / (cell + gap)).floor().max(1.0) as usize;
    let ox = r.0 + (r.2 - (cols as f32 * (cell + gap) - gap)) / 2.0;
    let oy = r.1 + (r.3 - (rows as f32 * (cell + gap) - gap)) / 2.0;
    let base = (c[0], c[1], c[2]);
    let plus = shade(base, 1.45);
    for row in 0..rows {
        for col in 0..cols {
            let sq = (ox + col as f32 * (cell + gap), oy + row as f32 * (cell + gap), cell, cell);
            rrect(px, w, h, sq, cell * 0.22, |_, v| shade(base, 1.06 - 0.2 * v));
            if (row * 7 + col * 3) % 5 == 0 && cell >= 9.0 {
                // faint "+" in the middle of the square
                let (cx, cy, arm) = (sq.0 + cell / 2.0, sq.1 + cell / 2.0, cell * 0.22);
                let t = (cell * 0.08).max(1.0);
                rrect(px, w, h, (cx - arm, cy - t / 2.0, arm * 2.0, t), 0.0, |_, _| plus);
                rrect(px, w, h, (cx - t / 2.0, cy - arm, t, arm * 2.0), 0.0, |_, _| plus);
            }
        }
    }
}

fn shade(c: (u8, u8, u8), k: f32) -> [u8; 3] {
    let f = |v: u8| (v as f32 * k).clamp(0.0, 255.0) as u8;
    [f(c.0), f(c.1), f(c.2)]
}

fn put(px: &mut [u8], w: usize, x: usize, y: usize, c: [u8; 3]) {
    let i = (y * w + x) * 4;
    px[i] = c[0];
    px[i + 1] = c[1];
    px[i + 2] = c[2];
    px[i + 3] = 255;
}

/// Is (x, y) inside a rounded rect (x0..x1, y0..y1, radius rad)?
fn inside(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, rad: f32) -> bool {
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let rad = rad.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0).max(0.0);
    let cx = x.clamp(x0 + rad, x1 - rad);
    let cy = y.clamp(y0 + rad, y1 - rad);
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= rad * rad
}

/// Fill a rounded rect; `color(u, v)` gets the position inside it (0..1).
fn rrect(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), rad: f32, color: impl Fn(f32, f32) -> [u8; 3]) {
    let (x0, y0, x1, y1) = (r.0, r.1, r.0 + r.2, r.1 + r.3);
    let rad = rad.min(r.2 / 2.0).min(r.3 / 2.0).max(0.0);
    let (ix0, iy0) = (x0.floor().max(0.0) as usize, y0.floor().max(0.0) as usize);
    let (ix1, iy1) = ((x1.ceil().max(0.0) as usize).min(w), (y1.ceil().max(0.0) as usize).min(h));
    for y in iy0..iy1 {
        let fy = y as f32 + 0.5;
        let v = ((fy - y0) / r.3).clamp(0.0, 1.0);
        for x in ix0..ix1 {
            let fx = x as f32 + 0.5;
            if fx < x0 || fx > x1 || fy < y0 || fy > y1 || !inside(fx, fy, x0, y0, x1, y1, rad) {
                continue;
            }
            put(px, w, x, y, color((fx - x0) / r.2, v));
        }
    }
}

/// A 1px rounded outline.
fn ring(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), rad: f32, c: [u8; 3]) {
    let (x0, y0, x1, y1) = (r.0, r.1, r.0 + r.2, r.1 + r.3);
    let rad = rad.min(r.2 / 2.0).min(r.3 / 2.0).max(0.0);
    let (ix0, iy0) = (x0.floor().max(0.0) as usize, y0.floor().max(0.0) as usize);
    let (ix1, iy1) = ((x1.ceil().max(0.0) as usize).min(w), (y1.ceil().max(0.0) as usize).min(h));
    for y in iy0..iy1 {
        let fy = y as f32 + 0.5;
        for x in ix0..ix1 {
            let fx = x as f32 + 0.5;
            if inside(fx, fy, x0, y0, x1, y1, rad) && !inside(fx, fy, x0 + 1.0, y0 + 1.0, x1 - 1.0, y1 - 1.0, (rad - 1.0).max(0.0)) {
                put(px, w, x, y, c);
            }
        }
    }
}

/// A file tile: glassy top-to-bottom gradient with a light rim on top.
fn tile(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), rad: f32, c: [u8; 3]) {
    let base = (c[0], c[1], c[2]);
    let big = r.2 > 8.0 && r.3 > 8.0;
    let rad = if big { rad.min(r.2 / 4.0).min(r.3 / 4.0) } else { 0.0 };
    rrect(px, w, h, r, rad, |_, v| shade(base, 1.12 - 0.28 * v));
    if big {
        ring(px, w, h, r, rad, shade(base, 1.35));
    }
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::Leaf;
    use crate::Category;

    fn file(name: &str, size: u64) -> Leaf {
        Leaf { name: name.into(), size, cat: Category::Video, color: 0 }
    }

    #[test]
    fn panels_tiles_and_hits() {
        let mut games = Node { name: "Games".into(), ..Default::default() };
        games.leaves = (0..30).map(|i| file(&format!("f{i}.bin"), 1000 - i * 10)).collect();
        games.size = games.leaves.iter().map(|l| l.size).sum();
        let mut user = Node { name: "alex".into(), size: games.size, ..Default::default() };
        user.children = vec![games];
        let mut users = Node { name: "Users".into(), size: user.size, ..Default::default() };
        users.children = vec![user];
        let mut root = Node { name: "/".into(), size: users.size + 500, ..Default::default() };
        root.children = vec![users];
        root.leaves = vec![file("big.mov", 500)];

        let st = Style::at(1.0);
        let items = layout(&root, 1200.0, 500.0, st);
        assert_eq!(items[0].kind, Kind::Group, "Users is a panel");
        assert!(items.iter().any(|i| i.kind == Kind::Pass), "Users / alex collapses");
        let games_tile = items.iter().position(|i| matches!(i.kind, Kind::Folder(_)) && i.depth == 2).unwrap();
        // every child of a tile stays inside it
        let t = &items[games_tile];
        for it in &items[games_tile + 1..t.end as usize] {
            assert!(it.x >= t.x - 0.01 && it.y >= t.y - 0.01 && it.x + it.w <= t.x + t.w + 0.01 && it.y + it.h <= t.y + t.h + 0.01);
        }
        // the small files end up in a mini grid
        assert!(items.iter().any(|i| matches!(i.kind, Kind::Rest(_)) && i.n > 0));
        // clicking the centre of the Games tile's name area returns the Games folder
        let (cx, cy) = (t.x + 10.0, t.y + 10.0);
        let hit_i = hit(&items, cx, cy).unwrap();
        assert_eq!(chain(&items, hit_i), vec![Ref::Child(0), Ref::Child(0), Ref::Child(0)]);
        assert_eq!(render(&items, 1200, 500, st).len(), 1200 * 500 * 4);
    }
}
