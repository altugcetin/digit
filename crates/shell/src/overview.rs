//! Workspaces with their windows live, in one of the styles of `frame`: the one in front shrinks to
//! a card with its windows side by side and the others beside it, or to one in a grid of all of
//! them, or a ribbon with all of them comes down over the desktop. Hyprland only, as the panel's
//! other styles (see `spaces`).

mod frame;

use crate::app::App;
use crate::compositor;
use crate::draw::{self, Face};
use crate::feel::Feel;
use crate::paint::Paint;
use crate::panel_corner::Rect;
use crate::spaces::{self, Target};
use crate::winshot::{Live, Picture, Want};
use frame::{CAPTION, Frame, between, mix, spread, toward};
pub use frame::Style;
use gtk::{cairo, gdk, gio, glib, graphene, gsk, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::corners::{Corner, Panel};
use kit::motion::{self, Tween};
use kit::palette::Palette;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

const MOST: usize = 10;
const ICON: f64 = 40.0;
const CLOSE: f64 = 28.0;
const TITLE: f64 = 30.0;
/// The small pictures, which the strip is made of; the grid's are as large as its cards.
const SMALL: usize = 320;
/// How small a picture is drawn from its large one.
const LARGE: f64 = 0.2;
/// How often the windows in the middle are pictured, those that peek in beside them, and the
/// others and the strip; none again while something moves, which takes every frame there is.
const MIDDLE: Duration = Duration::from_millis(33);
const BESIDE: Duration = Duration::from_millis(125);
const ELSEWHERE: Duration = Duration::from_millis(1000);
const NOT_NOW: Duration = Duration::from_secs(3600);
/// How often windows that are only seen small are looked at, and while something changes in them.
const GLANCE: Duration = Duration::from_millis(200);
const CHANGING: Duration = Duration::from_millis(50);
/// How long opening waits for the pictures of what's on the screen.
const WAIT: Duration = Duration::from_millis(70);
/// How often the windows are read while it's open.
const AGAIN: Duration = Duration::from_millis(700);
const OPEN_MS: i64 = 400;
const RIBBON_MS: i64 = 360;
/// The compositor goes to another workspace under this in less.
const CLOSE_MS: i64 = 340;
const SLIDE_MS: i64 = crate::appgrid::PAGE_MS;
/// How many frames are drawn unseen before it sets off: the first ones take long, with pictures to
/// load and shaders to make.
const WARM: u8 = 2;
/// How strongly those are drawn. GTK leaves out what's at 0.
const UNSEEN: f64 = 0.006;
/// How much of the way in this fades over the desktop, whose widgets it doesn't draw.
const VEIL: f64 = 0.12;

/// One thing drawn as strong as `a`.
fn faded(s: &gtk::Snapshot, a: f64, draw: impl FnOnce()) {
    if a < 1.0 {
        s.push_opacity(a);
    }
    draw();
    if a < 1.0 {
        s.pop();
    }
}

fn gsk_rect(r: Rect) -> graphene::Rect {
    graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
}

/// Whether a window drawn at `r` has room for the button that closes it.
fn closes(r: Rect) -> bool {
    r.w > 110.0 && r.h > 70.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Window(u64),
    Close(u64),
    Card(usize),
    Mini(usize),
}

struct Shot {
    id: u64,
    app_id: String,
    title: String,
    stable: String,
    name: String,
    private: bool,
    /// On the screen, from its corner.
    rect: Rect,
    /// Where it is among the others, on a card as large as the screen, and where it comes from.
    slot: Rect,
    was: Rect,
    icon: Option<gdk::Paintable>,
    picture: Option<gdk::Texture>,
    small: Option<gdk::Texture>,
}

struct Card {
    target: Target,
    idx: u64,
    active: bool,
    windows: Vec<Shot>,
}

struct Drag {
    window: u64,
    from: (f64, f64),
    at: (f64, f64),
    grown: Tween,
}

struct State {
    app: Rc<App>,
    style: Style,
    window: gtk::Window,
    paint: Paint,
    output: String,
    /// The screen, in the compositor's coordinates.
    screen: Rect,
    frame: Frame,
    rounding: f64,
    wallpaper: Option<(gdk::Texture, graphene::Rect)>,
    blurred: Option<gdk::Texture>,
    cards: Vec<Card>,
    live: Option<Live>,
    /// Pictures that came while something moved: loading them would hold it up.
    later: HashMap<u64, Picture>,
    hot: Option<Spot>,
    press: Option<Spot>,
    drag: Option<Drag>,
    feel: Feel<Spot>,
    open: bool,
    /// It hasn't set off yet: first it waits for pictures, then, `ready`, it's drawn unseen.
    waiting: bool,
    ready: bool,
    warmed: u8,
    /// The windows are being read, and there is something new to read.
    reading: bool,
    stale: bool,
    /// How far it's open.
    t: Tween,
    /// The card in the middle.
    at: Tween,
    /// Two fingers hold it between cards.
    held: bool,
    /// How far the windows are on their way from `was` to `slot`.
    settle: Tween,
    turned: i64,
    /// Nothing moves, and the windows are pictured as often as they're to be.
    lively: bool,
    scroll: f64,
    /// The notch and the dock are over it.
    lifted: bool,
    ticking: bool,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static ONE: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

fn opened() -> Option<Shared> {
    ONE.with(|one| one.borrow().as_ref().filter(|st| st.try_borrow().is_ok_and(|s| s.open)).cloned())
}

/// Opens it, and closes it again onto the workspace in the middle.
pub fn toggle(app: &Rc<App>, style: Style, output: Option<String>) {
    match opened() {
        Some(st) => {
            let at = st.borrow().middle();
            go(&st, at);
        }
        None => show(app, style, output),
    }
}

/// Workspaces or windows changed.
pub fn changed() {
    if let Some(st) = opened() {
        refresh(&st);
    }
}

/// Reads again without holding up a frame. Asked for while it reads, it does so once more.
fn refresh(st: &Shared) {
    {
        let mut s = st.borrow_mut();
        s.stale = true;
        if std::mem::replace(&mut s.reading, true) {
            return;
        }
    }
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        while weak.upgrade().is_some_and(|st| std::mem::take(&mut st.borrow_mut().stale)) {
            let windows = gio::spawn_blocking(kit::wm::windows).await;
            let Some(st) = weak.upgrade().filter(|st| st.borrow().open) else { break };
            if let Ok(windows) = windows {
                load(&st, windows, true);
                kick(&st);
            }
        }
        if let Some(st) = weak.upgrade() {
            st.borrow_mut().reading = false;
        }
    });
}

