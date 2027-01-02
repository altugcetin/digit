//! The clipboard history as a small list at the pointer, without Spotlight's bar around it.
//! Typing narrows it down, and picking a copy can paste it where the keyboard was.

use crate::app::App;
use crate::clip::{self, Clip, Data};
use crate::draw::{self, Face};
use crate::feel::{self, Feel};
use crate::paint::Paint;
use gtk::{gdk, gio, glib, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const W: f64 = 320.0;
const PAD: f64 = 6.0;
const ROW: f64 = 34.0;
/// The most room a picture takes: wide enough for a whole screen's.
const PICTURE: (f64, f64) = (W - 20.0, 170.0);
/// How many lines of a copy show.
const LINES: i32 = 3;
/// A line break within a paragraph.
const BREAK: &str = "\u{2028}";
/// Kept for a copy's age on the right, or the × that forgets it.
const SIDE: f64 = 50.0;
/// The round button under the panel that clears the history, as in Spotlight but smaller, and its
/// distance from the panel.
const CLEAR: f64 = 36.0;
const GAP: f64 = 8.0;
/// Room for the button to grow in under the pointer.
const GROW: f64 = 2.0;
/// The most of the list that shows at once: the row it cuts through says there's more.
const LIST: f64 = ROW * 11.5;
const RADIUS: f64 = 14.0;
/// How far under the pointer it starts, and over it when it opens upward.
const UNDER: f64 = 14.0;
const OVER: f64 = 6.0;
const EDGE: f64 = 6.0;

struct Line {
    clip: Rc<Clip>,
    age: String,
    look: Look,
    height: f64,
}

enum Look {
    Text(pango::Layout),
    Color(kit::color::Color, String),
    /// With the size it's drawn at.
    Picture(Option<gdk::Texture>, f64, f64),
}

impl Line {
    fn new(clip: Rc<Clip>, paint: &Paint, cfg: &crate::config::Config) -> Self {
        let (look, height) = match &clip.data {
            Data::Text(t) => match kit::color::parse(t) {
                Some(c) => (Look::Color(c, t.trim().to_string()), ROW),
                None => {
                    let l = draw::layout(paint, cfg, &start(t), 14.5, Face::Text(450));
                    l.set_width((W - 14.0 - SIDE) as i32 * pango::SCALE);
                    l.set_wrap(pango::WrapMode::WordChar);
                    shorten(&l);
                    let h = l.pixel_size().1 as f64;
                    (Look::Text(l), (h + 15.0).max(ROW))
                }
            },
            Data::Image(_) => {
                let (w, h) = clip.dimensions().map_or(PICTURE, |(w, h)| contain(w as f64, h as f64));
                (Look::Picture(clip.preview(crate::images::scale()), w, h), (h + 12.0).max(ROW))
            }
        };
        Self { age: crate::launcher::ago(clip.at), look, height, clip }
    }
}

/// Leaves `LINES` lines of a wrapped layout, the last one ending in "…" if more would follow.
/// Pango alone would run the next line on behind the last one, with a mark for the break.
fn shorten(l: &pango::Layout) {
    if l.line_count() > LINES && let Some(last) = l.line_readonly(LINES - 1) {
        let (text, from) = (l.text(), last.start_index() as usize);
        if let Some(n) = text[from..].find(BREAK) {
            l.set_text(&format!("{}…", &text[..from + n]));
        }
    }
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_height(-LINES);
}

/// A picture's size in the room there is for one; a small one stays small.
fn contain(w: f64, h: f64) -> (f64, f64) {
    let k = (PICTURE.0 / w).min(PICTURE.1 / h).min(1.0);
    ((w * k).round().max(1.0), (h * k).round().max(1.0))
}

/// The first lines of `text` with something on them, without the indent they share: one more than
/// show, so what's cut off ends in "…".
fn start(text: &str) -> String {
    let some: String = text.chars().skip_while(|c| matches!(c, '\n' | '\r')).take(600).collect();
    let lines: Vec<String> = some.lines().map(|l| l.trim_end().replace('\t', "  ")).filter(|l| !l.is_empty()).take(LINES as usize + 1).collect();
    let indent = lines.iter().map(|l| l.len() - l.trim_start_matches(' ').len()).min().unwrap_or(0);
    // Line breaks, not paragraphs: pango counts the lines of each paragraph on its own.
    lines.iter().map(|l| &l[indent..]).collect::<Vec<_>>().join(BREAK)
}

/// Where a panel of height `h` goes for the pointer at (`x`, `y`) on a screen: its left edge, the
/// edge it keeps as it grows, whether that's its bottom, and how tall it may get.
fn place(x: f64, y: f64, h: f64, screen: (f64, f64)) -> (f64, f64, bool, f64) {
    let left = (x - 18.0).clamp(EDGE, (screen.0 - W - EDGE).max(EDGE));
    let (top, bottom) = (y + UNDER, y - OVER);
    let (below, above) = (screen.1 - EDGE - top, bottom - EDGE);
    if h > below && above > below { (left, bottom, true, above) } else { (left, top, false, below) }
}

struct Panel {
    app: Rc<App>,
    window: gtk::Window,
    scrim: gtk::Window,
    paint: Paint,
    lines: Vec<Line>,
    query: String,
    /// The lit copy.
    at: Option<usize>,
    feel: Feel<u64>,
    clear: Feel<()>,
    ticking: Rc<Cell<bool>>,
    /// The most the panel can take of the window; the button has the rest.
    tall: f64,
    up: bool,
    fade: Tween,
    height: Tween,
    scroll: Tween,
    pointer: Option<(f64, f64)>,
    pressed: Option<u64>,
    /// The button went down on the round one.
    clearing: bool,
    /// The window that had the keyboard, and its app.
    target: Option<(u64, String)>,
}

type Shared = Rc<RefCell<Panel>>;

thread_local! {
    static OPEN: RefCell<Option<Shared>> = const { RefCell::new(None) };
    /// Counts the times it was asked for, so one on its way can be called off.
    static ASKED: Cell<u64> = const { Cell::new(0) };
}

fn current() -> Option<Shared> {
    OPEN.with(|o| o.borrow().clone())
}

pub fn toggle(app: &Rc<App>) {
    if current().is_some() {
        return close();
    }
    let asked = ASKED.get() + 1;
    ASKED.set(asked);
    // Before the panel takes the keyboard from it.
    let target = app.running.borrow().iter().find(|w| w.focused).map(|w| (w.id, w.app_id.clone()));
    let app = app.clone();
    glib::spawn_future_local(async move {
        let ask = if crate::compositor::niri_running() { crate::cursorpos::read } else { kit::wm::pointer };
        let at = gio::spawn_blocking(ask).await.ok().flatten();
        if ASKED.get() == asked && current().is_none() {
            show(&app, at, target);
        }
    });
}

pub fn close() {
    ASKED.set(ASKED.get() + 1);
    let Some(p) = OPEN.with(|o| o.borrow_mut().take()) else { return };
    let (window, scrim) = { let p = p.borrow(); (p.window.clone(), p.scrim.clone()) };
    glib::idle_add_local_once(move || {
        scrim.destroy();
        window.destroy();
    });
}

/// Something was copied or forgotten.
pub fn changed() {
    if let Some(p) = current() {
        fill(&p);
    }
}

impl Panel {
    fn head(&self) -> f64 {
        if self.query.is_empty() { 0.0 } else { ROW }
    }

    /// The button stands under the whole history, not under what was searched for.
    fn clears(&self) -> bool {
        self.query.is_empty() && !self.lines.is_empty()
    }

    fn content(&self) -> f64 {
        if self.lines.is_empty() { ROW } else { self.lines.iter().map(|l| l.height).sum() }
    }

    fn list(&self) -> f64 {
        self.content().min(LIST).min(self.tall - 2.0 * PAD - self.head()).max(ROW)
    }

    fn full(&self) -> f64 {
        2.0 * PAD + self.head() + self.list()
    }

    fn key(&self, i: usize) -> Option<u64> {
        self.lines.get(i).map(|l| l.clip.id)
    }

    fn clear_center(&self, now: i64) -> (f64, f64) {
        (GROW + CLEAR / 2.0, self.top(now) + self.height.value(now) + GAP + CLEAR / 2.0)
    }

    fn on_clear(&self, x: f64, y: f64, now: i64) -> bool {
        let (cx, cy) = self.clear_center(now);
        self.clears() && (x - cx).hypot(y - cy) <= CLEAR / 2.0 + GROW
    }

    /// The panel's own top in its window.
    fn top(&self, now: i64) -> f64 {
        if self.up { self.tall - self.height.value(now) } else { 0.0 }
    }

    /// The row at a point in the window.
    fn row_at(&self, x: f64, y: f64, now: i64) -> Option<usize> {
        let y = y - self.top(now) - PAD - self.head();
        if !(0.0..W).contains(&x) || !(0.0..self.list()).contains(&y) {
            return None;
        }
        let mut top = -self.scroll.value(now);
        self.lines.iter().position(|l| {
            top += l.height;
            y < top
        })
    }

    /// Whether a point is on the × of the copy `i`, up in its corner.
    fn on_close(&self, i: usize, x: f64, y: f64, now: i64) -> bool {
        let top = self.top(now) + PAD + self.head() - self.scroll.value(now) + self.lines.iter().take(i).map(|l| l.height).sum::<f64>();
        i < self.lines.len() && x > W - 36.0 && y < top + ROW
    }

    fn inside(&self, x: f64, y: f64, now: i64) -> bool {
        let top = self.top(now);
        (0.0..W).contains(&x) && (top..top + self.height.value(now)).contains(&y)
    }

    fn aim(&mut self, at: Option<usize>, now: i64) {
        self.at = at;
        self.feel.hover_row(at.and_then(|i| self.key(i)), now);
    }

    fn scroll_to(&mut self, to: f64, now: i64) {
        let to = to.clamp(0.0, (self.content() - self.list()).max(0.0));
        self.scroll.go(to, now, 140, motion::STANDARD);
    }

    /// Brings the lit row into view.
    fn reveal(&mut self, now: i64) {
        let Some(i) = self.at.filter(|i| *i < self.lines.len()) else { return };
        let top: f64 = self.lines[..i].iter().map(|l| l.height).sum();
        let (bottom, seen) = (top + self.lines[i].height, self.scroll.target());
        if top < seen {
            self.scroll_to(top, now);
        } else if bottom > seen + self.list() {
            self.scroll_to(bottom - self.list(), now);
        }
    }

    /// Whether the pointer is on the lit row, whose × then stands where its age does.
    fn held(&self, i: usize, now: i64) -> bool {
        self.at == Some(i) && self.pointer.is_some_and(|(x, y)| self.row_at(x, y, now) == Some(i))
    }

    fn busy(&self, now: i64) -> bool {
        self.feel.busy(now) || self.clear.busy(now) || [&self.fade, &self.height, &self.scroll].iter().any(|t| !t.settled(now))
    }

    fn draw(&self, s: &gtk::Snapshot, now: i64) {
        let pal = self.app.palette_at(now);
        let cfg = &self.app.cfg;
        let h = self.height.value(now);
        let shape = draw::round(0.0, 0.0, W, h, RADIUS);
        s.push_opacity(self.fade.value(now).clamp(0.0, 1.0));
        s.save();
        s.translate(&gtk::graphene::Point::new(0.0, self.top(now) as f32));
        draw::fill(s, &shape, pal.body.alpha(1.0));
        let edge = gdk::RGBA::new(1.0, 1.0, 1.0, 0.07);
        s.append_border(&shape, &[1.0; 4], &[edge; 4]);
        s.push_rounded_clip(&shape);
        let mut y = PAD;
        if !self.query.is_empty() {
            draw::icon(s, &self.paint, cfg, "search", 17.0, false, pal.ink_meta, 23.0, y + ROW / 2.0);
            draw::text(s, &self.paint, cfg, &self.query, 14.5, Face::Text(480), pal.ink_main, 40.0, y + ROW / 2.0, W - 54.0, pango::Alignment::Left);
            y += ROW;
        }
        let list = self.list();
        if self.lines.is_empty() {
            let said = if !self.query.is_empty() { "No matches" } else if cfg.clipboard { "Nothing copied yet" } else { "Clipboard history is off" };
            draw::text(s, &self.paint, cfg, said, 14.5, Face::Text(450), pal.ink_faint, 14.0, y + ROW / 2.0, W - 28.0, pango::Alignment::Left);
        }
        let lit = |key: u64, tint: kit::palette::Rgb, top: f64, h: f64| {
            let on = self.feel.glow(key, now);
            if on > 0.01 {
                feel::scaled(s, self.feel.scale(key, feel::ROW, now), W / 2.0, top + h / 2.0, || draw::fill(s, &draw::round(5.0, top + 1.0, W - 10.0, h - 2.0, 9.0), feel::faint(tint, on)));
            }
            on
        };
        s.push_clip(&gtk::graphene::Rect::new(0.0, y as f32, W as f32, list as f32));
        let mut top = y - self.scroll.value(now);
        for (i, l) in self.lines.iter().enumerate() {
            let rh = l.height;
            if top + rh > y && top < y + list {
                let on = lit(l.clip.id, pal.accent, top, rh);
                let (ink, meta) = (pal.on_accent.mix(pal.ink_main, on), pal.on_accent.alpha(0.75).mix(pal.ink_meta, on));
                let (held, mid) = (self.held(i, now), top + ROW / 2.0);
                let mut room = true;
                match &l.look {
                    Look::Text(text) => {
                        s.save();
                        s.translate(&gtk::graphene::Point::new(14.0, ((rh - text.pixel_size().1 as f64) / 2.0 + top).round() as f32));
                        s.append_layout(text, &ink.rgba());
                        s.restore();
                    }
                    Look::Color(c, text) => {
                        draw::fill(s, &draw::round(14.0, mid - 8.0, 16.0, 16.0, 8.0), kit::palette::Rgb::new(c.r, c.g, c.b).alpha(c.a));
                        draw::text(s, &self.paint, cfg, text, 14.5, Face::Text(450), ink, 40.0, mid, W - 40.0 - SIDE, pango::Alignment::Left);
                    }
                    Look::Picture(t, pw, ph) => {
                        let shape = draw::round(10.0, (top + (rh - ph) / 2.0).round(), *pw, *ph, 6.0);
                        s.push_rounded_clip(&shape);
                        match t {
                            Some(t) => s.append_scaled_texture(t, gtk::gsk::ScalingFilter::Trilinear, shape.bounds()),
                            None => s.append_color(&pal.ink_main.alpha(0.08).rgba(), shape.bounds()),
                        }
                        s.pop();
                        room = 10.0 + pw <= W - SIDE;
                    }
                }
                if held {
                    if !room {
                        draw::fill(s, &draw::round(W - 33.0, mid - 11.0, 22.0, 22.0, 11.0), pal.body.alpha(0.75));
                    }
                    draw::icon(s, &self.paint, cfg, "close", 16.0, false, if room { meta } else { pal.ink_main }, W - 22.0, mid);
                } else if room {
                    draw::text(s, &self.paint, cfg, &l.age, 12.5, Face::Text(450), meta, 14.0, mid, W - 28.0, pango::Alignment::Right);
                }
            }
            top += rh;
        }
        s.pop();
        s.pop();
        s.restore();
        if self.clears() {
            // Lights, grows and gives like the one in Spotlight.
            let (cx, cy) = self.clear_center(now);
            let (glow, size) = (self.clear.glow((), now), self.clear.scale((), feel::SMALL, now));
            let r = CLEAR / 2.0 * size + if motion::reduced() { 0.0 } else { 1.5 * glow };
            let shape = draw::round(cx - r, cy - r, 2.0 * r, 2.0 * r, r);
            draw::fill(s, &shape, pal.tile(0.09 * glow).alpha(1.0));
            s.append_border(&shape, &[1.0; 4], &[edge; 4]);
            feel::scaled(s, size, cx, cy, || draw::icon(s, &self.paint, cfg, "delete_sweep", 18.0, false, pal.ink_main.mix(pal.ink_sec, glow), cx, cy));
        }
        s.pop();
    }
}

fn kick(p: &Shared) {
    let (paint, ticking) = { let p = p.borrow(); (p.paint.clone(), p.ticking.clone()) };
    let weak = Rc::downgrade(p);
    feel::run(&paint, &ticking, move |now| weak.upgrade().is_some_and(|p| p.try_borrow().map_or(true, |p| p.busy(now))));
}

/// Lists the copies that go with what was typed, keeping the lit one lit if it's still there.
fn fill(p: &Shared) {
    {
        let mut p = p.borrow_mut();
        let now = glib::monotonic_time();
        let was = p.at.and_then(|i| Some((i, p.key(i)?)));
        let q = kit::fuzzy::fold(&p.query);
        p.lines = clip::history().into_iter().filter(|c| c.matches(&q)).map(|c| Line::new(c, &p.paint, &p.app.cfg)).collect();
        let kept = was.and_then(|(_, key)| p.lines.iter().position(|l| l.clip.id == key));
        let last = p.lines.len().checked_sub(1);
        let at = kept.or(last.map(|last| was.map_or(0, |(i, _)| i).min(last)));
        p.aim(at, now);
        let (full, scroll) = (p.full(), p.scroll.target());
        p.height.go(full, now, 180, motion::STANDARD);
        p.scroll_to(scroll, now);
        p.reveal(now);
    }
    kick(p);
}

fn search(p: &Shared, change: impl FnOnce(&mut String)) {
    {
        let mut p = p.borrow_mut();
        change(&mut p.query);
        // The best match is the latest one, at the top.
        p.at = None;
        p.scroll.set(0.0);
    }
    fill(p);
}

fn pick(p: &Shared, i: usize) {
    let (clip, target) = { let p = p.borrow(); (p.lines.get(i).map(|l| l.clip.clone()), p.target.clone()) };
    let Some(clip) = clip else { return };
    // While the panel still has the keyboard: only then may it set the clipboard.
    clip.take();
    close();
    clip.paste(target);
}

fn forget(p: &Shared, i: usize) {
    let Some(id) = p.borrow().lines.get(i).map(|l| l.clip.id) else { return };
    clip::forget(id);
    fill(p);
}

fn step(p: &Shared, down: bool) {
    {
        let mut p = p.borrow_mut();
        let now = glib::monotonic_time();
        let n = p.lines.len();
        if n == 0 {
            return;
        }
        let at = match (p.at, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        p.pointer = None;
        p.aim(Some(at), now);
        p.reveal(now);
    }
    kick(p);
}

fn typed(p: &Shared, text: &str) {
    let first = p.borrow().query.is_empty();
    // A digit first picks that copy; after other letters it's part of what's searched for.
    if first && let Some(n) = text.chars().next().and_then(|c| c.to_digit(10)).filter(|n| *n > 0) {
        if (n as usize) <= p.borrow().lines.len() {
            pick(p, n as usize - 1);
        }
        return;
    }
    let text: String = text.chars().filter(|c| !c.is_control() && !(first && c.is_whitespace())).collect();
    if !text.is_empty() && p.borrow().query.chars().count() < 100 {
        search(p, |q| q.push_str(&text));
    }
}

fn pressed_key(p: &Shared, key: gdk::Key, state: gdk::ModifierType) -> bool {
    match key {
        gdk::Key::Escape => if p.borrow().query.is_empty() { close() } else { search(p, String::clear) },
        gdk::Key::Down | gdk::Key::Up => step(p, key == gdk::Key::Down),
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => step(p, key == gdk::Key::Tab),
        gdk::Key::Return | gdk::Key::KP_Enter => {
            let at = p.borrow().at;
            if let Some(i) = at { pick(p, i) }
        }
        gdk::Key::Delete | gdk::Key::KP_Delete => {
            let at = p.borrow().at;
            if let Some(i) = at { forget(p, i) }
        }
        gdk::Key::BackSpace => {
            let all = state.contains(gdk::ModifierType::CONTROL_MASK);
            if !p.borrow().query.is_empty() {
                search(p, |q| if all { q.clear() } else { q.pop(); });
            }
        }
        _ => return false,
    }
    true
}

fn show(app: &Rc<App>, at: Option<(String, f64, f64)>, target: Option<(u64, String)>) {
    crate::popmenu::close();
    crate::datepop::close();
    let monitor = crate::screens::for_output(at.as_ref().map(|a| a.0.as_str()));
    let screen = monitor.as_ref().map_or((1920.0, 1080.0), |m| (m.geometry().width() as f64, m.geometry().height() as f64));
    let (x, y) = at.map_or((screen.0 / 2.0, screen.1 / 3.0), |(_, x, y)| (x, y));
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("digit-menu"));
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_monitor(monitor.as_ref());
    window.add_css_class("digit");
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Left, true);
    let scrim = crate::paint::scrim(monitor.as_ref(), close);
    let paint = Paint::new(1, 1);
    let now = glib::monotonic_time();
    let (most, under) = (2.0 * PAD + LIST + ROW, GAP + CLEAR + GROW);
    let panel = Rc::new(RefCell::new(Panel {
        app: app.clone(), window: window.clone(), scrim, paint: paint.clone(), lines: clip::history().into_iter().map(|c| Line::new(c, &paint, &app.cfg)).collect(), query: String::new(),
        at: None, feel: Feel::default(), clear: Feel::default(), ticking: Rc::default(), tall: most, up: false, fade: Tween::still(0.0), height: Tween::still(0.0), scroll: Tween::still(0.0),
        pointer: None, pressed: None, clearing: false, target,
    }));
    {
        let mut p = panel.borrow_mut();
        let (left, edge, up, room) = place(x, y, p.full() + under, screen);
        p.up = up;
        p.tall = most.min(room - under).floor();
        let full = p.full();
        p.height.set(full);
        p.fade.go(1.0, now, 140, motion::STANDARD);
        if !p.lines.is_empty() {
            p.aim(Some(0), now);
        }
        window.set_margin(Edge::Left, left as i32);
        window.set_margin(Edge::Top, if up { edge - p.tall - under } else { edge } as i32);
        window.set_default_size(W as i32, (p.tall + under) as i32);
        paint.set_size_request(W as i32, (p.tall + under) as i32);
    }
    paint.set_focusable(true);
    window.set_child(Some(&paint));
    let weak = Rc::downgrade(&panel);
    paint.on_draw(move |s| if let Some(p) = weak.upgrade() && let Ok(p) = p.try_borrow() {
        p.draw(s, p.paint.frame_clock().map_or_else(glib::monotonic_time, |c| c.frame_time()));
    });
    let motion = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(&panel);
    motion.connect_motion(move |_, x, y| {
        let Some(p) = weak.upgrade() else { return };
        {
            let mut p = p.borrow_mut();
            // Not when the list moved under a pointer that's still.
            if p.pointer.replace((x, y)) == Some((x, y)) {
                return;
            }
            let now = glib::monotonic_time();
            let at = p.row_at(x, y, now);
            let clears = p.on_clear(x, y, now);
            p.clear.hover(if clears { &[()] } else { &[] }, now);
            p.paint.set_cursor_from_name((at.is_some() || clears).then_some("pointer"));
            if at.is_some() && at != p.at {
                p.aim(at, now);
            }
        }
        kick(&p);
    });
    let weak = Rc::downgrade(&panel);
    motion.connect_leave(move |_| {
        let Some(p) = weak.upgrade() else { return };
        {
            let mut p = p.borrow_mut();
            p.pointer = None;
            p.clear.hover(&[], glib::monotonic_time());
        }
        kick(&p);
    });
    paint.add_controller(motion);
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let weak = Rc::downgrade(&panel);
    wheel.connect_scroll(move |_, _, dy| {
        let Some(p) = weak.upgrade() else { return glib::Propagation::Proceed };
        {
            let mut p = p.borrow_mut();
            let to = p.scroll.target() + dy * 2.0 * ROW;
            p.scroll_to(to, glib::monotonic_time());
        }
        kick(&p);
        glib::Propagation::Stop
    });
    paint.add_controller(wheel);
    let click = gtk::GestureClick::new();
    let weak = Rc::downgrade(&panel);
    click.connect_pressed(move |_, _, x, y| {
        let Some(p) = weak.upgrade() else { return };
        let now = glib::monotonic_time();
        // The window is as tall as the panel can get; the rest of it is beside the panel.
        let clears = p.borrow().on_clear(x, y, now);
        if !clears && !p.borrow().inside(x, y, now) {
            return close();
        }
        {
            let mut p = p.borrow_mut();
            p.pressed = p.row_at(x, y, now).and_then(|i| p.key(i));
            p.clearing = clears;
            if clears {
                p.clear.press((), now);
            }
            if let Some(key) = p.pressed {
                p.feel.press(key, now);
            }
        }
        kick(&p);
    });
    let weak = Rc::downgrade(&panel);
    click.connect_end(move |_, _| {
        let Some(p) = weak.upgrade() else { return };
        p.borrow().feel.release(glib::monotonic_time());
        p.borrow().clear.release(glib::monotonic_time());
        kick(&p);
    });
    let weak = Rc::downgrade(&panel);
    click.connect_released(move |_, _, x, y| {
        let Some(p) = weak.upgrade() else { return };
        let now = glib::monotonic_time();
        let clears = { let mut p = p.borrow_mut(); std::mem::take(&mut p.clearing) && p.on_clear(x, y, now) };
        if clears {
            clip::clear();
            return close();
        }
        let at = {
            let mut p = p.borrow_mut();
            let pressed = p.pressed.take();
            p.row_at(x, y, now).filter(|i| pressed.is_some() && pressed == p.key(*i))
        };
        let Some(i) = at else { return };
        let forgets = p.borrow().on_close(i, x, y, now);
        if forgets { forget(&p, i) } else { pick(&p, i) }
    });
    paint.add_controller(click);
    let keys = gtk::EventControllerKey::new();
    let input = gtk::IMMulticontext::new();
    input.set_use_preedit(false);
    keys.set_im_context(Some(&input));
    let weak = Rc::downgrade(&panel);
    input.connect_commit(move |_, text| if let Some(p) = weak.upgrade() { typed(&p, text) });
    let weak = Rc::downgrade(&panel);
    keys.connect_key_pressed(move |_, key, _, state| {
        if weak.upgrade().is_some_and(|p| pressed_key(&p, key, state)) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
    });
    paint.add_controller(keys);
    OPEN.with(|o| *o.borrow_mut() = Some(panel.clone()));
    window.present();
    paint.grab_focus();
    kick(&panel);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_under_the_pointer_and_stays_on_the_screen() {
        let screen = (1920.0, 1080.0);
        assert_eq!(place(800.0, 300.0, 380.0, screen), (782.0, 314.0, false, 760.0));
        // Near the right and left edges it moves aside.
        assert_eq!(place(1900.0, 300.0, 380.0, screen).0, 1594.0);
        assert_eq!(place(2.0, 300.0, 380.0, screen).0, 6.0);
        // Near the bottom it ends just over the pointer.
        assert_eq!(place(800.0, 900.0, 380.0, screen), (782.0, 894.0, true, 888.0));
        // A short one still fits under it there.
        assert!(!place(800.0, 900.0, 90.0, screen).2);
        // On a small screen it takes the side with more room, and no more than that.
        assert_eq!(place(300.0, 150.0, 380.0, (800.0, 400.0)), (282.0, 164.0, false, 230.0));
    }

    #[test]
    fn a_copy_starts_at_its_first_words_and_loses_the_indent_its_lines_share() {
        let text = |lines: &[&str]| lines.join(BREAK);
        assert_eq!(start("\n\n    fn main() {\n\n\t\tlet a = 1;\n    }\n"), text(&["fn main() {", "let a = 1;", "}"]));
        assert_eq!(start("    if x {\n        y();\n    }"), text(&["if x {", "    y();", "}"]));
        assert_eq!(start("a\nb\nc\nd\ne"), text(&["a", "b", "c", "d"]));
        assert_eq!(start(" \n "), "");
        assert!(start(&"word ".repeat(100_000)).len() <= 600);
    }

    #[test]
    fn a_picture_fills_the_width_and_a_small_one_stays_small() {
        assert_eq!(contain(1920.0, 1080.0), (300.0, 169.0));
        assert_eq!(contain(2048.0, 1536.0), (227.0, 170.0));
        assert_eq!(contain(400.0, 4000.0), (17.0, 170.0));
        assert_eq!(contain(32.0, 16.0), (32.0, 16.0));
        assert_eq!(contain(9000.0, 2.0), (300.0, 1.0));
    }
}
