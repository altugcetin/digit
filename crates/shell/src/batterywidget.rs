//! The batteries widget on the desktop: Control Center's rings, straight on the wallpaper. A
//! ring opens its device's history (see `battchart`) under the rings at the top of the screen
//! and over them at the bottom, until it's clicked again.

use crate::app::App;
use crate::chart::{self, Colors};
use crate::feel::{self, Feel};
use crate::paint::Paint;
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub(crate) const SHOWN: usize = 4;
const CELL_W: f64 = 92.0;
const CARD_H: f64 = 120.0;
const INSET: f64 = 12.0;
// The gap to the screen's edges, the same on every side.
const AIR: f64 = 28.0;
const SURFACE_W: f64 = SHOWN as f64 * CELL_W + 2.0 * INSET + 2.0 * AIR;
const SURFACE_H: f64 = CARD_H + 2.0 * AIR;

/// The room the surface keeps for a history to open into.
fn reach() -> f64 {
    chart::height(true)
}

type Rect = (f64, f64, f64, f64);

/// A ring, or one of the history's spans (true: the week).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Ring(usize),
    Span(bool),
}

/// A widget's history: the device it shows, how far it's open, its line drawn in, and its span;
/// the rings' and buttons' feel, where they are as designed, and the devices in ring order.
struct Open {
    id: Option<String>,
    reveal: Tween,
    drawn: Tween,
    week: bool,
    spots: Feel<Spot>,
    targets: Vec<(Spot, Rect)>,
    ids: Vec<String>,
    ticking: bool,
}

impl Default for Open {
    fn default() -> Self {
        Self { id: None, reveal: Tween::still(0.0), drawn: Tween::still(1.0), week: false, spots: Feel::default(), targets: Vec::new(), ids: Vec::new(), ticking: false }
    }
}

impl Open {
    fn moving(&self, now: i64) -> bool {
        !self.reveal.settled(now) || !self.drawn.settled(now) || self.spots.busy(now)
    }
}

/// The card face (excluding its shadow), in logical monitor coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CardRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

fn card_width(count: usize) -> f64 {
    count.min(SHOWN) as f64 * CELL_W + 2.0 * INSET
}

fn card_x(left: bool, width: f64, card_width: f64) -> f64 {
    if left { AIR } else { width - AIR - card_width }
}

/// The surface's margin from the top or bottom edge: under the bar (and `clock`, the room the
/// clock takes at the top left) at the top, clear of the dock (`dock`) at the bottom.
fn surface_margin(top: bool, left: bool, top_margin: i32, clock: i32, dock: i32) -> i32 {
    if top { top_margin + if left { clock } else { 0 } } else { dock }
}

/// Where the batteries sit on a screen `screen` big. `clock` is the room the desktop clock takes
/// at the top left (see `desk::room`) and `dock` the room the dock keeps on the left, right and
/// bottom (see `dock::room`). `k` is the size, against as designed: the card grows away from
/// its corner, the air to the edges staying as it is.
/// `open`: a history is open, which the card takes all its width and the history's room for.
#[allow(clippy::too_many_arguments)]
pub(crate) fn card_rect(placement: &str, device_count: usize, screen: (i32, i32), top_margin: i32, clock: i32, dock: [i32; 3], k: f64, open: bool) -> Option<CardRect> {
    if matches!(placement, "" | "off") || device_count == 0 {
        return None;
    }
    let (top, left) = (placement.starts_with("top"), placement.ends_with("left"));
    let margin = surface_margin(top, left, top_margin, clock, dock[2]) as f64;
    let side = if left { dock[0] } else { dock[1] } as f64;
    let (w, h) = if open { (card_width(SHOWN) * k, (CARD_H + reach()) * k) } else { (card_width(device_count) * k, CARD_H * k) };
    Some(CardRect {
        x: if left { side + card_x(true, screen.0 as f64, w) } else { card_x(false, screen.0 as f64 - side, w) },
        y: if top { margin + AIR } else { screen.1 as f64 - margin - AIR - h },
        w,
        h,
    })
}

/// A surface `side` long as designed, with its air around, once its widget is `k` times as big.
fn grown(side: f64, k: f64) -> f64 {
    (side - 2.0 * AIR) * k + 2.0 * AIR
}