fn show(app: &Rc<App>, style: Style, output: Option<String>) {
    let Some(monitor) = crate::screens::for_output(output.as_deref()) else { return };
    // One that is still closing makes room.
    if let Some(old) = ONE.with(|one| one.borrow_mut().take()) {
        end(&old);
    }
    let output = kit::screens::name(&monitor);
    let geo = monitor.geometry();
    let screen = Rect { x: geo.x().into(), y: geo.y().into(), w: geo.width().into(), h: geo.height().into() };
    let window = gtk::Window::new();
    window.init_layer_shell();
    // Over fullscreen apps too. The notch and the dock rise over it once it's there.
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("digit-overview"));
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(e, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_monitor(Some(&monitor));
    window.add_css_class("digit");
    let paint = Paint::new(1, 1);
    paint.set_hexpand(true);
    paint.set_vexpand(true);
    window.set_child(Some(&paint));
    let st = Rc::new(RefCell::new(State::new(app, style, window.clone(), paint, output.clone(), screen)));
    wire(&st);
    ONE.with(|one| *one.borrow_mut() = Some(st.clone()));
    load(&st, kit::wm::windows(), false);
    if style != Style::Ribbon {
        crate::dock::sink();
    }
    window.present();
    keep_corners(&st);
    // Windows that move or change size don't say so.
    let weak = Rc::downgrade(&st);
    glib::timeout_add_local(AGAIN, move || {
        let Some(st) = weak.upgrade().filter(|st| st.borrow().open) else { return glib::ControlFlow::Break };
        if !st.borrow().waiting {
            refresh(&st);
        }
        glib::ControlFlow::Continue
    });
    let weak = Rc::downgrade(&st);
    glib::timeout_add_local_once(WAIT, move || {
        if let Some(st) = weak.upgrade() {
            begin(&st, true);
        }
    });
    begin(&st, false);
}

/// The corners of the screen stay within reach: what opens this closes it again there.
fn keep_corners(st: &Shared) {
    let s = st.borrow();
    let Some(surface) = s.window.surface() else { return };
    let (w, h) = (s.screen.w as i32, s.screen.h as i32);
    let region = cairo::Region::create_rectangle(&cairo::RectangleInt::new(0, 0, w, h));
    for (corner, panel) in Corner::ALL.into_iter().zip(s.app.prefs.borrow().corners_on(&s.output)) {
        if panel != Panel::None {
            let (x, y) = (if corner.is_left() { 0 } else { w - 2 }, if corner.is_top() { 0 } else { h - 2 });
            let _ = region.subtract_rectangle(&cairo::RectangleInt::new(x, y, 2, 2));
        }
    }
    surface.set_input_region(Some(&region));
}

/// The notch rises over it, and the dock too where it covers the whole screen.
fn lift(app: &App, style: Style, output: &str, on: bool) {
    for n in app.notches.borrow().iter().filter(|n| n.output() == output) {
        n.lift(on);
    }
    if style != Style::Ribbon {
        crate::dock::lift(on);
    }
}

/// Sets off once what's on the screen is pictured, or `anyway`.
fn begin(st: &Shared, anyway: bool) {
    {
        let mut s = st.borrow_mut();
        // What lies under a fullscreen window isn't pictured.
        let seen = s.cards.iter().filter(|c| c.active).all(|c| {
            let full = c.windows.iter().any(|w| s.fills(w));
            c.windows.iter().all(|w| w.private || w.picture.is_some() || full && !s.fills(w))
        });
        if !s.open || !s.waiting || !(anyway || seen) {
            return;
        }
        s.ready = true;
    }
    kick(st);
}

/// Takes in the workspaces and `windows`. With `keep` a workspace that went away stays, empty, as
/// in the panel.
fn load(st: &Shared, mut windows: Vec<kit::wm::Win>, keep: bool) {
    let mut s = st.borrow_mut();
    let s = &mut *s;
    let app = s.app.clone();
    let now = glib::monotonic_time();
    let scale = s.window.scale_factor().max(1);
    let mut plans = spaces::card_list(&app.spaces.borrow(), &s.output, false, app.prefs.borrow().spaces_always, MOST);
    if keep && !s.cards.is_empty() {
        let old: Vec<(Target, u64)> = s.cards.iter().map(|c| (c.target, c.idx)).collect();
        let elsewhere: Vec<u64> = app.spaces.borrow().iter().filter(|sp| sp.output != s.output).map(|sp| sp.idx).collect();
        plans = spaces::steady(&old, plans, MOST, &elsewhere);
        plans.sort_by_key(|p| p.idx);
    }
    let (middle, was_active) = (s.cards.get(s.middle()).map(|c| c.idx), s.cards.iter().find(|c| c.active).map(|c| c.idx));
    // Drawn bottom first: tiled, then fullscreen, then floating, the last used of each on top.
    windows.sort_by_key(|w| (w.floating, w.fullscreen, w.stamp));
    let moved = s.settle.value(now);
    let mut old: HashMap<u64, Shot> = s.cards.drain(..).flat_map(|c| c.windows).map(|w| (w.id, w)).collect();
    let (sw, sh) = (s.screen.w, s.screen.h);
    let mut resettle = false;
    for plan in plans {
        let mine: Vec<&kit::wm::Win> = windows.iter().filter(|w| plan.target == Target::Id(w.space)).collect();
        let rects: Vec<Rect> = mine
            .iter()
            .map(|w| {
                let (x, y, ww, wh) = w.rect.unwrap_or((s.screen.x, s.screen.y, sw, sh));
                Rect { x: x - s.screen.x, y: y - s.screen.y, w: ww, h: wh }
            })
            .collect();
        // Side by side only where there's one large card: elsewhere they are as on the screen.
        let slots = if s.style == Style::Spread { spread(&rects, sw, sh) } else { rects.clone() };
        let shots = mine.into_iter().zip(rects).zip(slots).map(|((w, rect), slot)| match old.remove(&w.id) {
            Some(mut shot) => {
                // From where it is now.
                shot.was = between(shot.was, shot.slot, moved);
                resettle |= shot.was != slot;
                shot.title = w.title.clone();
                shot.private = w.private;
                if w.private {
                    // This may be seen where the window itself isn't to be.
                    (shot.picture, shot.small) = (None, None);
                }
                (shot.rect, shot.slot) = (rect, slot);
                shot
            }
            None => Shot { id: w.id, app_id: w.app_id.clone(), title: w.title.clone(), stable: w.stable.clone(), name: app.apps.display_name(&w.app_id), private: w.private, rect, slot, was: slot, icon: draw::app_icon(&app.apps, &w.app_id, ICON as i32, scale), picture: None, small: None },
        });
        s.cards.push(Card { target: plan.target, idx: plan.idx, active: plan.active, windows: shots.collect() });
    }
    if resettle {
        s.settle = Tween::still(0.0);
        s.settle.go(1.0, now, 300, motion::EMPHASIZED_DECEL);
    }
    let top = app.header();
    let [left, right, bottom] = crate::dock::cover(&s.output, (sw, sh));
    s.frame = Frame::new(s.style, sw, sh, if s.style == Style::Ribbon { [0.0, top, 0.0, 0.0] } else { [left, top, right, bottom] }, s.cards.len());
    let last = s.cards.len().saturating_sub(1) as f64;
    if !keep {
        s.at = Tween::still(s.cards.iter().position(|c| c.active).unwrap_or(0) as f64);
    } else {
        // One that came before the card in the middle moves it along.
        let place = |idx: Option<u64>| s.cards.iter().position(|c| Some(c.idx) == idx).map(|i| i as f64);
        let (middle, active) = (place(middle), s.cards.iter().find(|c| c.active).map(|c| c.idx));
        if let Some(i) = middle {
            s.at.shift(i - s.at.target().round());
        }
        // The compositor went to another workspace, by its own keys say: this goes along.
        if let Some(i) = place(active).filter(|_| active != was_active) {
            s.at.go(i, now, SLIDE_MS, motion::GENTLE);
        } else if s.at.target() > last {
            s.at.go(last, now, SLIDE_MS, motion::GENTLE);
        }
    }
    if let Some(id) = s.hot.and_then(Spot::window).filter(|id| s.shot(*id).is_none()) {
        s.hot = s.hot.filter(|h| h.window() != Some(id));
    }
    if s.drag.as_ref().is_some_and(|d| s.shot(d.window).is_none()) {
        s.drag = None;
    }
    let wants = s.wants();
    match &s.live {
        Some(live) => live.ask(wants),
        None if crate::winshot::able() => {
            let small = if s.style == Style::Spread { SMALL } else { SMALL.max((s.frame.card.w * scale as f64).ceil() as usize) };
            let live = Live::new(wants, small);
            listen(st, &live);
            s.live = Some(live);
        }
        None => {}
    }
}

