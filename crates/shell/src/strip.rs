use crate::app::App;
use crate::draw::{self, Face};
use crate::feel;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, gsk, pango};
use kit::palette::Rgb;
use std::rc::Rc;

const TEXT: f64 = 15.5;
/// Workspace row beside the logo: dot size, distance between centres, the active pill's size.
const DOT: f64 = 6.0;
const STEP: f64 = 16.0;
const PILL: f64 = 17.0;
const PILL_H: f64 = 8.0;
const EDGE: f64 = 10.0;
/// The fillet of a side's own piece, as the notch's.
const CARD_FILLET: f64 = 6.0;
/// How long the active pill takes to flow to its new workspace, and how long the row stays out.
const MORPH: i64 = 520_000;
const HOLD: i64 = 1_500_000;
const NUM: f64 = 14.5;
const ICON: f64 = 18.5;
/// The tallest a bar pill gets; on a lower bar it shrinks to keep `MIN_GAP` above and below.
const PILL_TALL: f64 = 28.0;
const MIN_GAP: f64 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone {
    Logo,
    Spaces,
    App,
    Menu(u8),
    Win,
    Status,
    Tray(u8),
    Date,
}

/// A piece a side of the bar lies on: x, y, width and height.
type Card = (f64, f64, f64, f64);

impl Zone {
    /// The side of the bar it's on: 0 is the left one, 1 the right.
    pub fn side(self) -> usize {
        usize::from(matches!(self, Zone::Status | Zone::Tray(_) | Zone::Date))
    }
}

#[derive(Clone, Copy, Default)]
pub struct Look {
    pub widen: f64,
    pub slab: f64,
    pub radius: f64,
    pub lift: f64,
    pub menu: f64,
    pub glass: f64,
    /// How much of the shade is under it.
    pub shadow: f64,
    pub luma: f64,
    pub blur: bool,
    /// How far up its left and right are drawn, and which of them are out of sight.
    pub up: [f64; 2],
    pub gone: [bool; 2],
    /// How much each side lies on a piece like the notch's own, over windows.
    pub card: [f64; 2],
    /// The shade under it lies on the wallpaper, and isn't drawn with it.
    pub shaded: bool,
    /// No window shows on the screen: the menus are the desktop's.
    pub bare: bool,
}

/// The workspace pill: which workspaces exist on this output (and whether they hold windows),
/// which is active, and the motion of the active mark between them.
pub struct Spaces {
    list: Vec<bool>,
    active: usize,
    from: f64,
    moved: i64,
    /// Always on, instead of only while switching.
    always: bool,
    shown: bool,
    open: kit::motion::Tween,
    /// How many workspace slots the pill is sized for, eased: a workspace joining or leaving the
    /// row widens or narrows the pill smoothly instead of all at once.
    span: kit::motion::Tween,
    until: i64,
    ticking: bool,
}

impl Default for Spaces {
    fn default() -> Self {
        Self { list: Vec::new(), active: 0, from: 0.0, moved: 0, always: false, shown: false, open: kit::motion::Tween::still(0.0), span: kit::motion::Tween::still(0.0), until: 0, ticking: false }
    }
}

fn ease_out(x: f64) -> f64 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

fn ease_both(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(3) / 2.0 }
}

/// Front and back of the active mark, in workspace positions, while it moves from `from` to `to`
/// (`t` 0..1): the front leaves first, the back follows, so the mark stretches and then settles.
fn ends(from: f64, to: f64, t: f64) -> (f64, f64) {
    if t >= 1.0 {
        return (to, to);
    }
    (from + (to - from) * ease_out(t / 0.7), from + (to - from) * ease_both((t - 0.2) / 0.8))
}

impl Spaces {
    fn at(&self, now: i64) -> (f64, f64) {
        let t = if kit::motion::reduced() { 1.0 } else { kit::motion::since(self.moved, now, MORPH) as f64 / MORPH as f64 };
        ends(self.from, self.active as f64, t)
    }

    /// Takes the workspaces on this output. When the active one moves the pill opens (unless it
    /// is always shown) and the active mark slides to its new place. False when nothing changed.
    pub fn update(&mut self, list: Vec<bool>, active: usize, always: bool, now: i64) -> bool {
        if self.list == list && self.active == active && self.always == always {
            return false;
        }
        let first = self.list.is_empty();
        let moved = !first && self.active != active;
        if moved {
            // Leave from wherever the mark is drawn now, even mid-move.
            let (head, _) = self.at(now);
            self.from = head.min(list.len().saturating_sub(1) as f64);
            self.moved = now;
            self.until = now + HOLD;
        } else if first {
            self.from = active as f64;
            self.moved = now - kit::motion::paced_us(MORPH);
        }
        self.always = always;
        let want = always || (moved || self.shown) && now < self.until;
        if want != self.shown {
            if want {
                // An even curve: a sharp decelerating one does most of the change in the first frames.
                self.open.go(1.0, now, 420, kit::motion::STANDARD);
            } else {
                self.open.go(0.0, now, 380, kit::motion::STANDARD);
            }
            self.shown = want;
        }
        let n = list.len() as f64;
        if first || list.is_empty() {
            self.span.set(n);
        } else if self.span.target() != n {
            self.span.go(n, now, 380, kit::motion::STANDARD);
        }
        self.list = list;
        self.active = active.min(self.list.len());
        true
    }