thread_local! {
    /// The screens where a history is open.
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The rings and buttons on each screen, in its surface, as last drawn.
    static SPOTS: RefCell<Vec<(String, Vec<Rect>)>> = const { RefCell::new(Vec::new()) };
    /// One on each screen whose places have it.
    static WIDGETS: RefCell<Vec<(gtk::Window, Paint)>> = const { RefCell::new(Vec::new()) };
    static SHOWN_AT: RefCell<String> = const { RefCell::new(String::new()) };
    static TIMER: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
}

/// A device's level changed.
pub fn changed() {
    WIDGETS.with(|w| w.borrow().iter().for_each(|(_, paint)| crate::alone::redraw(paint)));
}

/// Whether a history is open on the screen `output`.
pub(crate) fn opened(output: &str) -> bool {
    OPENED.with(|o| o.borrow().iter().any(|x| x == output))
}

/// Where the rings and the history's buttons sit on a screen `screen` big, in its coordinates:
/// the desktop icons' surface leaves these to the widget.
pub(crate) fn buttons(app: &App, output: &str, screen: (i32, i32)) -> Vec<CardRect> {
    let place = places(app, output)[1].clone();
    if matches!(place.as_str(), "" | "off") {
        return Vec::new();
    }
    let Some(spots) = SPOTS.with(|s| s.borrow().iter().find(|(o, _)| o == output).map(|(_, r)| r.clone())) else { return Vec::new() };
    let Some((x, y)) = origin(app, output, screen) else { return Vec::new() };
    spots.into_iter().map(|(rx, ry, rw, rh)| CardRect { x: x + rx, y: y + ry, w: rw, h: rh }).collect()
}

/// Where the widget's surface starts on a screen `screen` big, in its coordinates.
pub(crate) fn origin(app: &App, output: &str, screen: (i32, i32)) -> Option<(f64, f64)> {
    let place = places(app, output)[1].clone();
    if matches!(place.as_str(), "" | "off") {
        return None;
    }
    let (top, left) = (place.starts_with("top"), place.ends_with("left"));
    let (clock, dock) = (crate::desk::room(app, output), crate::dock::room(output));
    let k = app.prefs.borrow().size_of("battery");
    let (sw, sh) = (grown(SURFACE_W, k), grown(SURFACE_H + reach(), k));
    let x = if left { dock[0] as f64 } else { screen.0 as f64 - dock[1] as f64 - sw };
    let margin = surface_margin(top, left, app.reserve(), clock, dock[2]) as f64;
    let y = if top { margin } else { screen.1 as f64 - margin - sh };
    Some((x, y))
}

fn clear() {
    for (window, _) in WIDGETS.with(|w| std::mem::take(&mut *w.borrow_mut())) {
        window.destroy();
    }
    OPENED.with(|o| o.borrow_mut().clear());
    SPOTS.with(|s| s.borrow_mut().clear());
    if let Some(id) = TIMER.with(|t| t.borrow_mut().take()) {
        id.remove();
    }
}

/// Where each desktop widget sits on the screen `output`, in `kit::deskwidget::WIDGETS` order.
pub(crate) fn places(app: &App, output: &str) -> [String; 7] {
    let primary = app.primary_name();
    app.prefs.borrow().places_on(output, output == primary)
}

