use crate::pane::{file_of, target_of};
use gtk::{gdk, gio, prelude::*};
use kit::folder::Look;
use std::cell::RefCell;
use std::collections::HashMap;

/// A folder's look, size and whether it's lowered for the grid (see [`set_low`]).
type Key = (Look, i32, bool);

/// The icon a folder was given, kept with its entry when a listing reads it.
const GIVEN: &str = "digit::folder-icon";

thread_local! {
    static CACHE: RefCell<HashMap<Key, gdk::Texture>> = RefCell::new(HashMap::new());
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

/// Keeps the icon a folder was given with its entry.
pub fn give(info: &gio::FileInfo, icon: Option<&str>) {
    info.set_attribute_string(GIVEN, icon.unwrap_or_default());
}

pub fn given(info: &gio::FileInfo) -> Option<String> {
    info.attribute_string(GIVEN).filter(|i| !i.is_empty()).map(|i| i.to_string())
}

/// An entry for a folder on its own, outside any listing.
pub fn alone(file: &gio::File) -> gio::FileInfo {
    let info = gio::FileInfo::new();
    info.set_attribute_object("standard::file", file);
    give(&info, file.path().filter(|_| file.is_native()).and_then(|p| kit::foldericon::read(&p)).as_deref());
    info
}

pub fn look(info: &gio::FileInfo) -> Look {
    let file = target_of(info).or_else(|| file_of(info)).unwrap_or_else(|| gio::File::for_path("/"));
    Look::of(&file, given(info).as_deref())
}

pub fn folder(info: &gio::FileInfo, size: i32) -> Option<gdk::Texture> {
    art(look(info), size, false)
}

/// How far the grid's folder comes down its square: its foot then sits where a file icon's
/// does, and its name as close under it.
const LOWER: f64 = 0.08;

fn art(look: Look, size: i32, low: bool) -> Option<gdk::Texture> {
    let size = size.clamp(16, 512);
    let key = (look, size, low);
    if let Some(t) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return Some(t);
    }
    let tex = if low { lowered(&art(look, size, false)?, (size as f64 * LOWER).round() as usize) } else { look.texture(&accent(), size)? };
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

    repaint(CACHE.with(|cache| std::mem::take(&mut *cache.borrow_mut())));
}

/// Brings the folders on screen up to the icons they were given.
pub fn refresh_given() {
    repaint(CACHE.with(|cache| cache.borrow().clone()));
}

/// Keeps existing file rows and selection intact: only replaces folder artwork still showing
/// one of `old`, including in the preview windows.
fn repaint(old: HashMap<Key, gdk::Texture>) {
    if old.is_empty() || !gtk::is_initialized_main_thread() {
        return;
    }
    let icons: HashMap<gdk::Paintable, Key> = old.into_iter().map(|(key, texture)| (texture.upcast(), key)).collect();
    for window in gtk::Window::list_toplevels() {
        recolor(&window, &icons);
    }
}

fn recolor(widget: &gtk::Widget, icons: &HashMap<gdk::Paintable, Key>) {
    if let Some(image) = widget.downcast_ref::<gtk::Image>()
        && let Some(paintable) = image.paintable()
        && let Some((_, size, low)) = icons.get(&paintable)
        && let Some(info) = kit::tag::get::<gio::FileInfo>(image, "digit-folder")
        && let Some(texture) = art(look(&info), *size, *low)
        && paintable != texture
    {
        image.set_paintable(Some(&texture));
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        recolor(&widget, icons);
    }
}

/// Shows the folder of `info` in `img`.
pub fn set(img: &gtk::Image, info: &gio::FileInfo, px: i32) {
    put(img, info, px, false);
}

/// [`set`], with the folder lowered to stand on the same line as the files beside it.
pub fn set_low(img: &gtk::Image, info: &gio::FileInfo, px: i32) {
    put(img, info, px, true);
}

fn put(img: &gtk::Image, info: &gio::FileInfo, px: i32, low: bool) {
    let sf = img.scale_factor().max(1);
    match art(look(info), px * sf, low) {
        Some(t) => img.set_paintable(Some(&t)),
        None => img.set_icon_name(Some("folder")),
    }
    kit::tag::set(img, "digit-folder", info.clone());
    img.set_pixel_size(px);
}
