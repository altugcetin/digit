use gtk::{gdk, gio, prelude::*};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// By glyph, size and whether it's lowered for the grid (see [`set_low`]).
    static CACHE: RefCell<HashMap<(String, i32, bool), gdk::Texture>> = RefCell::new(HashMap::new());
    static ACCENT: RefCell<Option<String>> = const { RefCell::new(None) };
    static GLYPHS: std::cell::Cell<&'static str> = const { std::cell::Cell::new("Material Symbols Rounded") };
}

fn accent() -> String {
    ACCENT.with(|a| {
        let mut a = a.borrow_mut();
        if a.is_none() {
            *a = Some(kit::style::ink().accent);
        }
        a.clone().unwrap_or_default()
    })
}

pub fn folder(glyph: &str, size: i32) -> Option<gdk::Texture> {
    art(glyph, size, false)
}

/// How far the grid's folder comes down its square: its foot then sits where a file icon's
/// does, and its name as close under it.
const LOWER: f64 = 0.08;

fn art(glyph: &str, size: i32, low: bool) -> Option<gdk::Texture> {
    let size = size.clamp(16, 512);
    let key = (glyph.to_string(), size, low);
    if let Some(t) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Some(t);
    }
    let tex = if low { lowered(&art(glyph, size, false)?, (size as f64 * LOWER).round() as usize) } else { kit::folder::texture(&accent(), glyph, size)? };
    CACHE.with(|c| c.borrow_mut().insert(key, tex.clone()));
    Some(tex)
}

/// `tex` moved down by `rows`, into the clear margin below the folder.
fn lowered(tex: &gdk::Texture, rows: usize) -> gdk::Texture {
    let (w, h) = (tex.width() as usize, tex.height() as usize);
    let stride = w * 4;
    let mut data = vec![0u8; stride * h];
    tex.download(&mut data, stride);
    let rows = rows.min(h);
    data.copy_within(0..stride * (h - rows), stride * rows);
    data[..stride * rows].fill(0);
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::B8g8r8a8Premultiplied, &gtk::glib::Bytes::from_owned(data), stride).upcast()
}

pub fn refresh_accent() {
    let next = kit::style::ink().accent;
    let changed = ACCENT.with(|a| {
        let mut current = a.borrow_mut();
        if current.as_ref() == Some(&next) {
            return false;
        }
        *current = Some(next);
        true
    });
    let family = kit::style::glyph_family();
    let glyphs_changed = GLYPHS.with(|current| current.replace(family) != family);
    if !changed && !glyphs_changed {
        return;
    }

    let old = CACHE.with(|cache| std::mem::take(&mut *cache.borrow_mut()));
    if old.is_empty() {
        return;
    }
    // Keep existing file rows and selection intact. Only replace folder artwork
    // still showing one of our old textures, including in the preview windows.
    let icons: HashMap<gdk::Paintable, (String, i32, bool)> = old.into_iter()
        .map(|(key, texture)| (texture.upcast(), key))
        .collect();
    for window in gtk::Window::list_toplevels() {
        recolor(&window, &icons);
    }
}

fn recolor(widget: &gtk::Widget, icons: &HashMap<gdk::Paintable, (String, i32, bool)>) {
    if let Some(image) = widget.downcast_ref::<gtk::Image>()
        && let Some(paintable) = image.paintable()
        && let Some((glyph, size, low)) = icons.get(&paintable)
        && let Some(texture) = art(glyph, *size, *low)
    {
        image.set_paintable(Some(&texture));
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        recolor(&widget, icons);
    }
}

pub fn set(img: &gtk::Image, file: &gio::File, px: i32) {
    put(img, file, px, false);
}

/// [`set`], with the folder lowered to stand on the same line as the files beside it.
pub fn set_low(img: &gtk::Image, file: &gio::File, px: i32) {
    put(img, file, px, true);
}

fn put(img: &gtk::Image, file: &gio::File, px: i32, low: bool) {
    let sf = img.scale_factor().max(1);
    match art(kit::folder::glyph(file), px * sf, low) {
        Some(t) => img.set_paintable(Some(&t)),
        None => img.set_icon_name(Some("folder")),
    }
    img.set_pixel_size(px);
}