fn listen(st: &Shared, live: &Live) {
    let pictures = live.pictures.clone();
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        while let Ok(p) = pictures.recv().await {
            let Some(st) = weak.upgrade() else { return };
            let first = {
                let mut s = st.borrow_mut();
                if s.shot(p.id).is_none_or(|w| w.private) {
                    continue;
                }
                let first = !p.small && s.shot(p.id).is_some_and(|w| w.picture.is_none());
                // Loading one from memory can hold up a frame: only the first ones may.
                if p.quick() || first && s.waiting {
                    s.take(p);
                } else {
                    s.later.insert(p.id, p);
                }
                first
            };
            if first {
                begin(&st, false);
            }
            kick(&st);
        }
    });
}

impl Spot {
    fn window(self) -> Option<u64> {
        match self {
            Spot::Window(id) | Spot::Close(id) => Some(id),
            _ => None,
        }
    }
}

fn wire(st: &Shared) {
    let (window, paint) = {
        let s = st.borrow();
        (s.window.clone(), s.paint.clone())
    };
    let weak = Rc::downgrade(st);
    paint.on_draw(move |s| {
        if let Some(st) = weak.upgrade()
            && let Ok(st) = st.try_borrow()
        {
            st.draw(s);
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(st);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(st) = weak.upgrade().filter(|st| st.borrow().open) else { return glib::Propagation::Proceed };
        press_key(&st, key, mods)
    });
    window.add_controller(keys);
    let pointer = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(st);
    pointer.connect_motion(move |_, x, y| {
        let Some(st) = weak.upgrade() else { return };
        {
            let Ok(mut s) = st.try_borrow_mut() else { return };
            // It moves under a still pointer while it opens.
            if s.drag.is_some() || !s.open || !s.t.settled(glib::monotonic_time()) {
                return;
            }
            let at = s.spot(x, y);
            if s.hot == at {
                return;
            }
            s.point(at);
            s.paint.set_cursor_from_name(at.map(|_| "pointer"));
        }
        kick(&st);
    });
    paint.add_controller(pointer);
    let drag = gtk::GestureDrag::new();
    let weak = Rc::downgrade(st);
    drag.connect_drag_begin(move |_, x, y| {
        let Some(st) = weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        s.press = s.spot(x, y);
        if let Some(p) = s.press {
            s.feel.press(p, glib::monotonic_time());
        }
        drop(s);
        kick(&st);
    });
    let weak = Rc::downgrade(st);
    drag.connect_drag_update(move |g, dx, dy| {
        let (Some(st), Some((x, y))) = (weak.upgrade(), g.start_point()) else { return };
        {
            let mut s = st.borrow_mut();
            let at = (x + dx, y + dy);
            if let Some(d) = s.drag.as_mut() {
                d.at = at;
            } else {
                let Some(Spot::Window(window)) = s.press.filter(|_| s.open && dx.hypot(dy) >= 8.0) else { return };
                let mut grown = Tween::still(0.0);
                grown.go(1.0, glib::monotonic_time(), 200, motion::EMPHASIZED_DECEL);
                s.drag = Some(Drag { window, from: (x, y), at, grown });
                s.point(None);
                s.paint.set_cursor_from_name(Some("grabbing"));
            }
        }
        kick(&st);
    });
    let weak = Rc::downgrade(st);
    drag.connect_drag_end(move |g, dx, dy| {
        let (Some(st), Some((x, y))) = (weak.upgrade(), g.start_point()) else { return };
        let (press, dragged, open) = {
            let mut s = st.borrow_mut();
            s.feel.release(glib::monotonic_time());
            (s.press.take(), s.drag.is_some(), s.open)
        };
        if open {
            if dragged { let_go(&st, (x + dx, y + dy)) } else { click(&st, press, (x + dx, y + dy)) }
        }
        kick(&st);
    });
    paint.add_controller(drag);
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    let weak = Rc::downgrade(st);
    scroll.connect_scroll(move |c, dx, dy| {
        let Some(st) = weak.upgrade() else { return glib::Propagation::Proceed };
        let by = if dx.abs() > dy.abs() { dx } else { dy };
        scrolled(&st, by, c.unit() == gdk::ScrollUnit::Surface);
        glib::Propagation::Stop
    });
    let weak = Rc::downgrade(st);
    scroll.connect_scroll_end(move |_| {
        if let Some(st) = weak.upgrade() {
            rest(&st);
        }
    });
    paint.add_controller(scroll);
}

/// A wheel turns one card at a time; two fingers move them along.
fn scrolled(st: &Shared, by: f64, fingers: bool) {
    let now = glib::monotonic_time();
    let mut s = st.borrow_mut();
    if !s.open || s.cards.is_empty() {
        return;
    }
    let last = (s.cards.len() - 1) as f64;
    if fingers {
        s.held = true;
        let at = s.at.value(now) + by / (s.frame.card.w * 0.6);
        // Past the ends it gives less.
        s.at.set(at.clamp(-0.12, last + 0.12));
        s.point(None);
        drop(s);
        kick(st);
        return;
    }
    if now - s.turned < 120_000 {
        return;
    }
    s.scroll += by;
    if s.scroll.abs() >= 1.0 {
        let to = (s.at.target().round() + s.scroll.signum()).clamp(0.0, last);
        s.scroll = 0.0;
        s.turned = now;
        drop(s);
        slide(st, to as usize);
    }
}

/// The fingers are off: on to the nearest card.
fn rest(st: &Shared) {
    let to = {
        let mut s = st.borrow_mut();
        if !std::mem::take(&mut s.held) {
            return;
        }
        s.middle()
    };
    bring(st, to, motion::EMPHASIZED_DECEL);
}

/// Brings the card `to` to the middle, as the app grid turns its pages.
fn slide(st: &Shared, to: usize) {
    bring(st, to, motion::GENTLE);
}

fn bring(st: &Shared, to: usize, curve: motion::Curve) {
    {
        let mut s = st.borrow_mut();
        let now = glib::monotonic_time();
        s.at.go(to as f64, now, SLIDE_MS, curve);
        s.point(None);
    }
    kick(st);
}

fn press_key(st: &Shared, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
    let (middle, n, hot) = {
        let s = st.borrow();
        (s.middle(), s.cards.len(), s.hot.and_then(Spot::window))
    };
    let step = |by: i64| slide(st, (middle as i64 + by).clamp(0, n as i64 - 1) as usize);
    match key {
        gdk::Key::Escape => back(st),
        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => match hot {
            Some(id) => pick(st, id),
            None => go(st, middle),
        },
        gdk::Key::Tab | gdk::Key::Page_Down => step(1),
        gdk::Key::ISO_Left_Tab | gdk::Key::Page_Up => step(-1),
        gdk::Key::Left | gdk::Key::Right | gdk::Key::Up | gdk::Key::Down if st.borrow().style != Style::Spread => {
            let way = match key {
                gdk::Key::Left => (-1.0, 0.0),
                gdk::Key::Right => (1.0, 0.0),
                gdk::Key::Up => (0.0, -1.0),
                _ => (0.0, 1.0),
            };
            let to = st.borrow().frame.arrow(middle, n, way);
            slide(st, to);
        }
        gdk::Key::Left | gdk::Key::Right | gdk::Key::Up | gdk::Key::Down => {
            let way = match key {
                gdk::Key::Left => (-1.0, 0.0),
                gdk::Key::Right => (1.0, 0.0),
                gdk::Key::Up => (0.0, -1.0),
                _ => (0.0, 1.0),
            };
            let next = {
                let s = st.borrow();
                let all: Vec<(u64, Rect)> = s.cards.get(middle).map(|c| c.windows.iter().map(|w| (w.id, w.slot)).collect()).unwrap_or_default();
                match hot.and_then(|id| all.iter().find(|w| w.0 == id)) {
                    Some(&(_, from)) => toward(from, &all, way),
                    // The first press starts at the window used last.
                    None if way.0 == 0.0 || n == 1 => s.latest(middle),
                    None => None,
                }
            };
            match next {
                Some(id) => {
                    st.borrow_mut().point(Some(Spot::Window(id)));
                    kick(st);
                }
                // Past the last window on that side the next workspace follows.
                None if way.0 != 0.0 => step(way.0 as i64),
                None => {}
            }
        }
        gdk::Key::Delete => {
            if let Some(id) = hot {
                shut(st, id);
            }
        }
        _ => {
            let Some(c) = key.to_unicode().filter(|c| !c.is_control() && !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK)) else { return glib::Propagation::Proceed };
            let to = c.to_digit(10).map(|d| if d == 0 { 10 } else { d as u64 });
            if let Some(idx) = to {
                let at = st.borrow().cards.iter().position(|c| c.idx == idx);
                if let Some(at) = at {
                    go(st, at);
                }
            } else {
                // Typing looks for something.
                let app = st.borrow().app.clone();
                back(st);
                crate::launcher::show(&app, &c.to_string());
            }
        }
    }
    glib::Propagation::Stop
}