    /// Advances to `now`: folds the pill once the switch has been on screen long enough. True
    /// while anything still moves.
    pub fn step(&mut self, now: i64) -> bool {
        if self.shown && !self.always && now >= self.until {
            self.open.go(0.0, now, 380, kit::motion::STANDARD);
            self.shown = false;
        }
        (self.shown && !self.always) || !self.open.settled(now) || !self.span.settled(now) || kit::motion::since(self.moved, now, MORPH) < MORPH
    }

    /// Whether the pill is shown or opening (not folding away).
    pub fn showing(&self) -> bool {
        self.shown
    }

    /// How far the pill is open, 0..1.
    pub fn openness(&self, now: i64) -> f64 {
        self.open.value(now).clamp(0.0, 1.0)
    }

    /// The pill's width when fully open, once any workspace joining or leaving has settled.
    pub fn width(&self) -> f64 {
        if self.list.is_empty() { 0.0 } else { 2.0 * EDGE + (self.list.len() - 1) as f64 * STEP + PILL }
    }

    /// The pill's width when fully open, as drawn at `now`.
    pub fn width_at(&self, now: i64) -> f64 {
        let n = self.span.value(now).max(0.0);
        if n < 0.001 { 0.0 } else { 2.0 * EDGE + (n - 1.0).max(0.0) * STEP + PILL }
    }

    /// Draws the workspace dots inside the pill that starts at `x0`, and the active mark: a bar of
    /// constant height that stretches toward the new workspace and settles there.
    pub fn draw(&self, s: &gtk::Snapshot, x0: f64, mid: f64, now: i64, ink: kit::palette::Rgb, accent: kit::palette::Rgb) {
        let first = x0 + EDGE + PILL / 2.0;
        let at = |i: f64| first + i * STEP;
        let (head, tail) = self.at(now);
        // Nothing is marked while the desktop shows.
        let marked = self.active < self.list.len();
        let (lo, hi) = if marked { (head.min(tail), head.max(tail)) } else { (-9.0, -9.0) };
        // A dot joining or leaving the row grows in or shrinks away while the pill resizes.
        let span = self.span.value(now).max(0.0);
        for k in 0..self.list.len().max(span.ceil() as usize) {
            let filled = self.list.get(k).copied().unwrap_or(false);
            let i = k as f64;
            let grow = smooth(span - i);
            if grow < 0.01 || i >= lo - 0.45 && i <= hi + 0.45 {
                continue;
            }
            let d = if filled { DOT } else { DOT * 0.8 } * (0.4 + 0.6 * grow);
            let color = if filled { ink.alpha(0.88 * grow) } else { ink.alpha(0.38 * grow) };
            let c = at(i);
            draw::fill(s, &draw::round(c - d / 2.0, mid - d / 2.0, d, d, d / 2.0), color);
        }
        if marked {
            let (l, r) = (at(lo) - PILL / 2.0, at(hi) + PILL / 2.0);
            draw::fill(s, &draw::round(l, mid - PILL_H / 2.0, r - l, PILL_H, PILL_H / 2.0), accent);
        }
    }
}

fn motion_in(x: f64) -> f64 {
    x * x * (3.0 - 2.0 * x)
}

fn smooth(x: f64) -> f64 {
    motion_in(x.clamp(0.0, 1.0))
}

impl Look {
    /// How dark the ink on it is, 0 to 1: over a bright wallpaper, with no glass under it.
    fn dark(&self) -> f64 {
        smooth((self.luma - 0.32) / 0.22) * (1.0 - self.glass)
    }
}

/// The soft shade under a bar without glass that's `header` high.
pub fn shade(s: &gtk::Snapshot, look: &Look, w: f64, header: f64) {
    let (bar, dark) = (look.menu * (1.0 - look.widen), look.dark());
    let strength = bar * (1.0 - look.glass) * look.shadow;
    let reach = header + 2.0 * look.lift * (1.0 - look.widen) + 14.0;
    if strength <= 0.002 {
        return;
    }
    let color = kit::palette::Rgb::new(0.0, 0.0, 0.0).mix(kit::palette::Rgb::new(1.0, 1.0, 1.0), 1.0 - dark);
    let stop = |at: f32, alpha: f64| gtk::gsk::ColorStop::new(at, color.alpha(alpha * strength).rgba());
    s.append_linear_gradient(
        &graphene::Rect::new(0.0, 0.0, w as f32, reach as f32),
        &graphene::Point::new(0.0, 0.0),
        &graphene::Point::new(0.0, reach as f32),
        &[stop(0.0, 0.30 - 0.12 * dark), stop(0.45, 0.17 - 0.07 * dark), stop(0.8, 0.05 - 0.02 * dark), stop(1.0, 0.0)],
    );
}

