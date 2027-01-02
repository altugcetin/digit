use super::{Win, niri, text};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Fills in which screen `windows` are on, where on all of them together, and whether they are
/// fullscreen, which niri only tells in parts.
pub(super) fn fill(windows: &mut [Win], read: &[Value]) {
    let (Some(spaces), Some(outputs)) = (niri(json!("Workspaces")), niri(json!("Outputs"))) else { return };
    let (Some(spaces), Some(outputs)) = (spaces["Workspaces"].as_array(), outputs["Outputs"].as_object()) else { return };
    let gap = super::niri_preview::gap();
    for space in spaces {
        let name = text(space, "output");
        let Some(screen) = outputs.get(&name).map(|o| &o["logical"]) else { continue };
        // At once: when a window was focused is only told a while after.
        if let Some(w) = space["active_window_id"].as_u64().and_then(|id| windows.iter_mut().find(|w| w.id == id)) {
            w.front = true;
        }
        let at = |k: &str| screen[k].as_f64().unwrap_or(0.0);
        let tiles: Vec<Tile> = read.iter().filter(|w| w["workspace_id"] == space["id"]).filter_map(Tile::read).collect();
        let size = (at("width"), at("height"));
        for (tile, (x, y)) in tiles.iter().zip(places(&tiles, size, gap)) {
            if let Some(w) = windows.iter_mut().find(|w| w.id == tile.id) {
                w.output = name.clone();
                w.column_gap = Some(gap);
                w.fullscreen = tile.fills(size);
                w.rect = Some((at("x") + x + tile.inset.0, at("y") + y + tile.inset.1, tile.window.0, tile.window.1));
            }
        }
    }
}

/// A window with what niri draws around it.
struct Tile {
    id: u64,
    /// Its column and its place in that, from 1. None when it floats.
    cell: Option<(u64, u64)>,
    size: (f64, f64),
    /// On the screen. None when it's tiled out of sight.
    at: Option<(f64, f64)>,
    window: (f64, f64),
    inset: (f64, f64),
}

impl Tile {
    fn read(w: &Value) -> Option<Self> {
        let l = &w["layout"];
        let pair = |k: &str| Some((l[k][0].as_f64()?, l[k][1].as_f64()?));
        Some(Self {
            id: w["id"].as_u64()?,
            cell: l["pos_in_scrolling_layout"][0].as_u64().zip(l["pos_in_scrolling_layout"][1].as_u64()),
            size: pair("tile_size")?,
            at: pair("tile_pos_in_workspace_view"),
            window: pair("window_size")?,
            inset: pair("window_offset_in_tile").unwrap_or_default(),
        })
    }

    fn fills(&self, (w, h): (f64, f64)) -> bool {
        self.size.0 >= w - 1.0 && self.size.1 >= h - 1.0
    }
}