fn click(st: &Shared, press: Option<Spot>, (x, y): (f64, f64)) {
    let (at, middle, all) = {
        let s = st.borrow();
        (s.spot(x, y), s.middle(), s.style != Style::Spread)
    };
    if at != press {
        return;
    }
    match at {
        Some(Spot::Window(id)) => pick(st, id),
        Some(Spot::Close(id)) => shut(st, id),
        Some(Spot::Card(i) | Spot::Mini(i)) if all || i == middle => go(st, i),
        Some(Spot::Card(i) | Spot::Mini(i)) => slide(st, i),
        None => back(st),
    }
}

/// Closes the window `id`; the others take its room.
fn shut(st: &Shared, id: u64) {
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        let _ = gio::spawn_blocking(move || kit::wm::close(id)).await;
        again(&weak);
    });
}

/// Reads again once the compositor has had time to act, and once more for slow apps.
fn again(st: &std::rc::Weak<RefCell<State>>) {
    for ms in [120, 600] {
        let weak = st.clone();
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if let Some(st) = weak.upgrade().filter(|st| st.borrow().open) {
                refresh(&st);
            }
        });
    }
}

/// A dragged window let go at a point: it moves to the workspace there, or back to its place.
fn let_go(st: &Shared, at: (f64, f64)) {
    let to = {
        let mut s = st.borrow_mut();
        let s = &mut *s;
        s.paint.set_cursor_from_name(None);
        let now = glib::monotonic_time();
        let to = s.drop_at(at);
        let from = s.cards.iter().position(|c| c.windows.iter().any(|w| Some(w.id) == s.drag.as_ref().map(|d| d.window)));
        let lifted = s.lifted_rect(now);
        let Some(d) = s.drag.take() else { return };
        // From the hand it goes to its place.
        let on = from.map(|i| s.frame.card(i, s.at.value(now), 1.0));
        if let (Some(r), Some(on)) = (lifted, on) {
            let k = s.screen.w / on.w;
            let moved = s.settle.value(now);
            for w in s.cards.iter_mut().flat_map(|c| &mut c.windows) {
                w.was = if w.id == d.window { Rect { x: (r.x - on.x) * k, y: (r.y - on.y) * k, w: r.w * k, h: r.h * k } } else { between(w.was, w.slot, moved) };
            }
            s.settle = Tween::still(0.0);
            s.settle.go(1.0, now, 280, motion::EMPHASIZED_DECEL);
        }
        to.filter(|&to| Some(to) != from).map(|to| (d.window, s.cards[to].target, s.output.clone()))
    };
    let Some((id, target, output)) = to else { return };
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        let _ = gio::spawn_blocking(move || match target {
            Target::Id(space) => kit::wm::move_to_space(id, space),
            Target::Index(idx) => kit::wm::move_to_space_index(id, idx, &output),
        })
        .await;
        again(&weak);
    });
}

/// Closes onto the window `id`.
fn pick(st: &Shared, id: u64) {
    let at = {
        let mut s = st.borrow_mut();
        let Some(at) = s.cards.iter().position(|c| c.windows.iter().any(|w| w.id == id)) else { return };
        // It comes to the front there.
        let windows = &mut s.cards[at].windows;
        if let Some(i) = windows.iter().position(|w| w.id == id) {
            let shot = windows.remove(i);
            windows.push(shot);
        }
        at
    };
    compositor::hold_focus();
    close(st, at);
    spaces::send(move || compositor::focus_after_panel(id));
}

/// Closes onto the card `i`.
fn go(st: &Shared, i: usize) {
    let (target, active, output) = {
        let s = st.borrow();
        let Some(c) = s.cards.get(i) else { return };
        (c.target, c.active, s.output.clone())
    };
    close(st, i);
    if !active {
        spaces::send(move || match target {
            Target::Id(id) => compositor::focus_space(id),
            Target::Index(idx) => {
                kit::wm::focus_space_index(idx, &output);
            }
        });
    }
}

