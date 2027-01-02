use super::{Zone, float_rect, niri, text};
use serde_json::{Value, json};

type Rect = [f64; 4];

pub struct NiriPreview {
    work: Rect,
    tile: Option<Rect>,
}

/// The settings of niri's layout that decide where a new column goes.
struct Columns {
    gap: f64,
    width: f64,
    center: String,
}

/// How far apart columns are.
pub(super) fn gap() -> f64 {
    Columns::now().gap
}

impl Columns {
    fn now() -> Self {
        Self::read(&std::fs::read_to_string(crate::niriconf::dir().join("digit-compositor.kdl")).unwrap_or_default())
    }

    /// From the config digit writes; niri's own defaults where it has none.
    fn read(config: &str) -> Self {
        let value = |key: &str, nth: usize| config.lines().map(str::trim).find(|l| l.split_whitespace().next() == Some(key)).and_then(|l| l.split_whitespace().nth(nth)).map(|v| v.trim_matches([';', '"']));
        Self {
            gap: value("gaps", 1).and_then(|v| v.parse().ok()).unwrap_or(16.0),
            width: value("default-column-width", 3).and_then(|v| v.parse().ok()).unwrap_or(0.5),
            center: value("center-focused-column", 1).unwrap_or("never").to_owned(),
        }
    }

    /// The tile a new column gets right of the `active` one, as niri's scrolling.rs places it.
    /// `columns` are the widths of the workspace's columns, `moving` the width of a window that
    /// is moved there and keeps it.
    fn rect(&self, [x, y, w, h]: Rect, columns: &[f64], active: usize, moving: Option<f64>) -> Rect {
        let g = self.gap;
        let width = moving.unwrap_or((w - g) * self.width - g).min(w);
        let centered = (w - width) / 2.0;
        // Where a column that starts at `at` comes to be once the view has scrolled to show it.
        let shown = |at: f64, width: f64| at.min(w - g - width).max(((w - width) / 2.0).clamp(0.0, g));
        let at = match columns.get(active) {
            _ if self.center == "always" => centered,
            None => shown(0.0, width),
            Some(last) if self.center == "on-overflow" && last + width + 3.0 * g > w => centered,
            Some(last) => {
                // ponytail: niri doesn't tell how far the view is scrolled, so it's taken to be at
                // its start. Columns that don't fill the screen may be off by that much.
                let before: f64 = columns[..active].iter().map(|c| c + g).sum();
                shown(shown(g + before, *last) + last + g, width)
            }
        };
        [x + at, y + g, width, h - 2.0 * g]
    }
}

impl NiriPreview {
    /// `work` is the part of the screen that windows get: niri doesn't tell it.
    pub fn read(output: &str, moving: Option<u64>, work: Rect) -> Option<Self> {
        let spaces = niri(json!("Workspaces"))?;
        let space = spaces["Workspaces"].as_array()?.iter().find(|w| text(w, "output") == output && w["is_active"] == true)?;
        let windows = niri(json!("Windows"))?;
        Some(Self { work, tile: tile(windows["Windows"].as_array()?, space, moving, work, &Columns::now()) })
    }

    pub fn rect(&self, zone: Zone) -> Option<Rect> {
        if zone == Zone::Float { Some(float_rect(self.work)) } else { self.tile }
    }
}