/// One mark in the status pill.
enum Mark {
    Glyph(&'static str),
    /// Wi-Fi as a fan of arcs: how many of its three are lit, none when it is off.
    Wifi(u8),
    Battery(crate::power::Own, bool),
}

/// The battery's case, before its nub.
const CASE: (f64, f64) = (28.0, 13.0);

impl Mark {
    fn width(&self) -> f64 {
        match self {
            Mark::Battery(..) => CASE.0 + 4.0,
            _ => 22.0,
        }
    }
}


/// The arcs lit for a Wi-Fi signal of `strength` (0–100): the dot always, then one arc each.
fn wifi_arcs(strength: u8) -> u8 {
    match strength {
        0..=24 => 1,
        25..=54 => 2,
        _ => 3,
    }
}

/// Wi-Fi as a fan opening upwards from a dot, centred on (cx, mid): `lit` of its three parts
/// in `ink`, the rest faint.
fn wifi(s: &gtk::Snapshot, cx: f64, mid: f64, lit: u8, ink: Rgb) {
    let base = (mid + 6.0) as f32;
    let cx = cx as f32;
    let faint = ink.alpha(0.3);
    let dot = gsk::PathBuilder::new();
    dot.add_circle(&graphene::Point::new(cx, base - 1.4), 1.9);
    s.append_fill(&dot.to_path(), gsk::FillRule::Winding, &(if lit >= 1 { ink } else { faint }).rgba());
    let stroke = gsk::Stroke::new(2.1);
    stroke.set_line_cap(gsk::LineCap::Round);
    for (i, r) in [(2u8, 6.1f32), (3, 10.4)] {
        let (dx, dy) = (r * std::f32::consts::FRAC_1_SQRT_2, r * std::f32::consts::FRAC_1_SQRT_2);
        let arc = gsk::PathBuilder::new();
        arc.move_to(cx - dx, base - 0.4 - dy);
        arc.svg_arc_to(r, r, 0.0, false, true, cx + dx, base - 0.4 - dy);
        s.append_stroke(&arc.to_path(), &stroke, &(if lit >= i { ink } else { faint }).rgba());
    }
}

fn bolt(cx: f32, mid: f32, k: f32) -> gsk::Path {
    let path = gsk::PathBuilder::new();
    path.move_to(cx + 1.5 * k, mid - 7.0 * k);
    for (x, y) in [(-4.0, 1.0), (-0.4, 1.0), (-1.5, 7.0), (4.0, -1.0), (0.4, -1.0)] {
        path.line_to(cx + x * k, mid + y * k);
    }
    path.close();
    path.to_path()
}

fn plug(cx: f32, mid: f32, k: f32) -> gsk::Path {
    let path = gsk::PathBuilder::new();
    let slot = |x: f32, y: f32, h: f32| path.add_rect(&graphene::Rect::new(cx + x * k, mid + y * k, 1.6 * k, h * k));
    slot(-2.6, -6.0, 4.0);
    slot(1.0, -6.0, 4.0);
    slot(-0.8, 3.0, 3.5);
    path.move_to(cx - 4.0 * k, mid - 2.5 * k);
    path.line_to(cx + 4.0 * k, mid - 2.5 * k);
    path.line_to(cx + 4.0 * k, mid - 0.5 * k);
    path.svg_arc_to(4.0 * k, 4.0 * k, 0.0, false, true, cx - 4.0 * k, mid - 0.5 * k);
    path.close();
    path.to_path()
}

fn battery(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &crate::config::Config, (x, mid): (f64, f64), b: crate::power::Own, ink: Rgb, percent: bool) {
    let (w, h) = CASE;
    let y = (mid - h / 2.0).round();
    let mid = y + h / 2.0;
    let faint = ink.alpha(0.55);
    let low = !b.powered() && (b.level as f64) <= kit::power::LOW;
    let tint = if low { kit::palette::RED } else { ink };
    let charged = w * (b.level as f64 / 100.0).clamp(0.0, 1.0);

    let figures = if percent { b.level.min(100).to_string() } else { String::new() };
    let face = Face::Number(600);
    let (px, badge, space) = (12.0, 5.4, 1.2);
    let wide = |px: f64| if percent { draw::width(widget, cfg, &figures, px, face) } else { 0.0 };
    let extra = match (b.powered(), percent) {
        (true, true) => badge + space,
        (true, false) => badge,
        _ => 0.0,
    };
    let fit = ((w - 3.6) / (wide(px) + extra).max(1.0)).min(1.0);
    let (px, badge, extra) = (px * fit, badge * fit, extra * fit);
    let digits = wide(px);
    let left = x + (w - digits - extra) / 2.0;
    let mark = b.powered().then(|| {
        let (cx, k) = ((left + digits + extra - badge / 2.0) as f32, (0.67 * fit) as f32);
        if b.charging { bolt(cx, mid as f32, k) } else { plug(cx, mid as f32, k) }
    });
    let part = |from: f64, to: f64| graphene::Rect::new((x + from) as f32, y as f32, (to - from) as f32, h as f32);

    s.push_rounded_clip(&draw::round(x, y, w, h, h * 0.38));
    s.push_mask(gsk::MaskMode::InvertedAlpha);
    if percent {
        draw::centered(s, widget, cfg, &figures, px, face, ink.alpha(1.0), left + digits / 2.0, mid);
    }
    if let Some(mark) = &mark {
        s.append_fill(mark, gsk::FillRule::Winding, &ink.alpha(1.0).rgba());
    }
    s.pop();
    s.append_color(&tint.rgba(), &part(0.0, charged));
    s.append_color(&faint.rgba(), &part(charged, w));
    s.pop();
    s.pop();

    let nub = gsk::PathBuilder::new();
    let (nx, reach) = ((x + w + 1.0) as f32, 2.3);
    nub.move_to(nx, mid as f32 - reach);
    nub.svg_arc_to(1.7, reach, 0.0, false, true, nx, mid as f32 + reach);
    nub.close();
    s.append_fill(&nub.to_path(), gsk::FillRule::Winding, &faint.rgba());
}

impl Strip {
    pub fn new(app: &Rc<App>, header: f64, keep: f64) -> Self {
        let s: Self = glib::Object::new();
        let imp = s.imp();
        *imp.app.borrow_mut() = Rc::downgrade(app);
        imp.header.set(header);
        imp.keep.set(keep);
        s
    }