/// Closes onto the workspace it was opened over.
fn back(st: &Shared) {
    let at = st.borrow().cards.iter().position(|c| c.active);
    close(st, at.unwrap_or_else(|| st.borrow().middle()));
}

fn close(st: &Shared, onto: usize) {
    {
        let mut s = st.borrow_mut();
        if !s.open {
            return;
        }
        let now = glib::monotonic_time();
        s.open = false;
        s.drag = None;
        s.live = None;
        s.later.clear();
        s.point(None);
        s.at.go(onto as f64, now, CLOSE_MS - 60, motion::GENTLE);
        let (ms, curve) = if s.style == Style::Ribbon { (motion::PANEL_CLOSE_MS, motion::LEAVE) } else { (CLOSE_MS, motion::GENTLE) };
        s.t.go(0.0, now, ms, curve);
        s.window.set_keyboard_mode(KeyboardMode::None);
        // Over a fullscreen app neither shows.
        let full = s.cards.get(onto).is_some_and(|c| c.windows.iter().any(|w| s.fills(w)));
        if full && std::mem::take(&mut s.lifted) {
            lift(&s.app, s.style, &s.output, false);
        }
        if let Some(surface) = s.window.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
    }
    kick(st);
    // An app that goes fullscreen over it leaves it no frames to end on.
    let weak = Rc::downgrade(st);
    glib::timeout_add_local_once(Duration::from_millis(motion::paced(CLOSE_MS) as u64 + 300), move || {
        if let Some(st) = weak.upgrade() {
            end(&st);
        }
    });
}

/// Lets go of the window.
fn end(st: &Shared) {
    let (window, app, style, output, lifted) = {
        let mut s = st.borrow_mut();
        s.open = false;
        s.live = None;
        s.later.clear();
        s.cards.clear();
        draw::forget(&s.paint);
        (s.window.clone(), s.app.clone(), s.style, s.output.clone(), std::mem::take(&mut s.lifted))
    };
    let current = ONE.with(|one| one.borrow_mut().take_if(|o| Rc::ptr_eq(o, st)));
    window.set_visible(false);
    if lifted {
        lift(&app, style, &output, false);
    } else if style != Style::Ribbon {
        // Closed before they rose.
        crate::dock::lift(false);
    }
    window.destroy();
    drop(current);
    kit::app::trim_later(1500);
}

fn kick(st: &Shared) {
    let paint = {
        let mut s = st.borrow_mut();
        s.paint.queue_draw();
        if s.ticking {
            return;
        }
        s.ticking = true;
        s.paint.clone()
    };
    let weak = Rc::downgrade(st);
    paint.add_tick_callback(move |w, clock| {
        let Some(st) = weak.upgrade() else { return glib::ControlFlow::Break };
        let Ok(mut s) = st.try_borrow_mut() else { return glib::ControlFlow::Continue };
        let now = clock.frame_time();
        w.queue_draw();
        if s.waiting && s.ready {
            s.warmed += 1;
            if s.warmed == WARM {
                // It's on the screen by now, still unseen.
                // Over a fullscreen app the ribbon comes alone.
                s.lifted = s.style != Style::Ribbon || !s.app.covered(&s.output);
                if s.lifted {
                    lift(&s.app, s.style, &s.output, true);
                }
            }
            if s.warmed > WARM {
                s.waiting = false;
                let (ms, curve) = if s.style == Style::Ribbon { (RIBBON_MS, motion::EMPHASIZED_DECEL) } else { (OPEN_MS, motion::GENTLE) };
                s.t.go(1.0, now, ms, curve);
            }
            return glib::ControlFlow::Continue;
        }
        let moving = s.moving(now);
        if s.lively == moving && !s.waiting {
            s.lively = !moving;
            if let Some(live) = &s.live {
                live.ask(s.wants());
            }
        }
        if !moving {
            // One a frame: each is as large as its window.
            let next = s.later.keys().next().copied();
            if let Some(p) = next.and_then(|id| s.later.remove(&id)) {
                s.take(p);
            }
        }
        if moving || s.feel.busy(now) || !s.later.is_empty() {
            return glib::ControlFlow::Continue;
        }
        s.ticking = false;
        let over = !s.open;
        drop(s);
        if over {
            // Not from inside its own tick.
            let st = st.clone();
            glib::idle_add_local_once(move || end(&st));
        }
        glib::ControlFlow::Break
    });
}

impl State {
    fn new(app: &Rc<App>, style: Style, window: gtk::Window, paint: Paint, output: String, screen: Rect) -> Self {
        let (wallpaper, blurred) = (app.wallpapers.sharp(&output, screen.w, screen.h), app.wallpapers.blurred(&output));
        Self {
            app: app.clone(),
            style,
            window,
            paint,
            output,
            screen,
            frame: Frame::new(style, screen.w, screen.h, [0.0; 4], 1),
            rounding: 14.0 * app.round(),
            wallpaper,
            blurred,
            cards: Vec::new(),
            live: None,
            later: HashMap::new(),
            hot: None,
            press: None,
            drag: None,
            feel: Feel::default(),
            open: true,
            waiting: true,
            ready: false,
            warmed: 0,
            reading: false,
            stale: false,
            t: Tween::still(0.0),
            at: Tween::still(0.0),
            held: false,
            settle: Tween::still(1.0),
            turned: 0,
            lively: false,
            scroll: 0.0,
            lifted: false,
            ticking: false,
        }
    }

    fn middle(&self) -> usize {
        (self.at.target().round().max(0.0) as usize).min(self.cards.len().saturating_sub(1))
    }

    fn shot(&self, id: u64) -> Option<&Shot> {
        self.cards.iter().flat_map(|c| &c.windows).find(|w| w.id == id)
    }

    /// The window of the card `i` that was used last: it's drawn on top.
    fn latest(&self, i: usize) -> Option<u64> {
        self.cards.get(i)?.windows.last().map(|w| w.id)
    }

    fn moving(&self, now: i64) -> bool {
        [&self.t, &self.at, &self.settle].iter().any(|t| !t.settled(now)) || self.held || self.drag.as_ref().is_some_and(|d| !d.grown.settled(now))
    }

    fn point(&mut self, at: Option<Spot>) {
        self.hot = at;
        let keys: Vec<Spot> = match at {
            // Its window stays lit under the button.
            Some(Spot::Close(id)) => vec![Spot::Close(id), Spot::Window(id)],
            at => at.into_iter().collect(),
        };
        self.feel.hover(&keys, glib::monotonic_time());
    }

    fn take(&mut self, p: Picture) {
        if let Some(shot) = self.cards.iter_mut().flat_map(|c| &mut c.windows).find(|w| w.id == p.id) {
            let small = p.small;
            if let Some(texture) = p.texture() {
                *(if small { &mut shot.small } else { &mut shot.picture }) = Some(texture);
            }
        }
    }

