use gtk::gdk_pixbuf::Pixbuf;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion;
use kit::palette::Rgb;
use kit::theme;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

mod secret;
pub(crate) use secret::Sequence;

const LAYERS: [&str; 9] = ["#1e2029", "#292c37", "#414555", "#5c6073", "#777c90", "#9399ad", "#b2b7c8", "#d0d4e1", "#eff1f5"];
const SPAN: i64 = 1_400_000;

pub use kit::wallfocus::Focus;

fn state_file() -> PathBuf {
    theme::state_dir().join("wallpaper")
}

pub fn current() -> Option<String> {
    let path = std::fs::read_to_string(state_file()).ok()?.trim().to_string();
    std::path::Path::new(&path).is_file().then_some(path)
}

pub fn remember(path: &str) -> bool {
    if !std::path::Path::new(path).is_file() {
        return false;
    }
    if !history(path) {
        return false;
    }
    atomic_write(&state_file(), path).is_ok()
}

fn atomic_write(file: &std::path::Path, text: &str) -> std::io::Result<()> {
    kit::atomic::write(file, text)
}

pub(crate) fn history(path: &str) -> bool {
    if !std::path::Path::new(path).is_file() { return false; }
    let mut used = used();
    used.retain(|p| p != path);
    used.insert(0, path.to_string());
    used.truncate(60);
    atomic_write(&theme::state_dir().join("wallpapers-used"), &used.join("\n")).is_ok()
}

pub fn used() -> Vec<String> {
    std::fs::read_to_string(theme::state_dir().join("wallpapers-used"))
        .unwrap_or_default()
        .lines()
        .filter(|l| std::path::Path::new(l).is_file())
        .map(str::to_string)
        .collect()
}

pub fn listed(dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    newest_first(entries.flatten().map(|e| e.path()))
}

/// [`listed`], and what is in the folders inside `dir`. Hidden folders and links to others are
/// passed by, and a folder holding far more than wallpapers isn't read to its end.
pub fn listed_deep(dir: &std::path::Path) -> Vec<String> {
    const MOST: usize = 20_000;
    let (mut files, mut dirs, mut seen) = (Vec::new(), vec![(dir.to_path_buf(), 0)], 0);
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MOST {
                return newest_first(files);
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => {
                    if depth < 8 && !entry.file_name().as_encoded_bytes().starts_with(b".") {
                        dirs.push((entry.path(), depth + 1));
                    }
                }
                _ => files.push(entry.path()),
            }
        }
    }
    newest_first(files)
}

fn newest_first(files: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
    let mut files: Vec<(std::time::SystemTime, String)> = files
        .into_iter()
        .filter(|p| p.is_file() && kit::wallfocus::is_image(p))
        .map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), p.to_string_lossy().into_owned()))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().map(|(_, p)| p).collect()
}

/// Shared by the picker, slideshow and first-run wallpaper discovery.
pub fn directories() -> Vec<PathBuf> {
    let custom = kit::prefs::text(&crate::config::table(), "wall_dir", "");
    let pictures = glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(|| glib::home_dir().join("Pictures"));
    search_directories(&custom, pictures)
}

fn search_directories(custom: &str, pictures: PathBuf) -> Vec<PathBuf> {
    let custom = custom.trim();
    if !custom.is_empty() && !custom.chars().any(char::is_control) {
        let path = kit::prefs::home(custom);
        if path.is_absolute() {
            return vec![path];
        }
    }
    vec![pictures.join("Wallpapers"), pictures.join("wallpapers"), pictures]
}

pub fn thumbnail(path: &str) -> Option<gdk::Texture> {
    let file = gio::File::for_path(path);
    let uri = file.uri();
    let mtime = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs().to_string();
    let name = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri.as_str())?;
    let dir = glib::user_cache_dir().join("thumbnails/large");
    let cached = dir.join(format!("{name}.png"));
    let fresh = Pixbuf::from_file(&cached).ok().filter(|p| p.option("tEXt::Thumb::MTime").as_deref() == Some(mtime.as_str()));
    let pixbuf = match fresh {
        Some(p) => p,
        None => {
            let p = Pixbuf::from_file_at_scale(path, 256, 256, true).ok()?;
            let _ = std::fs::create_dir_all(&dir);
            let tmp = dir.join(format!("{name}.digit.png"));
            if p.savev(&tmp, "png", &[("tEXt::Thumb::URI", uri.as_str()), ("tEXt::Thumb::MTime", mtime.as_str())]).is_ok() {
                let _ = std::fs::rename(&tmp, &cached);
            }
            p
        }
    };
    let format = if pixbuf.has_alpha() { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    Some(gdk::MemoryTexture::new(pixbuf.width(), pixbuf.height(), format, &pixbuf.read_pixel_bytes(), pixbuf.rowstride() as usize).upcast())
}

pub fn decode(path: &str, w: i32, h: i32, focus: Focus) -> Option<gdk::Texture> {
    decode_all(path, &[(w, h)], focus).into_iter().next().and_then(|(_, t)| t)
}

pub fn decode_all(path: &str, sizes: &[(i32, i32)], focus: Focus) -> Vec<((i32, i32), Option<gdk::Texture>)> {
    let tag = |(w, h): (i32, i32)| format!("screen-{w}x{h}{}", kit::wallfocus::tag(focus));
    let mut out: Vec<((i32, i32), Option<gdk::Texture>)> = sizes.iter().map(|&s| (s, crate::stash::get(path, &tag(s)).filter(|t| (t.width(), t.height()) == s))).collect();
    let missing: Vec<(i32, i32)> = out.iter().filter(|(_, t)| t.is_none()).map(|(s, _)| *s).collect();
    if missing.is_empty() {
        return out;
    }
    // Zoomed in, a smaller part of the picture fills the screen: read it larger to stay sharp.
    let zoomed: Vec<(i32, i32)> = missing.iter().map(|&(w, h)| ((w as f64 * focus.2).round() as i32, (h as f64 * focus.2).round() as i32)).collect();
    if let Some(master) = crate::stash::master(path, &zoomed) {
        for (size, slot) in out.iter_mut().filter(|(_, t)| t.is_none()) {
            if let Some(pb) = crate::stash::cover_at(&master, size.0, size.1, focus) {
                let t = crate::stash::texture(&pb);
                crate::stash::put(path, &tag(*size), t.clone());
                *slot = Some(t);
            }
        }
    }
    kit::app::trim();
    out
}

pub fn bundled() -> Option<String> {
    std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs())
        .map(|dir| dir.join("backgrounds/digit-still.png"))
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
}

// The installed PNG remains the stable input for automatic theme extraction.
// Only the built-in artwork is rendered from SVG with a custom accent.
pub fn still(accent: Rgb, size: (i32, i32)) -> Option<Pixbuf> {
    render_still(Some(accent), false, size)
}

fn render_still(accent: Option<Rgb>, hide_logo: bool, size: (i32, i32)) -> Option<Pixbuf> {
    let mut svg = include_str!("../../../data/wallpapers/Still.svg").to_owned();
    if let Some(color) = accent {
        for (layer, tone) in LAYERS.into_iter().zip(theme::wallpaper_tones(color)) {
            svg = svg.replace(layer, &tone);
        }
    }
    if hide_logo {
        svg = svg.replace(r#"id="wordmark""#, r#"display="none""#);
    }
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(svg.into_bytes()));
    let width = size.0.max((size.1 as f64 * 16.0 / 9.0).ceil() as i32).min(3840);
    Pixbuf::from_stream_at_scale(&stream, width, -1, true, gio::Cancellable::NONE).ok()
}

pub fn found() -> Option<String> {
    let image = |p: &std::path::Path| {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp" | "avif" | "jxl"))
    };
    for dir in directories() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && image(p)).collect();
        files.sort();
        if let Some(first) = files.first() {
            return Some(first.to_string_lossy().into_owned());
        }
    }
    None
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Same,
    Span,
    Separate,
}

impl Layout {
    pub fn read(prefs: &toml::Table) -> Self {
        match prefs.get("wallpaper_layout").and_then(toml::Value::as_str) {
            Some("span") => Self::Span,
            Some("separate") => Self::Separate,
            _ => Self::Same,
        }
    }

    pub fn key(self) -> &'static str {
        match self { Self::Same => "same", Self::Span => "span", Self::Separate => "separate" }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn sub(self, part: Self) -> Self {
        Self { x: self.x + part.x * self.w, y: self.y + part.y * self.h, w: part.w * self.w, h: part.h * self.h }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub output: String,
    pub rect: Rect,
    pub scale: f64,
}

impl Monitor {
    fn pixels(&self) -> (i32, i32) {
        ((self.rect.w * self.scale).ceil().max(1.0) as i32, (self.rect.h * self.scale).ceil().max(1.0) as i32)
    }
}

pub fn bounds(monitors: &[Monitor]) -> Rect {
    let x = monitors.iter().map(|m| m.rect.x).reduce(f64::min).unwrap_or(0.0);
    let y = monitors.iter().map(|m| m.rect.y).reduce(f64::min).unwrap_or(0.0);
    let right = monitors.iter().map(|m| m.rect.x + m.rect.w).reduce(f64::max).unwrap_or(1.0);
    let bottom = monitors.iter().map(|m| m.rect.y + m.rect.h).reduce(f64::max).unwrap_or(1.0);
    Rect { x, y, w: (right - x).max(1.0), h: (bottom - y).max(1.0) }
}

/// Logical positions and dimensions already account for scale; scale only sizes the decode.
pub fn span_regions(monitors: &[Monitor]) -> Vec<Rect> {
    let b = bounds(monitors);
    monitors.iter().map(|m| Rect { x: (m.rect.x - b.x) / b.w, y: (m.rect.y - b.y) / b.h, w: m.rect.w / b.w, h: m.rect.h / b.h }).collect()
}

/// The normalized source rectangle for a centered cover crop, without distortion.
pub fn cover_crop(image: (f64, f64), target: (f64, f64)) -> Rect {
    let k = (target.0 / image.0.max(1.0)).max(target.1 / image.1.max(1.0)).max(f64::EPSILON);
    let w = (target.0 / (image.0.max(1.0) * k)).clamp(0.0, 1.0);
    let h = (target.1 / (image.1.max(1.0) * k)).clamp(0.0, 1.0);
    Rect { x: (1.0 - w) / 2.0, y: (1.0 - h) / 2.0, w, h }
}

pub fn image_for<'a>(layout: Layout, prefs: &'a toml::Table, output: &str, global: &'a str) -> &'a str {
    if layout == Layout::Separate {
        prefs.get("wallpapers").and_then(toml::Value::as_table).and_then(|t| t.get(output)).and_then(toml::Value::as_str).filter(|p| !p.is_empty()).unwrap_or(global)
    } else { global }
}

/// Each screen's own picture set to the given ones, the others (unplugged screens' too) kept.
fn add_choices(choices: &mut toml::Table, changes: impl IntoIterator<Item = (String, String)>) {
    for (output, path) in changes { choices.insert(output, toml::Value::String(path)); }
}

#[cfg(test)]
fn connector_choices(prefs: &toml::Table, changes: impl IntoIterator<Item = (String, String)>) -> toml::Table {
    let mut choices = prefs.get("wallpapers").and_then(toml::Value::as_table).cloned().unwrap_or_default();
    add_choices(&mut choices, changes);
    choices
}

pub fn theme_source<'a>(layout: Layout, prefs: &'a toml::Table, monitors: &[Monitor], global: &'a str) -> &'a str {
    let primary = prefs.get("primary_monitor").and_then(toml::Value::as_str).unwrap_or("");
    let monitor = kit::screens::pick(monitors, primary, |m| m.output.clone(), |m| m.rect.x == 0.0 && m.rect.y == 0.0);
    monitor.map_or(global, |m| image_for(layout, prefs, &m.output, global))
}

/// Consecutive folder entries, wrapping only when there are fewer images than outputs.
fn rotation_images<'a>(images: &'a [String], current: &str, count: usize) -> Vec<&'a str> {
    if images.is_empty() { return Vec::new(); }
    let start = images.iter().position(|p| p == current).map_or(0, |i| i + 1);
    (0..count).map(|i| images[(start + i) % images.len()].as_str()).collect()
}

