//! Where a window being moved goes among the columns of a workspace on niri, and where that leaves
//! the others.

use crate::panel_corner::Rect;

/// A tiled window: its column and its place in that, and where it is.
#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub id: u64,
    pub cell: (u64, u64),
    pub rect: Rect,
}

/// The columns from left to right without the window `but`: their left edges, widths and numbers.
fn columns(tiles: &[Tile], but: u64) -> Vec<(f64, f64, u64)> {
    let mut all: Vec<(f64, f64, u64)> = Vec::new();
    for t in tiles.iter().filter(|t| t.id != but) {
        match all.iter_mut().find(|c| c.2 == t.cell.0) {
            Some(c) => *c = (c.0.min(t.rect.x), c.1.max(t.rect.w), c.2),
            None => all.push((t.rect.x, t.rect.w, t.cell.0)),
        }
    }
    all.sort_by_key(|c| c.2);
    all
}

/// Before which of the other columns the window `id` goes when it's let go at `x`. None where that
/// changes nothing: where it came from, or over what's left of its own column. `tiles` are where
/// they are seen, with the columns the compositor has them in.
pub fn index(tiles: &[Tile], id: u64, x: f64) -> Option<usize> {
    let others = columns(tiles, id);
    let at = others.iter().filter(|c| c.0 + c.1 / 2.0 < x).count();
    let Some(own) = tiles.iter().find(|t| t.id == id) else { return (!others.is_empty()).then_some(at) };
    let same = match others.iter().find(|c| c.2 == own.cell.0) {
        Some(c) => (c.0..c.0 + c.1).contains(&x),
        None => at == others.iter().filter(|c| c.2 < own.cell.0).count(),
    };
    (!same).then_some(at)
}

/// The tiles with the window `id`, `width` wide, in a column of its own before the column `at` of
/// the others, `gap` apart where they don't tell.
pub fn put(tiles: &[Tile], id: u64, width: f64, at: usize, gap: f64) -> Vec<Tile> {
    let whole = columns(tiles, u64::MAX);
    let gap = whole.windows(2).map(|c| c[1].0 - c[0].0 - c[0].1).find(|g| (0.0..200.0).contains(g)).unwrap_or(gap);
    let others = columns(tiles, id);
    let mut x = whole.first().map_or(gap, |c| c.0);
    let mut out = tiles.to_vec();
    let mut number = 1;
    for i in 0..=others.len() {
        if i == at.min(others.len()) {
            for t in out.iter_mut().filter(|t| t.id == id) {
                t.cell = (number, 1);
                t.rect.x = x;
            }
            x += width + gap;
            number += 1;
        }
        let Some(&(from, wide, was)) = others.get(i) else { break };
        for (t, old) in out.iter_mut().zip(tiles).filter(|(t, old)| t.id != id && old.cell.0 == was) {
            t.cell = (number, old.cell.1);
            t.rect.x = old.rect.x + x - from;
        }
        x += wide + gap;
        number += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(id: u64, cell: (u64, u64), x: f64, w: f64) -> Tile {
        Tile { id, cell, rect: Rect { x, y: 46.0, w, h: 500.0 } }
    }

    /// Three columns, the second of two windows.
    fn row() -> Vec<Tile> {
        vec![tile(1, (1, 1), 10.0, 600.0), tile(2, (2, 1), 620.0, 400.0), tile(3, (2, 2), 620.0, 400.0), tile(4, (3, 1), 1030.0, 800.0)]
    }

    fn xs(tiles: &[Tile]) -> Vec<(u64, u64, f64)> {
        tiles.iter().map(|t| (t.id, t.cell.0, t.rect.x)).collect()
    }

    #[test]
    fn a_window_goes_where_it_passes_the_middle_of_the_next() {
        let row = row();
        assert_eq!(index(&row, 1, 300.0), None, "where it came from");
        assert_eq!((index(&row, 1, 700.0), index(&row, 1, 900.0), index(&row, 1, 1900.0)), (None, Some(1), Some(2)));
        assert_eq!((index(&row, 4, 900.0), index(&row, 4, 700.0), index(&row, 4, 0.0)), (None, Some(1), Some(0)));
        // Out of a column it shares, to either side of it.
        assert_eq!((index(&row, 2, 800.0), index(&row, 2, 500.0), index(&row, 2, 1100.0)), (None, Some(1), Some(2)));
        // From another workspace there's no place it came from.
        assert_eq!((index(&row, 9, 100.0), index(&row, 9, 900.0)), (Some(0), Some(2)));
        assert_eq!(index(&[], 9, 100.0), None);
    }

    #[test]
    fn the_others_make_room_and_keep_their_order() {
        let out = put(&row(), 1, 600.0, 1, 16.0);
        assert_eq!(xs(&out), [(1, 2, 420.0), (2, 1, 10.0), (3, 1, 10.0), (4, 3, 1030.0)]);
        let out = put(&row(), 4, 800.0, 0, 16.0);
        assert_eq!(xs(&out), [(1, 2, 820.0), (2, 3, 1430.0), (3, 3, 1430.0), (4, 1, 10.0)]);
        // One of two in a column gets its own, and the other stays.
        let out = put(&row(), 2, 400.0, 2, 16.0);
        assert_eq!(xs(&out), [(1, 1, 10.0), (2, 3, 1030.0), (3, 2, 620.0), (4, 4, 1440.0)]);
        // Come from elsewhere, and only held over it.
        let mut with = row();
        with.truncate(1);
        with.push(tile(9, (u64::MAX, 1), f64::INFINITY, 500.0));
        assert_eq!(xs(&put(&with, 9, 500.0, 0, 16.0)), [(1, 2, 526.0), (9, 1, 10.0)]);
        let out = put(&row(), 9, 500.0, 1, 16.0);
        assert_eq!(xs(&out), [(1, 1, 10.0), (2, 3, 1130.0), (3, 3, 1130.0), (4, 4, 1540.0)]);
    }

    #[test]
    fn what_made_room_doesnt_change_where_the_window_goes() {
        // Otherwise the columns would jump back and forth under a still pointer.
        let row = row();
        for x in (0..2000).step_by(10).map(f64::from) {
            if let Some(at) = index(&row, 1, x) {
                // Where they are now, still counted as the compositor has them.
                let seen: Vec<Tile> = put(&row, 1, 600.0, at, 16.0).iter().zip(&row).map(|(t, was)| Tile { rect: t.rect, ..*was }).collect();
                assert_eq!(index(&seen, 1, x), Some(at), "{x}");
            }
        }
    }
}