pub fn apply(app: &Rc<App>) {
    let monitors = kit::screens::all();
    // Where the batteries go on each screen, and what moves them there.
    let wanted: Vec<(gdk::Monitor, String, String, i32, [i32; 3])> = monitors
        .into_iter()
        .filter_map(|m| {
            let output = m.connector()?.to_string();
            let place = places(app, &output)[1].clone();
            let (clock, dock) = (crate::desk::room(app, &output), crate::dock::room(&output));
            Some((m, output, place, clock, dock))
        })
        .filter(|(_, _, place, _, _)| !matches!(place.as_str(), "" | "off"))
        .collect();
    let k = app.prefs.borrow().size_of("battery");
    let key = format!("{} {k} {}", app.reserve(), wanted.iter().map(|(_, o, p, c, d)| format!("{o}:{p}:{c}:{d:?}")).collect::<Vec<_>>().join(" "));
    if SHOWN_AT.with(|s| *s.borrow() == key) && WIDGETS.with(|w| w.borrow().len()) == wanted.len() {
        // Same places: options (levels, the card) only need a redraw.
        changed();
        return;
    }
    clear();
    SHOWN_AT.with(|s| *s.borrow_mut() = key);
    if !app.cfg.wallpaper {
        return;
    }
    for (m, output, place, clock, dock) in wanted {
        let (top, left) = (place.starts_with("top"), place.ends_with("left"));
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_layer(Layer::Bottom);
        window.set_namespace(Some("digit-desktop"));
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(-1);
        window.set_monitor(Some(&m));
        window.add_css_class("digit");
        window.set_anchor(if top { Edge::Top } else { Edge::Bottom }, true);
        window.set_anchor(if left { Edge::Left } else { Edge::Right }, true);
        window.set_margin(if top { Edge::Top } else { Edge::Bottom }, surface_margin(top, left, app.reserve(), clock, dock[2]));
        window.set_margin(if left { Edge::Left } else { Edge::Right }, if left { dock[0] } else { dock[1] });
        let paint = Paint::new(grown(SURFACE_W, k).ceil() as i32, grown(SURFACE_H + reach(), k).ceil() as i32);
        let weak = paint.downgrade();
        let a = Rc::downgrade(app);
        let glides = Rc::new(RefCell::new(crate::glide::Glides::default()));
        let open = Rc::new(RefCell::new(Open::default()));
        input(app, &paint, &open, &output, k);
        crate::deskcards::menu_on_right_click(app, &paint, &output, "battery");
        crate::alone::join(&paint, &output);
        let o = open.clone();
        let out = output.clone();
        paint.on_draw(move |s| {
            let (Some(p), Some(app)) = (weak.upgrade(), a.upgrade()) else { return };
            crate::deskcards::sized(s, AIR, k);
            let (font, on) = {
                let prefs = app.prefs.borrow();
                (prefs.font_of("battery"), prefs.desktop_motion)
            };
            {
                let mut g = glides.borrow_mut();
                g.begin(on);
                let mut open = o.borrow_mut();
                crate::draw::zoomed(k, || crate::draw::in_font(&font, || crate::draw::rasterized(|| draw(s, &p, &app, &out, left, top, &mut g, &mut open))));
                take_clicks(&p, &out, &open.targets, k);
            }
            crate::glide::follow(&p, &glides);
            keep_going(&p, &o);
        });
        window.set_child(Some(&paint));
        window.connect_realize(|w| {
            if let Some(surface) = w.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });
        window.present();
        WIDGETS.with(|w| w.borrow_mut().push((window, paint)));
    }
    if WIDGETS.with(|w| w.borrow().is_empty()) {
        return;
    }
    // The phone's level and the palette have no signal of their own here.
    let id = glib::timeout_add_local(Duration::from_secs(30), || {
        changed();
        glib::ControlFlow::Continue
    });
    TIMER.with(|t| *t.borrow_mut() = Some(id));
}

