//! WizTree-style nested treemap: every file is its own rectangle inside its
//! folder. `layout` turns a scan tree into rectangles (down to pixel size),
//! `render` paints them into an RGBA buffer, `hit` finds what is under a point.
//! Pure maths and pixels: nothing here touches the disk.

use crate::category::PALETTE;
use crate::scan::Node;
use crate::treemap::squarify;

/// What a rectangle stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A top-level folder of the view: drawn with a header strip.
    Group,
    /// A folder shown with its contents inside (second level of a card).
    Dir(u8),
    /// A folder shown as one tile (deeper than the view shows); double-click opens it.
    Folder(u8),
    /// A file, with its palette colour.
    File(u8),
    /// Many entries too small to draw, packed into one block of mini squares.
    Rest(u8),
    /// Free space on the drive (only at the top level).
    Free,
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
    /// Height of a top-level folder's header strip.
    pub header: f32,
    /// Space between top-level cards.
    pub card_gap: f32,
    /// Space between tiles.
    pub gap: f32,
    /// Corner radius of cards and of tiles.
    pub card_radius: f32,
    pub radius: f32,
    /// Entries whose tile would be smaller than this (side, in px) are packed.
    pub min_side: f32,
    /// Room for a folder's name at the top of a second-level folder tile.
    pub label: f32,
    /// How many folder levels a card shows (1 = cards only).
    pub max_depth: u16,
}

