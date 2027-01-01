//! Digit's folder artwork: the folder in the accent color or one of its own, with an optional
//! glyph, used by Files and the desktop.

use crate::paint::{layout, mix, rgb, rounded, show};
use gtk::{cairo, gdk, gio, glib, prelude::*};
use std::path::PathBuf;

thread_local! {
    static SPECIAL: Vec<(PathBuf, &'static str)> = {
        let mut v = vec![(glib::home_dir(), "home")];
        for (d, g) in [
            (glib::UserDirectory::Desktop, "desktop_windows"),
            (glib::UserDirectory::Documents, "description"),
            (glib::UserDirectory::Downloads, "download"),
            (glib::UserDirectory::Music, "music_note"),
            (glib::UserDirectory::Pictures, "image"),
            (glib::UserDirectory::Videos, "movie"),
            (glib::UserDirectory::Templates, "file_copy"),
            (glib::UserDirectory::PublicShare, "group"),
        ] {
            if let Some(p) = glib::user_special_dir(d) {
                if p != glib::home_dir() {
                    v.push((p, g));
                }
            }
        }
        v
    };
}

pub fn glyph(file: &gio::File) -> &'static str {
    if let Some(p) = file.path() {
        if let Some(g) = SPECIAL.with(|s| s.iter().find(|(sp, _)| *sp == p).map(|(_, g)| *g)) {
            return g;
        }
        if p == std::path::Path::new("/") {
            return "hard_drive";
        }
    }
    let name = file.basename().map(|b| b.to_string_lossy().to_lowercase()).unwrap_or_default();
    match name.as_str() {
        "screenshots" => "screenshot_region",
        "wallpapers" | "backgrounds" => "wallpaper",
        "projects" | "code" | "src" | "dev" | "repos" | "git" => "code",
        "games" => "sports_esports",
        "applications" | "apps" => "apps",
        "books" => "menu_book",
        "backups" | "backup" => "backup",
        "fonts" | ".fonts" => "font_download",
        "dropbox" | "nextcloud" | "onedrive" | "google drive" => "cloud",
        "camera" | "photos" | "dcim" => "photo_camera",
        "recordings" | "podcasts" => "mic",
        _ => "",
    }
}

/// The colors a folder can be given: the end of KDE's icon name for it, what it's called, and
/// the shade Digit draws it in.
pub const COLORS: [(&str, &str, &str); 9] = [
    ("red", "Red", "#ff6b6b"),
    ("orange", "Orange", "#ff9f43"),
    ("yellow", "Yellow", "#f7d154"),
    ("green", "Green", "#4cd486"),
    ("cyan", "Cyan", "#45cfe0"),
    ("blue", "Blue", "#5b93ff"),
    ("violet", "Violet", "#b07cff"),
    ("brown", "Brown", "#ab7d55"),
    ("grey", "Grey", "#a7afb8"),
];

/// How a folder is drawn: its color, by its name in [`COLORS`] or empty for the accent, and
/// its glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Look {
    pub color: &'static str,
    pub glyph: &'static str,
}

impl Look {
    /// `file`'s look with the icon it was given (see [`crate::foldericon`]). KDE's folder icons
    /// with a picture on them show as Digit's glyph for it; an icon unknown here changes nothing.
    pub fn of(file: &gio::File, icon: Option<&str>) -> Self {
        let kind = icon.and_then(|i| i.strip_prefix("folder-")).unwrap_or_default();
        let color = COLORS.iter().map(|c| c.0).find(|c| *c == kind).unwrap_or_default();
        let glyph = match kind {
            "bookmark" => "bookmark",
            "cloud" => "cloud",
            "development" => "code",
            "games" => "sports_esports",
            "mail" => "mail",
            "music" => "music_note",
            "print" => "print",
            "tar" => "folder_zip",
            "temp" => "schedule",
            "important" => "priority_high",
            _ => glyph(file),
        };
        Self { color, glyph }
    }

    /// Draws it, where `accent` is the color of folders without their own.
    pub fn texture(self, accent: &str, size: i32) -> Option<gdk::Texture> {
        texture(shade(self.color).unwrap_or(accent), self.glyph, size)
    }
}

/// The shade a color of [`COLORS`] is drawn in.
pub fn shade(color: &str) -> Option<&'static str> {
    COLORS.iter().find(|c| c.0 == color).map(|c| c.2)
}