/// `glides`: the levels on their way to new ones; `open`: the history, which this lays out.
#[allow(clippy::too_many_arguments)]
fn draw(s: &gtk::Snapshot, p: &Paint, app: &App, output: &str, left: bool, top: bool, glides: &mut crate::glide::Glides, open: &mut Open) {
    let mut list = crate::batteries::list(app);
    open.targets.clear();
    if list.is_empty() {
        return;
    }
    // This computer's own battery first, like the Mac's widget.
    list.sort_by_key(|g| !g.own);
    list.truncate(SHOWN);
    open.ids = list.iter().map(|g| g.id.clone()).collect();
    let now = glib::monotonic_time();
    let (with_card, levels) = {
        let prefs = app.prefs.borrow();
        (prefs.desktop_battery_bg, prefs.desktop_battery_levels)
    };
    // Like the desktop clock, the ink follows the wallpaper behind it, or sits on a card.
    let look = crate::deskcards::look(app, output, top, with_card, "battery");
    let mut pal = app.palette_at(glib::monotonic_time());
    pal.ink_main = look.ink;
    pal.ink_meta = look.ink;
    let w = card_width(list.len());
    let x = card_x(left, SURFACE_W, w);
    // Without the levels, the names move up under the rings and the card shrinks to fit.
    let h = if levels { CARD_H } else { CARD_H - 18.0 };
    // The rings keep to the edge of the screen they're near; the history opens away from it.
    let rings = if top { AIR } else { AIR + reach() };
    let top_y = if top { rings } else { rings + CARD_H - h };
    let reveal = open.reveal.value(now).clamp(0.0, 1.0);
    let history = open.id.clone().filter(|_| reveal > 0.001).map(|id| crate::battchart::shown(app, &id, open.week));
    let full = history.as_ref().map_or(0.0, |v| chart::height(v.note.is_some()));
    let wide = card_width(SHOWN);
    // Open, the card takes all its width, so even one device's history has room.
    let cw = w + (wide - w) * if history.is_some() { reveal } else { 0.0 };
    if let Some(fill) = look.card {
        let ext = full * reveal;
        crate::deskcards::card(s, app, (card_x(left, SURFACE_W, cw), if top { top_y } else { top_y - ext }, cw, h + ext), fill);
    }
    if let Some(shade) = look.shade {
        s.push_shadow(&[gtk::gsk::Shadow::new(shade, 0.0, 1.0, 10.0)]);
    }
    for (i, g) in list.iter().enumerate() {
        let cx = x + INSET + CELL_W * (i as f64 + 0.5);
        let cy = top_y + 42.0;
        // The ring and the level go round to a level ten or more away instead of jumping there.
        let mut g = g.clone();
        g.level = glides.at(&g.path, g.level as f64, 10.0, now).round().clamp(0.0, 100.0) as u8;
        let key = Spot::Ring(i);
        let chosen = open.id.as_deref() == Some(g.id.as_str()) && open.reveal.target() > 0.0;
        let lit = 0.10 * open.spots.on(key, chosen, now) + 0.08 * open.spots.glow(key, now);
        feel::scaled(s, open.spots.scale(key, feel::SMALL, now), cx, cy, || {
            if lit > 0.001 {
                crate::draw::fill(s, &crate::draw::round(cx - 27.0, cy - 27.0, 54.0, 54.0, 27.0), look.ink.alpha(lit));
            }
            crate::batteries::cell(s, p, &app.cfg, &pal, &g, cx, cy, CELL_W, false, levels);
        });
        open.targets.push((key, (cx - CELL_W / 2.0, top_y, CELL_W, h)));
    }
    if let Some(v) = &history {
        let y = if top { top_y + h } else { top_y - full * reveal };
        let look = chart::Look { widget: p.upcast_ref(), cfg: &app.cfg, colors: Colors::ink(look.ink), round: app.round(), feel: &open.spots, now };
        let spans = [(Spot::Span(false), "Day", !open.week), (Spot::Span(true), "Week", open.week)];
        let mut hits = Vec::new();
        chart::card(s, &look, v, &spans, card_x(left, SURFACE_W, wide) + INSET, y, wide - 2.0 * INSET, reveal, open.drawn.value(now), 0.0, &mut hits);
        open.targets.extend(hits.into_iter().map(|(k, x, y, w, h)| (k, (x, y, w, h))));
    }
    if look.shade.is_some() {
        s.pop();
    }
}

/// After a frame: keeps drawing frames while the history opens, closes or draws its line in, or
/// a ring or button glows.
fn keep_going(paint: &Paint, open: &Rc<RefCell<Open>>) {
    let start = {
        let Ok(mut o) = open.try_borrow_mut() else { return };
        o.moving(glib::monotonic_time()) && !std::mem::replace(&mut o.ticking, true)
    };
    if !start {
        return;
    }
    let open = open.clone();
    paint.add_tick_callback(move |paint, clock| {
        paint.queue_draw();
        let mut o = open.borrow_mut();
        if o.moving(clock.frame_time()) {
            glib::ControlFlow::Continue
        } else {
            o.ticking = false;
            glib::ControlFlow::Break
        }
    });
}

