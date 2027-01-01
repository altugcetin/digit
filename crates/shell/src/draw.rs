use crate::config::Config;
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*};
use kit::palette::Rgb;
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Hash, PartialEq, Eq)]
struct Key {
    widget: usize,
    text: String,
    px: u32,
    face: (u8, i32),
    glyphs: &'static str,
    family: String,
    width: i32,
    align: u8,
}

const LAYOUT_LIMIT: usize = 768;

struct CachedLayout {
    owner: glib::WeakRef<gtk::Widget>,
    layout: pango::Layout,
}

#[derive(Default)]
struct Layouts {
    clock: u64,
    entries: HashMap<Key, (u64, CachedLayout)>,
}

// Free a batch so a stream of changing numbers doesn't scan the cache on every miss.
// Every access has a distinct stamp, including hits from widgets that redraw constantly.
fn evict_oldest<K, V>(entries: &mut HashMap<K, (u64, V)>) {
    let mut ages: Vec<_> = entries.values().map(|(stamp, _)| *stamp).collect();
    let cutoff = *ages.select_nth_unstable(LAYOUT_LIMIT / 8).1;
    entries.retain(|_, (stamp, _)| *stamp >= cutoff);
}

thread_local! {
    /// Layouts by widget address, each with that widget held weakly: a new widget can land on
    /// a dead one's address, and must not get layouts made from the dead one's Pango context.
    static LAYOUTS: RefCell<Layouts> = RefCell::new(Layouts::default());
    static RASTER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ZOOM: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
    static GROWN: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
    /// The family text and numbers are drawn in instead of the shell's own, while [`in_font`] runs.
    static FAMILY: RefCell<String> = const { RefCell::new(String::new()) };
    /// Outlines unhinted (see [`layout`]), but glyphs on whole pixels: placed at fractions,
    /// each glyph is kept once for every fraction it lands on, and the GL renderer's glyph
    /// cache fills and is redrawn all the more often.
    static UNHINTED: gtk::cairo::FontOptions = {
        let mut o = gtk::cairo::FontOptions::new().expect("cairo font options");
        o.set_hint_style(gtk::cairo::HintStyle::None);
        o.set_hint_metrics(gtk::cairo::HintMetrics::On);
        o.set_antialias(gtk::cairo::Antialias::Gray);
        o
    };
}

/// Runs `draw` with its text and numbers in `family`, the shell's own fonts when it's empty:
/// the desktop widgets' font setting. Icons keep their own font.
pub fn in_font(family: &str, draw: impl FnOnce()) {
    let was = FAMILY.with(|f| f.replace(family.to_string()));
    draw();
    FAMILY.with(|f| *f.borrow_mut() = was);
}


/// Runs `draw` for a surface whose snapshot is scaled by `k` (a desktop widget at its size, see
/// `deskcards::sized`): text and icons are then laid out at the size they show at and drawn with
/// the scale undone, since GSK draws glyphs laid out at one size and scaled to another clipped.
pub fn zoomed(k: f64, draw: impl FnOnce()) {
    let was = ZOOM.with(|z| z.replace(if k.is_finite() && k > 0.0 { k } else { 1.0 }));
    draw();
    ZOOM.with(|z| z.set(was));
}

fn zoom() -> f64 {
    ZOOM.with(|z| z.get())
}

/// The nearest size text is drawn at while it's scaled by `k`. GSK makes the fonts and glyphs of
/// each size anew and keeps them, so an animation through sizes that are all different only adds
/// to memory; these steps are too small to see.
pub fn step(k: f64) -> f64 {
    (k * 64.0).round() / 64.0
}

/// Runs `draw` for a snapshot scaled by `k` while something animates: its text and icons keep to
/// the sizes of [`step`], the rest is drawn at just the size it's scaled to.
pub fn grown(k: f64, draw: impl FnOnce()) {
    let was = GROWN.with(|g| g.get());
    GROWN.with(|g| g.set(was * k));
    draw();
    GROWN.with(|g| g.set(was));
}

/// How much [`put`] scales text by, to bring it to a size of [`step`].
fn evened(grown: f64) -> f64 {
    if grown > 0.0 && step(grown) > 0.0 { step(grown) / grown } else { 1.0 }
}