    pub fn follow(&self, f: impl Fn(i64) -> Option<Look> + 'static) {
        *self.imp().follow.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_header(&self, header: f64) {
        self.imp().header.set(header);
        self.queue_draw();
    }

    pub fn on_resize(&self, f: impl Fn(i32) + 'static) {
        *self.imp().resize.borrow_mut() = Some(Box::new(f));
    }

    pub fn zone_x(&self, zone: Zone) -> Option<f64> {
        self.imp().zones.borrow().iter().find(|(z, _)| *z == zone).map(|(_, r)| r.0)
    }

    pub fn zone_end(&self, zone: Zone) -> Option<f64> {
        self.imp().zones.borrow().iter().find(|(z, _)| *z == zone).map(|(_, r)| r.0 + r.2)
    }

    pub fn zone_at(&self, x: f64, y: f64) -> Option<Zone> {
        self.imp().pointer.set(x);
        if y > self.imp().header.get() + 2.0 * self.imp().lift.get() {
            return None;
        }
        self.imp().zones.borrow().iter().find(|(_, r)| x >= r.0 && x <= r.0 + r.2).map(|(z, _)| *z)
    }

    pub fn hover(&self, zone: Option<Zone>) {
        if self.imp().hot.replace(zone) != zone {
            let keys: Vec<Zone> = zone.into_iter().collect();
            self.imp().feel.hover(&keys, App::now());
            self.kick();
        }
    }

    pub fn press(&self, zone: Option<Zone>) {
        if let Some(zone) = zone {
            self.imp().feel.press(zone, App::now());
            self.kick();
        }
    }

    pub fn release(&self) {
        self.imp().feel.release(App::now());
        self.kick();
    }

    /// Draws while the pills move.
    fn kick(&self) {
        let weak = self.downgrade();
        feel::run(self, &self.imp().moving, move |now| weak.upgrade().is_some_and(|w| w.imp().feel.busy(now)));
    }

    pub fn hold(&self, zone: Option<Zone>) {
        if self.imp().held.replace(zone) != zone {
            self.queue_draw();
            if let Some(f) = self.imp().on_hold.borrow().as_ref() {
                f();
            }
        }
    }

    /// `f` runs when something opens from a pill, or that one closes.
    pub fn on_hold(&self, f: impl Fn() + 'static) {
        *self.imp().on_hold.borrow_mut() = Some(Box::new(f));
    }

    /// Whether it was last drawn with something on it.
    pub fn drawn(&self) -> bool {
        !self.imp().zones.borrow().is_empty()
    }

    /// The zone under the pointer, as last set by `hover`.
    pub fn hot(&self) -> Option<Zone> {
        self.imp().hot.get()
    }

    /// Where a panel under the bar starts so the pill above it keeps the same space below as
    /// above: the pill's bottom plus its top gap, in screen pixels for a bar at the screen top.
    pub fn under_pill(&self) -> Option<f64> {
        let (top, bottom) = self.imp().pill_y.get();
        if bottom <= top {
            return None;
        }
        let root = self.root()?;
        let at = |y: f64| self.compute_point(&root, &gtk::graphene::Point::new(0.0, y as f32)).map(|p| p.y() as f64);
        Some((at(bottom)? + at(top)?).round())
    }

    pub fn held(&self) -> Option<Zone> {
        self.imp().held.get()
    }

    /// The workspaces on this output changed. When the active one moves, the workspace pill opens
    /// beside the logo (unless it is always shown) and the active mark slides to its new place;
    /// the pill folds away again a moment later.
    pub fn set_spaces(&self, list: Vec<bool>, active: usize, always: bool) {
        let imp = self.imp();
        {
            let mut sp = imp.spaces.borrow_mut();
            if !sp.update(list, active, always, App::now()) {
                return;
            }
            if std::mem::replace(&mut sp.ticking, true) {
                drop(sp);
                self.queue_draw();
                return;
            }
        }
        self.add_tick_callback(|w, _| {
            let now = App::now();
            w.queue_draw();
            let mut sp = w.imp().spaces.borrow_mut();
            if sp.step(now) {
                glib::ControlFlow::Continue
            } else {
                sp.ticking = false;
                glib::ControlFlow::Break
            }
        });
    }


    /// The workspace dot under the pointer, as last seen by `zone_at`.
    pub fn hovered_space(&self) -> Option<usize> {
        self.space_at(self.imp().pointer.get())
    }

    /// Which workspace dot of the pill is under `x`, if any.
    pub fn space_at(&self, x: f64) -> Option<usize> {
        let (x0, _, w, _) = self.imp().zones.borrow().iter().find(|(z, _)| *z == Zone::Spaces).map(|(_, r)| *r)?;
        let n = self.imp().spaces.borrow().list.len();
        if n == 0 || x < x0 || x > x0 + w {
            return None;
        }
        let first = x0 + EDGE + PILL / 2.0;
        Some((((x - first) / STEP).round().max(0.0) as usize).min(n - 1))
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let imp = self.imp();
        let now = self.frame_clock().map(|c| c.frame_time()).unwrap_or_else(App::now);
        let look = imp.follow.borrow().as_ref().and_then(|f| f(now)).unwrap_or(Look { slab: imp.keep.get(), radius: 14.0, ..Look::default() });
        // It stays in its place while the bar slides away.
        if !look.shaded && self.width() as f64 > imp.keep.get() + 1.0 {
            shade(s, &look, self.width() as f64, imp.header.get());
        }
        if look.gone == [true; 2] {
            imp.zones.borrow_mut().clear();
            return;
        }
        if look.up != [0.0; 2] {
            draw::wipe(s, self.width() as f64, imp.header.get(), now);
        }
        self.draw_bar(s, look, now);
    }

    /// The pieces the bar's left and right lie on over windows, as x, y, width and height, for
    /// what they last had on them.
    pub fn cards(&self) -> Option<[Card; 2]> {
        self.imp().cards.get()
    }

    /// Draws the piece `side` of the bar lies on: another island beside a floating one, else
    /// hanging in the screen's corner as the notch does from its edge.
    fn draw_card(&self, s: &gtk::Snapshot, side: usize, (x, y, w, h): Card, floating: bool, round: f64, color: Rgb) {
        if floating {
            draw::fill(s, &draw::round(x, y, w, h, crate::metrics::scaled(h / 2.0, round, h)), color);
        } else {
            let corner = if side == 0 { kit::corners::Corner::TopLeft } else { kit::corners::Corner::TopRight };
            crate::panel_corner::slab(s, corner, crate::panel_corner::Rect { x, y, w, h }, crate::metrics::scaled(14.0, round, h), CARD_FILLET, color);
        }
    }

    fn draw_bar(&self, s: &gtk::Snapshot, look: Look, now: i64) {
        let imp = self.imp();
        let Some(app) = imp.app.borrow().upgrade() else { return };
        let pal = app.palette_at(now);
        let w = self.width() as f64;
        let h = imp.header.get();
        let (t, slab, radius, lift, menu) = (look.widen, look.slab, look.radius, look.lift, look.menu);
        imp.lift.set(lift);
        if (t <= 0.002 && menu <= 0.002) || w <= imp.keep.get() + 1.0 {
            imp.zones.borrow_mut().clear();
            return;
        }
        let zero = graphene::Size::zero();
        let band = h + 2.0 * lift * (1.0 - t);
        // Over a clear bar the pills sit midway between the screen's top edge and the windows
        // below; a glass band or the bar's own slab draws an edge, and they center in that.
        let room = if app.wide() { band } else { (app.reserve() as f64 + app.prefs.borrow().edge_gap).clamp(band, band + 16.0) };
        // On pieces of its own it's as high as the notch.
        let carded = look.card[0].max(look.card[1]);
        let space = band + (room - band) * (1.0 - look.glass) * (1.0 - t) * (1.0 - carded);
        let mid = space / 2.0;
        let full = gtk::gsk::RoundedRect::new(graphene::Rect::new(0.0, 0.0, w as f32, (space.max(band) + CARD_FILLET) as f32), zero, zero, zero, zero);
        let bar = menu * (1.0 - t);
        let glass = bar * look.glass;
        let clear = bar * (1.0 - look.glass);
        let dark = look.dark();
        let stop = |at: f32, c: kit::palette::Rgb| gtk::gsk::ColorStop::new(at, c.rgba());
        // Each side slides on its own, and as one while they go together.
        let sides = if look.up[0] == look.up[1] && look.card[0] == look.card[1] { vec![(0.0, w, 0)] } else { vec![(0.0, (w / 2.0).round(), 0), ((w / 2.0).round(), w - (w / 2.0).round(), 1)] };
        for (x, w, i) in sides {
            let glass = glass * (1.0 - look.card[i]);
            if glass <= 0.002 || look.gone[i] {
                continue;
            }
            s.save();
            s.translate(&graphene::Point::new(x as f32, -look.up[i].round() as f32));
            let tint = pal.body.alpha((if look.blur { 0.46 } else { 0.86 }) * glass);
            s.append_color(&tint.rgba(), &graphene::Rect::new(0.0, 0.0, w as f32, band as f32));
            s.append_linear_gradient(
                &graphene::Rect::new(0.0, 0.0, w as f32, band as f32),
                &graphene::Point::new(0.0, 0.0),
                &graphene::Point::new(0.0, band as f32),
                &[stop(0.0, kit::palette::Rgb::new(1.0, 1.0, 1.0).alpha(0.07 * glass)), stop(1.0, kit::palette::Rgb::new(1.0, 1.0, 1.0).alpha(0.0))],
            );
            s.append_color(&kit::palette::Rgb::new(1.0, 1.0, 1.0).alpha(0.075 * glass).rgba(), &graphene::Rect::new(0.0, (band - 1.0) as f32, w as f32, 1.0));
            s.append_linear_gradient(
                &graphene::Rect::new(0.0, band as f32, w as f32, 10.0),
                &graphene::Point::new(0.0, band as f32),
                &graphene::Point::new(0.0, (band + 10.0) as f32),
                &[stop(0.0, kit::palette::Rgb::new(0.0, 0.0, 0.0).alpha(0.16 * glass)), stop(1.0, kit::palette::Rgb::new(0.0, 0.0, 0.0).alpha(0.0))],
            );
            s.restore();
        }
        let body = if t > 0.002 {
            let bw = slab + (w - slab) * t;
            let r = (radius * (1.0 - t)).max(0.0) as f32;
            let body = gtk::gsk::RoundedRect::new(graphene::Rect::new(((w - bw) / 2.0) as f32, 0.0, bw as f32, h as f32), zero, zero, graphene::Size::new(r, r), graphene::Size::new(r, r));
            // The full-width bar goes up as one.
            s.save();
            s.translate(&graphene::Point::new(0.0, -look.up[0].round() as f32));
            s.push_rounded_clip(&body);
            s.append_color(&pal.body.rgba(), body.bounds());
            s.pop();
            s.restore();
            if menu > 0.5 { full.clone() } else { body }
        } else {
            full.clone()
        };
        // The middle kept free for the notch shrinks with the screen, so narrow or scaled-up
        // screens still have room for the app menus.
        let edge = ((w - imp.keep.get().min(w * 0.36)) / 2.0).floor() - 10.0;
        let show = motion_in(((t - 0.3) / 0.55).clamp(0.0, 1.0)).max(menu);
        if edge < 80.0 || show <= 0.01 {
            imp.zones.borrow_mut().clear();
            return;
        }
        let white = kit::palette::Rgb::new(1.0, 1.0, 1.0);
        let night = kit::palette::Rgb::new(0.07, 0.07, 0.09);
        let top = white.mix(night, 1.0 - dark);
        let ink = |side: usize| top.mix(pal.ink_main, (1.0 - t) * (1.0 - look.card[side]));
        let ink_main = ink(0);
        let ink_meta = top.alpha(0.80).mix(pal.ink_meta.mix(pal.ink_main, 0.4), (1.0 - t) * (1.0 - look.card[1]));
        s.push_rounded_clip(&body);
        s.push_opacity(show);
        let halo = if kit::effects::reduced() { 0.0 } else { clear * (1.0 - t) };
        let bar = s;
        let marks = [gtk::Snapshot::new(), gtk::Snapshot::new()];
        let s = &marks[0];
        let cfg = &app.cfg;
        let held = imp.held.get();
        // Every pill keeps the same space from the bar's edges, above, below and at the sides,
        // whether the bar is the notch's or the island's.
        // Where a click still lands on a pill: down to the pill's lower edge at least.
        let reach = space.max(band);
        let ph = (space - 2.0 * MIN_GAP).min(PILL_TALL);
        let gap = ((space - ph) / 2.0).round();
        imp.pill_y.set((mid - ph / 2.0, mid + ph / 2.0));
        let pill = |s: &gtk::Snapshot, zone: Zone, x: f64, width: f64, inside: &dyn Fn()| {
            let ink_main = ink(zone.side());
            let lit = (0.22 * imp.feel.on(zone, held == Some(zone), now)).max(0.14 * imp.feel.glow(zone, now));
            feel::scaled(s, imp.feel.scale(zone, feel::PILL, now), x + width / 2.0, mid, || {
                if lit > 0.002 {
                    draw::fill(s, &draw::round(x, mid - ph / 2.0, width, ph, ph / 2.0), ink_main.alpha(lit));
                }
                inside();
            });
        };
        let mut zones = Vec::with_capacity(4);
        let scale = self.scale_factor().max(1);
        const PAD: f64 = 12.0;
        let logo_px = 20;
        let logo_width = logo_px as f64 + 2.0 * PAD;
        if imp.logo.borrow().as_ref().is_none_or(|(k, _)| *k != scale) {
            *imp.logo.borrow_mut() = Some((scale, kit::distro::logo(logo_px, scale, true)));
        }
        let mut x = gap;
        let logo = imp.logo.borrow().as_ref().and_then(|(_, l)| l.clone());
        pill(s, Zone::Logo, x, logo_width, &|| {
            if crate::menubar::logo(s, &app, x + PAD, mid - logo_px as f64 / 2.0, logo_px as f64, scale, ink_main) {
                return;
            }
            match &logo {
                Some(l) => {
                    s.save();
                    s.translate(&graphene::Point::new((x + PAD) as f32, (mid - logo_px as f64 / 2.0) as f32));
                    l.snapshot_symbolic(s, logo_px as f64, logo_px as f64, &[ink_main.rgba()]);
                    s.restore();
                }
                None => draw::icon(s, self, cfg, "deployed_code", 20.0, true, ink_main, x + logo_width / 2.0, mid),
            }
        });
        zones.push((Zone::Logo, (x, 0.0, logo_width, reach)));
        x += logo_width;
        // The workspace pill, its own pill beside the logo: it grows open from the left.
        let (open, row) = {
            let sp = imp.spaces.borrow();
            (sp.openness(now), sp.width_at(now))
        };
        if open > 0.002 && row > 0.0 {
            let pw = (row * open).max(1.0);
            let shape = draw::round(x, mid - ph / 2.0, pw, ph, (ph / 2.0).min(pw / 2.0));
            pill(s, Zone::Spaces, x, pw, &|| {});
            s.push_rounded_clip(&shape);
            s.push_opacity(open);
            imp.spaces.borrow().draw(s, x, mid, now, ink_main, pal.accent);
            s.pop();
            s.pop();
            if open > 0.5 {
                zones.push((Zone::Spaces, (x, 0.0, pw, reach)));
            }
            x += pw;
        }
        let bare = look.bare;
        let focused = if bare {
            Some((String::new(), false))
        } else {
            let list = app.running.borrow();
            crate::compositor::front(&list).map(|r| (r.app_id.clone(), r.private))
        };
        if let Some((id, private)) = focused.filter(|(i, _)| (bare || !i.is_empty()) && app.app_menus()) {
            let icon = if !bare && app.prefs.borrow().menubar_app_icon {
                if imp.icon.borrow().as_ref().is_none_or(|(k, _)| *k != id) {
                    *imp.icon.borrow_mut() = Some((id.clone(), draw::app_icon(&app.apps, &id, 18, scale)));
                }
                imp.icon.borrow().as_ref().and_then(|(_, p)| p.clone())
            } else {
                None
            };
            let icon_space = if icon.is_some() { 20.0 + 8.0 } else { 0.0 };
            // A window left out of screen sharing says so after the name.
            let eye_space = if private { 6.0 + ICON } else { 0.0 };
            let name = if bare { "Desktop".to_string() } else { app.apps.display_name(&id) };
            let text_w = draw::width(self, cfg, &name, TEXT, Face::Text(650)).ceil().min(edge - x - 112.0 - icon_space - eye_space).max(0.0);
            if text_w > 8.0 {
                let width = 2.0 * PAD + icon_space + text_w + eye_space;
                pill(s, Zone::App, x, width, &|| {
                    if let Some(p) = &icon {
                        draw::paintable(s, p, x + PAD, mid - 10.0, 20.0);
                    }
                    draw::text(s, self, cfg, &name, TEXT, Face::Text(650), ink_main, x + PAD + icon_space, mid, text_w + 1.0, pango::Alignment::Left);
                    if private {
                        draw::icon(s, self, cfg, "visibility_off", ICON, true, ink_main, x + width - PAD - ICON / 2.0, mid);
                    }
                });
                zones.push((Zone::App, (x, 0.0, width, reach)));
                x += width;
                let ww = if bare { 0.0 } else { draw::width(self, cfg, "Window", TEXT, Face::Text(450)).ceil() + 2.0 * PAD };
                if !bare && imp.titles.borrow().0 != id {
                    *imp.titles.borrow_mut() = (id.clone(), crate::appmenu::titles(&id));
                }
                let titles = if bare { crate::menubar::DESKTOP.to_vec() } else { imp.titles.borrow().1.clone() };
                for (i, title) in titles.iter().enumerate() {
                    let tw = draw::width(self, cfg, title, TEXT, Face::Text(450)).ceil() + 2.0 * PAD;
                    if x + tw + ww >= edge {
                        break;
                    }
                    let zone = Zone::Menu(i as u8);
                    pill(s, zone, x, tw, &|| draw::text(s, self, cfg, title, TEXT, Face::Text(450), ink_main, x + PAD, mid, tw - 2.0 * PAD + 1.0, pango::Alignment::Left));
                    zones.push((zone, (x, 0.0, tw, reach)));
                    x += tw;
                }
                if !bare && x + ww < edge {
                    pill(s, Zone::Win, x, ww, &|| draw::text(s, self, cfg, "Window", TEXT, Face::Text(450), ink_main, x + PAD, mid, ww - 2.0 * PAD + 1.0, pango::Alignment::Left));
                    zones.push((Zone::Win, (x, 0.0, ww, reach)));
                }
            }
        }
        let (s, ink_main) = (&marks[1], ink(1));
        let date = app.date.borrow().clone();
        let date_w = draw::width(self, cfg, &date, TEXT, Face::Text(500)).ceil();
        let mut r = w - gap;
        if !date.is_empty() {
            let width = date_w + 24.0;
            r -= width;
            pill(s, Zone::Date, r, width, &|| draw::text(s, self, cfg, &date, TEXT, Face::Text(500), ink_meta, r + 12.0, mid, date_w + 1.0, pango::Alignment::Left));
            zones.push((Zone::Date, (r, 0.0, width, reach)));
            r -= 4.0;
        }
        let mut glyphs: Vec<(Mark, Option<String>)> = Vec::with_capacity(7);
        {
            let modes = &app.prefs.borrow().modes;
            if modes.indicator && let Some(mode) = modes.current() {
                glyphs.push((Mark::Glyph(mode.glyph()), None));
            }
        }
        if app.dnd.get() {
            glyphs.push((Mark::Glyph("bedtime"), None));
        }
        match app.link.get() {
            Some(kit::nm::Link::Wifi(strength)) => glyphs.push((Mark::Wifi(wifi_arcs(strength)), None)),
            Some(kit::nm::Link::WifiOff) => glyphs.push((Mark::Wifi(0), None)),
            Some(link) => glyphs.push((Mark::Glyph(link.glyph()), None)),
            None => {}
        }
        if let Some((level, muted)) = app.volume.get() {
            let g = if muted || level <= 0.001 { "volume_off" } else if level < 0.5 { "volume_down" } else { "volume_up" };
            glyphs.push((Mark::Glyph(g), None));
        }
        if let Some(g) = crate::devices::summary(&app.gadgets.borrow()) {
            glyphs.push((Mark::Glyph(g.glyph), Some(format!("{}%", g.level))));
        }
        let saving = app.power.borrow().saving();
        let percent = app.prefs.borrow().battery_percent;
        let battery_now = app.battery.get();
        // Power Saver is on, perhaps on its own for a low battery.
        if saving {
            glyphs.push((Mark::Glyph("eco"), None));
        }
        // The battery, where there is one, stands in for Control Center's switch at the end: the
        // pill opens Control Center either way.
        match battery_now {
            Some(b) => glyphs.push((Mark::Battery(b, percent), None)),
            None => glyphs.push((Mark::Glyph("toggle_on"), None)),
        }
        let widths: Vec<f64> = glyphs.iter().map(|(m, t)| m.width() + t.as_ref().map_or(0.0, |t| 2.0 + draw::width(self, cfg, t, NUM, Face::Number(500)).ceil())).collect();
        let total = widths.iter().sum::<f64>() + 6.0 * (glyphs.len().saturating_sub(1)) as f64 + 20.0;
        if r - total >= w - edge {
            r -= total;
            pill(s, Zone::Status, r, total, &|| {
                let mut gx = r + 10.0;
                for ((m, t), gw) in glyphs.iter().zip(widths.iter()) {
                    match m {
                        Mark::Glyph(g) => draw::icon(s, self, cfg, g, ICON, true, ink_main, gx + 11.0, mid),
                        Mark::Wifi(lit) => wifi(s, gx + 11.0, mid, *lit, ink_main),
                        Mark::Battery(b, percent) => battery(s, self, cfg, (gx + 1.0, mid), *b, ink_main, *percent),
                    }
                    if let Some(t) = t {
                        draw::text(s, self, cfg, t, NUM, Face::Number(500), ink_meta, gx + 24.0, mid, gw - m.width() - 1.0, pango::Alignment::Left);
                    }
                    gx += gw + 6.0;
                }
            });
            zones.push((Zone::Status, (r, 0.0, total, reach)));
            let tray: Vec<(Option<gtk::gdk::Paintable>, String)> = app.sni.borrow().iter().map(|i| (i.icon.clone(), if i.id.is_empty() { i.title.clone() } else { i.id.clone() })).collect();
            r -= 4.0;
            for (i, (icon, name)) in tray.iter().enumerate().rev() {
                if r - 30.0 < w - edge {
                    break;
                }
                r -= 30.0;
                let zone = Zone::Tray(i as u8);
                pill(s, zone, r, 30.0, &|| match icon {
                    Some(p) => draw::paintable(s, p, r + 6.0, mid - 9.0, 18.0),
                    None => draw::monogram(s, self, cfg, name, r + 6.0, mid - 9.0, 18.0, ink_main.alpha(0.2), ink_main),
                });
                zones.push((zone, (r, 0.0, 30.0, reach)));
            }
        }
        let reaches = |side: usize| zones.iter().filter(move |(z, _)| z.side() == side).map(|(_, r)| (r.0, r.0 + r.2));
        let left = reaches(0).fold(0.0, |a: f64, r| a.max(r.1));
        let right = reaches(1).fold(w, |a: f64, r| a.min(r.0));
        let floating = lift > 0.0;
        // Around the pills as far as they keep from its top and bottom.
        let inset = (h - ph) / 2.0;
        let cards = if floating {
            [(gap - inset, mid - h / 2.0, left - gap + 2.0 * inset, h), (right - inset, mid - h / 2.0, w - gap - right + 2.0 * inset, h)]
        } else {
            [(0.0, 0.0, left + gap, band), (right - gap, 0.0, w - right + gap, band)]
        };
        imp.cards.set(Some(cards));
        for (side, marks) in marks.into_iter().enumerate() {
            let Some(marks) = marks.to_node().filter(|_| !look.gone[side]) else { continue };
            let card = look.card[side] * (1.0 - t);
            bar.save();
            bar.translate(&graphene::Point::new(0.0, -look.up[side].round() as f32));
            if card > 0.002 {
                self.draw_card(bar, side, cards[side], floating, app.notch_round(), pal.body.alpha(pal.body.a * card));
            }
            let halo = halo * (1.0 - card);
            if halo > 0.02 {
                let c = if dark > 0.5 { white.alpha(0.46 * halo) } else { kit::palette::Rgb::new(0.0, 0.0, 0.0).alpha(0.64 * halo) };
                draw::halo(bar, &marks, c);
            }
            bar.append_node(&marks);
            bar.restore();
        }
        zones.retain(|(z, _)| !look.gone[z.side()]);
        bar.pop();
        bar.pop();
        if show > 0.5 {
            *imp.zones.borrow_mut() = zones;
        } else {
            imp.zones.borrow_mut().clear();
        }
    }
}

mod imp {
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib};
    use std::cell::{Cell, RefCell};
    use std::rc::Weak;