/// None for a window tiled here already: it stays in its tile, so only floating it is offered.
fn tile(windows: &[Value], space: &Value, moving: Option<u64>, work: Rect, layout: &Columns) -> Option<Rect> {
    let width = |w: &Value| w["layout"]["tile_size"][0].as_f64();
    let column = |w: &Value| w["layout"]["pos_in_scrolling_layout"][0].as_u64();
    let tiled: Vec<&Value> = windows.iter().filter(|w| w["workspace_id"] == space["id"] && column(w).is_some()).collect();
    if moving.is_some() && tiled.iter().any(|w| w["id"].as_u64() == moving) {
        return None;
    }
    let moving = moving.and_then(|id| windows.iter().find(|w| w["id"].as_u64() == Some(id))).and_then(width);
    let count = tiled.iter().filter_map(|w| column(w)).max().unwrap_or(0);
    let columns: Vec<f64> = (1..=count).map(|i| tiled.iter().filter(|w| column(w) == Some(i)).filter_map(|w| width(w)).fold(0.0, f64::max)).collect();
    // With a floating window active, the column that had focus last.
    let active = tiled.iter().find(|w| w["id"] == space["active_window_id"]).or_else(|| {
        tiled.iter().max_by_key(|w| (w["focus_timestamp"]["secs"].as_u64(), w["focus_timestamp"]["nanos"].as_u64()))
    });
    let active = active.and_then(|w| column(w)).map_or(0, |c| c.saturating_sub(1) as usize);
    let rect = layout.rect(work, &columns, active, moving);
    (rect[2] > 0.0 && rect[3] > 0.0).then_some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = [0.0, 38.0, 2048.0, 1242.0];

    fn layout(center: &str) -> Columns {
        Columns { gap: 8.0, width: 0.5, center: center.into() }
    }

    #[test]
    fn the_layout_is_read_from_digits_config() {
        let c = Columns::read("layout {\n    gaps 8\n    default-column-width { proportion 0.33333; }\n    center-focused-column \"on-overflow\"\n}\n");
        assert_eq!((c.gap, c.width, c.center.as_str()), (8.0, 0.33333, "on-overflow"));
        let c = Columns::read("");
        assert_eq!((c.gap, c.width, c.center.as_str()), (16.0, 0.5, "never"));
    }

    #[test]
    fn a_new_column_opens_right_of_the_active_one() {
        let l = layout("never");
        assert_eq!(l.rect(WORK, &[], 0, None), [8.0, 46.0, 1012.0, 1226.0]);
        assert_eq!(l.rect(WORK, &[1012.0], 0, None), [1028.0, 46.0, 1012.0, 1226.0]);
        // Scrolled in at the right edge when it doesn't fit next to the active one.
        assert_eq!(l.rect(WORK, &[1012.0, 1012.0], 1, None)[0], 1028.0);
        assert_eq!(l.rect(WORK, &[2032.0], 0, None)[0], 1028.0);
        // Narrow columns leave room.
        assert_eq!(l.rect(WORK, &[400.0, 400.0], 0, None)[0], 416.0);
        // As wide as the screen.
        assert_eq!(l.rect(WORK, &[1012.0], 0, Some(2048.0)), [0.0, 46.0, 2048.0, 1226.0]);
    }

    #[test]
    fn a_centered_layout_centers_the_new_column() {
        assert_eq!(layout("always").rect(WORK, &[], 0, None)[0], 518.0);
        assert_eq!(layout("on-overflow").rect(WORK, &[1012.0], 0, None)[0], 1028.0);
        assert_eq!(layout("on-overflow").rect(WORK, &[1152.0], 0, None)[0], 518.0);
    }

    #[test]
    fn a_moved_window_keeps_its_width_and_one_tiled_here_only_floats() {
        let win = |id: u64, space: u64, column: Option<u64>, width: f64, secs: u64| json!({
            "id": id, "workspace_id": space, "focus_timestamp": { "secs": secs, "nanos": 0 },
            "layout": { "pos_in_scrolling_layout": column.map(|c| [c, 1]), "tile_size": [width, 1226.0] },
        });
        let windows = [win(1, 1, Some(1), 600.0, 5), win(2, 1, Some(2), 500.0, 9), win(3, 1, None, 700.0, 10), win(4, 2, Some(1), 800.0, 1)];
        let at = |active: u64, moving| tile(&windows, &json!({ "id": 1, "active_window_id": active }), moving, WORK, &layout("never"));
        assert_eq!(at(1, Some(2)), None);
        assert_eq!(at(1, Some(4)), Some([616.0, 46.0, 800.0, 1226.0]));
        // A floating window is active: the last focused column counts.
        assert_eq!(at(3, Some(3)), Some([1124.0, 46.0, 700.0, 1226.0]));
    }
}
