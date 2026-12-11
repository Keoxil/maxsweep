//! Squarified treemap layout (Bruls, Huizing, van Wijk).
//! Turns a list of sizes into rectangles that fill a box, keeping tiles close to square
//! so names stay readable. Pure maths: no files are touched here.

/// A tile in the same units as the box you passed in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Lay out `sizes` (largest first works best) inside a `w` x `h` box.
/// Returns one rect per size, in the same order. Zero sizes get an empty rect.
pub fn squarify(sizes: &[u64], w: f64, h: f64) -> Vec<Rect> {
    let mut out = vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; sizes.len()];
    let total: f64 = sizes.iter().map(|&s| s as f64).sum();
    if total <= 0.0 || w <= 0.0 || h <= 0.0 {
        return out;
    }
    // Scale sizes to areas so they add up to the box area.
    let scale = (w * h) / total;
    let areas: Vec<(usize, f64)> = sizes
        .iter()
        .enumerate()
        .filter(|(_, &s)| s > 0)
        .map(|(i, &s)| (i, s as f64 * scale))
        .collect();

    let mut free = Rect { x: 0.0, y: 0.0, w, h };
    let mut start = 0;
    while start < areas.len() {
        // Grow the current row while it keeps the tiles more square.
        let mut end = start + 1;
        while end < areas.len()
            && worst(&areas[start..=end], free.w.min(free.h))
                <= worst(&areas[start..end], free.w.min(free.h))
        {
            end += 1;
        }
        free = place_row(&areas[start..end], free, &mut out);
        start = end;
    }
    out
}

/// Worst aspect ratio of a row laid along a side of length `side`.
fn worst(row: &[(usize, f64)], side: f64) -> f64 {
    let sum: f64 = row.iter().map(|r| r.1).sum();
    let (min, max) = row
        .iter()
        .fold((f64::MAX, 0.0f64), |(lo, hi), r| (lo.min(r.1), hi.max(r.1)));
    let s2 = side * side;
    let sum2 = sum * sum;
    (s2 * max / sum2).max(sum2 / (s2 * min))
}

/// Place one row along the shorter side of `free`, return the space left over.
fn place_row(row: &[(usize, f64)], free: Rect, out: &mut [Rect]) -> Rect {
    let sum: f64 = row.iter().map(|r| r.1).sum();
    if free.w >= free.h {
        // Column on the left.
        let col_w = sum / free.h;
        let mut y = free.y;
        for &(i, a) in row {
            let th = a / col_w;
            out[i] = Rect { x: free.x, y, w: col_w, h: th };
            y += th;
        }
        Rect { x: free.x + col_w, y: free.y, w: free.w - col_w, h: free.h }
    } else {
        // Row along the top.
        let row_h = sum / free.w;
        let mut x = free.x;
        for &(i, a) in row {
            let tw = a / row_h;
            out[i] = Rect { x, y: free.y, w: tw, h: row_h };
            x += tw;
        }
        Rect { x: free.x, y: free.y + row_h, w: free.w, h: free.h - row_h }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_the_box_without_overflow() {
        let sizes = [600, 600, 400, 300, 200, 200, 100];
        let rects = squarify(&sizes, 600.0, 400.0);
        let area: f64 = rects.iter().map(|r| r.w * r.h).sum();
        assert!((area - 240_000.0).abs() < 1e-6);
        for r in &rects {
            assert!(r.x >= -1e-9 && r.y >= -1e-9);
            assert!(r.x + r.w <= 600.0 + 1e-6 && r.y + r.h <= 400.0 + 1e-6);
        }
        // Areas stay proportional to sizes.
        assert!((rects[0].w * rects[0].h - 600.0 * 400.0 * 600.0 / 2400.0).abs() < 1e-6);
    }

    #[test]
    fn handles_empty_and_zero() {
        assert!(squarify(&[], 10.0, 10.0).is_empty());
        let r = squarify(&[0, 5], 10.0, 10.0);
        assert_eq!(r[0].w * r[0].h, 0.0);
        assert!((r[1].w * r[1].h - 100.0).abs() < 1e-9);
    }
}
