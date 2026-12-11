//! WizTree-style nested treemap: every file is its own rectangle inside its
//! folder. `layout` turns a scan tree into rectangles (down to pixel size),
//! `render` paints them into an RGBA buffer, `hit` finds what is under a point.
//! Pure maths and pixels: nothing here touches the disk.

use crate::category::Category;
use crate::scan::Node;
use crate::treemap::squarify;

/// What a rectangle stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A top-level folder of the view: drawn with a header strip.
    Group,
    /// A folder deeper down.
    Dir,
    File(Category),
    /// Many entries too small to see, merged into one block.
    Rest,
    /// Free space on the drive (only at the top level).
    Free,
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
}

/// Sizes that control the look, in device pixels.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    /// Height of a top-level folder's header strip.
    pub header: f32,
    /// Gap around folders.
    pub pad: f32,
    /// Entries smaller than this many square pixels are merged.
    pub min_area: f32,
}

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

/// Lay out `view` in a `w` x `h` pixel box. `free` adds a Free Space block.
pub fn layout(view: &Node, free: Option<u64>, w: f32, h: f32, st: Style) -> Vec<Item> {
    let mut items = Vec::new();
    let mut entries = entries_of(view);
    if let Some(f) = free.filter(|f| *f > 0) {
        entries.push((f, Ref::None, true)); // last, so it lands bottom-right
    }
    place(view, entries, (0.0, 0.0, w, h), 1, u32::MAX, &mut items, st);
    items
}

fn place(node: &Node, mut entries: Vec<Entry>, r: (f32, f32, f32, f32), depth: u16, parent: u32, items: &mut Vec<Item>, st: Style) {
    let (x, y, w, h) = r;
    if entries.is_empty() || w < 1.0 || h < 1.0 {
        return;
    }
    // Merge everything too small to see into one "rest" block.
    let total: u64 = entries.iter().map(|e| e.0).sum();
    let scale = (w * h) as f64 / total.max(1) as f64;
    if let Some(cut) = entries.iter().position(|e| !e.2 && (e.0 as f64 * scale) < st.min_area as f64) {
        let rest: u64 = entries[cut..].iter().filter(|e| !e.2).map(|e| e.0).sum();
        let free: Vec<Entry> = entries[cut..].iter().filter(|e| e.2).cloned().collect();
        entries.truncate(cut);
        if rest > 0 {
            entries.push((rest, Ref::None, false));
        }
        entries.extend(free);
    }
    let sizes: Vec<u64> = entries.iter().map(|e| e.0).collect();
    let rects = squarify(&sizes, w as f64, h as f64);
    for (e, rc) in entries.iter().zip(rects) {
        let (rx, ry, rw, rh) = (x + rc.x as f32, y + rc.y as f32, rc.w as f32, rc.h as f32);
        if rw < 0.5 || rh < 0.5 {
            continue;
        }
        let base = Item { x: rx, y: ry, w: rw, h: rh, kind: Kind::Rest, depth, parent, r: e.1, end: 0, size: e.0 };
        match e.1 {
            Ref::Child(i) => {
                let child = &node.children[i as usize];
                let idx = items.len();
                let group = depth == 1 && rh > st.header * 2.0 && rw > st.header * 2.0;
                items.push(Item { kind: if group { Kind::Group } else { Kind::Dir }, ..base });
                // Clear gaps near the top, hairlines deeper down (deep trees would
                // otherwise turn into black frames).
                let pad = if depth <= 2 { st.pad } else { st.pad * 0.34 };
                let top = if group { st.header } else { pad };
                let inner = (rx + pad, ry + top, rw - 2.0 * pad, rh - top - pad);
                if inner.2 >= 2.0 && inner.3 >= 2.0 {
                    place(child, entries_of(child), inner, depth + 1, idx as u32, items, st);
                }
                items[idx].end = items.len() as u32;
            }
            Ref::Leaf(i) => {
                let cat = node.leaves[i as usize].cat;
                let end = items.len() as u32 + 1;
                items.push(Item { kind: Kind::File(cat), end, ..base });
            }
            Ref::None => {
                let end = items.len() as u32 + 1;
                items.push(Item { kind: if e.2 { Kind::Free } else { Kind::Rest }, end, ..base });
            }
        }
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

/// Paint `items` into a `w` x `h` RGBA buffer (premultiplied, opaque).
pub fn render(items: &[Item], w: usize, h: usize, st: Style) -> Vec<u8> {
    let mut px = vec![0u8; w * h * 4];
    fill(&mut px, w, h, (0.0, 0.0, w as f32, h as f32), [10, 10, 13]);
    for it in items {
        let r = (it.x, it.y, it.w, it.h);
        match it.kind {
            Kind::Group => {
                fill(&mut px, w, h, r, [18, 18, 23]);
                fill(&mut px, w, h, (it.x, it.y, it.w, st.header), [24, 24, 31]);
                outline(&mut px, w, h, r, [40, 40, 50]);
            }
            Kind::Dir => fill(&mut px, w, h, r, [12, 12, 16]),
            Kind::File(c) => {
                let (cr, cg, cb) = c.rgb();
                cushion(&mut px, w, h, r, [cr, cg, cb]);
            }
            Kind::Rest => cushion(&mut px, w, h, r, [70, 70, 82]),
            Kind::Free => {
                fill(&mut px, w, h, r, [14, 14, 18]);
                grid(&mut px, w, h, r, st.header * 0.5, [26, 26, 33]);
                outline(&mut px, w, h, r, [40, 40, 50]);
            }
        }
    }
    px
}

/// Integer pixel bounds of a float rect, clipped to the buffer.
fn bounds(w: usize, h: usize, r: (f32, f32, f32, f32)) -> (usize, usize, usize, usize) {
    let x0 = r.0.round().max(0.0) as usize;
    let y0 = r.1.round().max(0.0) as usize;
    let x1 = ((r.0 + r.2).round().max(0.0) as usize).min(w);
    let y1 = ((r.1 + r.3).round().max(0.0) as usize).min(h);
    (x0, y0, x1.max(x0), y1.max(y0))
}

fn put(px: &mut [u8], w: usize, x: usize, y: usize, c: [u8; 3]) {
    let i = (y * w + x) * 4;
    px[i] = c[0];
    px[i + 1] = c[1];
    px[i + 2] = c[2];
    px[i + 3] = 255;
}

fn fill(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), c: [u8; 3]) {
    let (x0, y0, x1, y1) = bounds(w, h, r);
    for y in y0..y1 {
        for x in x0..x1 {
            put(px, w, x, y, c);
        }
    }
}

fn outline(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), c: [u8; 3]) {
    let (x0, y0, x1, y1) = bounds(w, h, r);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for x in x0..x1 {
        put(px, w, x, y0, c);
        put(px, w, x, y1 - 1, c);
    }
    for y in y0..y1 {
        put(px, w, x0, y, c);
        put(px, w, x1 - 1, y, c);
    }
}

