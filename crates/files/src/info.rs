use crate::pane::{file_of, is_dir, kind, size_text, target_of, when};
use gtk::{gio, glib, pango, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub struct Info {
    pub root: gtk::Box,
    body: gtk::Box,
    busy: RefCell<Option<Arc<AtomicBool>>>,
}

fn tile(body: &gtk::Box, class: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.add_css_class("info-tile");
    if !class.is_empty() {
        b.add_css_class(class);
    }
    body.append(&b);
    b
}

/// The tile at the top: a picture, the name under it, and what it is.
fn head(body: &gtk::Box, picture: &gtk::Image, name: &str, kind: &str) {
    let b = tile(body, "head");
    b.set_spacing(4);
    picture.add_css_class("info-art");
    b.append(picture);
    let t = kit::ui::text(name, "name big");
    t.set_wrap(true);
    t.set_wrap_mode(pango::WrapMode::WordChar);
    t.set_max_width_chars(20);
    t.set_selectable(true);
    t.set_xalign(0.5);
    t.set_justify(gtk::Justification::Center);
    b.append(&t);
    if !kind.is_empty() {
        let k = kit::ui::text(kind, "sub");
        k.set_xalign(0.5);
        b.append(&k);
    }
}

fn line(tile: &gtk::Box, label: &str, value: &str) -> gtk::Label {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    b.add_css_class("fact");
    let l = kit::ui::text(label, "sub");
    l.set_valign(gtk::Align::Start);
    b.append(&l);
    let v = kit::ui::text(value, "value");
    v.set_hexpand(true);
    v.set_wrap(true);
    v.set_wrap_mode(pango::WrapMode::WordChar);
    // A long value takes more lines, never a wider panel.
    v.set_max_width_chars(16);
    v.set_selectable(true);
    v.set_xalign(1.0);
    v.set_justify(gtk::Justification::Right);
    b.append(&v);
    tile.append(&b);
    v
}

pub fn mode(m: u32) -> String {
    let bits = [(0o400, 'r'), (0o200, 'w'), (0o100, 'x'), (0o040, 'r'), (0o020, 'w'), (0o010, 'x'), (0o004, 'r'), (0o002, 'w'), (0o001, 'x')];
    let s: String = bits.iter().map(|(b, c)| if m & b != 0 { *c } else { '-' }).collect();
    format!("{s}  ({:o})", m & 0o7777)
}

impl Info {
    pub fn new() -> Rc<Info> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("info");
        root.set_size_request(300, -1);
        // Its values fill their tiles, but the panel keeps its width.
        root.set_hexpand(false);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_vexpand(true);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        scroll.set_child(Some(&body));
        root.append(&scroll);
        Rc::new(Info { root, body, busy: RefCell::new(None) })
    }

    pub fn show(&self, infos: &[gio::FileInfo], here: &gio::File) {
        if let Some(b) = self.busy.borrow_mut().take() {
            b.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        kit::ui::clear(&self.body);
        match infos {
            [] => {
                let f = here.clone();
                let picture = gtk::Image::new();
                crate::art::set(&picture, &f, 128);
                let name = f.query_info("standard::display-name", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>).map(|i| i.display_name().to_string()).unwrap_or_else(|_| crate::title_of(&f));
                head(&self.body, &picture, &name, "");
                let facts = tile(&self.body, "");
                if let Ok(fs) = f.query_filesystem_info("filesystem::free,filesystem::size,filesystem::type", None::<&gio::Cancellable>) {
                    let free = fs.attribute_uint64("filesystem::free");
                    let size = fs.attribute_uint64("filesystem::size");
                    if size > 0 {
                        let space = tile(&self.body, "");
                        line(&space, "Free space", &format!("{} of {}", size_text(free), size_text(size)));
                        let bar = gtk::ProgressBar::new();
                        bar.set_fraction(1.0 - free as f64 / size as f64);
                        bar.set_margin_top(4);
                        bar.set_margin_bottom(6);
                        space.append(&bar);
                    }
                    if let Some(t) = fs.attribute_string("filesystem::type") {
                        line(&facts, "Filesystem", &t);
                    }
                }
                line(&facts, "Location", &f.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| f.uri().to_string()));
            }
            [one] => self.single(one),
            many => {
                let picture = gtk::Image::from_icon_name("edit-select-all");
                picture.set_pixel_size(96);
                head(&self.body, &picture, &format!("{} items", many.len()), "");
                let facts = tile(&self.body, "");
                let bytes: i64 = many.iter().filter(|i| !is_dir(i)).map(|i| i.size()).sum();
                let dirs = many.iter().filter(|i| is_dir(i)).count();
                line(&facts, "Files", &format!("{} · {}", many.len() - dirs, size_text(bytes.max(0) as u64)));
                if dirs > 0 {
                    line(&facts, "Folders", &dirs.to_string());
                }
            }
        }
    }

    fn single(&self, info: &gio::FileInfo) {
        let Some(file) = file_of(info) else { return };
        let img = gtk::Image::from_gicon(&info.icon().unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic").upcast()));
        img.set_pixel_size(160);
        let target = target_of(info).unwrap_or(file.clone());
        if is_dir(info) {
            crate::art::set(&img, &target, 160);
        }
        let im = img.clone();
        crate::thumbs::texture_for(&target, info, move |t| {
            if let Some(t) = t {
                im.set_paintable(Some(&t));
            }
        });
        head(&self.body, &img, &info.display_name(), &kind(info));
        let facts = tile(&self.body, "");
        if is_dir(info) {
            let v = line(&facts, "Size", "Calculating…");
            let stop = crate::ops::sizes(target.clone(), move |bytes, count| v.set_text(&format!("{} · {count} items", size_text(bytes))));
            *self.busy.borrow_mut() = Some(stop);
        } else {
            line(&facts, "Size", &format!("{} ({} bytes)", size_text(info.size().max(0) as u64), info.size()));
        }
        if let Some(d) = info.modification_date_time() {
            line(&facts, "Modified", &when(&d));
        }
        if let Ok(full) = target.query_info("time::created,time::access,owner::user,owner::group", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>) {
            if full.has_attribute("time::created") {
                if let Ok(d) = glib::DateTime::from_unix_local(full.attribute_uint64("time::created") as i64) {
                    line(&facts, "Created", &when(&d));
                }
            }
            if let Some(u) = full.attribute_string("owner::user") {
                line(&facts, "Owner", &format!("{u}{}", full.attribute_string("owner::group").map(|g| format!(" · {g}")).unwrap_or_default()));
            }
        }
        if info.has_attribute("unix::mode") {
            line(&facts, "Permissions", &mode(info.attribute_uint32("unix::mode")));
        }
        let ct = info.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_default();
        if ct.starts_with("image/") {
            if let Some(p) = target.path() {
                if let Some((_, w, h)) = gtk::gdk_pixbuf::Pixbuf::file_info(&p) {
                    line(&facts, "Dimensions", &format!("{w} × {h}"));
                }
            }
        }
        if let Some(orig) = kit::trash::original_path(info) {
            line(&facts, "Was in", &orig.to_string_lossy());
        }
        if let Some(app) = (!is_dir(info)).then(|| gio::AppInfo::default_for_type(&ct, false)).flatten() {
            line(&facts, "Opens with", &app.display_name());
        }
        line(&facts, "Location", &target.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| target.uri().to_string()));
        let _ = glib::Priority::DEFAULT;
    }
}