/// Draws the folder for an accent color ("#rrggbb"). Callers keep their own cache.
/// The dock's Apps button: a dark tile holding a grid of colored squares, drawn in the blocks
/// Digit's own icons are.
pub fn grid_texture(size: i32) -> Option<gdk::Texture> {
    let size = size.clamp(16, 512);
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        let s = size as f64;
        // The tile the other icons sit on (see `crate::art`).
        let (x, y, w) = (s * 0.08, s * 0.055, s * 0.84);
        rounded(&cr, x, y, w, w, w * 0.225);
        let g = cairo::LinearGradient::new(0.0, y, 0.0, y + w);
        g.add_color_stop_rgb(0.0, 0.25, 0.26, 0.3);
        g.add_color_stop_rgb(1.0, 0.11, 0.11, 0.13);
        cr.set_source(&g).ok()?;
        cr.fill().ok()?;
        const COLORS: [[f64; 3]; 9] = [
            [1.0, 0.36, 0.33], [1.0, 0.62, 0.2], [1.0, 0.84, 0.25],
            [0.3, 0.82, 0.45], [0.22, 0.75, 0.9], [0.28, 0.52, 1.0],
            [0.62, 0.42, 1.0], [0.95, 0.4, 0.75], [0.85, 0.85, 0.88],
        ];
        // Two blocks a square and one between them, each in whole pixels so the edges stay sharp.
        let cell = (w * 20.0 / 128.0).round();
        let gap = (w * 10.0 / 128.0).round().max(1.0);
        let inset = (w - cell * 3.0 - gap * 2.0) / 2.0;
        let (left, top) = ((x + inset).round(), (y + inset).round());
        for (k, c) in COLORS.iter().enumerate() {
            let (cx, cy) = ((k % 3) as f64, (k / 3) as f64);
            cr.rectangle(left + cx * (cell + gap), top + cy * (cell + gap), cell, cell);
            cr.set_source_rgb(c[0], c[1], c[2]);
            cr.fill().ok()?;
        }
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?.to_vec();
    Some(gdk::MemoryTexture::new(size, size, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(data), stride).upcast())
}

pub fn texture(accent: &str, glyph: &str, size: i32) -> Option<gdk::Texture> {
    let size = size.clamp(16, 512);
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        let s = size as f64;
        let a = rgb(accent);
        let back = mix(a, [0.0, 0.0, 0.0], 0.30);
        let top = mix(a, [1.0, 1.0, 1.0], 0.16);
        let bottom = mix(a, [0.0, 0.0, 0.0], 0.06);
        let (x, w) = (s * 0.06, s * 0.88);
        rounded(&cr, x, s * 0.13, w * 0.40, s * 0.16, s * 0.045);
        cr.set_source_rgb(back[0], back[1], back[2]);
        cr.fill().ok()?;
        rounded(&cr, x, s * 0.18, w, s * 0.64, s * 0.07);
        cr.set_source_rgb(back[0], back[1], back[2]);
        cr.fill().ok()?;
        rounded(&cr, x + s * 0.03, s * 0.21, w - s * 0.06, s * 0.2, s * 0.04);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.85);
        cr.fill().ok()?;
        for (dy, alpha) in [(s * 0.025, 0.10), (s * 0.012, 0.16)] {
            rounded(&cr, x, s * 0.28 + dy, w, s * 0.58, s * 0.075);
            cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
            cr.fill().ok()?;
        }
        rounded(&cr, x, s * 0.28, w, s * 0.58, s * 0.075);
        let g = cairo::LinearGradient::new(0.0, s * 0.28, 0.0, s * 0.86);
        g.add_color_stop_rgb(0.0, top[0], top[1], top[2]);
        g.add_color_stop_rgb(1.0, bottom[0], bottom[1], bottom[2]);
        cr.set_source(&g).ok()?;
        cr.fill().ok()?;
        cr.move_to(x + s * 0.07, s * 0.28 + 0.75);
        cr.line_to(x + w - s * 0.07, s * 0.28 + 0.75);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
        cr.set_line_width(1.0_f64.max(s / 96.0));
        cr.stroke().ok()?;
        if !glyph.is_empty() && size >= 28 {
            let l = layout(&cr, glyph, &format!("{} {}px", crate::style::glyph_family(), (s * 0.32).round()));
            let (tw, th) = l.pixel_size();
            let (gx, gy) = (s / 2.0 - tw as f64 / 2.0, s * 0.57 - th as f64 / 2.0);
            let ink = mix(a, [0.0, 0.0, 0.0], 0.52);
            cr.move_to(gx, gy + (s * 0.012).max(1.0));
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.28);
            show(&cr, &l);
            cr.move_to(gx, gy);
            cr.set_source_rgba(ink[0], ink[1], ink[2], 0.78);
            show(&cr, &l);
        }
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?.to_vec();
    let texture: gdk::Texture = gdk::MemoryTexture::new(size, size, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(data), stride).upcast();
    Some(texture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_given_icon_sets_the_color_or_the_glyph() {
        let games = gio::File::for_path("/nowhere/games");
        let look = |icon| Look::of(&games, icon);
        assert_eq!(look(None), Look { color: "", glyph: "sports_esports" });
        // A color leaves the glyph its name earns it.
        assert_eq!(look(Some("folder-red")), Look { color: "red", glyph: "sports_esports" });
        assert_eq!(look(Some("folder-development")), Look { color: "", glyph: "code" });
        for other in ["folder", "inode-directory", "firefox", "/home/me/icon.png", ""] {
            assert_eq!(look(Some(other)), look(None), "{other}");
        }
    }
}