impl Style {
    /// The MaxSweep look at a given screen scale.
    pub fn at(scale: f32) -> Self {
        Style {
            header: 26.0 * scale,
            card_gap: 8.0 * scale,
            gap: 3.0 * scale,
            card_radius: 8.0 * scale,
            radius: 4.0 * scale,
            min_side: 26.0 * scale,
            label: 40.0 * scale,
            max_depth: 3,
        }
    }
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

/// Lay out `view` in a `w` x `h` pixel box. `free` adds a Free Space column.
pub fn layout(view: &Node, free: Option<u64>, w: f32, h: f32, st: Style) -> Vec<Item> {
    let mut items = Vec::new();
    let entries = entries_of(view);
    let mut used_w = w;
    if let Some(f) = free.filter(|f| *f > 0) {
        // A slim column on the right, like the mockup: never more than 14% of the width.
        let share = f as f64 / (f + view.size).max(1) as f64;
        let fw = (w as f64 * share).min(w as f64 * 0.14).max(w as f64 * 0.06) as f32;
        used_w = w - fw;
        let g = st.card_gap / 2.0;
        items.push(Item {
            x: used_w + g, y: g, w: fw - 2.0 * g, h: h - 2.0 * g, kind: Kind::Free, depth: 1,
            parent: u32::MAX, r: Ref::None, end: 0, size: f, n: 0,
        });
        items[0].end = 1;
    }
    place(view, entries, (0.0, 0.0, used_w, h), 1, u32::MAX, &mut items, st);
    // Keep the Free column last so it draws on top of nothing and hit-tests last.
    if free.is_some() && !items.is_empty() {
        let f = items.remove(0);
        for it in items.iter_mut() {
            if it.parent != u32::MAX {
                it.parent -= 1;
            }
            it.end -= 1;
        }
        let n = items.len() as u32;
        items.push(Item { end: n + 1, ..f });
    }
    items
}

fn place(node: &Node, mut entries: Vec<Entry>, r: (f32, f32, f32, f32), depth: u16, parent: u32, items: &mut Vec<Item>, st: Style) {
    let (x, y, w, h) = r;
    if entries.is_empty() || w < 2.0 || h < 2.0 {
        return;
    }
    // Pack everything whose tile would be too small into one "rest" block.
    let total: u64 = entries.iter().map(|e| e.0).sum();
    let scale = (w * h) as f64 / total.max(1) as f64;
    let min_area = (st.min_side * st.min_side) as f64;
    let mut rest = (0u64, 0u32, 9u8);
    if let Some(cut) = entries.iter().position(|e| (e.0 as f64 * scale) < min_area) {
        // the packed block takes the colour of the biggest thing inside it
        rest.2 = match entries[cut].1 {
            Ref::Leaf(i) => node.leaves[i as usize].color,
            Ref::Child(i) => dominant_color(&node.children[i as usize]),
            Ref::None => 9,
        };
        rest.0 = entries[cut..].iter().map(|e| e.0).sum();
        rest.1 = (entries.len() - cut) as u32;
        entries.truncate(cut);
        entries.push((rest.0, Ref::None, false));
    }
    let sizes: Vec<u64> = entries.iter().map(|e| e.0).collect();
    let rects = squarify(&sizes, w as f64, h as f64);
    for (e, rc) in entries.iter().zip(rects) {
        let (rx, ry, rw, rh) = (x + rc.x as f32, y + rc.y as f32, rc.w as f32, rc.h as f32);
        if rw < 1.0 || rh < 1.0 {
            continue;
        }
        // Top-level cards keep a wider gap than tiles.
        let g = if depth == 1 { st.card_gap / 2.0 } else { st.gap / 2.0 };
        let (tx, ty, tw, th) = (rx + g, ry + g, (rw - 2.0 * g).max(1.0), (rh - 2.0 * g).max(1.0));
        let base = Item { x: tx, y: ty, w: tw, h: th, kind: Kind::Rest(rest.2), depth, parent, r: e.1, end: 0, size: e.0, n: 0 };
        match e.1 {
            Ref::Child(i) => {
                let child = &node.children[i as usize];
                let idx = items.len();
                let color = dominant_color(child);
                let card = depth == 1 && th > st.header * 2.0 && tw > st.header * 2.0;
                let open = card || (depth < st.max_depth && tw > st.min_side * 2.5 && th > st.label + st.min_side);
                let kind = if card { Kind::Group } else if open { Kind::Dir(color) } else { Kind::Folder(color) };
                items.push(Item { kind, ..base });
                if open {
                    let top = if card { st.header } else { st.label };
                    let inset = st.gap * 1.5;
                    let inner = (tx + inset, ty + top, tw - 2.0 * inset, th - top - inset);
                    // Skip through folders that are almost the whole card (Users -> alex).
                    let (mut shown, mut holder) = (child, idx as u32);
                    let mut passes = Vec::new();
                    if card {
                        while passes.len() < 3 {
                            match shown.children.first() {
                                Some(d) if d.size as f64 >= shown.size as f64 * 0.8 && !d.children.is_empty() => {
                                    let pi = items.len();
                                    items.push(Item { kind: Kind::Pass, parent: holder, r: Ref::Child(0), depth, end: 0, ..base });
                                    passes.push(pi);
                                    holder = pi as u32;
                                    shown = d;
                                }
                                _ => break,
                            }
                        }
                    }
                    if inner.2 >= 4.0 && inner.3 >= 4.0 {
                        place(shown, entries_of(shown), inner, depth + 1, holder, items, st);
                    }
                    for pi in passes {
                        items[pi].end = items.len() as u32;
                    }
                }
                items[idx].end = items.len() as u32;
            }
            Ref::Leaf(i) => {
                let color = node.leaves[i as usize].color;
                let end = items.len() as u32 + 1;
                items.push(Item { kind: Kind::File(color), end, ..base });
            }
            Ref::None => {
                let end = items.len() as u32 + 1;
                items.push(Item { kind: Kind::Rest(rest.2), end, n: rest.1, ..base });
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

/// Paint `items` into a `w` x `h` RGBA buffer (opaque).
pub fn render(items: &[Item], w: usize, h: usize, st: Style) -> Vec<u8> {
    let mut px = vec![0u8; w * h * 4];
    rrect(&mut px, w, h, (0.0, 0.0, w as f32, h as f32), 0.0, |_, _| [10, 10, 13]);
    for (i, it) in items.iter().enumerate() {
        let r = (it.x, it.y, it.w, it.h);
        match it.kind {
            Kind::Group => {
                rrect(&mut px, w, h, r, st.card_radius, |_, _| [21, 21, 27]);
                ring(&mut px, w, h, r, st.card_radius, [38, 38, 47]);
            }
            Kind::Dir(c) => {
                // a folder tile: deep tint of its colour, children sit inside
                let [r0, g0, b0] = shade(PALETTE[c as usize], 0.42);
                rrect(&mut px, w, h, r, st.radius, |_, v| shade((r0, g0, b0), 1.08 - 0.16 * v));
                ring(&mut px, w, h, r, st.radius, shade(PALETTE[c as usize], 0.75));
            }
            Kind::File(c) | Kind::Folder(c) => {
                // small lightness change per tile so neighbours of one type stay distinct
                let jitter = 0.92 + 0.16 * ((i as u32).wrapping_mul(2654435761) >> 28) as f32 / 15.0;
                tile(&mut px, w, h, r, st.radius, shade(PALETTE[c as usize], jitter));
            }
            Kind::Rest(c) => {
                let base = PALETTE[c as usize];
                rrect(&mut px, w, h, r, st.radius, |_, _| shade(base, 0.30));
                minigrid(&mut px, w, h, r, st, shade(base, 0.85));
            }
            Kind::Pass => {}
            Kind::Free => {
                rrect(&mut px, w, h, r, st.card_radius, |_, _| [15, 15, 19]);
                ring(&mut px, w, h, r, st.card_radius, [38, 38, 47]);
                let inner = (it.x + st.gap * 2.0, it.y + st.header + st.gap * 2.0, it.w - st.gap * 4.0, it.h - st.header - st.gap * 4.0);
                squares(&mut px, w, h, inner, st.min_side * 0.5, [30, 30, 38]);
            }
        }
    }
    px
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
    let big = r.2 > 6.0 && r.3 > 6.0;
    rrect(px, w, h, r, if big { rad } else { 1.0 }, |_, v| shade(base, 1.14 - 0.34 * v));
    if big {
        ring(px, w, h, r, rad, shade(base, 1.35));
    }
}

/// Packed small entries: a tidy grid of mini rounded squares.
fn minigrid(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), st: Style, c: [u8; 3]) {
    let cell = (st.min_side * 0.42).max(4.0);
    let gap = (cell * 0.28).max(1.5);
    let cols = ((r.2 - gap) / (cell + gap)).floor().max(0.0) as usize;
    let rows = ((r.3 - gap) / (cell + gap)).floor().max(0.0) as usize;
    if cols == 0 || rows == 0 {
        return;
    }
    let ox = r.0 + (r.2 - (cols as f32 * (cell + gap) - gap)) / 2.0;
    let oy = r.1 + (r.3 - (rows as f32 * (cell + gap) - gap)) / 2.0;
    let base = (c[0], c[1], c[2]);
    for row in 0..rows {
        for col in 0..cols {
            let sq = (ox + col as f32 * (cell + gap), oy + row as f32 * (cell + gap), cell, cell);
            rrect(px, w, h, sq, cell * 0.22, |_, v| shade(base, 1.08 - 0.25 * v));
        }
    }
}

/// Empty outlined squares (the Free Space panel).
fn squares(px: &mut [u8], w: usize, h: usize, r: (f32, f32, f32, f32), cell: f32, c: [u8; 3]) {
    let gap = cell * 0.25;
    let cols = ((r.2 + gap) / (cell + gap)).floor().max(0.0) as usize;
    let rows = ((r.3 + gap) / (cell + gap)).floor().max(0.0) as usize;
    for row in 0..rows {
        for col in 0..cols {
            let sq = (r.0 + col as f32 * (cell + gap), r.1 + row as f32 * (cell + gap), cell, cell);
            ring(px, w, h, sq, cell * 0.2, c);
        }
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
    fn every_file_gets_a_rect_inside_its_folder() {
        let mut movies = Node { name: "Movies".into(), ..Default::default() };
        movies.leaves = vec![file("a.mov", 600), file("b.mov", 300)];
        movies.size = 900;
        let mut root = Node { name: "/".into(), ..Default::default() };
        root.leaves = vec![file("c.mov", 100)];
        root.children = vec![movies];
        root.size = 1000;

        let st = Style { min_side: 1.0, ..Style::at(1.0) };
        let items = layout(&root, Some(500), 600.0, 400.0, st);
        let files: Vec<&Item> = items.iter().filter(|i| matches!(i.kind, Kind::File(_))).collect();
        assert_eq!(items.last().unwrap().kind, Kind::Free, "free space is the last column");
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