static RASTER_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns the cairo path of [`rasterized`] on or off: the "Draw desktop text with cairo" setting.
pub fn set_raster(on: bool) {
    RASTER_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Runs `draw`, with its text and icons rasterized by cairo instead of GSK's glyph cache when the
/// setting is on (it is off by default).
///
/// For surfaces that redraw rarely, like the desktop clock and widgets: with GTK's OpenGL
/// renderer on NVIDIA, a frame sometimes draws with glyphs missing (cause unknown; it doesn't
/// happen with Vulkan), and such a frame stays on screen until the next redraw, up to a minute
/// later. A cairo node is drawn on the CPU and uploaded as a plain texture, so it never touches
/// the renderer's glyph atlas.
pub fn rasterized(draw: impl FnOnce()) {
    let was = RASTER.with(|r| r.replace(RASTER_ON.load(std::sync::atomic::Ordering::Relaxed)));
    draw();
    RASTER.with(|r| r.set(was));
}

/// Draws `l`, laid out `k` times as large as the snapshot's units (see [`zoomed`]), at the
/// snapshot's origin; through cairo inside [`rasterized`].
fn put(s: &gtk::Snapshot, l: &pango::Layout, color: Rgb, k: f64) {
    if !RASTER.with(|r| r.get()) {
        if k != 1.0 {
            s.scale(1.0 / k as f32, 1.0 / k as f32);
        }
        let even = evened(GROWN.with(|g| g.get()));
        if (even - 1.0).abs() > 1e-6 {
            // Around its middle, so it stays where it is on what it's drawn on.
            let (_, r) = l.pixel_extents();
            let (cx, cy) = (r.x() as f32 + r.width() as f32 / 2.0, r.y() as f32 + r.height() as f32 / 2.0);
            s.translate(&graphene::Point::new(cx, cy));
            s.scale(even as f32, even as f32);
            s.translate(&graphene::Point::new(-cx, -cy));
        }
        s.append_layout(l, &color.rgba());
        return;
    }
    let (ink, logical) = l.pixel_extents();
    let x0 = ink.x().min(logical.x()) - 2;
    let y0 = ink.y().min(logical.y()) - 2;
    let x1 = (ink.x() + ink.width()).max(logical.x() + logical.width()) + 2;
    let y1 = (ink.y() + ink.height()).max(logical.y() + logical.height()) + 2;
    // The scale is undone inside cairo: GL draws nothing of a cairo node under a transform that
    // undoes the one around it.
    let k32 = k as f32;
    let cr = s.append_cairo(&graphene::Rect::new(x0 as f32 / k32, y0 as f32 / k32, (x1 - x0) as f32 / k32, (y1 - y0) as f32 / k32));
    cr.scale(1.0 / k, 1.0 / k);
    cr.set_source_rgba(color.r, color.g, color.b, color.a);
    kit::paint::show(&cr, l);
}

fn face_key(face: Face) -> (u8, i32) {
    match face {
        Face::Text(w) => (0, w),
        Face::Number(w) => (1, w),
        Face::Icon(f) => (2, f as i32),
        Face::Lines => (3, 0),
    }
}

fn cached(widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face, width: i32, align: pango::Alignment) -> pango::Layout {
    let key = Key {
        widget: widget.as_ref().as_ptr() as usize,
        text: text.to_string(),
        px: (px * 64.0) as u32,
        face: face_key(face),
        glyphs: kit::style::glyph_family(),
        family: FAMILY.with(|f| f.borrow().clone()),
        width,
        align: match align {
            pango::Alignment::Left => 0,
            pango::Alignment::Center => 1,
            _ => 2,
        },
    };
    let widget = widget.as_ref();
    let hit = LAYOUTS.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.clock += 1;
        let now = cache.clock;
        let (stamp, entry) = cache.entries.get_mut(&key)?;
        if entry.owner.upgrade().as_ref() != Some(widget) { return None; }
        *stamp = now;
        Some(entry.layout.clone())
    });
    if let Some(l) = hit {
        return l;
    }
    let l = layout(widget, cfg, text, px, face);
    if width > 0 {
        l.set_width(width * pango::SCALE);
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.set_single_paragraph_mode(true);
        l.set_alignment(align);
    }
    LAYOUTS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.entries.len() >= LAYOUT_LIMIT {
            cache.entries.retain(|_, (_, entry)| entry.owner.upgrade().is_some());
            if cache.entries.len() >= LAYOUT_LIMIT {
                evict_oldest(&mut cache.entries);
            }
        }
        let stamp = cache.clock;
        cache.entries.insert(key, (stamp, CachedLayout { owner: widget.downgrade(), layout: l.clone() }));
    });
    l
}