    /// The windows to picture: those in the middle and beside it more often.
    fn wants(&self) -> Vec<Want> {
        let middle = self.middle();
        let mut out: Vec<(usize, Want)> = Vec::new();
        for (i, c) in self.cards.iter().enumerate() {
            let away = i.abs_diff(middle);
            // And the small one, which tells whether it's worth it.
            let (gap, glance) = match (self.style, away) {
                _ if !self.lively => (NOT_NOW, NOT_NOW),
                (Style::Spread, 0) => (MIDDLE, MIDDLE * 7),
                (Style::Spread, 1) => (BESIDE, BESIDE * 4),
                (Style::Spread, _) => (ELSEWHERE, ELSEWHERE),
                // The large one is for when it's closed onto.
                _ => (ELSEWHERE, GLANCE),
            };
            // These are seen small: it's those that follow what goes on.
            let busy = if self.lively && self.style != Style::Spread { CHANGING } else { glance };
            for w in c.windows.iter().filter(|w| !w.private) {
                let want = |gap, busy, small| Want { id: w.id, app_id: w.app_id.clone(), title: w.title.clone(), stable: w.stable.clone(), gap, busy, small };
                if self.style != Style::Ribbon || w.small.is_none() {
                    out.push((away, want(gap, gap, false)));
                }
                // Until it's open the large ones do for all.
                if self.lively || w.small.is_some() {
                    out.push((MOST, want(glance, busy, true)));
                }
            }
        }
        out.sort_by_key(|w| w.0);
        out.into_iter().map(|w| w.1).collect()
    }

    /// Where a window is on its card `on`, `t` of the way from its place on the screen.
    fn placed(&self, w: &Shot, on: Rect, t: f64, now: i64) -> Rect {
        let slot = between(w.was, w.slot, self.settle.value(now));
        let r = between(w.rect, slot, t);
        let k = on.w / self.screen.w;
        Rect { x: on.x + r.x * k, y: on.y + r.y * k, w: r.w * k, h: r.h * k }
    }

    fn close_button(&self, r: Rect) -> Rect {
        Rect { x: r.x + r.w - CLOSE * 0.62, y: r.y - CLOSE * 0.38, w: CLOSE, h: CLOSE }
    }

    /// Whether the windows of the card `i` can be reached: where there is one large card, only its.
    fn near(&self, i: usize) -> bool {
        self.style != Style::Spread || i == self.middle()
    }

    fn spot(&self, x: f64, y: f64) -> Option<Spot> {
        let now = glib::monotonic_time();
        let at = self.at.value(now);
        let n = self.cards.len();
        if let Some(i) = (0..n).find(|&i| self.frame.mini(i, n).is_some_and(|r| r.contains(x, y))) {
            return Some(Spot::Mini(i));
        }
        // The button of the lit window lies over its edge.
        if let Some(id) = self.hot.and_then(Spot::window)
            && let Some(i) = self.cards.iter().position(|c| c.windows.iter().any(|w| w.id == id)).filter(|&i| self.near(i))
            && let Some(w) = self.shot(id)
        {
            let r = self.placed(w, self.frame.card(i, at, 1.0), 1.0, now);
            if closes(r) && self.close_button(r).contains(x, y) {
                return Some(Spot::Close(id));
            }
        }
        let i = (0..n).find(|&i| self.frame.card(i, at, 1.0).contains(x, y))?;
        let on = self.frame.card(i, at, 1.0);
        let over = self.cards[i].windows.iter().rev().filter(|_| self.near(i)).find(|w| self.placed(w, on, 1.0, now).contains(x, y));
        Some(over.map_or(Spot::Card(i), |w| Spot::Window(w.id)))
    }

    /// The card a window dropped at a point goes to.
    fn drop_at(&self, (x, y): (f64, f64)) -> Option<usize> {
        let (n, at) = (self.cards.len(), self.at.target());
        (0..n).find(|&i| self.frame.mini(i, n).is_some_and(|r| r.contains(x, y))).or_else(|| (0..n).find(|&i| self.frame.card(i, at, 1.0).contains(x, y)))
    }

    /// Where the dragged window is: under the pointer, and smaller where it's large, to see where
    /// it goes.
    fn lifted_rect(&self, now: i64) -> Option<Rect> {
        let d = self.drag.as_ref()?;
        let i = self.cards.iter().position(|c| c.windows.iter().any(|w| w.id == d.window))?;
        let r = self.placed(self.shot(d.window)?, self.frame.card(i, self.at.value(now), 1.0), 1.0, now);
        let least = if self.style == Style::Spread { self.frame.mini.0 * 1.5 } else { self.frame.card.w * 0.7 };
        let k = mix(1.0, (least / r.w).min(1.0), d.grown.value(now));
        // What was under the pointer stays there.
        let (u, v) = ((d.from.0 - r.x) / r.w, (d.from.1 - r.y) / r.h);
        Some(Rect { x: d.at.0 - u * r.w * k, y: d.at.1 - v * r.h * k, w: r.w * k, h: r.h * k })
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        if !self.waiting {
            let t = self.t.value(now).clamp(0.0, 1.0);
            self.scene(s, now, t, (t / VEIL).min(1.0));
        } else if self.ready {
            s.push_opacity(UNSEEN);
            self.scene(s, now, 1.0, 1.0);
            s.pop();
        }
    }

