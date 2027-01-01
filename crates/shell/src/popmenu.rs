use crate::app::App;
use crate::draw::{self, Face};
use crate::feel::{self, Feel};
use crate::paint::Paint;
use gtk::{gdk, glib, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const ROW: f64 = 32.0;
const SEP: f64 = 11.0;
const PAD: f64 = 6.0;
/// Kept clear of the screen's top and bottom.
const EDGE: f64 = 16.0;
/// How far a submenu lies over the menu it came from, so the pointer never crosses a gap.
const OVER: f64 = 4.0;
/// How long the pointer rests on a row before its submenu opens.
const OPEN_MS: u64 = 140;
/// How long it may rest on another row on its way to an open submenu.
const WAY_MS: u64 = 280;
/// How long a submenu that has no rows yet gets to find some.
const FILL_MS: u64 = 350;

pub enum Row {
    Item { id: i32, glyph: &'static str, label: String, hint: String, danger: bool, enabled: bool, sub: Option<Rc<Vec<Row>>>, act: Rc<dyn Fn()> },
    Sep,
}

/// Which row it is, whatever row it has become: its own id, or else its place.
type Key = i64;

/// What goes on behind a menu that changes while it's open (see `refresh`). Both are told a row's
/// id, or 0 for the menu itself; dropped once the menu has closed.
pub struct Live {
    pub opened: Box<dyn Fn(i32)>,
    pub closed: Box<dyn Fn(i32)>,
}

impl Row {
    pub fn item(label: impl Into<String>, act: impl Fn() + 'static) -> Row {
        Row::Item { id: 0, glyph: "", label: label.into(), hint: String::new(), danger: false, enabled: true, sub: None, act: Rc::new(act) }
    }

    /// Opens `rows` beside it.
    pub fn sub(label: impl Into<String>, rows: Vec<Row>) -> Row {
        let mut row = Row::item(label, || {});
        if let Row::Item { sub, .. } = &mut row {
            *sub = Some(Rc::new(rows));
        }
        row
    }

    /// Tells it apart from the others when the menu changes. Not 0.
    pub fn id(mut self, n: i32) -> Row {
        if let Row::Item { id, .. } = &mut self {
            *id = n;
        }
        self
    }

    /// A glyph before the label, as in Files' menus.
    pub fn glyph(mut self, name: &'static str) -> Row {
        if let Row::Item { glyph, .. } = &mut self {
            *glyph = name;
        }
        self
    }

    pub fn hint(mut self, h: &str) -> Row {
        if let Row::Item { hint, .. } = &mut self {
            *hint = h.to_string();
        }
        self
    }

    pub fn danger(mut self) -> Row {
        if let Row::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    pub fn off(mut self, disabled: bool) -> Row {
        if let Row::Item { enabled, .. } = &mut self {
            *enabled = !disabled;
        }
        self
    }

    fn height(&self) -> f64 {
        match self {
            Row::Item { .. } => ROW,
            Row::Sep => SEP,
        }
    }
}

struct Menu {
    app: Rc<App>,
    window: gtk::Window,
    monitor: Option<gdk::Monitor>,
    paint: Paint,
    /// 0 for the menu itself, 1 for a submenu of it, and so on.
    depth: usize,
    /// The row of the menu before it that it belongs to, and that row's id.
    from: (Key, i32),
    title: String,
    rows: Rc<Vec<Row>>,
    hover: Option<usize>,
    feel: Feel<Key>,
    ticking: Rc<Cell<bool>>,
    place: Place,
    /// Its left and top on the screen.
    at: (f64, f64),
    width: f64,
    fade: Tween,
    limit: f64,
    scroll: f64,
    /// Where the pointer is, while it's on this menu and the keyboard hasn't moved on.
    pointer: Option<(f64, f64)>,
    /// Where it last was on the row whose submenu is open.
    left_at: (f64, f64),
    wait: Option<glib::SourceId>,
    /// The row whose submenu opens as soon as it has rows.
    wanted: Option<Key>,
    /// The rows changed since the button went down.
    moved_on: bool,
    pressed: Option<Key>,
}

type Shared = Rc<RefCell<Menu>>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// From a point, down or up.
    Point { x: f64, y: f64, up: bool },
    /// Beside the menu before it.
    Beside { y: f64, left: bool },
}

type Hook = Box<dyn FnOnce()>;

thread_local! {
    /// The open menu and the submenus open from it, each from the one before.
    static OPEN: RefCell<Vec<Shared>> = const { RefCell::new(Vec::new()) };
    static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
    static SESSION: Cell<u64> = const { Cell::new(0) };
    /// The depth of the menu the keys act on.
    static KEYS: Cell<usize> = const { Cell::new(0) };
    static NEXT: RefCell<Option<Hook>> = const { RefCell::new(None) };
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    /// Catches a click beside the open menu, which closes it.
    static SCRIM: RefCell<Option<gtk::Window>> = const { RefCell::new(None) };
}

pub fn then(f: impl FnOnce() + 'static) {
    NEXT.with(|n| *n.borrow_mut() = Some(Box::new(f)));
}

pub fn take_then() -> Option<Box<dyn FnOnce()>> {
    NEXT.with(|n| n.borrow_mut().take())
}

pub fn settle() {
    if let Some(h) = NEXT.with(|n| n.borrow_mut().take()) {
        h();
    }
}

pub fn is_open() -> bool {
    OPEN.with(|o| !o.borrow().is_empty())
}

fn level(depth: usize) -> Option<Shared> {
    OPEN.with(|o| o.borrow().get(depth).cloned())
}

pub fn close() {
    if let Some(s) = SCRIM.with(|s| s.borrow_mut().take()) {
        s.destroy();
    }
    if !is_open() {
        return;
    }
    close_from(0);
    drop(LIVE.with(|l| l.borrow_mut().take()));
    if let Some(h) = HOOK.with(|h| h.borrow_mut().take()) {
        h();
    }
}

/// Closes the menu `show_live` gave `session` for, if it's still the open one.
pub fn end(session: u64) {
    if SESSION.get() == session {
        close();
    }
}

/// Closes the menu at `depth` and every submenu after it.
fn close_from(depth: usize) {
    while let Some(m) = OPEN.with(|o| { let mut o = o.borrow_mut(); if o.len() > depth { o.pop() } else { None } }) {
        halt(&m);
        let (window, id) = { let m = m.borrow(); (m.window.clone(), m.from.1) };
        glib::idle_add_local_once(move || window.destroy());
        LIVE.with(|l| if let Some(l) = l.borrow().as_ref() { (l.closed)(id) });
    }
    KEYS.set(KEYS.get().min(depth.saturating_sub(1)));
}

/// Forgets what was to happen once the pointer had rested.
fn halt(m: &Shared) {
    let wait = { let mut m = m.borrow_mut(); m.wanted = None; m.wait.take() };
    if let Some(wait) = wait {
        wait.remove();
    }
}

fn wait(m: &Shared, ms: u64, then: impl FnOnce(&Shared) + 'static) {
    halt(m);
    let weak = Rc::downgrade(m);
    let id = glib::timeout_add_local_once(Duration::from_millis(ms), move || {
        let Some(m) = weak.upgrade() else { return };
        m.borrow_mut().wait = None;
        then(&m);
    });
    m.borrow_mut().wait = Some(id);
}

fn key_of(rows: &[Row], i: usize) -> Key {
    match rows.get(i) {
        Some(Row::Item { id, .. }) if *id != 0 => *id as Key,
        // Past every id there is.
        _ => i64::from(i32::MAX) + 1 + i as Key,
    }
}

fn find(rows: &[Row], key: Key) -> Option<usize> {
    (0..rows.len()).find(|i| key_of(rows, *i) == key)
}

/// What the row `i` opens, if it can.
fn sub_of(rows: &[Row], i: usize) -> Option<(i32, Rc<Vec<Row>>)> {
    match rows.get(i) {
        Some(Row::Item { id, sub: Some(sub), enabled: true, .. }) => Some((*id, sub.clone())),
        _ => None,
    }
}

/// A submenu says so when there's nothing in it.
fn filled(rows: Rc<Vec<Row>>) -> Rc<Vec<Row>> {
    if rows.is_empty() { Rc::new(vec![Row::item("Empty", || {}).off(true)]) } else { rows }
}

/// Where a menu of this height goes from `y`: down, or near the bottom of the screen up when
/// there's more room there, so it never runs off the screen.
fn goes_up(y: f64, whole: f64, screen: f64) -> bool {
    let (below, above) = (screen - y - EDGE, y - EDGE);
    whole > below && above > below
}

/// The left edge of a submenu `w` wide beside a menu at `x` that is `of` wide, and whether that's
/// its left side. It stays on the side it's on (`now`) as the menus change.
fn beside(x: f64, of: f64, w: f64, screen: f64, now: Option<bool>) -> (f64, bool) {
    let (right, left) = (x + of - OVER, x - w + OVER);
    let fits = right + w + 6.0 <= screen;
    let to_left = now.unwrap_or(!fits && (left >= 6.0 || x > screen - x - of));
    (if to_left { left } else { right }.clamp(6.0, (screen - w - 6.0).max(6.0)), to_left)
}

/// Whether the pointer, last at `from`, is at `to` on its way to the near edge of a submenu: an
/// upright line at `x` from `top` to `bottom`. Other rows it crosses don't take the submenu away.
fn on_its_way(from: (f64, f64), to: (f64, f64), x: f64, top: f64, bottom: f64) -> bool {
    let way = (to.0 - from.0) / (x - from.0);
    if !(way > 0.0 && way <= 1.0) {
        return false;
    }
    let slack = 4.0;
    (from.1 + way * (top - from.1) - slack..=from.1 + way * (bottom - from.1) + slack).contains(&to.1)
}

fn measure(app: &App, paint: &Paint, rows: &[Row]) -> f64 {
    let mut width: f64 = 200.0;
    for r in rows {
        if let Row::Item { glyph, label, hint, sub, .. } = r {
            let lw = draw::width(paint, &app.cfg, label, 14.5, Face::Text(520)) + if glyph.is_empty() { 0.0 } else { 28.0 };
            let hw = if sub.is_some() { 24.0 } else if hint.is_empty() { 0.0 } else { 28.0 + draw::width(paint, &app.cfg, hint, 13.0, Face::Text(450)) };
            width = width.max(lw + hw + 40.0);
        }
    }
    width.min(420.0).ceil()
}

fn screen(monitor: Option<&gdk::Monitor>) -> (f64, f64) {
    monitor.map_or((1920.0, 1080.0), |m| (m.geometry().width() as f64, m.geometry().height() as f64))
}

impl Menu {
    fn top(&self) -> f64 {
        PAD + if self.title.is_empty() { 0.0 } else { 26.0 }
    }

    fn height(&self) -> f64 {
        self.top() + self.rows.iter().map(Row::height).sum::<f64>() + PAD
    }

    fn shown(&self) -> f64 {
        self.height().min(self.limit)
    }

    fn top_of(&self, i: usize) -> f64 {
        self.top() + self.rows.iter().take(i).map(Row::height).sum::<f64>()
    }

    /// Sizes and places it for the rows it has. `before` is where the menu it's beside is, and how
    /// wide that is.
    fn lay(&mut self, before: Option<(f64, f64)>) {
        let (screen_w, screen_h) = screen(self.monitor.as_ref());
        // A row that gets shorter, a count for one, doesn't pull the menu in.
        self.width = self.width.max(measure(&self.app, &self.paint, &self.rows));
        self.at = match &mut self.place {
            Place::Point { x, y, up } => {
                self.limit = if *up { *y - EDGE } else { (screen_h - *y - EDGE).max(160.0) };
                (x.clamp(6.0, (screen_w - self.width - 6.0).max(6.0)), *y)
            }
            Place::Beside { y, left } => {
                self.limit = screen_h - 2.0 * EDGE;
                let (x, of) = before.unwrap_or_default();
                (beside(x, of, self.width, screen_w, Some(*left)).0, *y)
            }
        };
        let h = self.shown();
        self.at.1 = match self.place {
            Place::Point { y, up: true, .. } => (y - h).max(EDGE),
            Place::Point { y, .. } => y,
            Place::Beside { y, .. } => y.min(screen_h - EDGE - h).max(EDGE),
        };
        self.scroll = self.scroll.min((self.height() - self.limit).max(0.0));
        self.window.set_margin(Edge::Left, self.at.0 as i32);
        self.window.set_margin(Edge::Top, self.at.1 as i32);
        self.paint.set_size_request(self.width as i32, h as i32);
        self.window.set_default_size(self.width as i32, h as i32);
        self.paint.queue_draw();
    }

    fn reveal(&mut self, i: usize) {
        let top = self.top_of(i);
        let view = self.shown();
        if top - self.scroll < PAD {
            self.scroll = (top - PAD).max(0.0);
        } else if top + ROW - self.scroll > view - PAD {
            self.scroll = (top + ROW - view + PAD).min((self.height() - self.limit).max(0.0));
        }
    }

    /// Highlights the row `at`.
    fn aim(&mut self, at: Option<usize>) {
        self.hover = at;
        self.feel.hover_row(at.map(|i| key_of(&self.rows, i)), glib::monotonic_time());
    }

    fn row_at(&self, y: f64) -> Option<usize> {
        let y = y + self.scroll;
        let mut top = self.top();
        for (i, r) in self.rows.iter().enumerate() {
            let h = r.height();
            if y >= top && y < top + h {
                return matches!(r, Row::Item { enabled: true, .. }).then_some(i);
            }
            top += h;
        }
        None
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        let pal = self.app.palette_at(now);
        let cfg = &self.app.cfg;
        let (w, h) = (self.width, self.shown());
        s.push_opacity(fade);
        draw::fill(s, &draw::round(0.0, 0.0, w, h, 14.0), pal.body.alpha(1.0));
        let edge = gdk::RGBA::new(1.0, 1.0, 1.0, 0.07);
        s.append_border(&draw::round(0.0, 0.0, w, h, 14.0), &[1.0; 4], &[edge, edge, edge, edge]);
        s.push_rounded_clip(&draw::round(0.0, 0.0, w, h, 14.0));
        s.save();
        s.translate(&gtk::graphene::Point::new(0.0, -self.scroll as f32));
        if !self.title.is_empty() {
            draw::text(s, &self.paint, cfg, &self.title, 12.5, Face::Text(600), pal.ink_meta, 14.0, PAD + 13.0, w - 28.0, pango::Alignment::Left);
        }
        let mut y = self.top();
        for (i, r) in self.rows.iter().enumerate() {
            match r {
                Row::Sep => {
                    draw::fill(s, &draw::round(12.0, y + SEP / 2.0, w - 24.0, 1.0, 0.0), pal.ink_main.alpha(0.08));
                }
                Row::Item { glyph, label, hint, danger, enabled, sub, .. } => {
                    let key = key_of(&self.rows, i);
                    let lit = if *enabled { self.feel.glow(key, now) } else { 0.0 };
                    if lit > 0.01 {
                        let tint = if *danger { pal.risk.alpha(0.85) } else { pal.accent };
                        feel::scaled(s, self.feel.scale(key, feel::ROW, now), w / 2.0, y + ROW / 2.0, || draw::fill(s, &draw::round(5.0, y + 1.0, w - 10.0, ROW - 2.0, 9.0), feel::faint(tint, lit)));
                    }
                    let rest = if !enabled {
                        pal.ink_faint
                    } else if *danger {
                        pal.risk
                    } else {
                        pal.ink_main
                    };
                    let ink = pal.on_accent.mix(rest, lit);
                    let text_x = if glyph.is_empty() { 14.0 } else {
                        let tint = if *danger || !enabled { ink } else { pal.on_accent.mix(pal.ink_sec, lit) };
                        draw::icon(s, &self.paint, cfg, glyph, 18.0, false, tint, 23.0, y + ROW / 2.0);
                        42.0
                    };
                    draw::text(s, &self.paint, cfg, label, 14.5, Face::Text(450), ink, text_x, y + ROW / 2.0, w - text_x - if sub.is_some() { 32.0 } else { 14.0 }, pango::Alignment::Left);
                    if sub.is_some() {
                        let tint = if *enabled { pal.on_accent.mix(pal.ink_meta, lit) } else { ink };
                        draw::icon(s, &self.paint, cfg, "chevron_right", 18.0, false, tint, w - 19.0, y + ROW / 2.0);
                    } else if !hint.is_empty() {
                        let hink = pal.on_accent.alpha(0.75).mix(pal.ink_meta, lit);
                        draw::text(s, &self.paint, cfg, hint, 13.0, Face::Text(450), hink, 14.0, y + ROW / 2.0, w - 28.0, pango::Alignment::Right);
                    }
                }
            }
            y += r.height();
        }
        s.restore();
        s.pop();
        s.pop();
    }
}

fn kick(m: &Shared) {
    let (paint, ticking) = {
        let m = m.borrow();
        (m.paint.clone(), m.ticking.clone())
    };
    let weak = Rc::downgrade(m);
    feel::run(&paint, &ticking, move |now| weak.upgrade().is_some_and(|m| m.try_borrow().map_or(true, |m| m.feel.busy(now))));
}

pub fn show(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64, title: &str, rows: Vec<Row>) {
    show_inner(app, monitor, x, y, title, rows, true, None);
}

/// A menu that `refresh` can change while it's open, by the number this gives.
pub fn show_live(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64, title: &str, rows: Vec<Row>, live: Live) -> Option<u64> {
    show_inner(app, monitor, x, y, title, rows, true, Some(live))
}

/// Desktop clicks near the top edge still need an outside-click scrim over the entire output.
pub fn show_desktop(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64, rows: Vec<Row>) {
    show_inner(app, monitor, x, y, "", rows, false, None);
}

#[allow(clippy::too_many_arguments)]
fn show_inner(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64, title: &str, rows: Vec<Row>, leave_bar: bool, live: Option<Live>) -> Option<u64> {
    close();
    crate::clipmenu::close();
    crate::datepop::close();
    let hook = NEXT.with(|n| n.borrow_mut().take());
    if rows.is_empty() {
        if let Some(h) = hook {
            h();
        }
        return None;
    }
    let scrim = crate::paint::scrim(monitor.as_ref(), close);
    // A menu from the menu bar leaves the bar uncovered, so moving to the next menu still works.
    if leave_bar && y < 80.0 {
        scrim.set_margin(Edge::Top, y.max(0.0) as i32);
    }
    SCRIM.with(|s| *s.borrow_mut() = Some(scrim));
    SESSION.set(SESSION.get() + 1);
    KEYS.set(0);
    let live = live.inspect(|l| (l.opened)(0));
    LIVE.with(|l| *l.borrow_mut() = live);
    let menu = raise(app, monitor, 0, (0, 0), title, Rc::new(rows), |m| {
        let up = goes_up(y, m.height(), screen(m.monitor.as_ref()).1);
        m.place = Place::Point { x, y, up };
        m.lay(None);
    });
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| if pressed_key(key) { glib::Propagation::Stop } else { glib::Propagation::Proceed });
    menu.borrow().window.add_controller(keys);
    HOOK.with(|h| *h.borrow_mut() = hook);
    menu.borrow().window.present();
    Some(SESSION.get())
}

/// Gives the open menu `rows` in place of its own, if it's still the one `show_live` gave
/// `session` for. What's lit, scrolled and open stays so, as far as it's still there.
pub fn refresh(session: u64, rows: Vec<Row>) -> bool {
    if SESSION.get() != session || !is_open() {
        return false;
    }
    // Some apps empty their menu before they fill it again.
    if rows.is_empty() {
        return true;
    }
    let (mut rows, mut depth, mut before) = (Rc::new(rows), 0, None);
    while let Some(m) = level(depth) {
        let next = level(depth + 1).map(|n| n.borrow().from.0);
        let slid = {
            let mut m = m.borrow_mut();
            let was = m.hover.map(|i| key_of(&m.rows, i));
            m.rows = rows.clone();
            m.moved_on = true;
            let top = m.at.1;
            m.lay(before);
            // The pointer stays where it is on the screen.
            let shift = top - m.at.1;
            if let Some((_, y)) = &mut m.pointer {
                *y += shift;
            }
            let under = m.pointer.map(|(_, y)| m.row_at(y));
            let at = next.map(|key| find(&rows, key)).or(under).unwrap_or_else(|| was.and_then(|key| find(&rows, key)));
            let keys: Vec<Key> = (0..rows.len()).map(|i| key_of(&rows, i)).collect();
            m.feel.retain(|key| keys.contains(&key));
            m.aim(at);
            before = Some((m.at.0, m.width));
            at.map(|i| keys[i]) != was
        };
        kick(&m);
        let Some(key) = next else {
            // The rows it was waiting for may be here.
            let (wanted, at) = { let m = m.borrow(); (m.wanted, m.hover) };
            if let (Some(key), Some(i)) = (wanted, at) && key == key_of(&rows, i) && sub_of(&rows, i).is_some_and(|(_, sub)| !sub.is_empty()) {
                halt(&m);
                spread(&m, i);
            } else if slid {
                // Another row came under the pointer, as if the pointer had gone to it.
                halt(&m);
                if at.is_some_and(|i| sub_of(&rows, i).is_some()) {
                    wait(&m, OPEN_MS, rest);
                }
            }
            break;
        };
        match find(&rows, key).and_then(|i| sub_of(&rows, i)) {
            Some((_, sub)) => rows = filled(sub),
            None => {
                close_from(depth + 1);
                break;
            }
        }
        depth += 1;
    }
    true
}

/// Opens the submenu of the row `i`, unless it's open already.
fn open_sub(m: &Shared, i: usize) {
    let (rows, depth) = { let m = m.borrow(); (m.rows.clone(), m.depth) };
    let key = key_of(&rows, i);
    let Some((id, sub)) = sub_of(&rows, i) else { return };
    if level(depth + 1).is_some_and(|c| c.borrow().from.0 == key) || m.borrow().wanted == Some(key) {
        return;
    }
    halt(m);
    close_from(depth + 1);
    LIVE.with(|l| if let Some(l) = l.borrow().as_ref() { (l.opened)(id) });
    if !sub.is_empty() || LIVE.with(|l| l.borrow().is_none()) {
        return spread(m, i);
    }
    // An app may fill it only now that it's asked for.
    wait(m, FILL_MS, move |m| {
        m.borrow_mut().wanted = None;
        let at = m.borrow().hover;
        if let Some(i) = at.filter(|i| key_of(&m.borrow().rows, *i) == key) {
            spread(m, i);
        }
    });
    m.borrow_mut().wanted = Some(key);
}

/// Puts the submenu of the row `i` on the screen.
fn spread(m: &Shared, i: usize) {
    let (app, monitor, depth, key, sub, x, of, y, at) = {
        let m = m.borrow();
        let Some(sub) = sub_of(&m.rows, i) else { return };
        // Its first row level with the one it's from.
        let y = m.at.1 + m.top_of(i) - m.scroll - PAD;
        (m.app.clone(), m.monitor.clone(), m.depth, key_of(&m.rows, i), sub, m.at.0, m.width, y, m.pointer)
    };
    let child = raise(&app, monitor, depth + 1, (key, sub.0), "", filled(sub.1), |c| {
        c.width = measure(&c.app, &c.paint, &c.rows);
        let left = beside(x, of, c.width, screen(c.monitor.as_ref()).0, None).1;
        c.place = Place::Beside { y, left };
        c.lay(Some((x, of)));
    });
    if let Some(at) = at {
        m.borrow_mut().left_at = at;
    }
    child.borrow().window.present();
}

/// The pointer moved over `m`, or its rows moved under the pointer.
fn moved(m: &Shared, x: f64, y: f64) {
    let (depth, from) = { let m = m.borrow(); (m.depth, m.from.0) };
    KEYS.set(depth);
    // The row it came from stays lit, whatever the pointer crossed on the way here.
    if let Some(before) = depth.checked_sub(1).and_then(level) {
        halt(&before);
        let at = find(&before.borrow().rows, from);
        if before.borrow().hover != at {
            before.borrow_mut().aim(at);
            kick(&before);
        }
    }
    let (at, was) = {
        let mut m = m.borrow_mut();
        m.pointer = Some((x, y));
        (m.row_at(y), m.hover)
    };
    m.borrow().paint.set_cursor_from_name(at.map(|_| "pointer"));
    if let Some(child) = level(depth + 1) {
        let (key, near, top, bottom) = {
            let (m, c) = (m.borrow(), child.borrow());
            let near = c.at.0 - m.at.0 + if matches!(c.place, Place::Beside { left: true, .. }) { c.width } else { 0.0 };
            (c.from.0, near, c.at.1 - m.at.1, c.at.1 - m.at.1 + c.shown())
        };
        // A line or a row that's off doesn't close it: they're only on the way to somewhere.
        let Some(i) = at else { return halt(m) };
        if key_of(&m.borrow().rows, i) == key {
            m.borrow_mut().left_at = (x, y);
            halt(m);
        } else if on_its_way(m.borrow().left_at, (x, y), near, top, bottom) {
            return wait(m, WAY_MS, rest);
        } else {
            return rest(m);
        }
    }
    if at != was {
        m.borrow_mut().aim(at);
        kick(m);
        halt(m);
        if at.is_some_and(|i| sub_of(&m.borrow().rows, i).is_some()) {
            wait(m, OPEN_MS, rest);
        }
    }
}

/// The pointer has come to rest on a row: that one's submenu is the one to show, if it has any.
fn rest(m: &Shared) {
    let (at, depth, was) = { let m = m.borrow(); (m.pointer.and_then(|(_, y)| m.row_at(y)), m.depth, m.hover) };
    let Some(i) = at else { return };
    if at != was {
        m.borrow_mut().aim(at);
        kick(m);
        close_from(depth + 1);
        halt(m);
        if sub_of(&m.borrow().rows, i).is_some() {
            wait(m, OPEN_MS, rest);
        }
        return;
    }
    open_sub(m, i);
}

fn left(m: &Shared) {
    halt(m);
    let open = level(m.borrow().depth + 1).map(|c| c.borrow().from.0);
    {
        let mut m = m.borrow_mut();
        m.pointer = None;
        let at = open.and_then(|key| find(&m.rows, key));
        m.aim(at);
    }
    kick(m);
}

fn run(m: &Shared, i: usize) {
    if sub_of(&m.borrow().rows, i).is_some() {
        return open_sub(m, i);
    }
    let act = match m.borrow().rows.get(i) {
        Some(Row::Item { act, enabled: true, .. }) => Some(act.clone()),
        _ => None,
    };
    close();
    if let Some(act) = act {
        glib::idle_add_local_once(move || act());
    }
}

/// Lights the next row that can be picked, `down` or up from the lit one.
fn step(m: &Shared, down: bool) {
    close_from(m.borrow().depth + 1);
    halt(m);
    {
        let mut m = m.borrow_mut();
        m.pointer = None;
        let picks: Vec<usize> = m.rows.iter().enumerate().filter(|(_, r)| matches!(r, Row::Item { enabled: true, .. })).map(|(i, _)| i).collect();
        if picks.is_empty() {
            return;
        }
        let at = m.hover.and_then(|h| picks.iter().position(|p| *p == h));
        let next = match (at, down) {
            (None, true) => 0,
            (None, false) => picks.len() - 1,
            (Some(a), true) => (a + 1) % picks.len(),
            (Some(a), false) => (a + picks.len() - 1) % picks.len(),
        };
        m.aim(Some(picks[next]));
        m.reveal(picks[next]);
    }
    kick(m);
}

fn pressed_key(key: gdk::Key) -> bool {
    let depth = KEYS.get();
    let Some(m) = level(depth) else { return false };
    let at = m.borrow().hover;
    let opens = at.filter(|i| sub_of(&m.borrow().rows, *i).is_some());
    match (key, opens) {
        (gdk::Key::Escape | gdk::Key::Left, _) if depth > 0 => close_from(depth),
        (gdk::Key::Escape, _) => close(),
        (gdk::Key::Down | gdk::Key::Up, _) => step(&m, key == gdk::Key::Down),
        (gdk::Key::Right | gdk::Key::Return | gdk::Key::KP_Enter, Some(i)) => {
            open_sub(&m, i);
            if let Some(child) = level(depth + 1) {
                KEYS.set(depth + 1);
                step(&child, true);
            }
        }
        (gdk::Key::Return | gdk::Key::KP_Enter, None) => if let Some(i) = at { run(&m, i) },
        (gdk::Key::Left | gdk::Key::Right, _) => {}
        _ => return false,
    }
    true
}

/// A menu with its window, the last one open now; `lay` sets where it goes.
#[allow(clippy::too_many_arguments)]
fn raise(app: &Rc<App>, monitor: Option<gdk::Monitor>, depth: usize, from: (Key, i32), title: &str, rows: Rc<Vec<Row>>, lay: impl FnOnce(&mut Menu)) -> Shared {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("digit-menu"));
    window.set_exclusive_zone(-1);
    // The keyboard stays with the menu while it is open, so focus-follows-mouse can't move
    // focus to a window under the pointer on the way to the menu; a click beside it closes it.
    // Its submenus leave the keyboard there.
    window.set_keyboard_mode(if depth == 0 { KeyboardMode::Exclusive } else { KeyboardMode::None });
    window.set_monitor(monitor.as_ref());
    window.add_css_class("digit");
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Left, true);
    let paint = Paint::new(1, 1);
    let mut fade = Tween::still(0.0);
    fade.go(1.0, glib::monotonic_time(), 140, motion::STANDARD);
    let menu = Rc::new(RefCell::new(Menu {
        app: app.clone(), window: window.clone(), monitor, paint: paint.clone(), depth, from, title: title.to_string(), rows,
        hover: None, feel: Feel::default(), ticking: Rc::default(), place: Place::Beside { y: 0.0, left: false }, at: (0.0, 0.0), width: 0.0, fade, limit: f64::MAX, scroll: 0.0,
        pointer: None, left_at: (0.0, 0.0), wait: None, wanted: None, moved_on: false, pressed: None,
    }));
    lay(&mut menu.borrow_mut());
    window.set_child(Some(&paint));
    let weak = Rc::downgrade(&menu);
    paint.on_draw(move |s| {
        if let Some(m) = weak.upgrade() {
            if let Ok(m) = m.try_borrow() {
                m.draw(s);
            }
        }
    });
    let motion = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(&menu);
    motion.connect_motion(move |_, x, y| if let Some(m) = weak.upgrade() { moved(&m, x, y) });
    let weak = Rc::downgrade(&menu);
    motion.connect_leave(move |_| if let Some(m) = weak.upgrade() { left(&m) });
    paint.add_controller(motion);
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let weak = Rc::downgrade(&menu);
    wheel.connect_scroll(move |_, _, dy| {
        let Some(m) = weak.upgrade() else { return glib::Propagation::Proceed };
        let max = { let m = m.borrow(); (m.height() - m.limit).max(0.0) };
        if max > 0.0 {
            close_from(depth + 1);
            halt(&m);
            let mut m = m.borrow_mut();
            m.scroll = (m.scroll + dy * 36.0).clamp(0.0, max);
            m.aim(None);
        }
        kick(&m);
        glib::Propagation::Stop
    });
    paint.add_controller(wheel);
    let click = gtk::GestureClick::new();
    let weak = Rc::downgrade(&menu);
    click.connect_pressed(move |_, _, _, y| {
        let Some(m) = weak.upgrade() else { return };
        {
            let mut m = m.borrow_mut();
            m.pressed = m.row_at(y).map(|i| key_of(&m.rows, i));
            m.moved_on = false;
            if let Some(key) = m.pressed {
                m.feel.press(key, glib::monotonic_time());
            }
        }
        kick(&m);
    });
    let weak = Rc::downgrade(&menu);
    click.connect_end(move |_, _| {
        let Some(m) = weak.upgrade() else { return };
        m.borrow().feel.release(glib::monotonic_time());
        kick(&m);
    });
    let weak = Rc::downgrade(&menu);
    click.connect_released(move |_, _, _, y| {
        let Some(m) = weak.upgrade() else { return };
        let at = {
            let m = m.borrow();
            // Not a row that slid under the pointer while the button was down.
            m.row_at(y).filter(|i| !m.moved_on || m.pressed == Some(key_of(&m.rows, *i)))
        };
        if let Some(i) = at {
            run(&m, i);
        }
    });
    paint.add_controller(click);
    OPEN.with(|o| o.borrow_mut().push(menu.clone()));
    let weak = Rc::downgrade(&menu);
    paint.add_tick_callback(move |p, clock| {
        p.queue_draw();
        let busy = weak.upgrade().and_then(|m| m.try_borrow().ok().map(|m| !m.fade.settled(clock.frame_time()))).unwrap_or(false);
        if busy { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
    });
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_submenu_opens_to_the_right_and_to_the_left_where_it_would_run_off() {
        assert_eq!(beside(100.0, 200.0, 220.0, 1920.0, None), (296.0, false));
        assert_eq!(beside(1600.0, 200.0, 220.0, 1920.0, None), (1384.0, true));
        // It stays on its side when it grows, as long as it's on the screen.
        assert_eq!(beside(1400.0, 200.0, 420.0, 1920.0, Some(false)), (1494.0, false));
        assert_eq!(beside(100.0, 200.0, 420.0, 1920.0, Some(true)), (6.0, true));
        // With room on neither side, the wider one.
        assert!(!beside(50.0, 300.0, 400.0, 700.0, None).1);
        assert!(beside(350.0, 300.0, 400.0, 700.0, None).1);
    }

    #[test]
    fn the_pointer_may_cross_other_rows_on_its_way_to_a_submenu() {
        let from = (100.0, 50.0);
        let to_right = |to| on_its_way(from, to, 196.0, 40.0, 240.0);
        assert!(to_right((120.0, 70.0)) && to_right((190.0, 230.0)) && to_right((101.0, 53.0)));
        // Straight down, back, or far under it: another row is what it wants.
        assert!(!to_right((100.0, 80.0)) && !to_right((90.0, 60.0)) && !to_right((110.0, 120.0)));
        let to_left = |to| on_its_way(from, to, 4.0, 40.0, 240.0);
        assert!(to_left((80.0, 70.0)) && !to_left((120.0, 70.0)));
    }

    #[test]
    fn a_menu_near_the_bottom_goes_up_only_when_there_is_more_room() {
        assert!(!goes_up(100.0, 400.0, 1080.0));
        assert!(goes_up(1000.0, 400.0, 1080.0));
        assert!(!goes_up(300.0, 2000.0, 1080.0));
    }

    #[test]
    fn rows_are_known_by_their_id_and_otherwise_by_their_place() {
        let rows = [Row::item("a", || {}), Row::item("b", || {}).id(7), Row::Sep, Row::sub("c", Vec::new()).id(9), Row::sub("d", Vec::new()).id(-3).off(true)];
        let later = [Row::item("new", || {}).id(4), Row::item("a", || {}), Row::item("b", || {}).id(7)];
        assert_eq!(find(&later, key_of(&rows, 1)), Some(2));
        assert_eq!(find(&later, key_of(&rows, 0)), None);
        assert_eq!((0..rows.len()).map(|i| find(&rows, key_of(&rows, i))).collect::<Vec<_>>(), (0..rows.len()).map(Some).collect::<Vec<_>>());
        assert!(sub_of(&rows, 3).is_some() && sub_of(&rows, 4).is_none() && sub_of(&rows, 1).is_none());
    }
}