fn grid(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), step: f32, c: [u8; 3]) {
    let (x0, y0, x1, y1) = bounds(w, h, r);
    let step = step.max(4.0) as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            if (x - x0) % step == 0 || (y - y0) % step == 0 {
                put(px, w, x, y, c);
            }
        }
    }
}

/// A file tile: lighter towards the top-left, darker bottom-right, thin dark edge.
fn cushion(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), c: [u8; 3]) {
    let (x0, y0, x1, y1) = bounds(w, h, r);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (fw, fh) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let edge = fw >= 3.0 && fh >= 3.0;
    for y in y0..y1 {
        let v = (y - y0) as f32 / fh;
        for x in x0..x1 {
            if edge && (x == x1 - 1 || y == y1 - 1) {
                put(px, w, x, y, [8, 8, 11]);
                continue;
            }
            let u = (x - x0) as f32 / fw;
            let k = 1.12 - 0.32 * (0.35 * u + 0.65 * v);
            let s = |ch: u8| ((ch as f32 * k).min(255.0)) as u8;
            put(px, w, x, y, [s(c[0]), s(c[1]), s(c[2])]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::Leaf;

    fn file(name: &str, size: u64) -> Leaf {
        Leaf { name: name.into(), size, cat: Category::Video }
    }

    #[test]
    fn every_file_gets_a_rect_inside_its_folder() {
        let mut movies = Node { name: "Movies".into(), ..Default::default() };
        movies.leaves = vec![file("a.mov", 600), file("b.mov", 300)];
        movies.size = 900;
        let mut root = Node { name: "/".into(), ..Default::default() };
        root.leaves = vec![file("c.mov", 100)];
        root.children = vec![movies];
        root.size = 1000;

        let st = Style { header: 20.0, pad: 2.0, min_area: 1.0 };
        let items = layout(&root, Some(500), 600.0, 400.0, st);
        let files: Vec<&Item> = items.iter().filter(|i| matches!(i.kind, Kind::File(_))).collect();
        assert_eq!(files.len(), 3, "all three files are drawn");
        assert!(items.iter().any(|i| i.kind == Kind::Free));

        let group = items.iter().position(|i| i.kind == Kind::Group).unwrap();
        let g = &items[group];
        for it in &items[group + 1..g.end as usize] {
            assert!(it.x >= g.x && it.y >= g.y + st.header - 0.01);
            assert!(it.x + it.w <= g.x + g.w + 0.01 && it.y + it.h <= g.y + g.h + 0.01);
        }
        // Clicking in the middle of a file returns that file, with its chain.
        let a = items.iter().position(|i| i.r == Ref::Leaf(0) && i.parent == group as u32).unwrap();
        let (cx, cy) = (items[a].x + items[a].w / 2.0, items[a].y + items[a].h / 2.0);
        assert_eq!(hit(&items, cx, cy), Some(a));
        assert_eq!(chain(&items, a), vec![Ref::Child(0), Ref::Leaf(0)]);

        let px = render(&items, 600, 400, st);
        assert_eq!(px.len(), 600 * 400 * 4);
    }
}