/// Where the tiles of one workspace are on a screen as large as `size`. Columns out of sight go on
/// from those niri places, `gap` apart.
fn places(tiles: &[Tile], size: (f64, f64), gap: f64) -> Vec<(f64, f64)> {
    let mut columns: BTreeMap<u64, Vec<&Tile>> = BTreeMap::new();
    for t in tiles {
        if let Some((column, _)) = t.cell {
            columns.entry(column).or_default().push(t);
        }
    }
    let columns: Vec<(u64, Vec<&Tile>)> = columns.into_iter().collect();
    let wide = |i: usize| columns[i].1.iter().map(|t| t.size.0).fold(0.0, f64::max);
    let mut xs: Vec<Option<f64>> = columns.iter().map(|(_, c)| c.iter().filter_map(|t| Some(t.at?.0)).reduce(f64::min)).collect();
    if let Some(first) = xs.first_mut().filter(|_| columns.iter().all(|(_, c)| c.iter().all(|t| t.at.is_none()))) {
        *first = Some(gap);
    }
    for i in 1..xs.len() {
        xs[i] = xs[i].or_else(|| Some(xs[i - 1]? + wide(i - 1) + gap));
    }
    for i in (1..xs.len()).rev() {
        xs[i - 1] = xs[i - 1].or_else(|| Some(xs[i]? - gap - wide(i - 1)));
    }
    // All columns start as far down, under the bar.
    let top = tiles.iter().filter(|t| t.cell.is_some() && !t.fills(size)).filter_map(|t| Some(t.at?.1)).reduce(f64::min).unwrap_or(gap);
    let hidden = |t: &Tile, (column, row): (u64, u64)| {
        let Some(i) = columns.iter().position(|c| c.0 == column) else { return (0.0, 0.0) };
        let all = &columns[i].1;
        let tall = |up_to: u64| all.iter().filter(|o| o.cell.is_some_and(|c| c.1 < up_to)).map(|o| o.size.1 + gap).sum::<f64>();
        // Tabs lie over each other: below each other they wouldn't fit.
        let tabs = top + tall(u64::MAX) - gap > size.1 + 1.0;
        (xs[i].unwrap_or(0.0), if t.fills(size) { 0.0 } else if tabs { top } else { top + tall(row) })
    };
    tiles.iter().map(|t| t.at.or_else(|| Some(hidden(t, t.cell?))).unwrap_or_default()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f64, f64) = (1920.0, 1080.0);

    fn tile(cell: Option<(u64, u64)>, size: (f64, f64), at: Option<(f64, f64)>) -> Tile {
        Tile { id: 1, cell, size, at, window: size, inset: (0.0, 0.0) }
    }

    #[test]
    fn a_window_is_read_as_niri_tells_it() {
        let w = json!({ "id": 7, "workspace_id": 2, "layout": { "pos_in_scrolling_layout": [2, 1], "tile_size": [804.0, 604.0], "window_size": [800, 600], "tile_pos_in_workspace_view": null, "window_offset_in_tile": [2.0, 2.0] } });
        let t = Tile::read(&w).unwrap();
        assert_eq!((t.id, t.cell, t.at, t.window, t.inset), (7, Some((2, 1)), None, (800.0, 600.0), (2.0, 2.0)));
        assert!(Tile::read(&json!({ "id": 7 })).is_none());
    }

    #[test]
    fn columns_out_of_sight_go_on_from_those_on_the_screen() {
        let half = (946.0, 1024.0);
        let all = [
            tile(Some((1, 1)), half, None),
            tile(Some((2, 1)), half, Some((10.0, 46.0))),
            tile(Some((3, 1)), half, Some((964.0, 46.0))),
            tile(Some((4, 1)), (600.0, 508.0), None),
            tile(Some((4, 2)), (600.0, 508.0), None),
            tile(None, (300.0, 200.0), Some((50.0, 60.0))),
        ];
        let at = places(&all, SCREEN, 8.0);
        assert_eq!(at, [(-944.0, 46.0), (10.0, 46.0), (964.0, 46.0), (1918.0, 46.0), (1918.0, 562.0), (50.0, 60.0)]);
    }

    #[test]
    fn tabs_out_of_sight_lie_over_each_other_and_fullscreen_windows_at_the_top() {
        let all = [
            tile(Some((1, 1)), (946.0, 1024.0), Some((8.0, 46.0))),
            tile(Some((2, 1)), (946.0, 1024.0), None),
            tile(Some((2, 2)), (946.0, 1024.0), None),
            tile(Some((3, 1)), SCREEN, None),
        ];
        let at = places(&all, SCREEN, 8.0);
        assert_eq!((at[1], at[2], at[3].1), ((962.0, 46.0), (962.0, 46.0), 0.0));
        assert!(all[3].fills(SCREEN) && !all[0].fills(SCREEN));
        // Nothing to go by: from the left edge.
        assert_eq!(places(&[tile(Some((1, 1)), (500.0, 500.0), None)], SCREEN, 8.0), [(8.0, 8.0)]);
        assert!(places(&[], SCREEN, 8.0).is_empty());
    }
}