    #[derive(Default)]
    pub struct Strip {
        pub(super) app: RefCell<Weak<crate::app::App>>,
        pub(super) header: Cell<f64>,
        pub(super) keep: Cell<f64>,
        #[allow(clippy::type_complexity)]
        pub(super) follow: RefCell<Option<Box<dyn Fn(i64) -> Option<super::Look>>>>,
        pub(super) lift: Cell<f64>,
        pub(super) cards: Cell<Option<[super::Card; 2]>>,
        pub(super) zones: RefCell<Vec<(super::Zone, (f64, f64, f64, f64))>>,
        pub(super) hot: Cell<Option<super::Zone>>,
        pub(super) held: Cell<Option<super::Zone>>,
        #[allow(clippy::type_complexity)]
        pub(super) on_hold: RefCell<Option<Box<dyn Fn()>>>,
        /// The top and bottom of the bar's pills, as last drawn.
        pub(super) pill_y: Cell<(f64, f64)>,
        pub(super) titles: RefCell<(String, Vec<&'static str>)>,
        pub(super) logo: RefCell<Option<(i32, Option<gtk::IconPaintable>)>>,
        pub(super) icon: RefCell<Option<(String, Option<gdk::Paintable>)>>,
        pub(super) spaces: RefCell<super::Spaces>,
        pub(super) pointer: Cell<f64>,
        pub(super) feel: crate::feel::Feel<super::Zone>,
        pub(super) moving: std::rc::Rc<Cell<bool>>,
        #[allow(clippy::type_complexity)]
        pub(super) resize: RefCell<Option<Box<dyn Fn(i32)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Strip {
        const NAME: &'static str = "DigitStrip";
        type Type = super::Strip;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Strip {}

    impl WidgetImpl for Strip {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
            // A pill it drew may have been let go since: it goes on from here.
            if !self.moving.get() && self.feel.busy(crate::app::App::now()) {
                let weak = self.obj().downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(w) = weak.upgrade() {
                        w.kick();
                    }
                });
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if let Some(f) = self.resize.borrow().as_ref() {
                f(width);
            }
        }
    }
}

glib::wrapper! {
    pub struct Strip(ObjectSubclass<imp::Strip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