/// Invalidate hand-drawn glyphs in every open panel, including idle canvases.
pub fn glyphs_changed() {
    LAYOUTS.with(|cache| cache.borrow_mut().entries.clear());
    fn redraw(widget: &gtk::Widget) {
        widget.queue_draw();
        let mut child = widget.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            redraw(&widget);
        }
    }
    for window in gtk::Window::list_toplevels() { redraw(&window); }
}

pub fn forget(widget: &impl IsA<gtk::Widget>) {
    let id = widget.as_ref().as_ptr() as usize;
    LAYOUTS.with(|c| c.borrow_mut().entries.retain(|k, _| k.widget != id));
}

pub fn shaped(widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face) -> pango::Layout {
    cached(widget, cfg, text, px, face, 0, pango::Alignment::Left)
}

#[derive(Clone, Copy)]
pub enum Face {
    Text(i32),
    Number(i32),
    Icon(bool),
    /// An icon that's only lines, drawn heavier to hold up beside filled ones.
    Lines,
}

fn weight(w: i32) -> pango::Weight {
    if w >= 550 {
        pango::Weight::Semibold
    } else if w >= 480 {
        pango::Weight::Medium
    } else {
        pango::Weight::Normal
    }
}

/// The family set by [`in_font`], else `own`.
fn family_or(own: &str) -> String {
    FAMILY.with(|f| { let f = f.borrow(); if f.is_empty() { own.to_string() } else { f.clone() } })
}

/// A context for unhinted text: GSK sizes a glyph's room by its unhinted outline, so a hinted
/// bold capital that snaps a pixel taller loses its top row.
pub fn unhinted(widget: &impl IsA<gtk::Widget>) -> pango::Context {
    let ctx = widget.as_ref().create_pango_context();
    UNHINTED.with(|o| kit::paint::font_options(&ctx, o));
    ctx
}

pub fn layout(widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face) -> pango::Layout {
    let ctx = unhinted(widget);
    let l = pango::Layout::new(&ctx);
    l.set_text(text);
    let mut fd = pango::FontDescription::new();
    fd.set_absolute_size(px * pango::SCALE as f64);
    match face {
        Face::Text(w) => {
            fd.set_family(&family_or(&cfg.font));
            fd.set_variations(Some(&format!("wght={w}")));
            fd.set_weight(weight(w));
        }
        Face::Number(w) => {
            fd.set_family(&family_or(&cfg.numbers));
            fd.set_variations(Some(&format!("wght={w}")));
            fd.set_weight(weight(w));
        }
        Face::Icon(fill) => {
            fd.set_family(kit::style::glyph_family());
            fd.set_variations(Some(&format!("FILL={},wght=400,opsz={}", fill as i32, px.clamp(20.0, 48.0))));
        }
        Face::Lines => {
            fd.set_family(kit::style::glyph_family());
            fd.set_variations(Some(&format!("FILL=1,wght=700,opsz={}", px.clamp(20.0, 48.0))));
        }
    }
    l.set_font_description(Some(&fd));
    if matches!(face, Face::Number(_)) {
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFontFeatures::new("tnum 1"));
        l.set_attributes(Some(&attrs));
    }
    l
}

pub fn width(widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face) -> f64 {
    let k = zoom();
    shaped(widget, cfg, text, px * k, face).pixel_extents().1.width() as f64 / k
}