#[derive(Clone)]
struct Frame {
    hide_logo: bool,
    accent: Option<Rgb>,
    texture: gdk::Texture,
    path: String,
    region: Rect,
    span_size: Option<(i32, i32)>,
    luma: std::sync::Arc<Vec<f32>>,
    /// The colors it has, the strongest first.
    tints: std::sync::Arc<Vec<kit::palette::Rgb>>,
    /// Which part of the image the crop kept (see `kit::wallfocus`).
    focus: Focus,
    /// What this screen shows, small and soft, for the lock screen and the app grid to lie on.
    blur: Option<Soft>,
}

impl Frame {
    // Only Still carries logo and accent overrides. Keep its artwork fixed during a repaint.
    fn repaint_of(&self, old: &Self) -> bool {
        self.path == old.path && self.region == old.region && self.span_size == old.span_size && self.focus == old.focus
            && (self.hide_logo != old.hide_logo || self.accent != old.accent)
    }

    fn region_for(&self, w: f64, h: f64) -> Rect {
        let image = (self.texture.width() as f64 * self.region.w, self.texture.height() as f64 * self.region.h);
        self.region.sub(cover_crop(image, (w, h)))
    }

    fn fit(&self, w: f64, h: f64, zoom: f64) -> graphene::Rect {
        let zoom = if self.span_size.is_some() { 1.0 } else { zoom };
        let r = self.region_for(w, h);
        let dw = w / r.w * zoom;
        let dh = h / r.h * zoom;
        graphene::Rect::new(((w - w * zoom) / 2.0 - r.x * dw) as f32, ((h - h * zoom) / 2.0 - r.y * dh) as f32, dw as f32, dh as f32)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Transition {
    #[default]
    Reveal,
    Blend,
    Fade,
    /// As Reveal, but quicker and from where the picture was chosen.
    Open,
}

/// A picture that was still coming in when the next one did.
#[derive(Clone)]
struct Passing {
    frame: Frame,
    start: i64,
    span: i64,
    from: Option<(f64, f64)>,
    transition: Transition,
}

impl Passing {
    /// More of them than this at once, and the first is simply there.
    const MOST: usize = 3;

    fn progress(&self, now: i64) -> f64 {
        ((now - self.start) as f64 / self.span.max(1) as f64).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Default)]
struct Scene {
    reveal: Option<secret::Reveal>,
    old: Option<Frame>,
    /// What goes on coming in between the two, the first one lowest.
    passing: Vec<Passing>,
    new: Option<Frame>,
    prime: Option<Frame>,
    warmed: bool,
    start: i64,
    span: i64,
    /// The middle of the circle it opens in, unless that's the screen's.
    from: Option<(f64, f64)>,
    transition: Transition,
    ticking: bool,
}

impl Scene {
    fn progress(&self, now: i64) -> f64 {
        if motion::reduced() || self.old.is_none() || self.start == 0 {
            return 1.0;
        }
        ((now - self.start) as f64 / self.length() as f64).clamp(0.0, 1.0)
    }

    fn length(&self) -> i64 {
        if self.transition != Transition::Reveal { self.span.max(1) } else { motion::paced_us(SPAN) }
    }

    /// Makes `frame` the one that comes in. What was still on its way goes on under it, so going
    /// through pictures quickly never makes one jump.
    fn follow(&mut self, frame: Frame, now: i64) {
        self.arrive(now);
        let moving = self.progress(now) < 1.0;
        let (start, span, from, transition) = (self.start, self.length(), self.from, self.transition);
        let before = self.new.replace(frame);
        if !moving {
            self.passing.clear();
            self.old = before;
            return;
        }
        self.passing.extend(before.map(|frame| Passing { frame, start, span, from, transition }));
        if self.passing.len() > Passing::MOST { self.old = Some(self.passing.remove(0).frame); }
    }

    /// Lets go of everything under one that is all there.
    fn arrive(&mut self, now: i64) {
        if let Some(i) = self.passing.iter().rposition(|p| p.progress(now) >= 1.0) {
            self.old = self.passing.drain(..=i).next_back().map(|p| p.frame);
        }
    }

    fn moving(&self, now: i64) -> bool {
        self.prime.is_some() || self.progress(now) < 1.0 || self.reveal.is_some()
    }

    fn step(&mut self, now: i64) {
        if self.reveal.as_ref().is_some_and(|r| !r.active(now)) { self.reveal = None; }
        if self.prime.is_some() {
            if self.warmed {
                if let Some(prime) = self.prime.take() { self.follow(prime, now); }
                self.warmed = false;
                self.transition = Transition::Reveal;
                self.from = None;
                self.start = now;
            } else {
                self.warmed = true;
            }
        } else if self.progress(now) >= 1.0 {
            self.old = None;
            self.passing.clear();
        } else {
            self.arrive(now);
        }
    }

    fn draw(&self, s: &gtk::Snapshot, w: f64, h: f64, now: i64) {
        let bounds = graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
        let t = self.progress(now);
        s.push_clip(&bounds);
        if let (Some(old), true) = (&self.old, t < 1.0) {
            let grow = if matches!(self.transition, Transition::Blend | Transition::Fade) { 0.0 } else { 0.015 * motion::REVEAL.at(t) };
            // Growing or not as it was before another came over it.
            let grow = if self.passing.is_empty() { grow } else { 0.0 };
            s.append_scaled_texture(&old.texture, gsk::ScalingFilter::Linear, &old.fit(w, h, 1.0 + grow));
            for p in &self.passing { Self::come_in(s, &p.frame, p.progress(now), p.transition, p.from, w, h); }
        }
        if let Some(new) = &self.new {
            if t >= 1.0 {
                s.append_texture(&new.texture, &new.fit(w, h, 1.0));
                if let Some(reveal) = &self.reveal { reveal.draw(s, new, w, h, now); }
            } else {
                Self::come_in(s, new, t, self.transition, self.from, w, h);
            }
        }
        if let Some(prime) = &self.prime {
            s.push_opacity(0.004);
            s.append_texture(&prime.texture, &prime.fit(w, h, 1.0));
            s.pop();
        }
        s.pop();
    }

    /// `new`, `t` of the way in over what is there.
    fn come_in(s: &gtk::Snapshot, new: &Frame, t: f64, transition: Transition, from: Option<(f64, f64)>, w: f64, h: f64) {
        if matches!(transition, Transition::Blend | Transition::Fade) {
            let e = motion::STANDARD.at(t);
            s.push_opacity(e);
            let zoom = if transition == Transition::Fade { 1.0 } else { 1.02 - 0.02 * e };
            s.append_scaled_texture(&new.texture, gsk::ScalingFilter::Linear, &new.fit(w, h, zoom));
            s.pop();
            return;
        }
        let p = motion::REVEAL.at(t);
        let (cx, cy) = from.unwrap_or((w / 2.0, h / 2.0));
        let reach = cx.max(w - cx).hypot(cy.max(h - cy));
        let soft = reach * 0.35;
        let radius = (p * (reach + soft)).max(1.0);
        let hard = ((radius - soft) / radius).clamp(0.0, 1.0) as f32;
        let white = |a: f32| gdk::RGBA::new(1.0, 1.0, 1.0, a);
        s.push_mask(gsk::MaskMode::Alpha);
        s.append_radial_gradient(
            &graphene::Rect::new(0.0, 0.0, w as f32, h as f32),
            &graphene::Point::new(cx as f32, cy as f32),
            radius as f32,
            radius as f32,
            0.0,
            1.0,
            &[gsk::ColorStop::new(0.0, white(1.0)), gsk::ColorStop::new(hard, white(1.0)), gsk::ColorStop::new(1.0, white(0.0))],
        );
        s.pop();
        s.append_scaled_texture(&new.texture, gsk::ScalingFilter::Linear, &new.fit(w, h, 1.035 - 0.035 * p));
        s.pop();
    }
}

mod imp {
    use super::Scene;
    use gtk::subclass::prelude::*;
    use gtk::{glib, prelude::*};
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Canvas {
        pub(super) scene: RefCell<Scene>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "DigitWallpaper";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let w = self.obj();
            let now = w.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
            let scene = self.scene.borrow().clone();
            scene.draw(snapshot, w.width() as f64, w.height() as f64, now);
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Canvas {
    fn show(&self, texture: Frame) {
        {
            let mut scene = self.imp().scene.borrow_mut();
            scene.reveal = None;
            if scene.new.is_none() || motion::reduced() {
                scene.old = None;
                scene.passing.clear();
                scene.prime = None;
                scene.new = Some(texture);
                drop(scene);
                self.queue_draw();
                crate::shade::changed();
                return;
            }
            scene.prime = Some(texture);
            scene.warmed = false;
        }
        self.tick();
    }

    fn tick(&self) {
        if self.imp().scene.borrow_mut().ticking {
            return;
        }
        self.imp().scene.borrow_mut().ticking = true;
        self.add_tick_callback(|w, clock| {
            let now = clock.frame_time();
            let mut scene = w.imp().scene.borrow_mut();
            let waited = scene.prime.is_some();
            scene.step(now);
            if waited && scene.prime.is_none() {
                // The menu bar's shade suits the new one.
                crate::shade::changed();
            }
            let moving = scene.moving(now);
            if !moving {
                scene.ticking = false;
            }
            drop(scene);
            w.queue_draw();
            if moving {
                glib::ControlFlow::Continue
            } else {
                crate::app::App::trim();
                glib::ControlFlow::Break
            }
        });
    }

    fn swap(&self, texture: Frame, ms: i64, transition: Transition, from: Option<(f64, f64)>) {
        if motion::reduced() { self.show(texture); return; }
        let now = crate::app::App::now();
        {
            let mut scene = self.imp().scene.borrow_mut();
            scene.reveal = None;
            scene.prime = None;
            scene.warmed = false;
            scene.follow(texture, now);
            scene.start = now;
            scene.span = motion::paced_us(ms * 1000);
            scene.transition = transition;
            scene.from = from;
        }
        self.tick();
    }

    fn remaining_ms(&self) -> i64 {
        let now = crate::app::App::now();
        let scene = self.imp().scene.borrow();
        if scene.prime.is_some() {
            return motion::paced_us(SPAN) / 1000;
        }
        ((1.0 - scene.progress(now)) * (scene.length() / 1000) as f64) as i64
    }
}

struct Render {
    hide_logo: bool,
    output: String,
    path: String,
    size: (i32, i32),
    view: Rect,
    focus: Focus,
}

fn decode_frames(requests: Vec<Render>, layout: Layout, b: Rect, global: String, live: Vec<Frame>, accent: Option<Rgb>) -> Vec<(String, Frame)> {
    let built_in = bundled();
    let tint = |path: &str| accent.filter(|_| built_in.as_deref() == Some(path));
    let mut frames = render_frames(requests, layout, b, global, |path, size, focus, hide_logo| {
        let hide_logo = hide_logo && built_in.as_deref() == Some(path);
        if let Some(frame) = live.iter().find(|f| f.path == path && f.hide_logo == hide_logo && f.accent == tint(path) && f.focus == focus &&
            if layout == Layout::Span { f.span_size == Some(size) }
            else { f.span_size.is_none() && (f.texture.width(), f.texture.height()) == size }) {
            return Some(frame.texture.clone());
        }
        if (hide_logo || tint(path).is_some())
            && let Some(pb) = render_still(tint(path), hide_logo, ((size.0 as f64 * focus.2).ceil() as i32, (size.1 as f64 * focus.2).ceil() as i32))
        {
            return crate::stash::cover_at(&pb, size.0, size.1, focus).map(|pb| crate::stash::texture(&pb));
        }
        if layout == Layout::Span { crate::stash::master(path, &[((size.0 as f64 * focus.2).round() as i32, (size.1 as f64 * focus.2).round() as i32)]).and_then(|pb| crate::stash::cover_at(&pb, size.0, size.1, focus)).map(|pb| crate::stash::texture(&pb)) }
        else { decode(path, size.0, size.1, focus) }
    });
    for (_, frame) in &mut frames {
        frame.accent = tint(&frame.path);
        frame.hide_logo &= built_in.as_deref() == Some(&frame.path);
    }
    frames
}

/// How bright a wallpaper is all over, and the colors it has.
type Seen = (std::sync::Arc<Vec<f32>>, std::sync::Arc<Vec<kit::palette::Rgb>>);

fn render_frames(requests: Vec<Render>, layout: Layout, b: Rect, global: String, mut decode: impl FnMut(&str, (i32, i32), Focus, bool) -> Option<gdk::Texture>) -> Vec<(String, Frame)> {
    let mut decoded = HashMap::new();
    let key = |f: Focus| ((f.0 * 100.0).round() as i32, (f.1 * 100.0).round() as i32, (f.2 * 100.0).round() as i32);
    let mut get = |path: &str, size, focus: Focus, hide_logo| decoded.entry((path.to_string(), size, key(focus), hide_logo)).or_insert_with(|| decode(path, size, focus, hide_logo).map(quick)).clone();
    let mut maps: HashMap<usize, Seen> = HashMap::new();
    let mut pixels: HashMap<usize, Pixbuf> = HashMap::new();
    let mut out = Vec::new();
    for Render { output, mut path, size, view, focus, hide_logo } in requests {
        let mut texture = get(&path, size, focus, hide_logo);
        if texture.is_none() && path != global {
            path = global.clone();
            texture = get(&path, size, focus, hide_logo);
        }
        if let Some(texture) = texture {
            let crop = cover_crop((texture.width() as f64, texture.height() as f64), if layout == Layout::Span { (b.w, b.h) } else { (size.0 as f64, size.1 as f64) });
            let region = if layout == Layout::Span { crop.sub(view) } else { crop };
            let whole = pixels.entry(texture.as_ptr() as usize).or_insert_with(|| bgra(&texture)).clone();
            let (luma, tints) = maps.entry(texture.as_ptr() as usize).or_insert_with(|| {
                let small = whole.scale_simple(128, 72, gtk::gdk_pixbuf::InterpType::Bilinear).unwrap();
                let small = small.read_pixel_bytes();
                (std::sync::Arc::new(small.chunks_exact(4).map(|p| luminance(p[0], p[1], p[2]) as f32).collect()), std::sync::Arc::new(crate::media::tints(&small, (128, 72))))
            }).clone();
            let aspect = if layout == Layout::Span { (view.w * b.w) / (view.h * b.h).max(f64::EPSILON) } else { size.0 as f64 / size.1.max(1) as f64 };
            let mut frame = Frame { hide_logo, accent: None, texture, path, region, luma, tints, span_size: (layout == Layout::Span).then_some(size), focus, blur: None };
            frame.blur = soften(&whole, frame.region_for(aspect * 1000.0, 1000.0), aspect);
            out.push((output, frame));
        }
    }
    out
}

/// The same picture in the order graphics cards keep pixels in. Sending one of a whole screen over
/// in another order takes long enough to hold up the frame it first shows in.
fn quick(texture: gdk::Texture) -> gdk::Texture {
    let to = match texture.format() {
        gdk::MemoryFormat::R8g8b8 => gdk::MemoryFormat::B8g8r8x8,
        gdk::MemoryFormat::R8g8b8a8 => gdk::MemoryFormat::B8g8r8a8,
        _ => return texture,
    };
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(to);
    let (bytes, stride) = downloader.download_bytes();
    gdk::MemoryTexture::new(texture.width(), texture.height(), to, &bytes, stride).upcast()
}

/// The texture's pixels in blue-green-red-alpha order, which is how the rest of this reads them.
fn bgra(texture: &gdk::Texture) -> Pixbuf {
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::B8g8r8a8);
    let (bytes, stride) = downloader.download_bytes();
    Pixbuf::from_bytes(&bytes, gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, texture.width(), texture.height(), stride as i32)
}

/// How wide the soft copy of a wallpaper is: blurring this few pixels costs next to nothing, and
/// drawing it larger only smooths it further.
const SOFT_W: i32 = 480;
/// Each of the three box passes reaches this far; together they stand in for a Gaussian blur of
/// about 14 px at `SOFT_W`, the look the app grid has always had.
const SOFT_REACH: usize = 7;

/// The part of `pixels` that `region` (fractions of it) shows, scaled to `SOFT_W` across at the
/// screen's `aspect` and blurred, as a texture. The blur clamps at the edges, so they don't darken.
fn soften(pixels: &Pixbuf, region: Rect, aspect: f64) -> Option<Soft> {
    let (pw, ph) = (pixels.width() as f64, pixels.height() as f64);
    let (x, y) = ((region.x * pw).floor().clamp(0.0, pw - 1.0), (region.y * ph).floor().clamp(0.0, ph - 1.0));
    let (w, h) = ((region.w * pw).round().clamp(1.0, pw - x), (region.h * ph).round().clamp(1.0, ph - y));
    let size = (SOFT_W, ((SOFT_W as f64 / aspect.max(0.1)).round() as i32).clamp(16, 2 * SOFT_W));
    let small = pixels.new_subpixbuf(x as i32, y as i32, w as i32, h as i32).scale_simple(size.0, size.1, gtk::gdk_pixbuf::InterpType::Bilinear)?;
    let stride = small.rowstride() as usize;
    let plain = Plain { data: small.read_pixel_bytes().to_vec(), size, stride };
    let texture = plain.blurred([SOFT_REACH; 3], |_| {});
    Some(Soft { texture, plain: std::sync::Arc::new(plain) })
}

/// A wallpaper's soft copy, and what it was made from, for others.
#[derive(Clone)]
struct Soft {
    texture: gdk::Texture,
    plain: std::sync::Arc<Plain>,
}

/// What a screen shows of its wallpaper, `SOFT_W` across.
pub struct Plain {
    data: Vec<u8>,
    size: (i32, i32),
    stride: usize,
}

impl Plain {
    fn blurred(&self, reach: [usize; 3], paint: impl Fn(&mut [u8])) -> gdk::Texture {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let (mut data, mut scratch) = (self.data.clone(), self.data.clone());
        for reach in reach {
            box_pass(&data, &mut scratch, w, h, self.stride, reach, true);
            box_pass(&scratch, &mut data, w, h, self.stride, reach, false);
        }
        paint(&mut data);
        gdk::MemoryTexture::new(self.size.0, self.size.1, gdk::MemoryFormat::B8g8r8a8, &glib::Bytes::from_owned(data), self.stride).upcast()
    }

    /// Blurred as the compositor does behind windows on a screen `across` pixels wide.
    pub fn behind(&self, blur: kit::wm::blur::Blur, across: f64) -> gdk::Texture {
        self.blurred(reaches(blur.deviation() * f64::from(self.size.0) / across.max(1.0)), |data| {
            for p in data.as_chunks_mut::<4>().0 {
                let rgb = blur.color([p[2], p[1], p[0]].map(|c| f32::from(c) / 255.0));
                let [r, g, b] = rgb.map(|c| (c * 255.0).round() as u8);
                (p[0], p[1], p[2]) = (b, g, r);
            }
        })
    }
}

/// How far three box passes reach to come closest to a Gauss curve of this deviation.
fn reaches(deviation: f64) -> [usize; 3] {
    let wide = |r: usize| ((2 * r + 1).pow(2) - 1) as f64 / 12.0;
    let low = (((4.0 * deviation * deviation + 1.0).sqrt() - 1.0) / 2.0).floor() as usize;
    let best = (0..=3).min_by(|&a, &b| {
        let off = |n: usize| (wide(low) * (3 - n) as f64 + wide(low + 1) * n as f64 - deviation * deviation).abs();
        off(a).total_cmp(&off(b))
    });
    std::array::from_fn(|i| low + usize::from(i < best.unwrap_or(0)))
}

/// One box blur of four-byte pixels along rows (`across`) or columns, reaching `reach` pixels each
/// way and repeating the edge pixel past the image.
fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, stride: usize, reach: usize, across: bool) {
    let (n, lines) = if across { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize, c: usize| if across { line * stride + i * 4 + c } else { i * stride + line * 4 + c };
    let width = (2 * reach + 1) as u32;
    for line in 0..lines {
        for c in 0..4 {
            let mut sum: u32 = (0..=2 * reach).map(|k| src[at(line, (k as isize - reach as isize).clamp(0, n as isize - 1) as usize, c)] as u32).sum();
            for i in 0..n {
                dst[at(line, i, c)] = ((sum + width / 2) / width) as u8;
                let out = i.saturating_sub(reach);
                let inn = (i + reach + 1).min(n - 1);
                sum = sum + src[at(line, inn, c)] as u32 - src[at(line, out, c)] as u32;
            }
        }
    }
}

struct Screen {
    monitor: RefCell<Monitor>,
    window: gtk::Window,
    /// The wallpaper, and what lies on it.
    layers: gtk::Overlay,
    canvas: Canvas,
}

#[derive(Default)]
struct DecodeQueue {
    running: Cell<bool>,
    pending: Cell<Option<Option<i64>>>,
}

impl DecodeQueue {
    fn begin(&self, fade: Option<i64>) -> bool {
        if self.running.replace(true) { self.pending.set(Some(fade)); false } else { true }
    }

    fn finish(&self) -> Option<Option<i64>> {
        self.running.set(false);
        self.pending.take()
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct LockScene {
    image: String,
    mode: Option<String>,
    lyrics: HashSet<String>,
    hidden: Vec<String>,
    weather: Option<crate::weather::Weather>,
    accent: String,
}

#[derive(Default)]
pub struct Wallpapers {
    offscreen: Cell<bool>,
    accent: Cell<Option<Rgb>>,
    lyrics: RefCell<HashSet<String>>,
    screens: RefCell<Vec<Rc<Screen>>>,
    shown: RefCell<String>,
    mode: RefCell<Option<String>>,
    prefs: RefCell<toml::Table>,
    previews: RefCell<HashMap<String, String>>,
    /// Where on its screen the preview was chosen, if it opens from there.
    from: Cell<Option<(f64, f64)>>,
    loading: Cell<u64>,
    decode_queue: DecodeQueue,
    ready: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl Wallpapers {
    pub fn lock_scene(&self, app: &crate::app::App) -> LockScene {
        let hidden = self.monitors().into_iter().map(|m| m.output).filter(|o| crate::alone::away(o)).collect();
        LockScene {
            image: self.shown(), mode: self.mode.borrow().clone(), lyrics: self.lyrics.borrow().clone(),
            hidden, weather: app.weather.borrow().clone(), accent: app.prefs.borrow().ui_accent.clone(),
        }
    }

    // Decode with the same layout, crop, blur and Still overrides, without mapping
    // a second set of desktop surfaces in the locker.
    pub fn prepare_lock(self: &Rc<Self>, snapshot: Option<LockScene>, app: &crate::app::App) {
        let cfg = &app.cfg;
        self.offscreen.set(true);
        if let Some(scene) = snapshot {
            app.weather.replace(scene.weather);
            for output in scene.hidden { crate::alone::follow(&output, true, false); }
            self.set_accent(&scene.accent);
            self.shown.replace(scene.image);
            self.mode.replace(scene.mode);
            self.lyrics.replace(scene.lyrics);
        } else if let Some(image) = current().or_else(found)
            .or_else(|| cfg.wallpapers.values().find(|p| std::path::Path::new(p).is_file()).cloned()).or_else(bundled) {
            self.shown.replace(image);
        }
        self.place_lock();
    }

    pub fn place_lock(self: &Rc<Self>) {
        let walls = self.clone();
        glib::spawn_future_local(async move {
            let positions = gio::spawn_blocking(kit::wm::outputs).await.unwrap_or_default();
            walls.place_at(&kit::screens::all(), &positions);
        });
    }

    fn screens(&self) -> Vec<Rc<Screen>> { self.screens.borrow().clone() }

    pub fn monitors(&self) -> Vec<Monitor> {
        self.screens().iter().map(|s| s.monitor.borrow().clone()).collect()
    }

    pub fn layout(&self) -> Layout { Layout::read(&self.prefs.borrow()) }

    pub fn place(self: &Rc<Self>, monitors: &[gdk::Monitor]) {
        // GDK supplies logical sizes and fractional scales. Compositor positions also cover
        // backends that don't expose output positions through xdg-output.
        self.place_at(monitors, &kit::wm::outputs());
    }

    fn place_at(self: &Rc<Self>, monitors: &[gdk::Monitor], positions: &[kit::wm::Output]) {
        let info: Vec<Monitor> = monitors.iter().map(|m| {
            let g = m.geometry();
            let output = m.connector().map(|c| c.to_string()).unwrap_or_default();
            let pos = positions.iter().find(|p| p.name == output);
            Monitor { output, rect: Rect { x: pos.map_or(g.x() as f64, |p| p.x), y: pos.map_or(g.y() as f64, |p| p.y), w: g.width().max(1) as f64, h: g.height().max(1) as f64 }, scale: m.scale().max(0.25) }
        }).collect();
        let old = self.screens();
        let mut next = Vec::new();
        let mut changed = self.monitors() != info;
        for (monitor, meta) in monitors.iter().zip(info) {
            if let Some(screen) = old.iter().find(|s| s.monitor.borrow().output == meta.output) {
                *screen.monitor.borrow_mut() = meta;
                next.push(screen.clone());
                continue;
            }
            let window = gtk::Window::new();
            window.init_layer_shell();
            window.set_layer(Layer::Background);
            window.set_namespace(Some("digit-wallpaper"));
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] { window.set_anchor(edge, true); }
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_monitor(Some(monitor));
            window.add_css_class("digit-wallpaper");
            let canvas: Canvas = glib::Object::new();
            canvas.set_hexpand(true);
            canvas.set_vexpand(true);
            let layers = gtk::Overlay::new();
            layers.set_child(Some(&canvas));
            window.set_child(Some(&layers));
            if !self.offscreen.get() { secret::listen(self, &window, &meta.output); }
            // Seed a hotplugged surface immediately; the correct region replaces it after decode.
            let seed = old.iter().find_map(|s| s.canvas.imp().scene.borrow().new.clone());
            if let Some(frame) = seed { canvas.show(frame); }
            if !self.offscreen.get() { window.present(); }
            next.push(Rc::new(Screen { monitor: RefCell::new(meta), window, layers, canvas }));
            changed = true;
        }
        *self.screens.borrow_mut() = next.clone();
        for screen in old.iter().filter(|s| !next.iter().any(|n| Rc::ptr_eq(s, n))) { screen.window.destroy(); }
        let prefs = (*crate::config::table()).clone();
        if *self.prefs.borrow() != prefs {
            *self.prefs.borrow_mut() = prefs;
            changed = true;
        }
        if changed { self.load(None); }
    }

    /// Also called after Settings changes, including connector choices and the primary output.
    pub fn prefs_changed(self: &Rc<Self>) -> bool {
        let before = self.theme_image();
        let prefs = (*crate::config::table()).clone();
        let changed = {
            let before = self.prefs.borrow();
            ["wallpaper_layout", "wallpapers", kit::wallfocus::KEY].iter().any(|key| before.get(*key) != prefs.get(*key))
        };
        let icons_changed = self.prefs.borrow().get("desktop_icons") != prefs.get("desktop_icons");
        *self.prefs.borrow_mut() = prefs;
        if icons_changed { self.background_focus(); }
        if changed {
            self.previews.borrow_mut().clear();
            self.load(Some(420));
        }
        before != self.theme_image()
    }

    // With icons enabled the desktop surface already owns keyboard focus.
    fn background_focus(&self) {
        let background = !kit::prefs::flag(&self.prefs.borrow(), "desktop_icons", true);
        let path = background.then(bundled).flatten();
        for screen in self.screens() {
            let enabled = {
                let scene = screen.canvas.imp().scene.borrow();
                scene.prime.as_ref().or(scene.new.as_ref()).is_some_and(|frame| path.as_ref() == Some(&frame.path))
            };
            screen.window.set_keyboard_mode(if enabled { KeyboardMode::OnDemand } else { KeyboardMode::None });
        }
    }

    pub fn reveal(&self, output: &str, animate: bool) {
        let Some(path) = bundled() else { return };
        let now = crate::app::App::now();
        let span = self.layout() == Layout::Span;
        for screen in self.screens() {
            if !span && screen.monitor.borrow().output != output { continue; }
            let mut scene = screen.canvas.imp().scene.borrow_mut();
            let Some(frame) = scene.new.as_ref() else { continue };
            if frame.path != path || frame.hide_logo || scene.moving(now) { continue; }
            scene.reveal = Some(secret::Reveal::new(now, frame.accent, animate && !motion::reduced()));
            drop(scene);
            screen.canvas.tick();
        }
    }

    pub fn set_accent(self: &Rc<Self>, value: &str) {
        let next = kit::style::custom_accent(value).map(|a| a.0);
        if self.accent.replace(next) == next || self.is_empty() { return; }
        self.refresh_still();
    }

    pub fn center_lyrics(self: &Rc<Self>, output: &str, visible: bool) {
        let mut lyrics = self.lyrics.borrow_mut();
        if lyrics.contains(output) == visible { return; }
        if visible { lyrics.insert(output.to_owned()); } else { lyrics.remove(output); }
        drop(lyrics);
        self.refresh_still();
    }

    pub fn keep_center_lyrics(self: &Rc<Self>, outputs: &[&str]) {
        let mut lyrics = self.lyrics.borrow_mut();
        let count = lyrics.len();
        lyrics.retain(|output| outputs.contains(&output.as_str()));
        if lyrics.len() == count { return; }
        drop(lyrics);
        self.refresh_still();
    }

    fn refresh_still(self: &Rc<Self>) {
        let visible = bundled().is_some_and(|path| {
            self.screens().iter().any(|s| {
                let scene = s.canvas.imp().scene.borrow();
                [scene.new.as_ref(), scene.prime.as_ref()].into_iter().flatten().any(|f| f.path == path)
            })
        });
        if visible || self.decode_queue.running.get() { self.load(Some(420)); }
    }

    pub fn size_of(&self, output: &str) -> Option<(i32, i32)> {
        self.monitors().iter().find(|m| m.output == output).map(Monitor::pixels)
    }

    pub fn is_empty(&self) -> bool { self.mode.borrow().is_none() && self.shown.borrow().is_empty() }

    pub fn mode_image(self: &Rc<Self>, path: Option<String>) -> bool {
        let path = path.filter(|p| std::path::Path::new(p).is_file());
        if *self.mode.borrow() == path { return false; }
        *self.mode.borrow_mut() = path;
        self.previews.borrow_mut().clear();
        self.load(Some(420));
        if self.is_empty() {
            for screen in self.screens() {
                screen.canvas.imp().scene.replace(Scene::default());
                screen.canvas.queue_draw();
            }
        }
        true
    }

    pub fn when_ready(&self, f: impl FnOnce() + 'static) { *self.ready.borrow_mut() = Some(Box::new(f)); }

    pub fn remaining_ms(&self) -> i64 {
        self.screens().iter().map(|s| s.canvas.remaining_ms()).max().unwrap_or(0)
    }

    /// Shows `path` on `output` until [`Self::commit`] or [`Self::unpreview`], opening from a
    /// place on the screen if there is one.
    pub fn preview(self: &Rc<Self>, path: String, output: &str, from: Option<(f64, f64)>) {
        self.from.set(from);
        self.previews.borrow_mut().clear();
        self.previews.borrow_mut().insert(output.to_string(), path);
        self.load(Some(340));
    }

    pub fn unpreview(self: &Rc<Self>, _output: &str) {
        self.from.set(None);
        self.previews.borrow_mut().clear();
        self.load(Some(420));
    }

    pub fn commit(self: &Rc<Self>, path: String, output: &str) -> bool {
        if self.layout() == Layout::Separate {
            if !history(&path) { return false; }
            if let Err(e) = kit::prefs::update_table("wallpapers", |t| add_choices(t, [(output.to_string(), path)])) {
                eprintln!("digit: {e}");
                return false;
            }
            *self.prefs.borrow_mut() = kit::prefs::read();
        } else {
            if !remember(&path) { return false; }
            *self.shown.borrow_mut() = path;
        }
        self.previews.borrow_mut().clear();
        self.load(None);
        true
    }

    pub fn shown(&self) -> String { self.shown.borrow().clone() }

    pub fn chosen(&self, output: &str) -> String {
        let global = self.shown();
        let prefs = self.prefs.borrow();
        image_for(Layout::read(&prefs), &prefs, output, &global).to_string()
    }

    pub fn theme_image(&self) -> Option<String> {
        if let Some(path) = self.mode.borrow().clone() { return Some(path); }
        let global = self.shown();
        let prefs = self.prefs.borrow();
        let path = theme_source(Layout::read(&prefs), &prefs, &self.monitors(), &global).to_string();
        if std::path::Path::new(&path).is_file() { Some(path) } else { current().or_else(found) }
    }

    pub fn preview_frames(&self) -> Vec<(String, gdk::Texture, Rect)> {
        self.screens().iter().filter_map(|s| {
            let monitor = s.monitor.borrow().clone();
            let frame = s.canvas.imp().scene.borrow().new.clone()?;
            let region = frame.region_for(monitor.rect.w, monitor.rect.h);
            Some((monitor.output, frame.texture, region))
        }).collect()
    }

    /// What `output` shows now, small and blurred: the picture the lock screen and the app grid
    /// lie on. It is made when the wallpaper is, off the main thread, from the very crop the
    /// screen displays, so on a spanning wallpaper each screen blurs its own part. It stays the
    /// same texture until the screen's wallpaper changes.
    pub fn blurred(&self, output: &str) -> Option<gdk::Texture> {
        let screens = self.screens();
        let screen = screens.iter().find(|s| s.monitor.borrow().output == output).or(screens.first())?;
        let frame = screen.canvas.imp().scene.borrow().new.clone()?;
        frame.blur.map(|soft| soft.texture)
    }

    /// The same before it was blurred, to do that another way.
    pub fn plain(&self, output: &str) -> Option<std::sync::Arc<Plain>> {
        let screens = self.screens();
        let screen = screens.iter().find(|s| s.monitor.borrow().output == output).or(screens.first())?;
        let scene = screen.canvas.imp().scene.borrow();
        Some(scene.new.as_ref()?.blur.as_ref()?.plain.clone())
    }

    /// The wallpaper the screen `output`, `w` by `h`, shows, and where it's drawn to show it there
    /// as the desktop does: for the lock screen to clear into the same picture.
    pub fn sharp(&self, output: &str, w: f64, h: f64) -> Option<(gdk::Texture, graphene::Rect)> {
        let screens = self.screens();
        let screen = screens.iter().find(|s| s.monitor.borrow().output == output).or(screens.first())?;
        let frame = screen.canvas.imp().scene.borrow().new.clone()?;
        let rect = frame.fit(w, h, 1.0);
        Some((frame.texture, rect))
    }

    pub fn texture(&self, output: &str) -> Option<gdk::Texture> {
        let screens = self.screens();
        let screen = screens.iter().find(|s| s.monitor.borrow().output == output).or(screens.first())?;
        let frame = screen.canvas.imp().scene.borrow().new.clone()?;
        // The lock screen consumes a texture, so crop only on that explicit request.
        let monitor = screen.monitor.borrow().clone();
        let r = frame.region_for(monitor.rect.w, monitor.rect.h);
        if r == (Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }) { return Some(frame.texture); }
        let t = frame.texture;
        let mut downloader = gdk::TextureDownloader::new(&t);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = downloader.download_bytes();
        let pb = Pixbuf::from_bytes(&bytes, gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, t.width(), t.height(), stride as i32);
        let (w, h) = (t.width() as f64, t.height() as f64);
        let crop = pb.new_subpixbuf((r.x * w).floor() as i32, (r.y * h).floor() as i32, (r.w * w).floor().max(1.0) as i32, (r.h * h).floor().max(1.0) as i32).copy()?;
        Some(crate::stash::texture(&crop))
    }

    /// The colors of what `output` shows, the strongest first. None for a grey wallpaper.
    pub fn tints(&self, output: &str) -> std::sync::Arc<Vec<kit::palette::Rgb>> {
        self.screens().iter().find(|s| s.monitor.borrow().output == output).and_then(|s| s.canvas.imp().scene.borrow().new.as_ref().map(|f| f.tints.clone())).unwrap_or_default()
    }

    /// Each screen, and where to put what lies right on its wallpaper.
    pub fn layers(&self) -> Vec<(String, gtk::Overlay)> {
        self.screens().iter().map(|s| (s.monitor.borrow().output.clone(), s.layers.clone())).collect()
    }

    pub fn top_luma(&self, output: &str, band: f64) -> Option<f64> {
        let screen = self.screens().into_iter().find(|s| s.monitor.borrow().output == output)?;
        let frame = screen.canvas.imp().scene.borrow().new.clone()?;
        let monitor = screen.monitor.borrow().clone();
        let region = frame.region_for(monitor.rect.w, monitor.rect.h);
        Some(region_luma(&frame.luma, 128, 72, region, band))
    }

    pub fn set(self: &Rc<Self>, path: String) {
        *self.shown.borrow_mut() = path;
        *self.prefs.borrow_mut() = kit::prefs::read();
        self.previews.borrow_mut().clear();
        self.load(None);
    }

    pub fn rotate(self: &Rc<Self>, images: &[String]) -> bool {
        let monitors = self.monitors();
        let choices = rotation_images(images, &self.shown(), if self.layout() == Layout::Separate { monitors.len().max(1) } else { 1 });
        let Some(first) = choices.first() else { return false };
        if self.layout() == Layout::Separate
            && let Err(e) = kit::prefs::update_table("wallpapers", |t| add_choices(t, monitors.iter().zip(&choices).map(|(monitor, image)| (monitor.output.clone(), (*image).to_string()))))
        {
            eprintln!("digit: {e}");
            return false;
        }
        if !remember(first) { return false; }
        self.set((*first).to_string());
        true
    }

    fn load(self: &Rc<Self>, fade: Option<i64>) {
        let generation = self.loading.get() + 1;
        self.loading.set(generation);
        let monitors = self.monitors();
        if monitors.is_empty() || self.is_empty() { return; }
        if !self.decode_queue.begin(fade) { return; }
        let layout = self.layout();
        let b = bounds(&monitors);
        let scale = monitors.iter().map(|m| m.scale).fold(1.0, f64::max);
        let span_size = ((b.w * scale).ceil() as i32, (b.h * scale).ceil() as i32);
        let regions = span_regions(&monitors);
        let prefs = self.prefs.borrow().clone();
        let accent = self.accent.get();
        let previews = self.previews.borrow().clone();
        let global = self.shown();
        let mut requests = Vec::new();
        for (monitor, region) in monitors.iter().zip(regions) {
            let path = if layout == Layout::Span { previews.values().next() } else { previews.get(&monitor.output) };
            let path = path.cloned().or_else(|| self.mode.borrow().clone()).unwrap_or_else(|| image_for(layout, &prefs, &monitor.output, &global).to_string());
            let focus = kit::wallfocus::read(&prefs, if layout == Layout::Span { kit::wallfocus::SPAN } else { &monitor.output });
            // A span shares one texture, including a wordmark that may cross the seam.
            let lyrics = self.lyrics.borrow();
            let hide_logo = if layout == Layout::Span { !lyrics.is_empty() } else { lyrics.contains(&monitor.output) };
            requests.push(Render { hide_logo, output: monitor.output.clone(), path, size: if layout == Layout::Span { span_size } else { monitor.pixels() }, view: region, focus });
        }
        // Reuse live frames as well as the disk cache. A span keeps one shared texture,
        // including while changing geometry or previewing on multiple outputs.
        let live: Vec<Frame> = self.screens().iter().flat_map(|s| {
            let scene = s.canvas.imp().scene.borrow();
            [scene.new.clone(), scene.old.clone(), scene.prime.clone()].into_iter().flatten().chain(scene.passing.iter().map(|p| p.frame.clone())).collect::<Vec<_>>()
        }).collect();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let frames = gio::spawn_blocking(move || {
                decode_frames(requests, layout, b, global, live, accent)
            }).await;
            if let Some(fade) = this.decode_queue.finish() { this.load(fade); return; }
            let Ok(frames) = frames else { return };
            if this.loading.get() != generation { return; }
            let screens = this.screens();
            for (output, frame) in frames {
                if let Some(screen) = screens.iter().find(|s| s.monitor.borrow().output == output) {
                    let before = screen.canvas.imp().scene.borrow().new.clone();
                    if before.as_ref().is_some_and(|f| f.path == frame.path && f.hide_logo == frame.hide_logo && f.accent == frame.accent && f.region == frame.region && f.span_size == frame.span_size && f.focus == frame.focus && f.texture.width() == frame.texture.width() && f.texture.height() == frame.texture.height()) { continue; }
                    let geometry_changed = before.as_ref().is_some_and(|f| f.path == frame.path && (f.region != frame.region || f.span_size != frame.span_size || f.focus != frame.focus));
                    if this.offscreen.get() {
                        screen.canvas.imp().scene.replace(Scene { new: Some(frame), ..Scene::default() });
                    } else if before.as_ref().is_some_and(|old| frame.repaint_of(old)) {
                        screen.canvas.swap(frame, 260, Transition::Fade, None);
                    } else if let Some(ms) = fade.or(geometry_changed.then_some(420)) {
                        match this.from.get().filter(|_| fade.is_some() && !geometry_changed) {
                            Some(from) => screen.canvas.swap(frame, 520, Transition::Open, Some(from)),
                            None => screen.canvas.swap(frame, ms, Transition::Blend, None),
                        }
                    } else {
                        screen.canvas.show(frame);
                    }
                }
            }
            if this.offscreen.get() { crate::lock::appearance_changed(); } else { this.background_focus(); }
            let ready = this.ready.borrow_mut().take();
            if let Some(ready) = ready { glib::timeout_add_local_once(std::time::Duration::from_millis(150), ready); }
        });
    }

    pub fn destroy(&self) {
        self.loading.set(self.loading.get() + 1);
        self.decode_queue.pending.set(None);
        let screens: Vec<_> = self.screens.borrow_mut().drain(..).collect();
        for s in screens { s.window.destroy(); }
    }
}

/// Position-only changes aren't signalled by every Wayland backend. Read the compositor's
/// layout off the GTK thread too; this never changes compositor state.
pub fn watch_layout(app: &Rc<crate::app::App>) {
    let weak = Rc::downgrade(app);
    let pending = Rc::new(Cell::new(false));
    glib::timeout_add_local(std::time::Duration::from_millis(1500), move || {
        let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
        if pending.replace(true) { return glib::ControlFlow::Continue; }
        let (weak, pending) = (Rc::downgrade(&app), pending.clone());
        glib::spawn_future_local(async move {
            let positions = gio::spawn_blocking(kit::wm::outputs).await.unwrap_or_default();
            pending.set(false);
            if positions.is_empty() && kit::wm::which() != kit::wm::Wm::Other { return; }
            let Some(app) = weak.upgrade() else { return };
            let monitors = kit::screens::all();
            let before = app.wallpapers.monitors();
            let theme = app.wallpapers.theme_image();
            app.wallpapers.place_at(&monitors, &positions);
            if theme != app.wallpapers.theme_image() { crate::retheme(&app); }
            if before != app.wallpapers.monitors() {
                let picker = app.picker.borrow().clone();
                if let Some(picker) = picker { picker.refresh_layout(); }
            }
        });
        glib::ControlFlow::Continue
    });
}

fn luminance(b: u8, g: u8, r: u8) -> f64 {
    let lin = |c: u8| { let c = c as f64 / 255.0; if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } };
    0.0722 * lin(b) + 0.7152 * lin(g) + 0.2126 * lin(r)
}

fn region_luma(data: &[f32], w: usize, h: usize, region: Rect, band: f64) -> f64 {
    let left = (region.x * w as f64).floor() as usize;
    let top = (region.y * h as f64).floor() as usize;
    let right = ((region.x + region.w) * w as f64).ceil().min(w as f64) as usize;
    let bottom = ((region.y + region.h * band.clamp(0.0, 1.0)) * h as f64).ceil().max((top + 1) as f64).min(h as f64) as usize;
    let (mut sum, mut n) = (0.0, 0usize);
    for y in top..bottom {
        for x in left..right {
            sum += data[y * w + x] as f64;
            n += 1;
        }
    }
    if n == 0 { 0.0 } else { sum / n as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_the_wordmark_only_changes_the_middle_in_both_palettes() {
        for accent in [None, Rgb::hex("#35d7b2")] {
            let shown = render_still(accent, false, (640, 360)).unwrap();
            let hidden = render_still(accent, true, (640, 360)).unwrap();
            let a = shown.read_pixel_bytes();
            let b = hidden.read_pixel_bytes();
            assert_ne!(a, b);
            let stride = hidden.rowstride() as usize;
            let channels = hidden.n_channels() as usize;
            let center = &b[180 * stride + 320 * channels..][..channels];
            for y in 0..360 {
                for x in 0..640 {
                    let i = y * stride + x * channels;
                    let pixel = &b[i..i + channels];
                    if (280..360).contains(&x) && (155..205).contains(&y) {
                        assert_eq!(pixel, center);
                    } else {
                        assert_eq!(pixel, &a[i..i + channels]);
                    }
                }
            }
        }
    }

    #[test]
    fn still_follows_the_accent_without_lightening_the_middle() {
        let render = |color| still(Rgb::hex(color).unwrap(), (640, 360)).unwrap();
        let mint = render("#35d7b2");
        let peach = render("#ff9060");
        for pb in [&mint, &peach] {
            assert_eq!((pb.width(), pb.height()), (640, 360));
            let pixels = pb.read_pixel_bytes();
            let mid = (180 * pb.rowstride() + 255 * pb.n_channels()) as usize;
            assert!(pixels[mid..mid + 3].iter().all(|c| *c < 65));
        }
        let green = mint.read_pixel_bytes();
        let orange = peach.read_pixel_bytes();
        assert!(green[1] > green[0]);
        assert!(orange[0] > orange[1]);
    }

    #[test]
    fn decode_queue_replaces_pending_requests_with_the_latest() {
        let queue = DecodeQueue::default();
        assert!(queue.begin(None));
        assert!(!queue.begin(Some(340)));
        assert!(!queue.begin(Some(420)));
        assert!(!queue.begin(None));
        assert_eq!(queue.finish(), Some(None));
        assert!(queue.begin(Some(420)));
        assert_eq!(queue.finish(), None);
    }

    fn monitor(output: &str, x: f64, y: f64, w: f64, h: f64, scale: f64) -> Monitor {
        Monitor { output: output.into(), rect: Rect { x, y, w, h }, scale }
    }

    fn close(a: f64, b: f64) { assert!((a - b).abs() < 1e-9, "{a} != {b}"); }

    #[test]
    fn span_regions_follow_side_by_side_outputs_and_negative_origin() {
        let monitors = [monitor("DP-1", -1920.0, 0.0, 1920.0, 1080.0, 1.0), monitor("DP-2", 0.0, 0.0, 1920.0, 1080.0, 1.0)];
        assert_eq!(bounds(&monitors), Rect { x: -1920.0, y: 0.0, w: 3840.0, h: 1080.0 });
        assert_eq!(span_regions(&monitors), [Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }, Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }]);
    }

    #[test]
    fn span_regions_follow_stacked_outputs_with_a_gap() {
        let monitors = [monitor("DP-1", 0.0, -1200.0, 1920.0, 1080.0, 1.0), monitor("DP-2", 0.0, 0.0, 1920.0, 1080.0, 1.0)];
        let regions = span_regions(&monitors);
        close(regions[0].h, 1080.0 / 2280.0);
        close(regions[1].y, 1200.0 / 2280.0);
        close(regions[1].h, regions[0].h);
        assert!(regions[0].y + regions[0].h < regions[1].y);
    }

    #[test]
    fn span_uses_logical_sizes_for_mixed_size_and_fractional_scale_outputs() {
        // A 4K output at 2x and a 2560x1440 output at 1.25x.
        let monitors = [monitor("DP-1", 0.0, 36.0, 1920.0, 1080.0, 2.0), monitor("DP-2", 1920.0, 0.0, 2048.0, 1152.0, 1.25)];
        assert_eq!(monitors[0].pixels(), (3840, 2160));
        assert_eq!(monitors[1].pixels(), (2560, 1440));
        let regions = span_regions(&monitors);
        close(regions[0].w, 1920.0 / 3968.0);
        close(regions[0].y, 36.0 / 1152.0);
        close(regions[0].h, 1080.0 / 1152.0);
        close(regions[1].x, regions[0].w);
        close(regions[1].x + regions[1].w, 1.0);
    }

    #[test]
    fn cover_crop_centers_without_changing_aspect_ratio() {
        assert_eq!(cover_crop((4000.0, 2000.0), (1000.0, 1000.0)), Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 });
        assert_eq!(cover_crop((2000.0, 4000.0), (1000.0, 1000.0)), Rect { x: 0.0, y: 0.25, w: 1.0, h: 0.5 });
        for (image, target) in [((3840.0, 2160.0), (3968.0, 1152.0)), ((1080.0, 1920.0), (1920.0, 3000.0))] {
            let r = cover_crop(image, target);
            close(image.0 * r.w / (image.1 * r.h), target.0 / target.1);
        }
    }