    /// All of it `t` of the way open, with what's behind the windows as strong as `veil`. The
    /// windows start and end right over the real ones, and fading everything at once takes long.
    fn scene(&self, s: &gtk::Snapshot, now: i64, t: f64, veil: f64) {
        let pal = self.app.palette_at(now);
        if veil < 0.003 {
            return;
        }
        let at = self.at.value(now);
        let all = graphene::Rect::new(0.0, 0.0, self.screen.w as f32, self.screen.h as f32);
        if self.style == Style::Ribbon {
            self.ribbon(s, at, t, now, &pal);
            self.lifted(s, now, &pal);
            return;
        }
        faded(s, veil, || match &self.blurred {
            Some(b) => s.append_texture(b, &all),
            None => s.append_color(&pal.body.alpha(1.0).rgba(), &all),
        });
        if self.blurred.is_some() {
            s.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, (0.42 * veil) as f32), &all);
        }
        for (i, card) in self.cards.iter().enumerate() {
            let on = self.frame.card(i, at, t);
            if on.x < self.screen.w && on.x + on.w > 0.0 {
                self.card(s, card, i, on, (t, veil), now, &pal);
            }
        }
        match self.style {
            Style::Spread => self.strip(s, at, t, now, &pal),
            _ => self.numbers(s, at, t, &pal),
        }
        self.lifted(s, now, &pal);
    }

    /// The window that's being dragged.
    fn lifted(&self, s: &gtk::Snapshot, now: i64, pal: &Palette) {
        if let (Some(r), Some(w)) = (self.lifted_rect(now), self.drag.as_ref().and_then(|d| self.shot(d.window))) {
            self.picture(s, w, r, 1.0, pal, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&self, s: &gtk::Snapshot, card: &Card, i: usize, on: Rect, (t, veil): (f64, f64), now: i64, pal: &Palette) {
        let shape = draw::round(on.x, on.y, on.w, on.h, if self.style == Style::Spread { 26.0 } else { 18.0 } * self.app.round() * t);
        s.push_rounded_clip(&shape);
        let k = (on.w / self.screen.w) as f32;
        faded(s, veil, || match &self.wallpaper {
            Some((texture, r)) => s.append_texture(texture, &graphene::Rect::new(on.x as f32 + r.x() * k, on.y as f32 + r.y() * k, r.width() * k, r.height() * k)),
            None => s.append_color(&pal.ground.alpha(1.0).rgba(), &gsk_rect(on)),
        });
        let dragged = self.drag.as_ref().map(|d| d.window);
        let over = self.drag.as_ref().and_then(|d| self.drop_at(d.at)) == Some(i) && card.windows.iter().all(|w| Some(w.id) != dragged);
        let lit = if over { 0.16 } else { 0.07 * self.feel.glow(Spot::Card(i), now) };
        if lit > 0.002 {
            s.append_color(&gdk::RGBA::new(1.0, 1.0, 1.0, lit as f32), &gsk_rect(on));
        }
        // Two windows that trade places cross; the picked one is over the others.
        for w in card.windows.iter().filter(|w| Some(w.id) != dragged) {
            let r = self.placed(w, on, t, now);
            self.picture(s, w, r, self.feel.scale(Spot::Window(w.id), 0.02, now), pal, false);
        }
        s.pop();
        for w in card.windows.iter().filter(|w| Some(w.id) != dragged) {
            self.marks(s, w, self.placed(w, on, t, now), t, now, pal);
        }
    }

    /// What lies on a window's edges: its app's icon, and under the pointer a ring, its title and
    /// the button that closes it.
    fn marks(&self, s: &gtk::Snapshot, w: &Shot, r: Rect, t: f64, now: i64, pal: &Palette) {
        let cfg = &self.app.cfg;
        let glow = self.feel.glow(Spot::Window(w.id), now) * t;
        let middle = r.x + r.w / 2.0;
        let shown = ((t - 0.5) * 2.0).clamp(0.0, 1.0);
        if glow > 0.003 {
            let round = self.corner(w, r) + 4.0;
            s.append_border(&draw::round(r.x - 4.0, r.y - 4.0, r.w + 8.0, r.h + 8.0, round), &[if self.style == Style::Spread { 3.0 } else { 2.0 }; 4], &[pal.ink_main.alpha(glow).rgba(); 4]);
        }
        // Without a picture the icon is in its place.
        if self.style == Style::Spread && shown > 0.0 && (w.picture.is_some() || w.small.is_some()) {
            let size = ICON * (0.6 + 0.4 * shown);
            let (x, y) = ((middle - size / 2.0).round(), (r.y + r.h - size * 0.62).round());
            if shown < 1.0 {
                s.push_opacity(shown);
            }
            match &w.icon {
                Some(p) => draw::paintable(s, p, x, y, size),
                None => draw::monogram(s, &self.paint, cfg, &w.name, x, y, size, pal.raised, pal.ink_main),
            }
            if shown < 1.0 {
                s.pop();
            }
        }
        if glow > 0.003 {
            s.push_opacity(glow);
            let text = if w.title.is_empty() { &w.name } else { &w.title };
            let wide = draw::width(&self.paint, cfg, text, 13.0, Face::Text(520)).min(r.w.max(220.0) - 28.0).ceil() + 2.0;
            let below = match self.style {
                Style::Spread => r.y + r.h + ICON * 0.38 + 8.0,
                Style::Grid => r.y + r.h + 10.0,
                // Under the whole of it: the numbers are in between.
                Style::Ribbon => self.frame.slab.y + self.frame.slab.h + 8.0,
            };
            let (x, y) = ((middle - wide / 2.0).round(), below.round());
            draw::fill(s, &draw::round(x - 14.0, y, wide + 28.0, TITLE, TITLE / 2.0), pal.body);
            draw::text(s, &self.paint, cfg, text, 13.0, Face::Text(520), pal.ink_main, x, y + TITLE / 2.0, wide, pango::Alignment::Center);
            if closes(r) {
                let c = self.close_button(r);
                let on = self.feel.glow(Spot::Close(w.id), now);
                draw::fill(s, &draw::round(c.x, c.y, c.w, c.h, CLOSE / 2.0), pal.risk.mix(pal.body, on));
                draw::icon(s, &self.paint, cfg, "close", 18.0, false, pal.body.mix(pal.ink_main, on), c.x + CLOSE / 2.0, c.y + CLOSE / 2.0);
            }
            s.pop();
        }
    }

    fn fills(&self, w: &Shot) -> bool {
        w.rect.w >= self.screen.w && w.rect.h >= self.screen.h
    }

    /// The corner of a window drawn at `r`, as round as it is on the screen. Fullscreen it has none.
    fn corner(&self, w: &Shot, r: Rect) -> f64 {
        if self.fills(w) { 0.0 } else { self.rounding * r.w / w.rect.w.max(1.0) }
    }

    /// A window at `r`, `k` its size: its picture, or its app's icon while there is none.
    fn picture(&self, s: &gtk::Snapshot, w: &Shot, r: Rect, k: f64, pal: &Palette, small: bool) {
        let r = Rect { x: r.x + r.w * (1.0 - k) / 2.0, y: r.y + r.h * (1.0 - k) / 2.0, w: r.w * k, h: r.h * k };
        // Outside the spread the small ones are what follows, and large enough.
        let enough = self.style != Style::Spread && w.small.as_ref().is_some_and(|p| r.w <= f64::from(p.width()) * 1.15);
        let small = small || enough || w.picture.as_ref().is_some_and(|p| r.w / f64::from(p.width()) < LARGE);
        let (one, other) = if small { (&w.small, &w.picture) } else { (&w.picture, &w.small) };
        let texture = one.as_ref().or(other.as_ref());
        s.push_rounded_clip(&draw::round(r.x, r.y, r.w, r.h, self.corner(w, r)));
        match texture {
            Some(t) => {
                // Filling its place, cut rather than stretched.
                let k = (r.w / f64::from(t.width())).max(r.h / f64::from(t.height()));
let at = gsk_rect(Rect { w: f64::from(t.width()) * k, h: f64::from(t.height()) * k, ..r });
                if k < 0.5 {
                    // Plain: a texture node has every smaller size made first (see `Picture`).
                    s.append_scaled_texture(t, gsk::ScalingFilter::Linear, &at);
                } else {
                    s.append_texture(t, &at);
                }
            }
            None => {
                s.append_color(&pal.body.alpha(1.0).mix(pal.ink_main.alpha(1.0), 0.92).rgba(), &gsk_rect(r));
                let size = (ICON * 1.6).min(r.h * 0.5).min(r.w * 0.5);
                let (x, y) = ((r.x + (r.w - size) / 2.0).round(), (r.y + (r.h - size) / 2.0).round());
                match &w.icon {
                    Some(p) => draw::paintable(s, p, x, y, size),
                    None => draw::monogram(s, &self.paint, &self.app.cfg, &w.name, x, y, size, pal.raised, pal.ink_main),
                }
            }
        }
        s.pop();
    }

    /// What an empty card shows: that there's room for a new one, or its number.
    fn empty(&self, s: &gtk::Snapshot, i: usize, r: Rect, px: f64, pal: &Palette) {
        let card = &self.cards[i];
        let (x, y, ink) = (r.x + r.w / 2.0, r.y + r.h / 2.0, pal.ink_main.alpha(0.8));
        if i + 1 == self.cards.len() && !card.active {
            draw::icon(s, &self.paint, &self.app.cfg, "add", px * 1.3, false, ink, x, y);
        } else if self.style == Style::Spread {
            draw::centered(s, &self.paint, &self.app.cfg, &card.idx.to_string(), px, Face::Number(600), ink, x, y);
        }
    }

    /// The card `i`, small, at `r` and as round as `round`.
    fn mini(&self, s: &gtk::Snapshot, i: usize, (r, round): (Rect, f64), lit: f64, now: i64, pal: &Palette) {
        let card = &self.cards[i];
        s.push_rounded_clip(&draw::round(r.x, r.y, r.w, r.h, round));
        match &self.blurred {
            Some(b) => s.append_texture(b, &gsk_rect(r)),
            None => s.append_color(&pal.raised.alpha(1.0).rgba(), &gsk_rect(r)),
        }
        let k = r.w / self.screen.w;
        let dragged = self.drag.as_ref().map(|d| d.window).filter(|_| self.style == Style::Ribbon);
        for w in card.windows.iter().filter(|w| Some(w.id) != dragged) {
            let at = if self.style == Style::Ribbon { self.placed(w, r, 1.0, now) } else { Rect { x: r.x + w.rect.x * k, y: r.y + w.rect.y * k, w: w.rect.w * k, h: w.rect.h * k } };
            self.picture(s, w, at, 1.0, pal, true);
        }
        if card.windows.is_empty() {
            s.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.3), &gsk_rect(r));
        }
        if lit > 0.002 {
            s.append_color(&gdk::RGBA::new(1.0, 1.0, 1.0, lit as f32), &gsk_rect(r));
        }
        s.pop();
        if card.windows.is_empty() {
            self.empty(s, i, r, 18.0, pal);
        }
    }

    /// A ring around the card at `r`.
    fn ring(&self, s: &gtk::Snapshot, r: Rect, round: f64, pal: &Palette) {
        s.append_border(&draw::round(r.x - 4.0, r.y - 4.0, r.w + 8.0, r.h + 8.0, round + 4.0), &[2.0; 4], &[pal.ink_main.rgba(); 4]);
    }

    /// Every workspace in a row, small, with a ring around the one in the middle.
    fn strip(&self, s: &gtk::Snapshot, at: f64, t: f64, now: i64, pal: &Palette) {
        let shown = ((t - 0.35) / 0.65).clamp(0.0, 1.0);
        if shown <= 0.0 {
            return;
        }
        let n = self.cards.len();
        let place = |i: usize| self.frame.mini(i, n).map(|r| Rect { y: r.y - 18.0 * (1.0 - shown), ..r });
        let Some(first) = place(0) else { return };
        let drop = self.drag.as_ref().and_then(|d| (0..n).find(|&i| place(i).is_some_and(|r| r.contains(d.at.0, d.at.1))));
        let round = 10.0 * self.app.round();
        faded(s, shown, || {
            for (i, r) in (0..n).filter_map(|i| Some((i, place(i)?))) {
                let lit = if drop == Some(i) { 0.22 } else { 0.12 * self.feel.glow(Spot::Mini(i), now) };
                self.mini(s, i, (r, round), lit, now, pal);
            }
            let next = place(1).map_or(0.0, |r| r.x - first.x);
            self.ring(s, Rect { x: first.x + at * next, ..first }, round, pal);
        });
    }

    /// The number of the card `i` under it, at `r`.
    fn number(&self, s: &gtk::Snapshot, i: usize, r: Rect, px: f64, pal: &Palette) {
        let ink = if i == self.middle() { pal.ink_main } else { pal.ink_main.alpha(0.6) };
        draw::centered(s, &self.paint, &self.app.cfg, &self.cards[i].idx.to_string(), px, Face::Number(600), ink, r.x + r.w / 2.0, r.y + r.h + CAPTION / 2.0 + 2.0);
    }

    /// What's around the cards of the grid: their numbers, and a ring on the one chosen.
    fn numbers(&self, s: &gtk::Snapshot, at: f64, t: f64, pal: &Palette) {
        let shown = ((t - 0.5) * 2.0).clamp(0.0, 1.0);
        if shown <= 0.0 {
            return;
        }
        faded(s, shown, || {
            for (i, card) in self.cards.iter().enumerate() {
                let r = self.frame.card(i, at, t);
                if card.windows.is_empty() {
                    self.empty(s, i, r, 26.0, pal);
                }
                self.number(s, i, r, 16.0, pal);
            }
            if t > 0.999 {
                self.ring(s, self.frame.cell(at), 18.0 * self.app.round(), pal);
            } else if let Some(r) = (!self.cards.is_empty()).then(|| self.frame.card(self.middle(), at, t)) {
                self.ring(s, r, 18.0 * self.app.round(), pal);
            }
        });
    }

    /// The ribbon: every workspace in a row on a slab that comes down from the top.
    fn ribbon(&self, s: &gtk::Snapshot, at: f64, t: f64, now: i64, pal: &Palette) {
        let up = self.frame.up(t);
        let b = Rect { y: self.frame.slab.y - up, ..self.frame.slab };
        let slab = draw::round(b.x, b.y, b.w, b.h, 26.0 * self.app.round());
        s.append_outset_shadow(&slab, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.34), 0.0, 10.0, 0.0, 30.0);
        draw::fill(s, &slab, pal.body);
        let round = 12.0 * self.app.round();
        let drop = self.drag.as_ref().and_then(|d| self.drop_at(d.at));
        for i in 0..self.cards.len() {
            let r = self.frame.card(i, at, t);
            let lit = if drop == Some(i) { 0.2 } else { 0.1 * self.feel.glow(Spot::Card(i), now) };
            self.mini(s, i, (r, round), lit, now, pal);
            self.number(s, i, r, 13.0, pal);
        }
        if !self.cards.is_empty() {
            let r = self.frame.cell(at);
            self.ring(s, Rect { y: r.y - up, ..r }, round, pal);
        }
        for (i, card) in self.cards.iter().enumerate() {
            let r = self.frame.card(i, at, t);
            let dragged = self.drag.as_ref().map(|d| d.window);
            for w in card.windows.iter().filter(|w| Some(w.id) != dragged) {
                self.marks(s, w, self.placed(w, r, 1.0, now), t, now, pal);
            }
        }
    }
}