#[allow(clippy::too_many_arguments)]
pub fn text(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face, color: Rgb, x: f64, mid: f64, width: f64, align: pango::Alignment) {
    if width <= 4.0 || text.is_empty() {
        return;
    }
    let k = zoom();
    let (l, x, y) = placed(widget, cfg, text, px, face, x, mid, width, align);
    s.save();
    s.translate(&graphene::Point::new(x as f32, y as f32));
    put(s, &l, color, k);
    s.restore();
}

/// The layout [`text`] draws, and where its corner goes.
#[allow(clippy::too_many_arguments)]
fn placed(widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face, x: f64, mid: f64, width: f64, align: pango::Alignment) -> (pango::Layout, f64, f64) {
    let k = zoom();
    let l = cached(widget, cfg, text, px * k, face, (width * k).round().max(1.0) as i32, align);
    let h = l.pixel_extents().1.height() as f64 / k;
    // Rounded where a unit is a pixel; zoomed, a unit isn't one.
    let (x, y) = if k == 1.0 { (x.round(), (mid - h / 2.0).round()) } else { (x, mid - h / 2.0) };
    (l, x, y)
}

/// The outlines of what [`text`] draws, on a snapshot whose corner is at `origin` on the screen
/// and that's scaled as [`zoomed`] has it.
#[allow(clippy::too_many_arguments)]
pub fn outline(widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face, origin: (f64, f64), x: f64, mid: f64, width: f64, align: pango::Alignment) -> crate::morph::Outline {
    let k = zoom();
    let (l, x, y) = placed(widget, cfg, text, px, face, x, mid, width, align);
    crate::morph::Outline::of(&l, (origin.0 + x * k, origin.1 + y * k), 1.0)
}

#[allow(clippy::too_many_arguments)]
pub fn icon(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &Config, name: &str, px: f64, fill: bool, color: Rgb, cx: f64, mid: f64) {
    centered(s, widget, cfg, name, px, Face::Icon(fill), color, cx, mid);
}

/// Draws `text` with its ink, not its line box, centred on (cx, mid): for a few figures set
/// inside a shape, where the line's room above and below would put them off centre.
#[allow(clippy::too_many_arguments)]
pub fn centered(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &Config, text: &str, px: f64, face: Face, color: Rgb, cx: f64, mid: f64) {
    let k = zoom();
    let l = shaped(widget, cfg, text, px * k, face);
    let (ink, _) = l.pixel_extents();
    let x = cx - (ink.x() as f64 + ink.width() as f64 / 2.0) / k;
    let y = mid - (ink.y() as f64 + ink.height() as f64 / 2.0) / k;
    s.save();
    let (x, y) = if k == 1.0 { (x.round(), y.round()) } else { (x, y) };
    s.translate(&graphene::Point::new(x as f32, y as f32));
    put(s, &l, color, k);
    s.restore();
}

pub fn css(c: Rgb) -> String {
    format!("rgba({},{},{},{:.3})", (c.r * 255.0).round(), (c.g * 255.0).round(), (c.b * 255.0).round(), c.a)
}

pub fn slab(s: &gtk::Snapshot, parts: &kit::shape::Parts, color: Rgb) {
    let (body, coves) = parts;
    s.push_rounded_clip(body);
    s.append_color(&color.rgba(), body.bounds());
    s.pop();
    if let Some(c) = coves {
        s.append_fill(c, gsk::FillRule::Winding, &color.rgba());
    }
}

pub fn round(x: f64, y: f64, w: f64, h: f64, r: f64) -> gsk::RoundedRect {
    gsk::RoundedRect::from_rect(graphene::Rect::new(x as f32, y as f32, w as f32, h as f32), r as f32)
}

pub fn fill(s: &gtk::Snapshot, shape: &gsk::RoundedRect, color: Rgb) {
    // Buttons at rest have nothing behind them.
    if color.a < 0.002 {
        return;
    }
    s.push_rounded_clip(shape);
    s.append_color(&color.rgba(), shape.bounds());
    s.pop();
}