    #[test]
    fn cover_crop_composes_with_monitor_regions_to_keep_seams_aligned() {
        let crop = cover_crop((3840.0, 2160.0), (3840.0, 1080.0));
        let left = crop.sub(Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 });
        let right = crop.sub(Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 });
        close(left.x + left.w, right.x);
        assert_eq!(left, Rect { x: 0.0, y: 0.25, w: 0.5, h: 0.5 });
        assert_eq!(right, Rect { x: 0.5, y: 0.25, w: 0.5, h: 0.5 });
    }

    fn choices() -> toml::Table {
        "wallpaper_layout = 'separate'\nprimary_monitor = 'DP-2'\n[wallpapers]\n'DP-1' = '/one.png'\n'DP-2' = '/two.png'\n'HDMI-A-1' = '/unplugged.png'\n'empty' = ''".parse().unwrap()
    }

    #[test]
    fn separate_lookup_is_connector_specific_and_falls_back_to_global() {
        let prefs = choices();
        assert_eq!(image_for(Layout::Separate, &prefs, "DP-1", "/global.png"), "/one.png");
        assert_eq!(image_for(Layout::Separate, &prefs, "unknown", "/global.png"), "/global.png");
        assert_eq!(image_for(Layout::Separate, &prefs, "empty", "/global.png"), "/global.png");
        for layout in [Layout::Same, Layout::Span] { assert_eq!(image_for(layout, &prefs, "DP-1", "/global.png"), "/global.png"); }
    }

    #[test]
    fn connector_updates_preserve_disconnected_choices_and_explicit_global_choices() {
        let mut prefs = choices();
        let next = connector_choices(&prefs, [("DP-1".into(), "/global.png".into())]);
        assert_eq!(next["HDMI-A-1"].as_str(), Some("/unplugged.png"));
        assert_eq!(next["DP-2"].as_str(), Some("/two.png"));
        prefs.insert("wallpapers".into(), toml::Value::Table(next));
        assert_eq!(image_for(Layout::Separate, &prefs, "DP-1", "/new-global.png"), "/global.png");
        let serialized = toml::to_string(&prefs).unwrap();
        assert_eq!(serialized.parse::<toml::Table>().unwrap(), prefs);
    }

    #[test]
    fn theme_uses_primary_wallpaper_in_separate_and_global_in_other_layouts() {
        let prefs = choices();
        let monitors = [monitor("DP-1", 0.0, 0.0, 1920.0, 1080.0, 1.0), monitor("DP-2", 1920.0, 0.0, 1920.0, 1080.0, 1.0)];
        assert_eq!(theme_source(Layout::Separate, &prefs, &monitors, "/global.png"), "/two.png");
        for layout in [Layout::Same, Layout::Span] { assert_eq!(theme_source(layout, &prefs, &monitors, "/global.png"), "/global.png"); }
        assert_eq!(theme_source(Layout::Separate, &prefs, &monitors[..1], "/global.png"), "/one.png");
        assert_eq!(theme_source(Layout::Separate, &prefs, &[], "/global.png"), "/global.png");
    }

    #[test]
    fn theme_uses_first_monitor_when_primary_is_unset_or_has_no_choice() {
        let mut prefs = choices();
        prefs.remove("primary_monitor");
        let monitors = [monitor("DP-1", 0.0, 0.0, 1920.0, 1080.0, 1.0)];
        assert_eq!(theme_source(Layout::Separate, &prefs, &monitors, "/global.png"), "/one.png");
        let unknown = [monitor("new-output", 0.0, 0.0, 1920.0, 1080.0, 1.0)];
        assert_eq!(theme_source(Layout::Separate, &prefs, &unknown, "/global.png"), "/global.png");
    }

    #[test]
    fn rotation_assigns_different_consecutive_images_and_wraps_when_exhausted() {
        let images = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(rotation_images(&images, "a", 3), ["b", "c", "a"]);
        assert_eq!(rotation_images(&images, "c", 2), ["a", "b"]);
        assert_eq!(rotation_images(&images, "missing", 4), ["a", "b", "c", "a"]);
        assert!(rotation_images(&[], "a", 3).is_empty());
        assert_eq!(rotation_images(&["only".into()], "only", 3), ["only", "only", "only"]);
        let next = connector_choices(&choices(), [("DP-1".into(), "b".into()), ("DP-2".into(), "c".into())]);
        assert_eq!(next["HDMI-A-1"].as_str(), Some("/unplugged.png"));
    }

    #[test]
    fn luminance_uses_linear_light_and_bgra_channel_order() {
        close(luminance(0, 0, 255), 0.2126);
        close(luminance(255, 0, 0), 0.0722);
        close(luminance(255, 255, 255), 1.0);
        assert!(luminance(128, 128, 128) < 0.22);
    }

    #[test]
    fn luma_samples_each_monitors_region_and_its_top_band() {
        let (w, h) = (24, 12);
        let mut data = vec![0.0; w * h];
        // Upper-right is white, lower-left is white; the other two quadrants are black.
        for y in 0..h { for x in 0..w {
            if (x >= w / 2) == (y < h / 2) { data[y * w + x] = 1.0; }
        } }
        let left = Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 };
        let right = Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 };
        close(region_luma(&data, w, h, left, 0.5), 0.0);
        close(region_luma(&data, w, h, right, 0.5), 1.0);
        close(region_luma(&data, w, h, left, 1.0), 0.5);
        close(region_luma(&data, w, h, right, 1.0), 0.5);
        let bottom = Rect { x: 0.0, y: 0.5, w: 0.5, h: 0.5 };
        close(region_luma(&data, w, h, bottom, 0.32), 1.0);
    }

    #[test]
    fn layout_defaults_to_same_and_ignores_unknown_values() {
        assert_eq!(Layout::read(&toml::Table::new()), Layout::Same);
        assert_eq!(Layout::read(&"wallpaper_layout = 'invalid'".parse().unwrap()), Layout::Same);
        for layout in [Layout::Same, Layout::Span, Layout::Separate] {
            let prefs = [("wallpaper_layout".into(), toml::Value::String(layout.key().into()))].into_iter().collect();
            assert_eq!(Layout::read(&prefs), layout);
        }
        assert_eq!(span_regions(&[monitor("only", -20.0, 10.0, 1920.0, 1080.0, 1.5)]), [Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }]);
        assert!(span_regions(&[]).is_empty());
    }

    #[test]
    fn centered_lyrics_on_one_output_do_not_hide_another_outputs_wordmark() {
        let monitors = [monitor("left", 0.0, 0.0, 80.0, 40.0, 1.0), monitor("right", 80.0, 0.0, 80.0, 40.0, 1.0)];
        let requests = monitors.iter().map(|m| Render {
            output: m.output.clone(), hide_logo: m.output == "left", path: "still".into(),
            size: (80, 40), view: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, focus: kit::wallfocus::CENTER,
        }).collect();
        let frames = render_frames(requests, Layout::Same, bounds(&monitors), "still".into(), |_, size, _, hide| {
            Some(crate::stash::texture(&render_still(None, hide, size)?))
        });
        assert_eq!(frames.len(), 2);
        assert_ne!(frames[0].1.texture.as_ptr(), frames[1].1.texture.as_ptr());
        let walls = Rc::new(Wallpapers::default());
        walls.center_lyrics("left", true);
        walls.center_lyrics("right", true);
        walls.keep_center_lyrics(&["right"]);
        assert!(!walls.lyrics.borrow().contains("left"));
        assert!(walls.lyrics.borrow().contains("right"));
        walls.center_lyrics("right", false);
        assert!(walls.lyrics.borrow().is_empty());
    }

    #[test]
    fn span_decodes_one_shared_texture_for_all_outputs() {
        let path = "/no-file-needed.png".to_string();
        let texture: gdk::Texture = gdk::MemoryTexture::new(80, 40, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![255u8; 80 * 40 * 4]), 80 * 4).upcast();
        let monitors = [monitor("left", 0.0, 0.0, 40.0, 40.0, 1.0), monitor("right", 40.0, 0.0, 40.0, 40.0, 1.0)];
        let requests = monitors.iter().zip(span_regions(&monitors)).map(|(m, view)| Render { hide_logo: false, output: m.output.clone(), path: path.clone(), size: (80, 40), view, focus: kit::wallfocus::CENTER }).collect();
        let mut decodes = 0;
        let decoded = render_frames(requests, Layout::Span, bounds(&monitors), path.clone(), |_, _, _, _| {
            decodes += 1;
            Some(texture.clone())
        });
        assert_eq!(decodes, 1);
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].1.texture.as_ptr(), decoded[1].1.texture.as_ptr());
        close(decoded[0].1.region.x + decoded[0].1.region.w, decoded[1].1.region.x);
        // A cancelled preview can reuse the previous frame even if the file has gone away.
        let restored = decode_frames(vec![Render { hide_logo: false, output: "left".into(), path: path.clone(), size: (80, 40), view: span_regions(&monitors)[0], focus: kit::wallfocus::CENTER }], Layout::Span, bounds(&monitors), path, vec![decoded[0].1.clone()], None);
        assert_eq!(restored[0].1.texture.as_ptr(), decoded[0].1.texture.as_ptr());
    }

    #[test]
    fn still_repaints_only_fade_for_the_same_view() {
        let texture = gdk::MemoryTexture::new(2, 1, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![255u8; 8]), 8).upcast();
        let old = Frame { hide_logo: false, accent: None, texture, luma: Default::default(), tints: Default::default(), path: "still".into(), region: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, span_size: None, focus: kit::wallfocus::CENTER, blur: None };
        let hidden = Frame { hide_logo: true, ..old.clone() };
        let tinted = Frame { accent: Rgb::hex("#35d7b2"), ..old.clone() };
        assert!(hidden.repaint_of(&old) && old.repaint_of(&hidden));
        assert!(tinted.repaint_of(&old) && old.repaint_of(&tinted));
        assert!(!old.repaint_of(&old));
        assert!(!Frame { path: "other".into(), ..hidden }.repaint_of(&old));
        assert!(!Frame { focus: (0.1, 0.2, 1.5), ..tinted }.repaint_of(&old));
    }

    #[test]
    fn old_frame_covers_a_resized_output_without_distortion() {
        let texture = gdk::MemoryTexture::new(80, 40, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![255u8; 80 * 40 * 4]), 80 * 4).upcast();
        let frame = Frame { hide_logo: false, accent: None, texture, luma: Default::default(), tints: Default::default(), path: "image".into(), region: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, span_size: None, focus: kit::wallfocus::CENTER, blur: None };
        assert_eq!(frame.region_for(40.0, 40.0), Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 });
        let fit = frame.fit(40.0, 40.0, 1.0);
        close(fit.width() as f64 / fit.height() as f64, 2.0);
        close(fit.x() as f64, -20.0);
    }

    #[test]
    fn transition_keeps_the_previous_crop_until_the_new_region_is_warm() {
        let texture = gdk::MemoryTexture::new(2, 1, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![255u8; 8]), 8).upcast();
        let old = Frame { hide_logo: false, accent: None, texture, luma: Default::default(), tints: Default::default(), path: "image".into(), region: Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }, span_size: Some((2, 1)), focus: kit::wallfocus::CENTER, blur: None };
        let new = Frame { region: Rect { x: 0.5, ..old.region }, ..old.clone() };
        let mut scene = Scene { new: Some(old.clone()), prime: Some(new.clone()), ..Scene::default() };
        scene.step(100);
        assert_eq!(scene.new.as_ref().unwrap().region, old.region);
        scene.step(200);
        assert_eq!(scene.old.as_ref().unwrap().region, old.region);
        assert_eq!(scene.new.as_ref().unwrap().region, new.region);
        assert_eq!(scene.moving(201), !motion::reduced());
        scene.step(200 + SPAN);
        assert!(scene.old.is_none());
        assert_eq!(scene.new.as_ref().unwrap().region, new.region);
    }

    #[test]
    fn a_picture_still_coming_in_goes_on_under_the_next_one() {
        if motion::reduced() { return; }
        let texture = gdk::MemoryTexture::new(2, 1, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![255u8; 8]), 8).upcast();
        let blank = Frame { hide_logo: false, accent: None, texture, luma: Default::default(), tints: Default::default(), path: "0".into(), region: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, span_size: None, focus: kit::wallfocus::CENTER, blur: None };
        let mut scene = Scene { new: Some(blank.clone()), ..Scene::default() };
        let next = |scene: &mut Scene, n: i64, now: i64| {
            scene.follow(Frame { path: n.to_string(), ..blank.clone() }, now);
            (scene.start, scene.span, scene.transition) = (now, 1000, Transition::Open);
        };
        let under = |s: &Scene| (s.old.as_ref().map(|f| f.path.clone()), s.passing.iter().map(|p| p.frame.path.clone()).collect::<Vec<_>>().join(""));
        next(&mut scene, 1, 1000);
        assert_eq!(under(&scene), (Some("0".into()), "".into()));
        next(&mut scene, 2, 1400);
        next(&mut scene, 3, 1800);
        assert_eq!(under(&scene), (Some("0".into()), "12".into()));
        assert!((scene.passing[0].progress(1800) - 0.8).abs() < 1e-9, "it keeps its own time");
        scene.step(2100);
        assert_eq!(under(&scene), (Some("1".into()), "2".into()), "all there, so nothing under it shows");
        for n in 4..9 { next(&mut scene, n, 2100 + n); }
        assert_eq!(under(&scene), (Some("4".into()), "567".into()));
        scene.step(9000);
        assert_eq!(under(&scene), (None, "".into()));
    }

    #[test]
    fn custom_folder_replaces_default_search_locations() {
        let pictures = PathBuf::from("/pictures");
        let defaults = vec![pictures.join("Wallpapers"), pictures.join("wallpapers"), pictures.clone()];
        for value in ["", "  ", "relative/folder", "/bad\nfolder"] {
            assert_eq!(search_directories(value, pictures.clone()), defaults);
        }
        assert_eq!(search_directories(" /custom/wallpapers ", pictures.clone()), vec![PathBuf::from("/custom/wallpapers")]);
        assert_eq!(search_directories("~/Art", pictures), vec![glib::home_dir().join("Art")]);
    }

    #[test]
    fn wallpaper_scan_only_lists_images_in_the_selected_folder() {
        let dir = std::env::temp_dir().join(format!("digit-wallpapers-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(dir.join("nested.png")).unwrap();
        std::fs::write(dir.join("wall.PNG"), "image").unwrap();
        std::fs::write(dir.join("notes.txt"), "text").unwrap();
        std::fs::write(dir.join("nested.png/inside.jpg"), "image").unwrap();
        assert_eq!(listed(&dir), vec![dir.join("wall.PNG").display().to_string()]);
        assert!(listed(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn folders_inside_are_only_read_when_asked_for() {
        let dir = std::env::temp_dir().join(format!("digit-wallpaper-deep-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("nature/lakes")).unwrap();
        std::fs::create_dir_all(dir.join(".trash")).unwrap();
        for file in ["top.png", "nature/wood.jpg", "nature/lakes/lake.webp", "nature/notes.txt", ".trash/old.png"] {
            std::fs::write(dir.join(file), "x").unwrap();
        }
        // A way back in would never end.
        std::os::unix::fs::symlink(&dir, dir.join("nature/again")).unwrap();
        let names = |list: Vec<String>| list.iter().map(|p| p.rsplit('/').next().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(names(listed(&dir)), ["top.png".to_string()].into());
        assert_eq!(names(listed_deep(&dir)), ["lake.webp", "top.png", "wood.jpg"].map(str::to_string).into());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_crop_with_a_focus_comes_from_the_decode_not_a_second_centring() {
        // The decode already keeps the part the focus points at, so the frame's own crop of it
        // is the whole texture however the focus is set.
        let texture: gdk::Texture = gdk::MemoryTexture::new(80, 40, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![255u8; 80 * 40 * 4]), 80 * 4).upcast();
        let monitors = [monitor("a", 0.0, 0.0, 80.0, 40.0, 1.0)];
        let mut asked = Vec::new();
        let frames = render_frames(vec![Render { hide_logo: false, output: "a".into(), path: "p".into(), size: (80, 40), view: span_regions(&monitors)[0], focus: (0.5, 0.0, 1.0) }], Layout::Same, bounds(&monitors), "p".into(), |_, _, focus, _| {
            asked.push(focus);
            Some(texture.clone())
        });
        assert_eq!(asked, [(0.5, 0.0, 1.0)]);
        assert_eq!(frames[0].1.focus, (0.5, 0.0, 1.0));
        assert_eq!(frames[0].1.region, Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
    }

    #[test]
    fn a_wallpaper_goes_to_the_graphics_card_in_its_own_order() {
        let red: gdk::Texture = gdk::MemoryTexture::new(2, 1, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_static(&[255, 0, 0, 255, 0, 0]), 6).upcast();
        let made = quick(red);
        assert_eq!(made.format(), gdk::MemoryFormat::B8g8r8x8);
        assert_eq!(bgra(&made).read_pixel_bytes()[..3], [0, 0, 255]);
        assert_eq!(quick(made.clone()).as_ptr(), made.as_ptr(), "one that is right already stays the same");
    }

    #[test]
    fn a_live_frame_is_not_reused_for_another_focus() {
        let texture: gdk::Texture = gdk::MemoryTexture::new(80, 40, gdk::MemoryFormat::B8g8r8a8, &glib::Bytes::from_owned(vec![255u8; 80 * 40 * 4]), 80 * 4).upcast();
        let live = Frame { hide_logo: false, accent: None, texture: texture.clone(), luma: Default::default(), tints: Default::default(), path: "/gone.png".into(), region: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, span_size: None, focus: kit::wallfocus::CENTER, blur: None };
        let monitors = [monitor("a", 0.0, 0.0, 80.0, 40.0, 1.0)];
        let request = |focus| vec![Render { hide_logo: false, output: "a".into(), path: "/gone.png".into(), size: (80, 40), view: span_regions(&monitors)[0], focus }];
        // The same focus reuses the frame even though the file is gone ...
        let same = decode_frames(request(kit::wallfocus::CENTER), Layout::Same, bounds(&monitors), "/gone.png".into(), vec![live.clone()], None);
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].1.texture.as_ptr(), texture.as_ptr());
        // ... a new one does not: it needs a decode, and there is no file to decode.
        assert!(decode_frames(request((0.5, 0.0, 1.0)), Layout::Same, bounds(&monitors), "/gone.png".into(), vec![live], None).is_empty());
    }

    #[test]
    fn the_soft_copy_keeps_a_flat_color_and_spreads_an_edge() {
        let (w, h, stride) = (24usize, 6usize, 24 * 4);
        let flat = vec![200u8; stride * h];
        let mut out = vec![0u8; flat.len()];
        box_pass(&flat, &mut out, w, h, stride, 3, true);
        assert!(out.iter().all(|v| *v == 200), "a flat image doesn't darken at its edges");
        // Black on the left half, white on the right: the middle goes grey, the far ends stay put.
        let mut edge = vec![0u8; stride * h];
        for y in 0..h { for x in w / 2..w { for c in 0..4 { edge[y * stride + x * 4 + c] = 255; } } }
        box_pass(&edge, &mut out, w, h, stride, 3, true);
        assert_eq!(out[0], 0);
        assert_eq!(out[(w - 1) * 4], 255);
        let middle = out[(w / 2) * 4];
        assert!(middle > 0 && middle < 255);
        // Down a column the same image is unchanged, as every row is the same.
        let mut tall = vec![0u8; stride * h];
        box_pass(&edge, &mut tall, w, h, stride, 3, false);
        assert_eq!(tall, edge);
    }

    #[test]
    fn box_passes_come_close_to_the_blur_asked_for() {
        assert_eq!(reaches(7.48), [SOFT_REACH; 3]);
        for d in [1.6, 5.0, 8.3, 17.0] {
            let got = (reaches(d).iter().map(|r| ((2 * r + 1).pow(2) - 1) as f64 / 12.0).sum::<f64>()).sqrt();
            assert!((got - d).abs() < 0.3, "{d}: {got}");
        }
    }

    #[test]
    fn softening_gives_the_screens_shape_and_a_texture() {
        let pb = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, 320, 180).unwrap();
        pb.fill(0x336699ff);
        let soft = soften(&pb, Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, 16.0 / 9.0).unwrap();
        assert_eq!((soft.texture.width(), soft.texture.height()), (SOFT_W, 270));
        // A tall screen gets a tall copy.
        let tall = soften(&pb, Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 }, 0.5625).unwrap();
        assert_eq!((tall.texture.width(), tall.texture.height()), (SOFT_W, 853));
    }

}