/// The rings and buttons take clicks, `k` times as big as designed; the icons are told when
/// they moved.
fn take_clicks(p: &Paint, output: &str, targets: &[(Spot, Rect)], k: f64) {
    let rects: Vec<Rect> = targets.iter().map(|(_, (x, y, w, h))| (AIR + (x - AIR) * k, AIR + (y - AIR) * k, w * k, h * k)).collect();
    if let Some(surface) = p.root().and_then(|r| r.surface()) {
        let region = cairo::Region::create();
        for (x, y, w, h) in rects.iter().filter(|_| !crate::alone::away(output)) {
            let _ = region.union_rectangle(&cairo::RectangleInt::new(*x as i32, *y as i32, w.ceil() as i32, h.ceil() as i32));
        }
        surface.set_input_region(Some(&region));
    }
    let moved = SPOTS.with(|s| {
        let mut s = s.borrow_mut();
        match s.iter_mut().find(|(o, _)| o == output) {
            Some((_, old)) if *old == rects => false,
            Some((_, old)) => {
                *old = rects;
                true
            }
            None => {
                s.push((output.to_string(), rects));
                true
            }
        }
    });
    if moved {
        crate::deskicons::widget_buttons_moved();
    }
}

/// A ring opens its device's history and closes it again, and the spans switch; they glow under
/// the pointer. `k`: the size it's drawn at.
fn input(app: &Rc<App>, paint: &Paint, open: &Rc<RefCell<Open>>, output: &str, k: f64) {
    let at = move |x: f64, y: f64| (AIR + (x - AIR) / k, AIR + (y - AIR) / k);
    let spot = |o: &Open, (x, y): (f64, f64)| o.targets.iter().find(|(_, (rx, ry, rw, rh))| x >= *rx && x <= rx + rw && y >= *ry && y <= ry + rh).map(|(s, _)| *s);
    let click = gtk::GestureClick::new();
    let (weak, o) = (paint.downgrade(), open.clone());
    click.connect_pressed(move |_, _, x, y| {
        let Some(p) = weak.upgrade() else { return };
        if let Some(s) = spot(&o.borrow(), at(x, y)) {
            o.borrow().spots.press(s, glib::monotonic_time());
            keep_going(&p, &o);
        }
    });
    let (weak, o, a, out) = (paint.downgrade(), open.clone(), Rc::downgrade(app), output.to_string());
    click.connect_released(move |_, _, x, y| {
        let (Some(p), Some(app)) = (weak.upgrade(), a.upgrade()) else { return };
        let Some(s) = spot(&o.borrow(), at(x, y)) else { return };
        let now = glib::monotonic_time();
        let opened = {
            let mut open = o.borrow_mut();
            let shown = open.reveal.target() > 0.0;
            match s {
                Spot::Ring(i) => {
                    let Some(id) = open.ids.get(i).cloned() else { return };
                    if shown && open.id.as_deref() == Some(id.as_str()) {
                        open.reveal.go(0.0, now, motion::PANEL_CLOSE_MS, motion::LEAVE);
                        Some(false)
                    } else {
                        open.week = crate::batteries::list(&app).iter().find(|g| g.id == id).is_some_and(crate::battchart::weekly);
                        open.id = Some(id);
                        open.drawn.set(0.0);
                        open.drawn.go(1.0, now, 620, motion::SETTLE);
                        open.reveal.go(1.0, now, motion::PANEL_OPEN_MS, motion::SETTLE);
                        (!shown).then_some(true)
                    }
                }
                Spot::Span(week) if open.week != week => {
                    open.week = week;
                    open.drawn.set(0.0);
                    open.drawn.go(1.0, now, 620, motion::SETTLE);
                    None
                }
                Spot::Span(_) => None,
            }
        };
        if let Some(on) = opened {
            OPENED.with(|x| {
                let mut x = x.borrow_mut();
                x.retain(|v| *v != out);
                if on {
                    x.push(out.clone());
                }
            });
            // The icons make way for the history, or take its room back.
            crate::deskicons::apply(&app);
        }
        p.queue_draw();
        keep_going(&p, &o);
    });
    let (weak, o) = (paint.downgrade(), open.clone());
    click.connect_end(move |_, _| {
        let Some(p) = weak.upgrade() else { return };
        o.borrow().spots.release(glib::monotonic_time());
        keep_going(&p, &o);
    });
    paint.add_controller(click);
    let motion = gtk::EventControllerMotion::new();
    let (weak, o) = (paint.downgrade(), open.clone());
    motion.connect_motion(move |_, x, y| {
        let Some(p) = weak.upgrade() else { return };
        let hit = spot(&o.borrow(), at(x, y));
        p.set_cursor_from_name(hit.map(|_| "pointer"));
        o.borrow().spots.hover(&hit.into_iter().collect::<Vec<_>>(), glib::monotonic_time());
        keep_going(&p, &o);
    });
    let (weak, o) = (paint.downgrade(), open.clone());
    motion.connect_leave(move |_| {
        let Some(p) = weak.upgrade() else { return };
        o.borrow().spots.hover(&[], glib::monotonic_time());
        keep_going(&p, &o);
    });
    paint.add_controller(motion);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_rect_matches_surface_anchors_and_device_counts() {
        for count in 1..=SHOWN {
            let w = count as f64 * CELL_W + 2.0 * INSET;
            for (placement, x, y) in [
                ("top_left", AIR, 26.0 + AIR),
                ("top_right", 800.0 - AIR - w, 26.0 + AIR),
                ("bottom_left", AIR, 600.0 - AIR - CARD_H),
                ("bottom_right", 800.0 - AIR - w, 600.0 - AIR - CARD_H),
            ] {
                assert_eq!(card_rect(placement, count, (800, 600), 26, 0, [0; 3], 1.0, false), Some(CardRect { x, y, w, h: CARD_H }));
            }
        }
        let normal = card_rect("top_left", SHOWN, (800, 600), 26, 0, [0; 3], 1.0, false).unwrap();
        let clock = card_rect("top_left", SHOWN, (800, 600), 26, 214, [0; 3], 1.0, false).unwrap();
        assert_eq!(clock.y, normal.y + 214.0);
        // The clock only pushes the left corner down.
        assert_eq!(card_rect("top_right", SHOWN, (800, 600), 26, 214, [0; 3], 1.0, false).unwrap().y, normal.y);
        assert_eq!(card_rect("top_left", 99, (800, 600), 26, 0, [0; 3], 1.0, false), Some(normal));
        assert!(card_rect("off", SHOWN, (800, 600), 26, 0, [0; 3], 1.0, false).is_none());
        assert!(card_rect("top_right", 0, (800, 600), 26, 0, [0; 3], 1.0, false).is_none());
    }

    #[test]
    fn the_dock_pushes_the_batteries_off_its_edge() {
        let w = card_width(SHOWN);
        let bottom = card_rect("bottom_left", SHOWN, (800, 600), 26, 0, [0, 0, 70], 1.0, false).unwrap();
        assert_eq!(bottom.y, 600.0 - 70.0 - AIR - CARD_H);
        assert_eq!(card_rect("bottom_right", SHOWN, (800, 600), 26, 0, [0, 60, 0], 1.0, false).unwrap().x, 800.0 - 60.0 - AIR - w);
        assert_eq!(card_rect("top_left", SHOWN, (800, 600), 26, 0, [60, 0, 0], 1.0, false).unwrap().x, 60.0 + AIR);
        // A dock at the bottom leaves the top corners where they were.
        assert_eq!(card_rect("top_left", SHOWN, (800, 600), 26, 0, [0, 0, 70], 1.0, false).unwrap().y, 26.0 + AIR);
    }

    #[test]
    fn a_larger_card_grows_away_from_its_corner() {
        let (one, big) = (card_rect("bottom_right", SHOWN, (800, 600), 26, 0, [0; 3], 1.0, false).unwrap(), card_rect("bottom_right", SHOWN, (800, 600), 26, 0, [0; 3], 1.5, false).unwrap());
        assert_eq!((big.w, big.h), (one.w * 1.5, one.h * 1.5));
        // The air to the edges stays.
        assert_eq!((big.x + big.w, big.y + big.h), (one.x + one.w, one.y + one.h));
        let top = card_rect("top_left", SHOWN, (800, 600), 26, 0, [0; 3], 1.5, false).unwrap();
        assert_eq!((top.x, top.y), (AIR, 26.0 + AIR));
        // A history open takes its room from the edge the card is near outward.
        let open = card_rect("bottom_left", 1, (800, 600), 26, 0, [0; 3], 1.0, true).unwrap();
        assert_eq!((open.w, open.h), (card_width(SHOWN), CARD_H + reach()));
        assert_eq!(open.y + open.h, 600.0 - AIR);
        assert_eq!(grown(SURFACE_W, 1.0), SURFACE_W);
        assert_eq!(grown(SURFACE_W, 2.0) - 2.0 * AIR, 2.0 * (SURFACE_W - 2.0 * AIR));
    }
}