/// Has the top of a surface, `w` by `h`, presented again on each frame, at `now`, that something
/// slides off it. The frame it leaves with can get lost on the way to the screen, and as nothing that's
/// seen changes after that, its last row of pixels would stay. What this draws can't be seen.
pub fn wipe(s: &gtk::Snapshot, w: f64, h: f64, now: i64) {
    // Another size each time: what stays the same isn't drawn again.
    let more = (now / 1000 % 64) as f64 / 8.0;
    s.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.002), &graphene::Rect::new(0.0, 0.0, w as f32, (h + more) as f32));
}

pub fn halo(s: &gtk::Snapshot, node: &gsk::RenderNode, color: Rgb) {
    let area = node.bounds().inset_r(-8.0, -8.0);
    let aside = area.width();
    let hidden = gsk::TransformNode::new(node, Some(&gsk::Transform::new().translate(&graphene::Point::new(-aside, 0.0))));
    let shadow = gsk::ShadowNode::new(&hidden, &[gsk::Shadow::new(color.rgba(), aside, 0.5, 5.0)]);
    shadow.draw(&s.append_cairo(&area));
}

pub fn app_icon(apps: &crate::apps::Apps, app_id: &str, px: i32, scale: i32) -> Option<gdk::Paintable> {
    let display = gdk::Display::default()?;
    let theme = gtk::IconTheme::for_display(&display);
    let gicon = apps.find(app_id).and_then(|i| apps.list().get(i)?.icon.clone());
    let paintable = match gicon {
        Some(g) => theme.lookup_by_gicon(&g, px, scale, gtk::TextDirection::Ltr, gtk::IconLookupFlags::empty()),
        None if !app_id.is_empty() && theme.has_icon(app_id) => theme.lookup_icon(app_id, &[], px, scale, gtk::TextDirection::Ltr, gtk::IconLookupFlags::empty()),
        None => return None,
    };
    let paintable = kit::svgicon::steady(paintable.upcast_ref());
    // Drawn once into a texture: a themed icon drawn by the GPU costs more memory, and keeps it.
    Some(kit::art::plain_at(app_id, &paintable, (px * scale.max(1)) as f64).map_or(paintable, |t| t.upcast()))
}

pub fn paintable(s: &gtk::Snapshot, p: &gdk::Paintable, x: f64, y: f64, size: f64) {
    s.save();
    s.translate(&graphene::Point::new(x as f32, y as f32));
    p.snapshot(s, size, size);
    s.restore();
}

#[allow(clippy::too_many_arguments)]
pub fn monogram(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &Config, name: &str, x: f64, y: f64, size: f64, back: Rgb, ink: Rgb) {
    fill(s, &round(x, y, size, size, size * 0.26), back);
    let letter: String = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "·".into());
    text(s, widget, cfg, &letter, (size * 0.45).round(), Face::Text(650), ink, x, y + size / 2.0, size, pango::Alignment::Center);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_eviction_keeps_recently_used_entries() {
        let mut entries: HashMap<_, _> = (0..LAYOUT_LIMIT).map(|i| (i, (i as u64, ()))).collect();
        entries.get_mut(&0).unwrap().0 = LAYOUT_LIMIT as u64;
        evict_oldest(&mut entries);
        assert_eq!(entries.len(), LAYOUT_LIMIT - LAYOUT_LIMIT / 8);
        assert!(entries.contains_key(&0));
        assert!(!entries.contains_key(&1));
        assert!(entries.contains_key(&(LAYOUT_LIMIT - 1)));
    }

    #[test]
    fn text_keeps_to_few_sizes_while_it_grows() {
        let sizes: std::collections::BTreeSet<i64> = (0..10_000)
            .map(|i| {
                let k = 0.9 + 0.26 * i as f64 / 10_000.0;
                (k * evened(k) * 1e6).round() as i64
            })
            .collect();
        assert!(sizes.len() <= 18, "{} sizes", sizes.len());
        assert_eq!(evened(1.0), 1.0);
        assert_eq!(evened(0.0), 1.0);
    }

    #[test]
    fn growing_inside_something_that_grows_multiplies() {
        let now = || GROWN.with(|g| g.get());
        grown(0.5, || {
            grown(0.5, || assert_eq!(now(), 0.25));
            assert_eq!(now(), 0.5);
        });
        assert_eq!(now(), 1.0);
    }
}
