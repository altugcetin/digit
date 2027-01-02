//! Workspaces with their windows live, in one of the styles of `frame`: the one in front shrinks to
//! a card with the others beside it, or above and below, or to one in a grid of all of them, or a
//! ribbon with all of them comes down over the desktop. See `spaces` for when it's the
//! panel instead.

mod frame;
mod order;
mod spring;

use crate::app::App;
use crate::compositor;
use crate::draw::{self, Face};
use crate::feel::Feel;
use crate::paint::Paint;
use crate::panel_corner::Rect;
use crate::spaces::{self, Target};
use crate::winshot::{Kind, Live, Picture, Want};
use frame::{CAPTION, Frame, Look, between, mix, pan, spread, toward};
pub use frame::Style;
use spring::{Hand, Place, Spring, span};
use gtk::{cairo, gdk, gio, glib, graphene, gsk, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::corners::{Corner, Panel};
use kit::keybinds::{Dir, Win};
use kit::motion;
use kit::overview::Size;
use kit::wm::edges::Edges;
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
/// How long it takes to open and close; the compositor goes to another workspace under this in
/// less. See `spring` for everything else.
const OPEN_MS: f64 = 350.0;
const CLOSE_MS: f64 = 330.0;
const RIBBON_MS: (f64, f64) = (280.0, 220.0);
/// How often it's looked whether the cards rest: then the compositor goes to the workspace in the
/// middle too, so what opens opens there. And how long it may take to tell that it has.
const FOLLOW: Duration = Duration::from_millis(120);
const TELLS: i64 = 800_000;
/// How far on fingers that let go carry the cards, in seconds at their speed.
const CARRY: f64 = 0.12;
/// How many frames are drawn unseen before it sets off: the first ones take long, with pictures to
/// load and shaders to make.
const WARM: u8 = 2;
/// How strongly those are drawn. GTK leaves out what's at 0.
const UNSEEN: f64 = 0.006;
/// How much of the way in this fades over the desktop.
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

/// How much larger a picture of `size` is than its window of `of`, both in pixels. A pixel or two
/// are only rounding.
fn past(size: (u32, u32), of: (f64, f64)) -> (f64, f64) {
    let more = |a: u32, b: f64| if f64::from(a) > b + 2.0 { f64::from(a) / b.max(1.0) } else { 1.0 };
    (more(size.0, of.0), more(size.1, of.1))
}

/// What's seen of a window at `r` that lies on `on`, which is as round as `round`, and how round the
/// corners of that are, from the top left on around: `own`, or as much as it takes to stay on it.
/// None where there's no such shape: too little of it is seen for the corners. One round shape cut by
/// another would do for all, but has GTK draw each window on its own first, which takes most of a
/// frame's time.
fn within(r: Rect, own: f64, on: Rect, round: f64) -> Option<(Rect, [f64; 4])> {
    let (left, top, right, bottom) = (r.x - on.x, r.y - on.y, on.x + on.w - r.x - r.w, on.y + on.h - r.y - r.h);
    let (x, y) = (r.x.max(on.x), r.y.max(on.y));
    let seen = Rect { x, y, w: (r.x + r.w).min(on.x + on.w) - x, h: (r.y + r.h).min(on.y + on.h) - y };
    let corner = |a: f64, b: f64| {
        // Past the edge its own corner is cut off.
        let own = (own + a.min(b).min(0.0)).max(0.0);
        if a.max(b) < round { own.max(round - a.min(b).max(0.0)) } else { own }
    };
    let [a, b, c, d] = [corner(left, top), corner(right, top), corner(right, bottom), corner(left, bottom)];
    (a.max(d) + b.max(c) <= seen.w && a.max(b) + c.max(d) <= seen.h).then_some((seen, [a, b, c, d]))
}

/// Where the window begins and how much is left after it, in the strengths of a line of pixels
/// through a picture of it with its shadow. None if it can't be told.
fn solid(line: &[u8]) -> Option<(usize, usize)> {
    let middle = *line.get(line.len() / 2)?;
    if middle < 60 {
        return None;
    }
    // It may let something through itself.
    let window = |a: &u8| f64::from(*a) >= f64::from(middle) * 0.9;
    Some((line.iter().position(window)?, line.iter().rev().position(window)?))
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
    floating: bool,
    /// See [`kit::wm::Win::cell`].
    cell: Option<(u64, u64)>,
    /// On the screen, from its corner.
    rect: Rect,
    /// It was used last of those on its workspace, and is the one in focus there.
    front: bool,
    /// How much larger than it its picture is: niri's has the app's own shadow in it too.
    past: (f64, f64),
    /// How much of that is left of it and above it: an app's shadow may fall downwards.
    lean: (f64, f64),
    /// Where it is among the others, on a card as large as the screen.
    place: Place,
    /// The unmodified slot, for hit testing while neighbours move aside.
    slot: Rect,
    icon: Option<gdk::Paintable>,
    picture: Option<gdk::Texture>,
    small: Option<gdk::Texture>,
}

impl Shot {
    /// Whether it's past the edges of a screen `w` by `h`, where Hyprland doesn't picture it.
    fn off(&self, w: f64, h: f64) -> bool {
        let r = self.rect;
        r.x >= w || r.y >= h || r.x + r.w <= 0.0 || r.y + r.h <= 0.0
    }

    fn want(&self, kind: Kind, gap: Duration, busy: Duration) -> Want {
        Want { id: self.id, app_id: self.app_id.clone(), title: self.title.clone(), stable: self.stable.clone(), gap, busy, kind }
    }
}

struct Card {
    target: Target,
    idx: u64,
    active: bool,
    /// Its windows are in columns that go on past the screen.
    scrolls: bool,
    windows: Vec<Shot>,
}

impl Card {
    fn unchanged(&self, plan: &spaces::CardPlan, windows: &[kit::wm::Win], screen: Rect) -> bool {
        if (plan.target, plan.idx, plan.active) != (self.target, self.idx, self.active) {
            return false;
        }
        let mut mine = windows.iter().filter(|w| plan.target == Target::Id(w.space));
        let (mut scrolls, front) = (false, front(windows, plan.target));
        for shot in &self.windows {
            let Some(w) = mine.next() else { return false };
            scrolls |= w.scrolls;
            if shot.id != w.id || shot.app_id != w.app_id || shot.stable != w.stable || shot.title != w.title
                || shot.private != w.private || shot.front != (front == Some(w.id)) || shot.floating != w.floating || shot.cell != w.cell || shot.rect != on_screen(w, screen)
            {
                return false;
            }
        }
        self.scrolls == scrolls && mine.next().is_none()
    }
}

/// The window used last of those on a workspace.
fn front(windows: &[kit::wm::Win], on: Target) -> Option<u64> {
    windows.iter().filter(|w| on == Target::Id(w.space)).max_by_key(|w| (w.front, w.stamp)).map(|w| w.id)
}

/// What a card goes by from one reading to the next. niri numbers workspaces by place: one that
/// goes gives its number to the next.
type Key = (bool, u64);

fn key(c: &Card) -> Key {
    match c.target {
        Target::Id(id) if compositor::niri_running() => (true, id),
        _ => (false, c.idx),
    }
}

/// What letting go of a window does among the others, which show it already.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    /// It trades places with that one.
    Swap(u64),
    /// It goes into the row of that card, before that column of the others.
    Row(usize, usize),
}

struct Drag {
    window: u64,
    over: Option<Over>,
    from: (f64, f64),
    at: (f64, f64),
    grown: Spring,
    hand: Hand,
}

/// A window let go over the strip, on its way into the card there.
struct Flight {
    window: u64,
    place: Place,
}

/// Wait for pictures, draw the first frames unseen, then animate.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    Waiting,
    Warming(u8),
    Started,
}

impl Start {
    fn advance(&mut self, open: bool) -> bool {
        let Self::Warming(n) = *self else { return false };
        if !open { return false; }
        *self = if n < WARM { Self::Warming(n + 1) } else { Self::Started };
        true
    }
}

struct State {
    app: Rc<App>,
    style: Style,
    window: gtk::Window,
    paint: Paint,
    output: String,
    /// The screen, in the compositor's coordinates.
    screen: Rect,
    size: Size,
    /// All of them are small beside the large one too.
    strip: bool,
    frame: Frame,
    room: [f64; 4],
    column_gap: f64,
    scale: i32,
    rounding: f64,
    edges: Edges,
    wallpaper: Option<(gdk::Texture, graphene::Rect)>,
    blurred: Option<gdk::Texture>,
    /// The widgets and icons on the desktop.
    desk: Option<Desk>,
    /// They go on moving, and what else does there.
    live_desk: bool,
    /// It's drawn again every few frames for that.
    pulse: bool,
    /// It moved when it was last drawn: once more, to have all where it goes.
    moved: bool,
    /// The black around the screen's round corners, and how round they are.
    corners: RefCell<Option<(f32, gsk::RenderNode)>>,
    /// The wallpaper as the compositor blurs it behind windows.
    behind: Option<gdk::Texture>,
    cards: Vec<Card>,
    /// How far the windows of a card in the column were moved across, to see those past the screen.
    pans: HashMap<Key, f64>,
    live: Option<Live>,
    /// Missing full pictures on the workspace the overview is closing onto.
    closing: Vec<u64>,
    /// Pictures that came while something moved: loading them would hold it up.
    later: HashMap<u64, Picture>,
    hot: Option<Spot>,
    /// Where the pointer is. What's under it changes while it rests.
    pointer: Option<(f64, f64)>,
    press: Option<Spot>,
    drag: Option<Drag>,
    feel: Feel<Spot>,
    open: bool,
    start: Start,
    /// The windows are being read, and there is something new to read.
    reading: bool,
    stale: bool,
    retry: u64,
    /// How far it's open.
    opening: Spring,
    veil: f64,
    /// The card in the middle, and where the ring around it is in the grid and the ribbon.
    at: Spring,
    ring: Place,
    /// Two fingers hold it between cards.
    held: bool,
    hand: Hand,
    flights: Vec<Flight>,
    /// A window is being moved: what's read meanwhile may not know yet.
    sending: bool,
    /// The workspace the compositor was last sent to and when, until it tells it's there.
    asked: Option<(Key, i64)>,
    /// Counts what moved the cards, so only the last of it is followed.
    moves: u64,
    /// Counts openings and closings, so what waits for one leaves the next alone.
    turn: u64,
    turned: i64,
    /// Nothing moves, and the windows are pictured as often as they're to be.
    lively: bool,
    /// The visible range changed during a gesture, or a one-shot capture arrived.
    retarget: bool,
    scroll: f64,
    /// The notch and the dock are over it.
    lifted: bool,
    ticking: bool,
}

/// The widgets and icons on the desktop.
enum Desk {
    Still(gdk::Texture),
    Live(gsk::RenderNode),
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
        while let Some(turn) = weak.upgrade().and_then(|st| {
            let mut s = st.borrow_mut();
            std::mem::take(&mut s.stale).then_some(s.turn)
        }) {
            let first = weak.upgrade().is_some_and(|st| st.borrow().cards.is_empty());
            let windows = gio::spawn_blocking(move || {
                let windows = kit::wm::placed();
                crate::winshot::able();
                // They don't change while it's open.
                (windows, first.then(kit::wm::edges::edges))
            }).await;
            let Some(st) = weak.upgrade().filter(|st| st.borrow().open) else { break };
            // It's read again once the window is there.
            let current = {
                let s = st.borrow();
                s.turn == turn && !s.sending
            };
            if let Ok((windows, edges)) = windows
                && current
            {
                let first = st.borrow().cards.is_empty();
                if let Some(edges) = edges {
                    st.borrow_mut().edges = edges;
                    blur_behind(&st);
                    desktop(&st);
                }
                if load(&st, windows, !first) {
                    kick(&st);
                }
                if first {
                    let weak = Rc::downgrade(&st);
                    glib::timeout_add_local_once(WAIT, move || {
                        if let Some(st) = weak.upgrade().filter(|st| st.borrow().turn == turn) {
                            begin(&st, true);
                        }
                    });
                    begin(&st, false);
                }
            }
        }
        if let Some(st) = weak.upgrade() {
            st.borrow_mut().reading = false;
        }
    });
}

/// Takes in what's on the desktop, and goes on with that until the overview is gone if it's to move.
fn desktop(st: &Shared) {
    const STILL: Duration = Duration::from_millis(1000);
    /// What one takes in microseconds, and how often there's one then: nearly every frame of a quick
    /// screen, and fewer the longer they take. The last is how many while the cards move.
    const PACE: [(u128, i64, i64); 3] = [(1_500, 8_333, 16_667), (4_000, 16_667, 33_333), (u128::MAX, 33_333, i64::MAX)];
    /// Snow gains nothing from more.
    const SNOW: i64 = 16_667;
    let (paint, live) = {
        let s = st.borrow();
        if s.style == Style::Ribbon {
            return;
        }
        (s.paint.clone(), s.live_desk)
    };
    // All over the screen: nobody sees the ones under it.
    crate::deskview::hand_over(&st.borrow().output, true);
    take_desktop(st);
    if !live {
        return;
    }
    let moves = |s: &State| s.app.media.borrow().playing || crate::snow::on(&s.output).is_some();
    let there = |s: &State| s.open || !s.cards.is_empty();
    let weak = Rc::downgrade(st);
    if !moves(&st.borrow()) {
        glib::timeout_add_local_once(STILL, move || {
            if let Some(st) = weak.upgrade().filter(|st| there(&st.borrow())) {
                desktop(&st);
            }
        });
        return;
    }
    // In step with the screen.
    st.borrow_mut().pulse = true;
    let (ticks, took) = (std::cell::Cell::new(0i64), std::cell::Cell::new(0u128));
    paint.add_tick_callback(move |_, clock| {
        let Some(st) = weak.upgrade().filter(|st| st.try_borrow().is_ok_and(|s| there(&s))) else { return glib::ControlFlow::Break };
        let now = clock.frame_time();
        // As it was until it's open: enough else goes on by then.
        let opens = {
            let s = st.borrow();
            s.open && (s.start != Start::Started || !s.opening.within(now, 0.01))
        };
        if opens {
            return glib::ControlFlow::Continue;
        }
        let (_, rest, moving) = PACE.into_iter().find(|p| took.get() < p.0).unwrap_or(PACE[2]);
        let gap = match st.borrow() {
            s if s.moving(now) => moving,
            s if s.app.media.borrow().playing => rest,
            _ => rest.max(SNOW),
        };
        // Every so many of the screen's frames, evenly.
        let screen = clock.refresh_info(now).0.max(1);
        ticks.set(ticks.get() + 1);
        if ticks.get() < (gap.saturating_add(screen / 2) / screen).max(1) {
            return glib::ControlFlow::Continue;
        }
        ticks.set(0);
        if !moves(&st.borrow()) {
            st.borrow_mut().pulse = false;
            let weak = Rc::downgrade(&st);
            glib::idle_add_local_once(move || {
                if let Some(st) = weak.upgrade() {
                    desktop(&st);
                }
            });
            return glib::ControlFlow::Break;
        }
        let begun = std::time::Instant::now();
        take_desktop(&st);
        // One that took long by chance doesn't slow it down.
        took.set((took.get() * 7 + begun.elapsed().as_micros()) / 8);
        glib::ControlFlow::Continue
    });
}

/// Takes the desktop as it is now: as one picture to keep, or as what its widgets just drew. Making a
/// picture waits for the graphics card, which is too long to do with every frame.
fn take_desktop(st: &Shared) {
    let (renderer, output, size, scale, live) = {
        let s = st.borrow();
        (s.paint.native().and_then(|n| n.renderer()), s.output.clone(), (s.screen.w, s.screen.h), s.window.scale_factor().max(1), s.live_desk)
    };
    let desk = if live {
        crate::deskview::node(&output, size, true).map(Desk::Live)
    } else {
        renderer.and_then(|r| crate::deskview::picture(&r, &output, size, scale)).map(Desk::Still)
    };
    let mut s = st.borrow_mut();
    s.desk = desk;
    s.paint.queue_draw();
}

/// Has the wallpaper blurred as the compositor does, where that hasn't been done yet.
fn blur_behind(st: &Shared) {
    type Done = (std::sync::Arc<crate::wallpaper::Plain>, kit::wm::blur::Blur, f64, gdk::Texture);
    thread_local!(static DONE: RefCell<Option<Done>> = const { RefCell::new(None) });
    let (plain, blur, across) = {
        let s = st.borrow();
        let (Some(blur), Some(plain)) = (s.edges.blur, s.app.wallpapers.plain(&s.output)) else { return };
        (plain, blur, s.screen.w * f64::from(s.window.scale_factor().max(1)))
    };
    let done = DONE.with_borrow(|d| d.as_ref().filter(|d| std::sync::Arc::ptr_eq(&d.0, &plain) && d.1 == blur && d.2 == across).map(|d| d.3.clone()));
    if done.is_some() {
        st.borrow_mut().behind = done;
        return;
    }
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        let source = plain.clone();
        let Ok(texture) = gio::spawn_blocking(move || source.behind(blur, across)).await else { return };
        DONE.set(Some((plain, blur, across, texture.clone())));
        if let Some(st) = weak.upgrade() {
            st.borrow_mut().behind = Some(texture);
            kick(&st);
        }
    });
}

fn show(app: &Rc<App>, style: Style, output: Option<String>) {
    let Some(monitor) = crate::screens::for_output(output.as_deref()) else { return };
    let output = kit::screens::name(&monitor);
    let closing = ONE.with(|one| one.borrow().clone());
    if let Some(old) = closing {
        // One that is still closing turns back, or makes room.
        let same = old.try_borrow().is_ok_and(|s| s.output == output && s.style == style && !s.cards.is_empty() && s.start == Start::Started);
        if same {
            return reopen(&old);
        }
        end(&old);
    }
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
    refresh(&st);
    if style != Style::Ribbon {
        crate::dock::sink();
    }
    window.present();
    keep_corners(&st);
    watch(&st);
}

/// Reads the windows every so often while it's open: those that move or change size don't say so.
fn watch(st: &Shared) {
    let (weak, turn) = (Rc::downgrade(st), st.borrow().turn);
    glib::timeout_add_local(AGAIN, move || {
        let Some(st) = weak.upgrade().filter(|st| st.try_borrow().is_ok_and(|s| s.open && s.turn == turn)) else { return glib::ControlFlow::Break };
        if st.borrow().start == Start::Started {
            refresh(&st);
        }
        glib::ControlFlow::Continue
    });
}

/// Opens again what was closing, from where it is.
fn reopen(st: &Shared) {
    {
        let mut s = st.borrow_mut();
        let now = App::now();
        // A window may have become private while the closing animation ran.
        let app = s.app.clone();
        for hidden in app.running.borrow().iter().filter(|w| w.private) {
            if let Some(w) = s.cards.iter_mut().flat_map(|c| &mut c.windows).find(|w| w.id == hidden.id) {
                (w.private, w.picture, w.small) = (true, None, None);
            }
        }
        s.live = None;
        s.closing.clear();
        s.open = true;
        s.turn += 1;
        s.lively = false;
        let ms = if s.style == Style::Ribbon { RIBBON_MS.0 } else { OPEN_MS };
        s.opening.go(1.0, now, ms);
        s.window.set_keyboard_mode(KeyboardMode::Exclusive);
        if !s.lifted && (s.style != Style::Ribbon || !s.app.covered(&s.output)) {
            s.lifted = true;
            lift(&s.app, s.style, &s.output, true);
        }
    }
    keep_corners(st);
    refresh(st);
    watch(st);
    kick(st);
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
        if !s.open || s.start != Start::Waiting { return; }
        let niri = compositor::niri_running();
        // What lies under a fullscreen window isn't pictured.
        let seen = s.cards.iter().filter(|c| c.active).all(|c| {
            let full = c.windows.iter().any(|w| s.fills(w));
            c.windows.iter().all(|w| {
                w.private || full && !s.fills(w) || !niri && w.off(s.screen.w, s.screen.h) || !s.frame.in_view(w.place.target(), 0.0)
                    || if s.style == Style::Ribbon { w.small.is_some() } else { w.picture.is_some() }
            })
        });
        if !anyway && !seen {
            return;
        }
        s.start = Start::Warming(0);
    }
    kick(st);
}

/// Takes in the workspaces and `windows`. With `keep` a workspace that went away stays, empty, as
/// in the panel.
fn load(st: &Shared, mut windows: Vec<kit::wm::Win>, keep: bool) -> bool {
    let mut s = st.borrow_mut();
    let s = &mut *s;
    let app = s.app.clone();
    let now = App::now();
    let scale = s.window.scale_factor().max(1);
    let niri = compositor::niri_running();
    let mut plans = spaces::card_list(&app.spaces.borrow(), &s.output, niri, app.prefs.borrow().spaces_always, MOST);
    if keep && !s.cards.is_empty() {
        let old: Vec<(Target, u64)> = s.cards.iter().map(|c| (c.target, c.idx)).collect();
        let elsewhere: Vec<u64> = app.spaces.borrow().iter().filter(|sp| !niri && sp.output != s.output).map(|sp| sp.idx).collect();
        plans = spaces::steady(&old, plans, MOST, &elsewhere);
        plans.sort_by_key(|p| p.idx);
    }
    let (middle, was_active) = (s.cards.get(s.middle()).map(key), s.cards.iter().find(|c| c.active).map(key));
    // Drawn bottom first: tiled, then fullscreen, then floating, the last used of each on top.
    windows.sort_by_key(|w| (w.floating, w.fullscreen, w.front, w.stamp));
    let (sw, sh) = (s.screen.w, s.screen.h);
    let top = app.header();
    let room = if s.style == Style::Ribbon {
        [0.0, top, 0.0, 0.0]
    } else {
        let [left, right, bottom] = crate::dock::cover(&s.output);
        [left, top, right, bottom]
    };
    let gap = windows.iter().find_map(|w| w.column_gap).unwrap_or(s.column_gap);
    if keep && (s.live.is_some() || !crate::winshot::able()) && s.room == room && s.scale == scale && s.column_gap == gap
        && plans.len() == s.cards.len() && plans.iter().zip(&s.cards).all(|(p, c)| c.unchanged(p, &windows, s.screen))
    {
        return false;
    }
    (s.room, s.scale, s.column_gap) = (room, scale, gap);
    // Where each card was, for windows that are on another now.
    let was = s.look(now, true);
    let before: HashMap<u64, (Key, Rect)> = s.cards.iter().enumerate().flat_map(|(i, c)| c.windows.iter().map(move |w| (w.id, (i, key(c))))).map(|(id, (i, from))| (id, (from, s.frame.card(i, was)))).collect();
    let mut old: HashMap<u64, Shot> = s.cards.drain(..).flat_map(|c| c.windows).map(|w| (w.id, w)).collect();
    for plan in plans {
        let mine: Vec<&kit::wm::Win> = windows.iter().filter(|w| plan.target == Target::Id(w.space)).collect();
        let (scrolls, front) = (mine.iter().any(|w| w.scrolls), front(&windows, plan.target));
        let windows = mine.into_iter().map(|w| {
            let rect = on_screen(w, s.screen);
            match old.remove(&w.id).filter(|shot| shot.stable == w.stable && shot.app_id == w.app_id) {
                Some(mut shot) => {
                    shot.title = w.title.clone();
                    (shot.private, shot.front) = (w.private, front == Some(w.id));
                    (shot.floating, shot.cell) = (w.floating, w.cell);
                    if w.private {
                        // This may be seen where the window itself isn't to be.
                        (shot.picture, shot.small) = (None, None);
                    }
                    shot.rect = rect;
                    shot
                }
                None => Shot { id: w.id, app_id: w.app_id.clone(), title: w.title.clone(), stable: w.stable.clone(), name: app.apps.display_name(&w.app_id), private: w.private, floating: w.floating, cell: w.cell, rect, front: front == Some(w.id), past: (1.0, 1.0), lean: (0.5, 0.5), place: Place::still(rect), slot: rect, icon: draw::app_icon(&app.apps, &w.app_id, ICON as i32, scale), picture: None, small: crate::kept::of(w.id, &w.stable, &w.app_id).filter(|_| !w.private) },
            }
        });
        s.cards.push(Card { target: plan.target, idx: plan.idx, active: plan.active, scrolls, windows: windows.collect() });
    }
    // See `over_all`.
    let layer = if over_all(s) { Layer::Overlay } else { Layer::Top };
    if s.window.layer() != layer {
        s.window.set_layer(layer);
    }
    s.frame = Frame::new(s.style, sw, sh, room, s.cards.len(), s.size, s.strip);
    let last = s.cards.len().saturating_sub(1) as f64;
    if !keep {
        s.at.set(s.cards.iter().position(|c| c.active).unwrap_or(0) as f64);
        s.ring = Place::still(s.frame.cell(s.at.target()));
    } else {
        // One that came before the card in the middle moves it along.
        let place = |of: Option<Key>| s.cards.iter().position(|c| Some(key(c)) == of).map(|i| i as f64);
        let (middle, active) = (place(middle), s.cards.iter().find(|c| c.active).map(key));
        if let Some(i) = middle {
            s.at.shift(i - s.at.target().round());
        }
        // The compositor went to another workspace, by its own keys say: this goes along. Not where
        // it was sent from here: the cards may be further on by now.
        let sent = s.sent(now).is_some();
        if s.asked.is_some_and(|a| Some(a.0) == active) {
            s.asked = None;
        }
        if let Some(i) = place(active).filter(|_| active != was_active && !sent) {
            s.aim(i, now, None);
        } else if s.at.target() > last {
            s.aim(last, now, None);
        } else {
            s.aim(s.at.target(), now, None);
        }
    }
    let look = s.look(now, true);
    for i in 0..s.cards.len() {
        let (to, on) = (key(&s.cards[i]), s.frame.card(i, look));
        for w in &mut s.cards[i].windows {
            match before.get(&w.id) {
                // From the card it was on, as it is on the screen.
                Some((from, was)) if *from != to => w.place.recount(((on.x - was.x) * sw / was.w, (on.y - was.y) * sw / was.w), on.w / was.w),
                _ => {}
            }
        }
        s.arrange(i, now, |w| !before.contains_key(&w.id));
    }
    if let Some(id) = s.hot.and_then(Spot::window).filter(|id| s.shot(*id).is_none()) {
        s.hot = s.hot.filter(|h| h.window() != Some(id));
    }
    if s.drag.as_ref().is_some_and(|d| s.shot(d.window).is_none()) {
        s.drag = None;
    }
    s.later.retain(|id, _| s.cards.iter().any(|c| c.windows.iter().any(|w| w.id == *id && !w.private)));
    s.retarget = false;
    let wants = s.wants();
    match &s.live {
        Some(live) => live.ask(wants),
        None if crate::winshot::able() => {
            let live = Live::new(wants);
            listen(st, &live, s.turn);
            s.live = Some(live);
        }
        None => {}
    }
    true
}

/// The windows tiled in columns, where they are at `rects`.
fn tiles(windows: &[Shot], rects: &[Rect]) -> Vec<order::Tile> {
    windows.iter().zip(rects).filter_map(|(w, &rect)| Some(order::Tile { id: w.id, cell: w.cell?, rect })).collect()
}

/// Where `w` is on `screen`, from its corner.
fn on_screen(w: &kit::wm::Win, screen: Rect) -> Rect {
    w.rect.map_or(Rect { x: 0.0, y: 0.0, ..screen }, |(x, y, w, h)| Rect { x: x - screen.x, y: y - screen.y, w, h })
}

/// Whether it has to be on the highest layer, to be over fullscreen apps. On niri what came to a
/// layer first stays under what came later, so the notch and the dock rise over it only from
/// there: without such an app it stays below.
fn over_all(s: &State) -> bool {
    !compositor::niri_running() || s.cards.iter().flat_map(|c| &c.windows).any(|w| s.fills(w))
}

type Leans = HashMap<(String, (i32, i32)), (f64, f64)>;

thread_local! {
    /// See [`Shot::lean`], by app and how much larger its pictures are.
    static LEANS: RefCell<Leans> = RefCell::default();
}

/// How a window lies in its picture, `more` pixels larger than it. The compositor doesn't tell:
/// it's looked for once for each app, in a `full` picture, along two lines through the middle.
fn lean(renderer: Option<gsk::Renderer>, texture: &gdk::Texture, app_id: &str, more: (i32, i32), full: bool) -> (f64, f64) {
    const MIDDLE: (f64, f64) = (0.5, 0.5);
    let key = (app_id.to_string(), more);
    if let Some(known) = LEANS.with_borrow(|l| l.get(&key).copied()) {
        return known;
    }
    let Some(renderer) = renderer.filter(|r| full && r.is_realized()) else { return MIDDLE };
    let (w, h) = (texture.width() as f32, texture.height() as f32);
    let node = gsk::TextureNode::new(texture, &graphene::Rect::new(0.0, 0.0, w, h));
    let along = |line: graphene::Rect, more: i32| {
        let line = renderer.render_texture(&node, Some(&line));
        let (w, h) = (line.width() as usize, line.height() as usize);
        let mut pixels = vec![0; w * h * 4];
        line.download(&mut pixels, w * 4);
        let (before, after) = solid(&pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<_>>())?;
        ((before + after) as i32 - more).abs().le(&4).then(|| before as f64 / (before + after).max(1) as f64)
    };
    let found = (along(graphene::Rect::new(0.0, (h / 2.0).floor(), w, 1.0), more.0).unwrap_or(0.5), along(graphene::Rect::new((w / 2.0).floor(), 0.0, 1.0, h), more.1).unwrap_or(0.5));
    LEANS.with_borrow_mut(|l| l.insert(key, found));
    found
}

fn listen(st: &Shared, live: &Live, turn: u64) {
    let pictures = live.pictures.clone();
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        while let Ok(p) = pictures.recv().await {
            let Some(st) = weak.upgrade() else { return };
            let first = {
                let mut s = st.borrow_mut();
                if !s.open {
                    // Only this opening's last requests may finish during the zoom.
                    if s.live.as_ref().is_none_or(|live| !live.pictures.same_channel(&pictures)) { return; }
                    s.finish_picture(p);
                    continue;
                }
                if s.turn != turn { return; }
                let Some(w) = s.shot(p.id).filter(|w| !w.private) else { continue };
                let first = if p.small { w.small.is_none() } else { w.picture.is_none() };
                if first && s.style.single() && (!p.small || compositor::niri_running()) {
                    s.retarget = true;
                }
                if p.small && s.style == Style::Grid {
                    s.later.remove(&p.id);
                }
                // Loading one from memory can hold up a frame: only the first ones may.
                if p.quick() || first && (s.start != Start::Started || s.style.single()) {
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
    pointer.connect_enter(move |_, x, y| {
        if let Some(st) = weak.upgrade()
            && let Ok(mut s) = st.try_borrow_mut()
        {
            s.pointer = Some((x, y));
        }
    });
    let weak = Rc::downgrade(st);
    pointer.connect_leave(move |_| {
        if let Some(st) = weak.upgrade()
            && let Ok(mut s) = st.try_borrow_mut()
        {
            s.pointer = None;
        }
    });
    let weak = Rc::downgrade(st);
    pointer.connect_motion(move |c, x, y| {
        let Some(st) = weak.upgrade() else { return };
        {
            let Ok(mut s) = st.try_borrow_mut() else { return };
            s.pointer = Some((x, y));
            // It moves under a still pointer while it opens.
            if s.drag.is_some() || !s.open || !s.opening.within(App::now(), 0.02) {
                return;
            }
            let at = s.spot(x, y);
            if s.hot == at {
                return;
            }
            s.point(at);
            s.paint.set_cursor_from_name(at.map(|_| "pointer"));
        }
        if c.current_event_state().contains(gdk::ModifierType::SUPER_MASK) {
            take_keys(&st);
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
            s.feel.press(p, App::now());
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
            let now = App::now();
            if let Some(d) = s.drag.as_mut() {
                d.hand.moved((at.0 - d.at.0, at.1 - d.at.1), now);
                d.at = at;
                s.seek(now);
            } else {
                let Some(Spot::Window(window)) = s.press.filter(|_| s.open && dx.hypot(dy) >= 8.0) else { return };
                let mut grown = Spring::still(0.0);
                grown.go(1.0, now, span(0.0, 1.0));
                s.drag = Some(Drag { window, over: None, from: (x, y), at, grown, hand: Hand::default() });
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
            s.feel.release(App::now());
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
        let (by, fingers) = (if dx.abs() > dy.abs() { dx } else { dy }, c.unit() == gdk::ScrollUnit::Surface);
        let across = dx.abs() > dy.abs() || c.current_event_state().contains(gdk::ModifierType::SHIFT_MASK);
        if across && st.borrow().style == Style::Column {
            panned(&st, by, fingers);
        } else {
            scrolled(&st, by, fingers);
        }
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

/// Moves the windows of the card in the middle across, along with two fingers or a good part of
/// the screen at a time.
fn panned(st: &Shared, by: f64, fingers: bool) {
    {
        let mut s = st.borrow_mut();
        if !s.open || s.cards.is_empty() {
            return;
        }
        let (i, now) = (s.middle(), App::now());
        let by = if fingers { by * s.screen.w / s.frame.card.w } else { by * s.screen.w * 0.4 };
        s.pan(i, -by, None);
        s.arrange(i, now, |_| fingers);
        s.point(None);
    }
    kick(st);
}

/// A wheel turns one card at a time; two fingers move them along.
fn scrolled(st: &Shared, by: f64, fingers: bool) {
    let now = App::now();
    let mut s = st.borrow_mut();
    if !s.open || s.cards.is_empty() {
        return;
    }
    let last = (s.cards.len() - 1) as f64;
    if fingers {
        if !std::mem::replace(&mut s.held, true) {
            s.hand = Hand::default();
        }
        let by = by / (s.frame.step() * if s.style == Style::Column { 1.0 } else { 0.6 });
        s.hand.moved((by, 0.0), now);
        let at = s.at.value(now);
        // Past the ends it gives less and less.
        let past = (-at).max(at - last).max(0.0);
        let was = s.middle();
        s.at.set((at + by * (1.0 - past * 4.0).max(0.1)).clamp(-0.25, last + 0.25));
        s.retarget |= s.middle() != was;
        if !s.style.single() {
            s.ring = Place::still(s.frame.cell(s.at.target()));
        }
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

/// The fingers are off: on at their speed, to the card that leads to.
fn rest(st: &Shared) {
    {
        let mut s = st.borrow_mut();
        if !std::mem::take(&mut s.held) {
            return;
        }
        let now = App::now();
        let (speed, last) = (s.hand.let_go(now).0, s.cards.len().saturating_sub(1) as f64);
        let to = (s.at.target() + speed * CARRY).round().clamp(0.0, last);
        s.aim(to, now, Some(speed));
    }
    kick(st);
    follow(st);
}

/// Brings the card `to` to the middle.
fn slide(st: &Shared, to: usize) {
    {
        let mut s = st.borrow_mut();
        s.aim(to as f64, App::now(), None);
        s.point(None);
    }
    kick(st);
    follow(st);
}

/// Sends the compositor to the workspace in the middle once the cards rest there.
fn follow(st: &Shared) {
    let (weak, moves, turn) = {
        let mut s = st.borrow_mut();
        s.moves += 1;
        (Rc::downgrade(st), s.moves, s.turn)
    };
    glib::timeout_add_local(FOLLOW, move || {
        let Some(st) = weak.upgrade().filter(|st| st.try_borrow().is_ok_and(|s| s.open && !s.held && s.moves == moves && s.turn == turn)) else { return glib::ControlFlow::Break };
        // Not under moving cards: going there is a lot at once for the compositor and the rest of
        // the shell.
        if !st.borrow().at.within(App::now(), 0.01) {
            return glib::ControlFlow::Continue;
        }
        let at = st.borrow().middle();
        send_to(&st, at);
        glib::ControlFlow::Break
    });
}

/// Sends the compositor to the workspace of the card `i`; false if it's there or on its way. Sent
/// to the one it's on, it may go back to the one before.
fn send_to(st: &Shared, i: usize) -> bool {
    let (target, output) = {
        let mut s = st.borrow_mut();
        let now = App::now();
        let Some(c) = s.cards.get(i) else { return false };
        let (target, key) = (c.target, key(c));
        if s.sent(now).or_else(|| s.cards.iter().find(|c| c.active).map(self::key)) == Some(key) {
            return false;
        }
        s.asked = Some((key, now));
        (target, s.output.clone())
    };
    spaces::send(move || match target {
        Target::Id(id) => compositor::focus_space(id),
        Target::Index(idx) => {
            kit::wm::focus_space_index(idx, &output);
        }
    });
    true
}

fn press_key(st: &Shared, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
    let (middle, n, hot) = {
        let s = st.borrow();
        (s.middle(), s.cards.len(), s.hot.and_then(Spot::window))
    };
    if n == 0 {
        if matches!(key, gdk::Key::Escape | gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space) {
            close(st, 0);
        }
        return glib::Propagation::Stop;
    }
    let step = |by: i64| slide(st, (middle as i64 + by).clamp(0, n as i64 - 1) as usize);
    match key {
        gdk::Key::Escape => back(st),
        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => match hot {
            Some(id) => pick(st, id),
            None => go(st, middle),
        },
        gdk::Key::Tab | gdk::Key::Page_Down => step(1),
        gdk::Key::ISO_Left_Tab | gdk::Key::Page_Up => step(-1),
        gdk::Key::Left | gdk::Key::Right | gdk::Key::Up | gdk::Key::Down if !st.borrow().style.single() => {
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
            let (next, along) = {
                let s = st.borrow();
                // The way the workspaces lie.
                let along = if s.style == Style::Column { way.1 } else { way.0 };
                let all: Vec<(u64, Rect)> = s.cards.get(middle).map(|c| c.windows.iter().map(|w| (w.id, w.place.target())).collect()).unwrap_or_default();
                let next = match hot.and_then(|id| all.iter().find(|w| w.0 == id)) {
                    Some(&(_, from)) => toward(from, &all, way),
                    // The first press starts at the window used last.
                    None if along == 0.0 || n == 1 => s.latest(middle),
                    None => None,
                };
                (next, along)
            };
            match next {
                Some(id) => {
                    {
                        let mut s = st.borrow_mut();
                        s.point(Some(Spot::Window(id)));
                        if s.style == Style::Column {
                            s.pan(middle, 0.0, Some(id));
                            s.arrange(middle, App::now(), |_| false);
                        }
                    }
                    kick(st);
                }
                // Past the last window on that side the next workspace follows.
                None if along != 0.0 => step(along as i64),
                None => {}
            }
        }
        gdk::Key::Super_L | gdk::Key::Super_R | gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Control_L | gdk::Key::Control_R => {
            take_keys(st);
            return glib::Propagation::Proceed;
        }
        gdk::Key::Delete => {
            let meant = st.borrow().meant();
            if let Some(id) = meant {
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

/// niri's shortcuts are for the window it has focused: as soon as one may follow, that's the one
/// under the pointer. Hyprland leaves them to `shortcut`, as it focuses none while this is open.
fn take_keys(st: &Shared) {
    if !compositor::niri_running() {
        return;
    }
    let meant = st.try_borrow().ok().filter(|s| s.open && s.drag.is_none()).and_then(|s| s.meant());
    if let Some(id) = meant {
        spaces::send(move || compositor::focus(id));
    }
}

/// A shortcut for windows pressed on Hyprland while it's open: it's for the one under the pointer.
pub fn shortcut(act: Win) {
    let Some(st) = opened() else { return };
    let arrow = match act {
        Win::Focus(Dir::Left) | Win::StepWindow(..=0) => Some(gdk::Key::Left),
        Win::Focus(Dir::Right) | Win::StepWindow(_) => Some(gdk::Key::Right),
        Win::Focus(Dir::Up) => Some(gdk::Key::Up),
        Win::Focus(Dir::Down) => Some(gdk::Key::Down),
        _ => None,
    };
    if let Some(key) = arrow {
        press_key(&st, key, gdk::ModifierType::empty());
        return;
    }
    let (id, on, beside, floating) = {
        let s = st.borrow();
        let Some(id) = s.meant().filter(|_| s.drag.is_none()) else { return };
        let Some(on) = s.cards.iter().position(|c| c.windows.iter().any(|w| w.id == id)) else { return };
        let beside = match act {
            Win::Move(d) => s.beside(on, id, d),
            _ => None,
        };
        (id, on, beside, s.shot(id).is_some_and(|w| w.floating))
    };
    // The workspace of the card `by` further on.
    let next = |by: i64| usize::try_from(on as i64 + by).ok().and_then(|i| st.borrow().cards.get(i).map(|c| c.idx));
    let to = match act {
        Win::ToWorkspace(n) => Some(u64::from(n)),
        Win::MoveStepWorkspace(by) => next(by.into()),
        Win::Move(d) if beside.is_none() && !floating => next(if matches!(d, Dir::Left | Dir::Up) { -1 } else { 1 }).filter(|_| kit::keybinds::crosses(d, kit::keybinds::spaces_across())),
        _ => None,
    };
    match (act, beside, to) {
        (_, _, Some(idx)) => carry(&st, id, idx),
        (Win::Move(_), Some(other), _) => run(&st, move || kit::wm::swap(id, other)),
        (Win::Move(_), None, _) if !floating => {}
        (Win::ToWorkspace(_) | Win::MoveStepWorkspace(_), ..) => {}
        _ => run(&st, move || kit::wm::act_on(id, act)),
    }
}

/// Moves the window `id` to the workspace `idx` and goes along.
fn carry(st: &Shared, id: u64, idx: u64) {
    let (target, output) = {
        let mut s = st.borrow_mut();
        let card = s.cards.iter().find(|c| c.idx == idx);
        if card.is_some_and(|c| c.windows.iter().any(|w| w.id == id)) {
            return;
        }
        let target = card.map_or(Target::Index(idx), |c| c.target);
        s.sending = true;
        (target, s.output.clone())
    };
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        let on = output.clone();
        let _ = gio::spawn_blocking(move || match target {
            Target::Id(space) => kit::wm::move_to_space(id, space),
            Target::Index(idx) => kit::wm::move_to_space_index(id, idx, &on),
        })
        .await;
        let Some(st) = weak.upgrade() else { return };
        st.borrow_mut().sending = false;
        if !st.borrow().open {
            return;
        }
        let at = st.borrow().cards.iter().position(|c| c.idx == idx);
        match at {
            Some(at) => slide(&st, at),
            // It has a card once the compositor is there.
            None => spaces::send(move || {
                kit::wm::focus_space_index(idx, &output);
            }),
        }
        again(&weak);
    });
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
        Some(Spot::Card(i)) if all => go(st, i),
        Some(Spot::Card(i) | Spot::Mini(i)) if i == middle => go(st, i),
        Some(Spot::Card(i) | Spot::Mini(i)) => slide(st, i),
        None => back(st),
    }
}

/// Closes the window `id`; the others take its room.
fn shut(st: &Shared, id: u64) {
    run(st, move || kit::wm::close(id));
}

/// Has the compositor do something to its windows, and reads what came of it.
fn run(st: &Shared, what: impl FnOnce() -> bool + Send + 'static) {
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        let _ = gio::spawn_blocking(what).await;
        again(&weak);
    });
}

/// Reads again once the compositor has had time to act, and once more for slow apps.
fn again(st: &std::rc::Weak<RefCell<State>>) {
    let Some(current) = st.upgrade() else { return };
    let request = {
        let mut s = current.borrow_mut();
        s.retry += 1;
        (s.turn, s.retry)
    };
    for ms in [20, 120, 600] {
        let weak = st.clone();
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if let Some(st) = weak.upgrade().filter(|st| {
                let s = st.borrow();
                s.open && (s.turn, s.retry) == request
            }) {
                refresh(&st);
            }
        });
    }
}

/// A dragged window let go at a point: it goes to the workspace there, or back to its place, from
/// the hand and at its speed.
fn let_go(st: &Shared, at: (f64, f64)) {
    let to = {
        let mut s = st.borrow_mut();
        let s = &mut *s;
        s.paint.set_cursor_from_name(None);
        let now = App::now();
        let to = s.drop_at(at);
        let lifted = s.lifted_rect(now);
        let (Some(d), Some(r)) = (s.drag.take(), lifted) else { return };
        let Some(from) = s.cards.iter().position(|c| c.windows.iter().any(|w| w.id == d.window)) else { return };
        let to = to.unwrap_or(from);
        let (across, n, look) = (s.screen.w, s.cards.len(), s.look(now, true));
        let Some(i) = s.cards[from].windows.iter().position(|w| w.id == d.window) else { return };
        let mut shot = s.cards[from].windows.remove(i);
        let over = d.over;
        if let Some(Over::Swap(other)) = over
            && let Some(other) = s.cards[from].windows.iter_mut().find(|w| w.id == other)
        {
            std::mem::swap(&mut shot.rect, &mut other.rect);
        }
        let on = s.frame.card(to, look);
        let (k, speed) = (across / on.w, d.hand.let_go(now));
        // It's there at once, before the compositor has it: the others make room as it comes.
        shot.place = Place::still(Rect { x: (r.x - on.x) * k, y: (r.y - on.y) * k, w: r.w * k, h: r.h * k });
        let into = s.frame.mini(to, n).filter(|m| to != from && m.contains(at.0, at.1));
        if let Some(m) = into {
            let k = m.w / across;
            let mut place = Place::still(r);
            place.throw(Rect { x: m.x + shot.rect.x * k, y: m.y + shot.rect.y * k, w: shot.rect.w * k, h: shot.rect.h * k }, now, across, speed);
            s.flights.push(Flight { window: d.window, place });
        }
        let id = shot.id;
        if to == from { s.cards[to].windows.insert(i, shot) } else { s.cards[to].windows.push(shot) }
        if let Some(Over::Row(card, at)) = over {
            // As it's going to be, until the compositor tells.
            let windows = &mut s.cards[card].windows;
            let Some(w) = windows.iter_mut().find(|w| w.id == id) else { return };
            if card != from {
                // Where it was there says nothing here.
                (w.cell, w.rect.x) = (Some((u64::MAX, 1)), f64::INFINITY);
            }
            let wide = w.rect.w;
            let rects: Vec<Rect> = windows.iter().map(|w| w.rect).collect();
            let row = order::put(&tiles(windows, &rects), id, wide, at, s.column_gap);
            for t in row {
                if let Some(w) = windows.iter_mut().find(|w| w.id == t.id) {
                    (w.cell, w.rect.x) = (Some(t.cell), t.rect.x);
                }
            }
        }
        // Into the strip it's the one that flies there that's seen.
        if to != from {
            s.arrange(from, now, |_| false);
        }
        s.arrange(to, now, |w| w.id == id && into.is_some());
        if into.is_none()
            && let Some(w) = s.cards[to].windows.iter_mut().find(|w| w.id == id)
        {
            let slot = w.place.target();
            w.place.throw(slot, now, across, (speed.0 * k, speed.1 * k));
        }
        s.sending = to != from || over.is_some();
        s.sending.then(|| (d.window, s.cards[to].target, s.output.clone(), over))
    };
    let Some((id, target, output, over)) = to else { return };
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        let _ = gio::spawn_blocking(move || match (over, target) {
            (Some(Over::Swap(other)), _) => kit::wm::swap(id, other),
            (Some(Over::Row(_, at)), Target::Id(space)) => kit::wm::put_column(id, space, at),
            (_, Target::Id(space)) => kit::wm::move_to_space(id, space),
            (_, Target::Index(idx)) => kit::wm::move_to_space_index(id, idx, &output),
        })
        .await;
        if let Some(st) = weak.upgrade() {
            st.borrow_mut().sending = false;
        }
        again(&weak);
    });
}

/// Closes onto the window `id`.
fn pick(st: &Shared, id: u64) {
    if compositor::niri_running() || st.borrow().goes_on(id) {
        return pick_scrolled(st, id);
    }
    let Some(at) = raise(st, id) else { return };
    compositor::hold_focus();
    close(st, at);
    spaces::send(move || compositor::focus_after_panel(id));
}

/// The same where the compositor scrolls to the window: it closes onto where that leaves it.
fn pick_scrolled(st: &Shared, id: u64) {
    let niri = compositor::niri_running();
    if !niri {
        // Hyprland focuses nothing under a panel that has the keyboard.
        compositor::hold_focus();
        st.borrow().window.set_keyboard_mode(KeyboardMode::None);
        kick(st);
    }
    let (weak, turn) = (Rc::downgrade(st), st.borrow().turn);
    glib::spawn_future_local(async move {
        let windows = gio::spawn_blocking(move || {
            if niri { compositor::focus(id) } else { compositor::focus_once_free(id) }
            kit::wm::placed()
        })
        .await;
        let Some(st) = weak.upgrade().filter(|st| st.borrow().open && st.borrow().turn == turn) else { return };
        {
            let mut s = st.borrow_mut();
            let screen = s.screen;
            for w in windows.iter().flatten() {
                if let Some(shot) = s.cards.iter_mut().flat_map(|c| &mut c.windows).find(|shot| shot.id == w.id) {
                    shot.rect = on_screen(w, screen);
                }
            }
        }
        match raise(&st, id) {
            Some(at) => {
                close(&st, at);
                if !niri {
                    spaces::send(move || compositor::focus_after_panel(id));
                }
            }
            None => st.borrow().window.set_keyboard_mode(KeyboardMode::Exclusive),
        }
    });
}

/// Brings the window `id` to the front of its card, and tells which that is.
fn raise(st: &Shared, id: u64) -> Option<usize> {
    let mut s = st.borrow_mut();
    let at = s.cards.iter().position(|c| c.windows.iter().any(|w| w.id == id))?;
    let windows = &mut s.cards[at].windows;
    let i = windows.iter().position(|w| w.id == id)?;
    let shot = windows.remove(i);
    windows.push(shot);
    windows.iter_mut().for_each(|w| w.front = w.id == id);
    Some(at)
}

/// Closes onto the card `i`.
fn go(st: &Shared, i: usize) {
    if i >= st.borrow().cards.len() {
        if st.borrow().cards.is_empty() { close(st, 0); }
        return;
    }
    close(st, i);
    send_to(st, i);
}

/// Closes onto the workspace in the middle, where the compositor is too.
fn back(st: &Shared) {
    let (at, away) = {
        let s = st.borrow();
        // Opened over the empty desktop, it goes back to that.
        (s.middle(), s.moves == 0 && s.cards.iter().all(|c| !c.active))
    };
    if away { close(st, at) } else { go(st, at) }
}

/// Closes onto the card `onto`.
fn close(st: &Shared, onto: usize) {
    {
        let mut s = st.borrow_mut();
        if !s.open {
            return;
        }
        let now = App::now();
        s.open = false;
        if s.start != Start::Started { s.start = Start::Waiting; }
        s.drag = None;
        s.later.clear();
        s.point(None);
        s.turn += 1;
        s.held = false;
        s.aim(onto as f64, now, None);
        if s.style == Style::Grid && s.opening.within(now, 0.02) {
            // All of it grows around the ring: one still on its way would bend the way there.
            s.ring = Place::still(s.frame.cell(onto as f64));
        }
        // The slide starts immediately. Give the destination up to the same
        // head start as on opening before its windows grow to screen size.
        if s.prepare_close(onto) {
            let (weak, turn) = (Rc::downgrade(st), s.turn);
            glib::timeout_add_local_once(WAIT, move || {
                let Some(st) = weak.upgrade() else { return };
                let mut s = st.borrow_mut();
                if !s.open && s.turn == turn && !s.closing.is_empty() {
                    s.zoom_out(App::now());
                }
            });
        } else {
            s.live = None;
            s.zoom_out(now);
        }
        // It's drawn until all is in place, and then it's the real desktop: fading over that on the
        // way shows both.
        s.veil = 0.0;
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
    let (weak, turn) = (Rc::downgrade(st), st.borrow().turn);
    glib::timeout_add_local_once(Duration::from_millis(motion::paced(CLOSE_MS as i64) as u64 * 2 + 300), move || {
        if let Some(st) = weak.upgrade().filter(|st| st.borrow().turn == turn) {
            end(&st);
        }
    });
}

/// Lets go of the window.
fn end(st: &Shared) {
    let (window, app, style, output, lifted) = {
        let mut s = st.borrow_mut();
        s.open = false;
        s.turn += 1;
        s.live = None;
        s.later.clear();
        s.cards.clear();
        draw::forget(&s.paint);
        (s.window.clone(), s.app.clone(), s.style, s.output.clone(), std::mem::take(&mut s.lifted))
    };
    let current = ONE.with(|one| one.borrow_mut().take_if(|o| Rc::ptr_eq(o, st)));
    if style != Style::Ribbon {
        crate::deskview::hand_over(&output, false);
    }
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
        s.redraw(App::now());
        if s.ticking {
            return;
        }
        s.ticking = true;
        s.paint.clone()
    };
    let weak = Rc::downgrade(st);
    paint.add_tick_callback(move |_, clock| {
        let Some(st) = weak.upgrade() else { return glib::ControlFlow::Break };
        let Ok(mut s) = st.try_borrow_mut() else { return glib::ControlFlow::Continue };
        let now = clock.frame_time();
        s.redraw(now);
        let open = s.open;
        if s.start.advance(open) {
            if s.start == Start::Warming(WARM) {
                // It's on the screen by now, still unseen.
                // Over a fullscreen app the ribbon comes alone.
                s.lifted = s.style != Style::Ribbon || !s.app.covered(&s.output);
                if s.lifted {
                    lift(&s.app, s.style, &s.output, true);
                }
            }
            if s.start == Start::Started {
                let ms = if s.style == Style::Ribbon { RIBBON_MS.0 } else { OPEN_MS };
                s.opening.go(1.0, now, ms);
            }
            return glib::ControlFlow::Continue;
        }
        s.flights.retain(|f| !f.place.settled(now));
        let moving = s.moving(now);
        if s.open && s.start == Start::Started && (s.lively == moving || s.retarget) {
            s.retarget = false;
            s.lively = !moving;
            if s.lively && s.style.single() {
                s.release_distant();
            }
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
            let (st, turn) = (st.clone(), st.borrow().turn);
            glib::idle_add_local_once(move || {
                if st.borrow().turn == turn {
                    end(&st);
                }
            });
        }
        glib::ControlFlow::Break
    });
}

impl Frame {
    /// A number key can jump past all prefetched neighbours. Include columns
    /// that return to the screen as the overview pan unwinds.
    fn destination(&self, card: &Card, niri: bool) -> Vec<Want> {
        if !self.style.single() { return Vec::new(); }
        // What lies under a fullscreen window isn't pictured: it would be waited for in vain.
        let fills = |w: &Shot| w.rect.w >= self.w && w.rect.h >= self.h;
        let full = card.windows.iter().any(fills);
        card.windows.iter().filter(|w| {
            !w.private && (!full || fills(w)) && (niri || !w.off(self.w, self.h)) && w.picture.is_none() && (self.in_view(w.slot, 0.0) || w.rect.x < self.w && w.rect.x + w.rect.w > 0.0)
        }).map(|w| w.want(Kind::Full, NOT_NOW, NOT_NOW)).collect()
    }

    /// The windows to picture: those in the middle and beside it more often.
    fn captures(&self, cards: &[Card], middle: usize, scale: i32, start: Start, lively: bool, niri: bool) -> Vec<Want> {
        let scale = f64::from(scale);
        let mut out = Vec::new();
        for (i, c) in cards.iter().enumerate() {
            let away = i.abs_diff(middle);
            for w in c.windows.iter().filter(|w| !w.private && (niri || !w.off(self.w, self.h))) {
                let mut ask = |priority, kind, gap, busy| {
                    let (gap, busy) = if lively { (gap, busy) } else { (NOT_NOW, NOT_NOW) };
                    out.push((priority, w.want(kind, gap, busy)));
                };
                match self.style {
                    Style::Ribbon => {
                        let width = (self.card.w.max(self.card.h) * scale).ceil() as usize;
                        ask(away, Kind::Mini(SMALL.max(width * 2)), GLANCE, CHANGING);
                    }
                    Style::Grid if start != Start::Started || !lively && w.picture.is_none() => {
                        ask(away, Kind::Full, NOT_NOW, NOT_NOW);
                    }
                    Style::Grid => {
                        let width = (self.card.w * scale * w.place.target().w / self.w).ceil() as usize;
                        ask(away, Kind::Grid(width.max(1)), GLANCE, CHANGING);
                    }
                    Style::Spread | Style::Column => {
                        let visible = self.in_view(w.slot, 0.0);
                        if away <= 1 && visible {
                            let gap = if away == 0 { MIDDLE } else { BESIDE };
                            ask(away, Kind::Full, gap, gap);
                            if lively || w.small.is_some() {
                                let glance = if away == 0 { MIDDLE * 7 } else { BESIDE * 4 };
                                ask(MOST, Kind::Probe(self.strip.map(|_| SMALL)), glance, glance);
                            }
                            continue;
                        }
                        if lively && w.picture.is_none() && (away == 2 && visible || away <= 1 && self.in_view(w.slot, self.w * 0.5)) {
                            ask(2, Kind::Full, NOT_NOW, NOT_NOW);
                        }
                        if self.strip.is_some() && (!niri || w.small.is_none()) {
                            let gap = if niri { NOT_NOW } else { ELSEWHERE };
                            ask(MOST + away, Kind::Mini(SMALL), gap, gap);
                        }
                    }
                }
            }
        }
        out.sort_by_key(|w| w.0);
        out.into_iter().map(|w| w.1).collect()
    }
}

impl State {
    fn new(app: &Rc<App>, style: Style, window: gtk::Window, paint: Paint, output: String, screen: Rect) -> Self {
        let prefs = crate::config::table();
        let (wallpaper, blurred) = (app.wallpapers.sharp(&output, screen.w, screen.h), app.wallpapers.blurred(&output));
        Self {
            app: app.clone(),
            style,
            window,
            paint,
            output,
            screen,
            size: Size::read(&prefs),
            strip: style.single() && kit::overview::strip(&prefs),
            frame: Frame::new(style, screen.w, screen.h, [0.0; 4], 1, Size::Large, false),
            room: [0.0; 4],
            column_gap: 16.0,
            scale: 1,
            rounding: 14.0 * app.round(),
            edges: Edges::default(),
            wallpaper,
            blurred,
            desk: None,
            pulse: false,
            moved: false,
            corners: RefCell::new(None),
            live_desk: style != Style::Ribbon && kit::overview::live(&prefs),
            behind: None,
            cards: Vec::new(),
            pans: HashMap::new(),
            live: None,
            closing: Vec::new(),
            later: HashMap::new(),
            hot: None,
            pointer: None,
            press: None,
            drag: None,
            feel: Feel::default(),
            open: true,
            start: Start::Waiting,
            reading: false,
            stale: false,
            retry: 0,
            opening: Spring::still(0.0),
            veil: VEIL,
            at: Spring::still(0.0),
            ring: Place::still(Rect { x: 0.0, y: 0.0, w: screen.w, h: screen.h }),
            held: false,
            hand: Hand::default(),
            flights: Vec::new(),
            sending: false,
            asked: None,
            moves: 0,
            turn: 0,
            turned: 0,
            lively: false,
            retarget: false,
            scroll: 0.0,
            lifted: false,
            ticking: false,
        }
    }

    fn middle(&self) -> usize {
        (self.at.target().round().max(0.0) as usize).min(self.cards.len().saturating_sub(1))
    }

    /// The window a shortcut is for: the one lit, or the one that came under a resting pointer.
    fn meant(&self) -> Option<u64> {
        self.hot.and_then(Spot::window).or_else(|| self.pointer.and_then(|(x, y)| self.spot(x, y)).and_then(Spot::window))
    }

    /// The tiled window `d` of `id` on the card `i`, as the compositor has them.
    fn beside(&self, i: usize, id: u64, d: Dir) -> Option<u64> {
        let all: Vec<(u64, Rect)> = self.cards[i].windows.iter().filter(|w| !w.floating).map(|w| (w.id, w.rect)).collect();
        let way = match d {
            Dir::Left => (-1.0, 0.0),
            Dir::Right => (1.0, 0.0),
            Dir::Up => (0.0, -1.0),
            Dir::Down => (0.0, 1.0),
        };
        toward(all.iter().find(|w| w.0 == id)?.1, &all, way)
    }

    /// Whether the columns on the workspace of the window `id` go on past the screen.
    fn goes_on(&self, id: u64) -> bool {
        let past = |w: &Shot| !w.floating && (w.rect.x < -1.0 || w.rect.x + w.rect.w > self.screen.w + 1.0);
        self.cards.iter().any(|c| c.scrolls && c.windows.iter().any(|w| w.id == id) && c.windows.iter().any(past))
    }

    /// Where the compositor was sent, while it may still be on its way.
    fn sent(&self, now: i64) -> Option<Key> {
        self.asked.filter(|a| now - a.1 < TELLS).map(|a| a.0)
    }

    fn shot(&self, id: u64) -> Option<&Shot> {
        self.cards.iter().flat_map(|c| &c.windows).find(|w| w.id == id)
    }

    /// The window of the card `i` that was used last: it's drawn on top.
    fn latest(&self, i: usize) -> Option<u64> {
        self.cards.get(i)?.windows.last().map(|w| w.id)
    }

    /// Has it drawn. What comes while nothing of it moves, pictures of windows mostly, waits for the
    /// next time the desktop has it drawn anyway.
    fn redraw(&mut self, now: i64) {
        let moves = self.start != Start::Started || self.drag.is_some() || self.moving(now) || self.feel.busy(now);
        if moves || self.moved || !self.pulse {
            self.paint.queue_draw();
        }
        self.moved = moves;
    }

    fn moving(&self, now: i64) -> bool {
        // Closed, nothing else is waited for.
        if !self.open {
            return self.opening.target() != 0.0 || !self.opening.within(now, 0.003);
        }
        !self.opening.settled(now) || !self.at.settled(now) || !self.ring.settled(now) || self.held || !self.flights.is_empty() || self.drag.as_ref().is_some_and(|d| !d.grown.settled(now)) || self.cards.iter().flat_map(|c| &c.windows).any(|w| !w.place.settled(now))
    }

    /// How things stand at `now`, or once it's open.
    fn look(&self, now: i64, open: bool) -> Look {
        let t = if open { 1.0 } else { self.opening.value(now).clamp(0.0, 1.0) };
        Look { at: self.at.value(now), t, ring: self.ring.at(now) }
    }

    /// On to the card `to`, at `speed` or the one it has.
    fn aim(&mut self, to: f64, now: i64, speed: Option<f64>) {
        self.retarget |= to != self.at.target();
        let across = self.screen.w;
        let ms = span((to - self.at.value(now)) * self.frame.step(), across);
        if speed.is_some() || to != self.at.target() {
            self.at.throw(to, now, ms, speed.unwrap_or(self.at.speed(now)));
        }
        if !self.style.single() {
            self.ring.go(self.frame.cell(to), now, across);
        }
    }

    /// Moves the windows of the card `i` across by `by`, and as far as it takes to see `show`.
    fn pan(&mut self, i: usize, by: f64, show: Option<u64>) {
        const EDGE: f64 = 60.0;
        let Some(c) = self.cards.get(i) else { return };
        let (left, right) = self.frame.sight();
        let rects: Vec<Rect> = c.windows.iter().map(|w| w.rect).collect();
        let show = show.and_then(|id| c.windows.iter().find(|w| w.id == id)).map(|w| (w.rect.x, w.rect.x + w.rect.w));
        let key = key(c);
        let to = pan(&rects, (left + EDGE, right - EDGE), self.pans.get(&key).copied().unwrap_or(0.0) + by, show);
        self.pans.insert(key, to);
    }

    /// Where the windows of the card `i` go, as the compositor has them.
    fn slots(&self, i: usize) -> Vec<Rect> {
        let (w, h) = (self.screen.w, self.screen.h);
        let pan = self.pans.get(&key(&self.cards[i])).copied().unwrap_or(0.0);
        let rects: Vec<Rect> = self.cards[i].windows.iter().map(|w| Rect { x: w.rect.x + pan, ..w.rect }).collect();
        if self.spreads(i, &rects) { spread(&rects, w, h) } else { rects }
    }

    /// Whether the windows of the card `i`, at `rects`, are laid side by side: only where there's one
    /// large card. Elsewhere they are as on the screen, but for columns that go on past it, which
    /// couldn't be seen. Below each other, cards have room for those beside them.
    fn spreads(&self, i: usize, rects: &[Rect]) -> bool {
        let (w, h) = (self.screen.w, self.screen.h);
        let away = |r: &Rect| r.x >= w - 1.0 || r.y >= h - 1.0 || r.x + r.w <= 1.0 || r.y + r.h <= 1.0;
        match self.style {
            Style::Spread => true,
            // Columns that go on downwards would be over the next card.
            Style::Column => !self.cards[i].scrolls || rects.iter().any(|r| r.y >= h - 1.0 || r.y + r.h <= 1.0),
            _ => rects.iter().any(away),
        }
    }

    fn wide(&self, id: Option<u64>) -> f64 {
        id.and_then(|id| self.shot(id)).map_or(0.0, |w| w.rect.w)
    }

    /// What letting go of the window in the hand would do where it is.
    fn over(&self, d: &Drag) -> Option<Over> {
        let (to, from) = (self.drop_at(d.at)?, self.cards.iter().position(|c| c.windows.iter().any(|w| w.id == d.window))?);
        let shot = self.shot(d.window)?;
        if shot.floating || self.fills(shot) || self.frame.mini(to, self.cards.len()).is_some_and(|m| m.contains(d.at.0, d.at.1)) {
            return None;
        }
        let on = self.frame.card(to, self.look(App::now(), true));
        let k = on.w / self.screen.w;
        let (x, y) = ((d.at.0 - on.x) / k, (d.at.1 - on.y) / k);
        let windows = &self.cards[to].windows;
        if shot.cell.is_some() {
            let rects: Vec<Rect> = windows.iter().map(|w| w.rect).collect();
            if self.spreads(to, &rects) {
                return None;
            }
            let seen: Vec<Rect> = windows.iter().map(|w| w.place.target()).collect();
            return order::index(&tiles(windows, &seen), d.window, x).map(|at| Over::Row(to, at));
        }
        // As the compositor has them: those that made room would do so back and forth.
        if to != from { return None; }
        windows.iter().rev().find(|w| w.id != d.window && !w.floating && !self.fills(w) && w.slot.contains(x, y)).map(|w| Over::Swap(w.id))
    }

    /// The window in the hand moved: the others make room where it would go.
    fn seek(&mut self, now: i64) {
        let Some(d) = &self.drag else { return };
        let (was, over) = (d.over, self.over(d));
        if was == over {
            return;
        }
        let from = self.cards.iter().position(|c| c.windows.iter().any(|w| w.id == d.window));
        if let Some(d) = &mut self.drag {
            d.over = over;
        }
        let row = |o: Option<Over>| match o {
            Some(Over::Row(card, _)) => Some(card),
            _ => None,
        };
        let mut cards: Vec<usize> = [from, row(was), row(over)].into_iter().flatten().collect();
        cards.sort_unstable();
        cards.dedup();
        for i in cards {
            self.arrange(i, now, |_| false);
        }
    }

    /// Sends the windows of the card `i` to where they belong; those that are `new` are there.
    fn arrange(&mut self, i: usize, now: i64, new: impl Fn(&Shot) -> bool) {
        let w = self.screen.w;
        if self.pans.contains_key(&key(&self.cards[i])) {
            // There may be less to move across now.
            self.pan(i, 0.0, None);
        }
        let mut slots = self.slots(i);
        for (w, &slot) in self.cards[i].windows.iter_mut().zip(&slots) {
            self.retarget |= self.frame.in_view(w.slot, 0.0) != self.frame.in_view(slot, 0.0);
            w.slot = slot;
        }
        let (dragged, over) = self.drag.as_ref().map_or((None, None), |d| (Some(d.window), d.over));
        let windows = &self.cards[i].windows;
        match over {
            Some(Over::Swap(other)) => {
                let at = |id: u64| windows.iter().position(|w| w.id == id);
                if let (Some(a), Some(b)) = (dragged.and_then(at), at(other)) {
                    slots.swap(a, b);
                }
            }
            Some(Over::Row(card, at)) if card == i => {
                let row = order::put(&tiles(windows, &slots), dragged.unwrap_or(0), self.wide(dragged), at, self.column_gap);
                for t in row {
                    if let Some(k) = windows.iter().position(|w| w.id == t.id) {
                        slots[k] = t.rect;
                    }
                }
            }
            _ => {}
        }
        for (shot, slot) in self.cards[i].windows.iter_mut().zip(slots) {
            // The one in the hand is counted from where it was.
            if Some(shot.id) == dragged && !new(shot) {
                continue;
            }
            if new(shot) {
                shot.place = Place::still(slot);
            } else {
                shot.place.go(slot, now, w);
            }
        }
    }

    fn point(&mut self, at: Option<Spot>) {
        self.hot = at;
        let keys: Vec<Spot> = match at {
            // Its window stays lit under the button.
            Some(Spot::Close(id)) => vec![Spot::Close(id), Spot::Window(id)],
            at => at.into_iter().collect(),
        };
        self.feel.hover(&keys, App::now());
    }

    fn prepare_close(&mut self, onto: usize) -> bool {
        if self.start != Start::Started || motion::reduced() { return false; }
        let (Some(live), Some(card)) = (&self.live, self.cards.get(onto)) else { return false };
        let mut wants = self.frame.destination(card, compositor::niri_running());
        let running = self.app.running.borrow();
        wants.retain(|w| !running.iter().any(|r| r.id == w.id && r.private));
        if wants.is_empty() { return false; }
        self.closing = wants.iter().map(|w| w.id).collect();
        live.ask(wants);
        true
    }

    fn finish_picture(&mut self, p: Picture) {
        if p.small { return; }
        let Some(i) = self.closing.iter().position(|&id| id == p.id) else { return };
        let id = p.id;
        if !self.app.running.borrow().iter().any(|r| r.id == id && r.private) {
            self.take(p);
            if self.shot(id).is_none_or(|w| w.picture.is_none()) { return; }
        }
        self.closing.swap_remove(i);
        if self.closing.is_empty() {
            self.live = None;
            self.zoom_out(App::now());
        }
    }

    fn zoom_out(&mut self, now: i64) {
        // A late frame can still replace a thumbnail, without restarting the spring.
        if self.opening.target() != 0.0 {
            let ms = if self.style == Style::Ribbon { RIBBON_MS.1 } else { CLOSE_MS };
            self.opening.go(0.0, now, ms);
        }
    }

    fn take(&mut self, p: Picture) {
        // Hyprland's are just the window.
        let scale = if compositor::niri_running() { self.window.surface().map(|s| s.scale()) } else { None };
        if let Some(shot) = self.cards.iter_mut().flat_map(|c| &mut c.windows).find(|w| w.id == p.id) {
            if shot.private { return; }
            let small = p.small;
            let size = p.size;
            if let Some(k) = scale {
                shot.past = past(size, (shot.rect.w * k, shot.rect.h * k));
            }
            let original = p.original();
            if let Some(texture) = p.texture() {
                if shot.past != (1.0, 1.0) && let Some(k) = scale {
                    let more = ((f64::from(size.0) - shot.rect.w * k).round() as i32, (f64::from(size.1) - shot.rect.h * k).round() as i32);
                    shot.lean = lean(self.paint.native().and_then(|n| n.renderer()), &texture, &shot.app_id, more, !small);
                }
                if small && self.style == Style::Grid {
                    shot.picture = Some(original.unwrap_or_else(|| texture.clone()));
                }
                *(if small { &mut shot.small } else { &mut shot.picture }) = Some(texture);
            }
        }
    }

    /// Keep the next card ready in either direction, release distant buffers.
    fn release_distant(&mut self) {
        let middle = self.middle();
        for (i, c) in self.cards.iter_mut().enumerate() {
            for w in &mut c.windows {
                if middle.abs_diff(i) > 2 || !self.frame.in_view(w.slot, self.screen.w * 0.5) {
                    w.picture = None;
                    self.later.remove(&w.id);
                }
            }
        }
    }

    fn wants(&self) -> Vec<Want> {
        self.frame.captures(&self.cards, self.middle(), self.scale, self.start, self.lively, compositor::niri_running())
    }

    /// Where a window is on its card `on`, `t` of the way from its place on the screen.
    fn placed(&self, w: &Shot, on: Rect, t: f64, now: i64) -> Rect {
        let r = between(w.rect, w.place.at(now), t);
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
        let now = App::now();
        let look = self.look(now, true);
        let n = self.cards.len();
        if let Some(i) = (0..n).find(|&i| self.frame.mini(i, n).is_some_and(|r| r.contains(x, y))) {
            return Some(Spot::Mini(i));
        }
        // The button of the lit window lies over its edge.
        if let Some(id) = self.hot.and_then(Spot::window)
            && let Some(i) = self.cards.iter().position(|c| c.windows.iter().any(|w| w.id == id)).filter(|&i| self.near(i))
            && let Some(w) = self.shot(id)
        {
            let r = self.placed(w, self.frame.card(i, look), 1.0, now);
            if closes(r) && self.close_button(r).contains(x, y) {
                return Some(Spot::Close(id));
            }
        }
        if self.style == Style::Column {
            // Its windows go on past the card.
            let over = self.cards.iter().enumerate().find_map(|(i, c)| c.windows.iter().rev().find(|w| self.placed(w, self.frame.card(i, look), 1.0, now).contains(x, y)));
            if let Some(w) = over {
                return Some(Spot::Window(w.id));
            }
        }
        let i = (0..n).find(|&i| self.frame.card(i, look).contains(x, y))?;
        let on = self.frame.card(i, look);
        let over = self.cards[i].windows.iter().rev().filter(|_| self.near(i)).find(|w| self.placed(w, on, 1.0, now).contains(x, y));
        Some(over.map_or(Spot::Card(i), |w| Spot::Window(w.id)))
    }

    /// The card a window dropped at a point goes to.
    fn drop_at(&self, (x, y): (f64, f64)) -> Option<usize> {
        let (n, look) = (self.cards.len(), Look { at: self.at.target(), ..self.look(0, true) });
        (0..n).find(|&i| self.frame.mini(i, n).is_some_and(|r| r.contains(x, y))).or_else(|| {
            (0..n).find(|&i| {
                let r = self.frame.card(i, look);
                // The whole of the row is that workspace's.
                if self.style == Style::Column { y >= r.y && y <= r.y + r.h } else { r.contains(x, y) }
            })
        })
    }

    /// Where the dragged window is: under the pointer, and smaller where it's large, to see where
    /// it goes.
    fn lifted_rect(&self, now: i64) -> Option<Rect> {
        let d = self.drag.as_ref()?;
        let i = self.cards.iter().position(|c| c.windows.iter().any(|w| w.id == d.window))?;
        let r = self.placed(self.shot(d.window)?, self.frame.card(i, self.look(now, true)), 1.0, now);
        let least = match self.style {
            _ if self.strip => self.frame.mini.0 * 1.5,
            Style::Spread | Style::Column => self.frame.card.w * 0.3,
            _ => self.frame.card.w * 0.7,
        };
        let k = mix(1.0, (least / r.w).min(1.0), d.grown.value(now));
        // What was under the pointer stays there.
        let (u, v) = ((d.from.0 - r.x) / r.w, (d.from.1 - r.y) / r.h);
        Some(Rect { x: d.at.0 - u * r.w * k, y: d.at.1 - v * r.h * k, w: r.w * k, h: r.h * k })
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        if self.start == Start::Started {
            let look = self.look(now, false);
            self.scene(s, now, look, if self.veil > 0.0 { (look.t / self.veil).min(1.0) } else { 1.0 });
        } else if self.open && matches!(self.start, Start::Warming(_)) {
            s.push_opacity(UNSEEN);
            self.scene(s, now, self.look(now, true), 1.0);
            s.pop();
        }
    }

    /// All of it as it stands in `look`, with what's behind the windows as strong as `veil`. The
    /// windows start and end right over the real ones, and fading everything at once takes long.
    fn scene(&self, s: &gtk::Snapshot, now: i64, look: Look, veil: f64) {
        let pal = self.app.palette_at(now);
        if veil < 0.003 {
            return;
        }
        let t = look.t;
        let all = graphene::Rect::new(0.0, 0.0, self.screen.w as f32, self.screen.h as f32);
        if self.style == Style::Ribbon {
            self.ribbon(s, look, now, &pal);
            self.loose(s, look, now, &pal);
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
            let on = self.frame.card(i, look);
            if on.x < self.screen.w && on.x + on.w > 0.0 && on.y < self.screen.h && on.y + on.h > 0.0 {
                self.card(s, card, i, on, (t, veil), now, &pal);
            }
        }
        // The bar is over it all, and so are the corners of the screen.
        if crate::shade::on(&self.output) {
            crate::shade::draw(s, &self.app, &self.output, self.screen.w, t * veil, now);
        }
        match self.style {
            Style::Spread => self.strip(s, look, now, &pal),
            Style::Column => {
                let shown = ((t - 0.5) * 2.0).clamp(0.0, 1.0);
                for (i, _) in self.cards.iter().enumerate().filter(|(_, c)| shown > 0.0 && c.windows.is_empty()) {
                    faded(s, shown, || self.empty(s, i, self.frame.card(i, look), 34.0, &pal));
                }
                self.strip(s, look, now, &pal);
            }
            _ => self.numbers(s, look, &pal),
        }
        self.loose(s, look, now, &pal);
        self.lifted(s, now, &pal);
        let round = crate::corners::radius();
        if round > 0.0 {
            // Kept: a new one is made on the processor each time.
            let mut kept = self.corners.borrow_mut();
            if kept.as_ref().is_none_or(|k| k.0 != round) {
                let own = gtk::Snapshot::new();
                for c in Corner::ALL {
                    own.save();
                    let at = |near: bool, across: f64| if near { 0.0 } else { across as f32 - round };
                    own.translate(&graphene::Point::new(at(c.is_left(), self.screen.w), at(c.is_top(), self.screen.h)));
                    crate::corners::draw_mask(&own, c, round);
                    own.restore();
                }
                *kept = own.to_node().map(|n| (round, n));
            }
            if let Some((_, node)) = kept.as_ref() {
                s.append_node(node);
            }
        }
    }

    /// Whether a window on the card `on` is still on its way there from elsewhere on the screen.
    fn comes(&self, w: &Shot, on: Rect, t: f64, now: i64) -> bool {
        if t <= 0.99 || w.place.settled(now) { return false; }
        let r = self.placed(w, on, t, now);
        // In the column they go on past its sides anyway.
        let beside = self.style != Style::Column && (r.x < on.x - 2.0 || r.x + r.w > on.x + on.w + 2.0);
        beside || r.y < on.y - 2.0 || r.y + r.h > on.y + on.h + 2.0
    }

    /// The windows between cards, over everything.
    fn loose(&self, s: &gtk::Snapshot, look: Look, now: i64, pal: &Palette) {
        let dragged = self.drag.as_ref().map(|d| d.window);
        for (i, card) in self.cards.iter().enumerate() {
            let on = self.frame.card(i, look);
            for w in card.windows.iter().filter(|w| Some(w.id) != dragged && self.comes(w, on, look.t, now)) {
                self.picture(s, w, self.placed(w, on, look.t, now), None, (now, pal), false);
            }
        }
        for f in &self.flights {
            if let Some(w) = self.shot(f.window) {
                self.picture(s, w, f.place.at(now), None, (now, pal), false);
            }
        }
    }

    /// The window that's being dragged.
    fn lifted(&self, s: &gtk::Snapshot, now: i64, pal: &Palette) {
        if let (Some(r), Some(w)) = (self.lifted_rect(now), self.drag.as_ref().and_then(|d| self.shot(d.window))) {
            self.picture(s, w, r, None, (now, pal), false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&self, s: &gtk::Snapshot, card: &Card, i: usize, on: Rect, (t, veil): (f64, f64), now: i64, pal: &Palette) {
        let round = if self.style.single() { 26.0 } else { 18.0 } * self.app.round() * t;
        s.push_rounded_clip(&draw::round(on.x, on.y, on.w, on.h, round));
        let k = (on.w / self.screen.w) as f32;
        faded(s, veil, || match &self.wallpaper {
            Some((texture, r)) => s.append_texture(texture, &graphene::Rect::new(on.x as f32 + r.x() * k, on.y as f32 + r.y() * k, r.width() * k, r.height() * k)),
            None => s.append_color(&pal.ground.alpha(1.0).rgba(), &gsk_rect(on)),
        });
        if t < 0.99 && crate::shade::on(&self.output) {
            // On the wallpaper as on the desktop, until the one over everything is there.
            s.save();
            s.translate(&graphene::Point::new(on.x as f32, on.y as f32));
            s.scale(k, k);
            crate::shade::draw(s, &self.app, &self.output, self.screen.w, (1.0 - t) * veil, now);
            s.restore();
        }
        if let Some(desk) = &self.desk {
            faded(s, veil, || match desk {
                Desk::Still(picture) => s.append_scaled_texture(picture, gsk::ScalingFilter::Linear, &gsk_rect(on)),
                Desk::Live(node) => {
                    s.save();
                    s.translate(&graphene::Point::new(on.x as f32, on.y as f32));
                    s.scale(k, k);
                    s.append_node(node);
                    s.restore();
                }
            });
        }
        let dragged = self.drag.as_ref().map(|d| d.window);
        let over = self.drag.as_ref().and_then(|d| self.drop_at(d.at)) == Some(i) && card.windows.iter().all(|w| Some(w.id) != dragged);
        let lit = if over { 0.16 } else { 0.07 * self.feel.glow(Spot::Card(i), now) };
        if lit > 0.002 {
            s.append_color(&gdk::RGBA::new(1.0, 1.0, 1.0, lit as f32), &gsk_rect(on));
        }
        s.pop();
        let past = self.style == Style::Column;
        // Two windows that trade places cross; the picked one is over the others.
        for w in card.windows.iter().filter(|w| Some(w.id) != dragged && !self.comes(w, on, t, now)) {
            let r = self.placed(w, on, t, now);
            let k = self.feel.scale(Spot::Window(w.id), 0.02, now);
            let r = Rect { x: r.x + r.w * (1.0 - k) / 2.0, y: r.y + r.h * (1.0 - k) / 2.0, w: r.w * k, h: r.h * k };
            self.picture(s, w, r, Some((on, (!past).then_some(round))), (now, pal), false);
        }
        let icons = self.style == Style::Spread || past && !card.scrolls;
        for w in card.windows.iter().filter(|w| Some(w.id) != dragged && !self.comes(w, on, t, now)) {
            self.marks(s, w, self.placed(w, on, t, now), (t, icons), now, pal);
        }
    }

    /// What lies on a window's edges: its app's icon where `icons`, and under the pointer a ring, its title and
    /// the button that closes it.
    fn marks(&self, s: &gtk::Snapshot, w: &Shot, r: Rect, (t, icons): (f64, bool), now: i64, pal: &Palette) {
        let cfg = &self.app.cfg;
        let glow = self.feel.glow(Spot::Window(w.id), now) * t;
        let middle = r.x + r.w / 2.0;
        let shown = ((t - 0.5) * 2.0).clamp(0.0, 1.0);
        if glow > 0.003 && (self.focus().is_none() || self.style == Style::Ribbon) {
            let round = self.corner(w, r) + 4.0;
            s.append_border(&draw::round(r.x - 4.0, r.y - 4.0, r.w + 8.0, r.h + 8.0, round), &[if self.style.single() { 3.0 } else { 2.0 }; 4], &[pal.ink_main.alpha(glow).rgba(); 4]);
        }
        // Without a picture the icon is in its place.
        if icons && shown > 0.0 && (w.picture.is_some() || w.small.is_some()) {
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
                Style::Spread | Style::Column if icons => r.y + r.h + ICON * 0.38 + 8.0,
                Style::Spread | Style::Grid | Style::Column => r.y + r.h + 10.0,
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

    /// The shadow and the border of a window at `r`, as the compositor draws them, and as much
    /// smaller as it is. Neither goes past `on`.
    fn edge(&self, s: &gtk::Snapshot, w: &Shot, r: Rect, on: Option<(Rect, f64)>, now: i64) {
        const LEAST: f64 = 0.2;
        let k = r.w / w.rect.w.max(1.0);
        if k < LEAST || self.fills(w) {
            return;
        }
        let e = &self.edges;
        // The one under the pointer has the border of one in focus, and the one that is goes without.
        let own = self.feel.glow(Spot::Window(w.id), now).clamp(0.0, 1.0);
        let other = || self.cards.iter().flat_map(|c| &c.windows).filter(|o| o.id != w.id).map(|o| self.feel.glow(Spot::Window(o.id), now)).fold(0.0, f64::max).min(1.0);
        let focus = if w.front { own.max(1.0 - other()) } else { own };
        let wide = mix(e.border * k, e.border, own);
        let round = self.corner(w, r);
        let shape = draw::round(r.x - wide, r.y - wide, r.w + 2.0 * wide, r.h + 2.0 * wide, if round > 0.0 { round + wide } else { 0.0 });
        if let Some((on, round)) = on {
            s.push_rounded_clip(&draw::round(on.x, on.y, on.w, on.h, round));
        }
        if let Some(d) = e.shadow.filter(|d| d.color[3] > 0.0) {
            let [red, green, blue, alpha] = d.color;
            s.append_outset_shadow(&shape, &gdk::RGBA::new(red, green, blue, alpha), (d.offset.0 * k) as f32, (d.offset.1 * k) as f32, (d.spread * k) as f32, (d.blur * k) as f32);
        }
        let [red, green, blue, alpha] = std::array::from_fn(|i| e.inactive[i] + (e.active[i] - e.inactive[i]) * focus as f32);
        if wide > 0.0 && alpha > 0.003 {
            // A little under the window, for nothing to show between them.
            s.append_border(&shape, &[wide as f32 + 0.5; 4], &[gdk::RGBA::new(red, green, blue, alpha); 4]);
        }
        if on.is_some() {
            s.pop();
        }
    }

    /// A window at `r`: its picture, or its app's icon while there is none. It's cut where it goes
    /// past the card it's `on`, if that tells how round it is.
    fn picture(&self, s: &gtk::Snapshot, w: &Shot, r: Rect, on: Option<(Rect, Option<f64>)>, (now, pal): (i64, &Palette), small: bool) {
        let behind = on.map(|o| o.0).filter(|c| r.x + r.w > c.x && r.x < c.x + c.w).unwrap_or(Rect { x: 0.0, y: 0.0, ..self.screen });
        let (blur, on) = (self.edges.blur.is_some() && !small, on.and_then(|(card, round)| Some((card, round?))));
        if !small {
            self.edge(s, w, r, on, now);
        }
        // Outside the spread the small ones are what follows, and large enough.
        let enough = !self.style.single() && w.small.as_ref().is_some_and(|p| r.w * f64::from(self.scale) <= f64::from(p.width()) + 1.0);
        let small = small || enough || self.style.single() && w.picture.as_ref().is_some_and(|p| r.w * f64::from(self.scale) / f64::from(p.width()) < LARGE);
        let (one, other) = if small { (&w.small, &w.picture) } else { (&w.picture, &w.small) };
        let texture = one.as_ref().or(other.as_ref());
        let own = self.corner(w, r);
        let shape = on.map_or(Some((r, [own; 4])), |(on, round)| within(r, own, on, round));
        let twice = on.filter(|_| shape.is_none());
        if let Some((on, round)) = twice {
            s.push_rounded_clip(&draw::round(on.x, on.y, on.w, on.h, round));
        }
        let (seen, round) = shape.unwrap_or((r, [own; 4]));
        let [a, b, c, d] = round.map(|k| graphene::Size::new(k as f32, k as f32));
        s.push_rounded_clip(&gsk::RoundedRect::new(gsk_rect(seen), a, b, c, d));
        match texture {
            Some(t) => {
                // Under tiled windows compositors blur no more than the wallpaper.
                if let Some(b) = self.behind.as_ref().or(self.blurred.as_ref()).filter(|_| blur) {
                    s.append_texture(b, &gsk_rect(behind));
                }
                // Filling its place, cut rather than stretched.
                let (px, py) = w.past;
                let k = (r.w * px / f64::from(t.width())).max(r.h * py / f64::from(t.height()));
                let at = gsk_rect(Rect { x: r.x - r.w * (px - 1.0) * w.lean.0, y: r.y - r.h * (py - 1.0) * w.lean.1, w: f64::from(t.width()) * k, h: f64::from(t.height()) * k });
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
        if twice.is_some() {
            s.pop();
        }
    }

    /// What an empty card shows: that there's room for a new one, or its number.
    fn empty(&self, s: &gtk::Snapshot, i: usize, r: Rect, px: f64, pal: &Palette) {
        let card = &self.cards[i];
        let (x, y, ink) = (r.x + r.w / 2.0, r.y + r.h / 2.0, pal.ink_main.alpha(0.8));
        if i + 1 == self.cards.len() && !card.active {
            draw::icon(s, &self.paint, &self.app.cfg, "add", px * 1.3, false, ink, x, y);
        } else if self.style != Style::Column || px < 30.0 {
            draw::centered(s, &self.paint, &self.app.cfg, &card.idx.to_string(), px, Face::Number(600), ink, x, y);
        }
    }

    /// The card `i`, small, at `r` and as round as `round`.
    fn mini(&self, s: &gtk::Snapshot, i: usize, (r, round): (Rect, f64), lit: f64, now: i64, pal: &Palette) {
        let card = &self.cards[i];
        let shape = draw::round(r.x, r.y, r.w, r.h, round);
        s.push_rounded_clip(&shape);
        match &self.blurred {
            Some(b) => s.append_texture(b, &gsk_rect(r)),
            None => s.append_color(&pal.raised.alpha(1.0).rgba(), &gsk_rect(r)),
        }
        if card.windows.is_empty() {
            s.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.3), &gsk_rect(r));
        }
        s.pop();
        let k = r.w / self.screen.w;
        let dragged = self.drag.as_ref().map(|d| d.window).filter(|_| self.style == Style::Ribbon);
        for w in card.windows.iter().filter(|w| Some(w.id) != dragged && !(self.style == Style::Ribbon && self.comes(w, r, 1.0, now)) && !self.flights.iter().any(|f| f.window == w.id)) {
            let at = if self.style == Style::Ribbon { self.placed(w, r, 1.0, now) } else { Rect { x: r.x + w.rect.x * k, y: r.y + w.rect.y * k, w: w.rect.w * k, h: w.rect.h * k } };
            self.picture(s, w, at, Some((r, Some(round))), (now, pal), true);
        }
        if lit > 0.002 {
            s.push_rounded_clip(&shape);
            s.append_color(&gdk::RGBA::new(1.0, 1.0, 1.0, lit as f32), &gsk_rect(r));
            s.pop();
        }
        if card.windows.is_empty() {
            self.empty(s, i, r, 18.0, pal);
        }
    }

    /// The border the compositor marks the window in focus with, if it can be seen.
    fn focus(&self) -> Option<(f64, gdk::RGBA)> {
        let [red, green, blue, alpha] = self.edges.active;
        (self.edges.border >= 0.5 && alpha > 0.3).then(|| (self.edges.border, gdk::RGBA::new(red, green, blue, alpha)))
    }

    /// A ring around the card at `r`: as around a window in focus.
    fn ring(&self, s: &gtk::Snapshot, r: Rect, round: f64, pal: &Palette) {
        if let Some((wide, color)) = self.focus() {
            // It's what tells where one is: a little wider, to be seen in a quiet color too.
            let wide = wide.max(3.0);
            s.append_border(&draw::round(r.x - wide, r.y - wide, r.w + 2.0 * wide, r.h + 2.0 * wide, round + wide), &[wide as f32; 4], &[color; 4]);
            return;
        }
        s.append_border(&draw::round(r.x - 4.0, r.y - 4.0, r.w + 8.0, r.h + 8.0, round + 4.0), &[2.0; 4], &[pal.ink_main.rgba(); 4]);
    }

    /// Every workspace small, in a row or beside the column, with a ring around the one in the middle.
    fn strip(&self, s: &gtk::Snapshot, look: Look, now: i64, pal: &Palette) {
        let shown = ((look.t - 0.35) / 0.65).clamp(0.0, 1.0);
        if shown <= 0.0 {
            return;
        }
        let n = self.cards.len();
        let (off, down) = (18.0 * (1.0 - shown), self.style == Style::Column);
        let place = |i: usize| self.frame.mini(i, n).map(|r| if down { Rect { x: r.x - off, ..r } } else { Rect { y: r.y - off, ..r } });
        let Some(first) = place(0) else { return };
        let drop = self.drag.as_ref().and_then(|d| (0..n).find(|&i| place(i).is_some_and(|r| r.contains(d.at.0, d.at.1))));
        let round = 10.0 * self.app.round();
        faded(s, shown, || {
            if down {
                let b = self.frame.slab;
                self.slab(s, Rect { x: b.x - off, ..b }, 20.0, pal);
            }
            for (i, r) in (0..n).filter_map(|i| Some((i, place(i)?))) {
                let lit = if drop == Some(i) { 0.22 } else { 0.12 * self.feel.glow(Spot::Mini(i), now) };
                self.mini(s, i, (r, round), lit, now, pal);
            }
            let next = place(1).map_or((0.0, 0.0), |r| (r.x - first.x, r.y - first.y));
            self.ring(s, Rect { x: first.x + look.at * next.0, y: first.y + look.at * next.1, ..first }, round, pal);
        });
    }

    /// The number of the card `i` under it, at `r`.
    fn number(&self, s: &gtk::Snapshot, i: usize, r: Rect, px: f64, pal: &Palette) {
        let ink = if i == self.middle() { pal.ink_main } else { pal.ink_main.alpha(0.6) };
        draw::centered(s, &self.paint, &self.app.cfg, &self.cards[i].idx.to_string(), px, Face::Number(600), ink, r.x + r.w / 2.0, r.y + r.h + CAPTION / 2.0 + 2.0);
    }

    /// What's around the cards of the grid: their numbers, and a ring on the one chosen.
    fn numbers(&self, s: &gtk::Snapshot, look: Look, pal: &Palette) {
        let shown = ((look.t - 0.5) * 2.0).clamp(0.0, 1.0);
        if shown <= 0.0 {
            return;
        }
        faded(s, shown, || {
            for (i, card) in self.cards.iter().enumerate() {
                let r = self.frame.card(i, look);
                if card.windows.is_empty() {
                    self.empty(s, i, r, 26.0, pal);
                }
                self.number(s, i, r, 16.0, pal);
            }
            // It's what the grid grows out of: where it is is only its own once it's open.
            let (ring, k) = (look.ring, mix(self.screen.w / look.ring.w, 1.0, look.t));
            let (x, y) = (mix(self.screen.w / 2.0, ring.x + ring.w / 2.0, look.t), mix(self.screen.h / 2.0, ring.y + ring.h / 2.0, look.t));
            self.ring(s, Rect { x: x - ring.w * k / 2.0, y: y - ring.h * k / 2.0, w: ring.w * k, h: ring.h * k }, 18.0 * self.app.round(), pal);
        });
    }

    /// What small workspaces lie on, as round as `round`.
    fn slab(&self, s: &gtk::Snapshot, b: Rect, round: f64, pal: &Palette) {
        let slab = draw::round(b.x, b.y, b.w, b.h, round * self.app.round());
        s.append_outset_shadow(&slab, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.34), 0.0, 10.0, 0.0, 30.0);
        draw::fill(s, &slab, pal.body);
    }

    /// The ribbon: every workspace in a row on a slab that comes down from the top.
    fn ribbon(&self, s: &gtk::Snapshot, look: Look, now: i64, pal: &Palette) {
        let up = self.frame.up(look.t);
        let b = Rect { y: self.frame.slab.y - up, ..self.frame.slab };
        self.slab(s, b, 26.0, pal);
        let round = 12.0 * self.app.round();
        let drop = self.drag.as_ref().and_then(|d| self.drop_at(d.at));
        for i in 0..self.cards.len() {
            let r = self.frame.card(i, look);
            let lit = if drop == Some(i) { 0.2 } else { 0.1 * self.feel.glow(Spot::Card(i), now) };
            self.mini(s, i, (r, round), lit, now, pal);
            self.number(s, i, r, 13.0, pal);
        }
        self.ring(s, Rect { y: look.ring.y - up, ..look.ring }, round, pal);
        for (i, card) in self.cards.iter().enumerate() {
            let r = self.frame.card(i, look);
            let dragged = self.drag.as_ref().map(|d| d.window);
            for w in card.windows.iter().filter(|w| Some(w.id) != dragged) {
                self.marks(s, w, self.placed(w, r, 1.0, now), (look.t, false), now, pal);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: u64, rect: Rect) -> Card {
        let shot = Shot {
            id, app_id: String::new(), title: String::new(), stable: String::new(), name: String::new(),
            private: false, floating: false, cell: None, rect, front: false, past: (1.0, 1.0), lean: (0.5, 0.5), place: Place::still(rect),
            slot: rect, icon: None, picture: None, small: None,
        };
        Card { target: Target::Id(id), idx: id, active: id == 1, scrolls: false, windows: vec![shot] }
    }

    #[test]
    fn a_direct_jump_requests_only_full_pictures_of_the_destination() {
        let screen = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let mut cards: Vec<_> = (1..=7).map(|id| card(id, screen)).collect();
        cards[6].windows.extend(card(8, screen).windows);
        cards[6].windows[1].private = true;
        for style in [Style::Spread, Style::Column, Style::Grid, Style::Ribbon] {
            for strip in [false, true] {
                let frame = Frame::new(style, screen.w, screen.h, [0.0; 4], 7, Size::Medium, strip);
                let wants = frame.destination(&cards[6], false);
                if style.single() {
                    let initial = frame.captures(&cards, 0, 1, Start::Started, true, false);
                    assert!(!initial.iter().any(|w| w.id == 7 && w.kind == Kind::Full));
                    assert_eq!(wants.len(), 1);
                    assert_eq!((wants[0].id, wants[0].kind, wants[0].gap), (7, Kind::Full, NOT_NOW));
                } else {
                    assert!(wants.is_empty());
                }
            }
        }
    }

    #[test]
    fn closing_onto_a_fullscreen_window_waits_for_nothing_under_it() {
        let screen = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let mut c = card(1, Rect { x: 6.0, y: 40.0, w: 1908.0, h: 1034.0 });
        for style in [Style::Spread, Style::Column] {
            let frame = Frame::new(style, screen.w, screen.h, [0.0; 4], 3, Size::Medium, true);
            let asked = |c: &Card| frame.destination(c, false).iter().map(|w| w.id).collect::<Vec<_>>();
            assert_eq!(asked(&c), [1]);
            c.windows.extend(card(2, screen).windows);
            assert_eq!(asked(&c), [2]);
            c.windows[1].private = true;
            assert!(asked(&c).is_empty());
            c.windows.truncate(1);
        }
    }

    #[test]
    fn unchanged_cards_still_notice_privacy_order_and_geometry() {
        let screen = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let mut c = card(1, screen);
        c.windows.extend(card(2, screen).windows);
        c.windows[1].front = true;
        let plan = spaces::CardPlan { target: Target::Id(1), idx: 1, active: true };
        let mut windows = [1, 2].map(|id| kit::wm::Win { id, space: 1, stamp: id, ..Default::default() });
        assert!(c.unchanged(&plan, &windows, screen));
        // The focus went to the other one: its border is another.
        windows[0].stamp = 3;
        assert!(!c.unchanged(&plan, &windows, screen));
        windows[0].stamp = 1;
        windows.swap(0, 1);
        assert!(!c.unchanged(&plan, &windows, screen));
        windows.swap(0, 1);
        windows[0].private = true;
        assert!(!c.unchanged(&plan, &windows, screen));
        windows[0].private = false;
        windows[1].rect = Some((10.0, 0.0, 300.0, 300.0));
        assert!(!c.unchanged(&plan, &windows, screen));
    }

    #[test]
    fn cancellation_during_warmup_never_restarts_the_opening() {
        let mut start = Start::Waiting;
        assert!(!start.advance(true));
        for n in 0..=WARM {
            let mut start = Start::Warming(n);
            assert!(!start.advance(false));
            assert_eq!(start, Start::Warming(n));
        }
        let mut start = Start::Warming(0);
        for _ in 0..=WARM { assert!(start.advance(true)); }
        assert_eq!(start, Start::Started);
        assert!(!start.advance(true));
    }

    #[test]
    fn grid_retargets_physical_pixels_and_ribbon_starts_small() {
        let screen = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let cards: Vec<_> = (1..=6).map(|id| card(id, screen)).collect();
        for n in [2, 4, 6] {
            let frame = |style| Frame::new(style, screen.w, screen.h, [0.0, 34.0, 0.0, 90.0], n, Size::Medium, false);
            for scale in [1, 2] {
                let grid = frame(Style::Grid);
                let live = grid.captures(&cards[..n], 0, scale, Start::Started, true, false);
                let target = grid.card.w as usize * scale as usize;
                assert_eq!(live.len(), n);
                assert!(live.iter().all(|w| w.kind == Kind::Grid(target) && w.busy == CHANGING));
                let first = frame(Style::Ribbon).captures(&cards[..n], 0, scale, Start::Waiting, false, false);
                assert_eq!(first.len(), n);
                assert!(first.iter().all(|w| matches!(w.kind, Kind::Mini(_))));
            }
        }
    }

    #[test]
    fn spreads_watch_changes_with_or_without_the_strip_and_skip_hidden_windows() {
        let screen = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let mut cards: Vec<_> = (1..=6).map(|id| card(id, screen)).collect();
        cards[0].windows.extend(card(7, Rect { x: 8000.0, ..screen }).windows);
        cards[1].windows[0].private = true;
        for style in [Style::Column, Style::Spread] {
            for strip in [false, true] {
                let f = Frame::new(style, screen.w, screen.h, [0.0; 4], 6, Size::Medium, strip);
                for niri in [false, true] {
                    let first = f.captures(&cards, 0, 1, Start::Waiting, false, niri);
                    let full: Vec<_> = first.iter().filter(|w| w.kind == Kind::Full).map(|w| w.id).collect();
                    assert_eq!(full, if style == Style::Spread && niri { vec![1, 7] } else { vec![1] });
                    let live = f.captures(&cards, 0, 1, Start::Started, true, niri);
                    assert!(live.iter().any(|w| w.id == 1 && w.kind == Kind::Probe(strip.then_some(SMALL))));
                    assert!(live.iter().any(|w| w.id == 3 && w.kind == Kind::Full && w.gap == NOT_NOW));
                    assert!(!live.iter().any(|w| w.id == 2 || style == Style::Column && w.id == 7 && w.kind == Kind::Full));
                }
            }
        }
    }

    #[test]
    fn a_window_is_as_round_as_it_takes_to_stay_on_its_card() {
        let on = Rect { x: 100.0, y: 50.0, w: 160.0, h: 90.0 };
        // In the middle it keeps its own corners, and where it's the card it has the card's.
        let middle = Rect { x: 130.0, y: 80.0, w: 90.0, h: 30.0 };
        assert_eq!(within(middle, 2.0, on, 10.0), Some((middle, [2.0; 4])));
        assert_eq!(within(on, 0.0, on, 10.0), Some((on, [10.0; 4])));
        // The left half: only its outer corners give way.
        let half = Rect { x: 101.0, y: 53.0, w: 78.0, h: 86.0 };
        assert_eq!(within(half, 2.0, on, 10.0), Some((half, [9.0, 2.0, 2.0, 9.0])));
        // Past the left edge it's cut off straight, and too narrow for the card's corners it's None.
        assert_eq!(within(Rect { x: 60.0, y: 80.0, w: 90.0, h: 30.0 }, 2.0, on, 10.0), Some((Rect { x: 100.0, y: 80.0, w: 50.0, h: 30.0 }, [0.0, 2.0, 2.0, 0.0])));
        assert_eq!(within(Rect { x: 300.0, ..middle }, 2.0, on, 10.0), None);
        assert_eq!(within(Rect { x: 20.0, y: 50.0, w: 86.0, h: 90.0 }, 2.0, on, 10.0), None);
        // No corner of any window is outside the card's, however little of it is seen.
        for (x, w) in (-12..12).flat_map(|x| [4.0, 14.0, 30.0, 60.0].map(|w| (f64::from(x), w))) {
            for y in (-12..12).map(f64::from) {
                let Some((seen, [k, ..])) = within(Rect { x: on.x + x, y: on.y + y, w, h: 60.0 }, 1.0, on, 10.0) else { continue };
                assert!(k <= seen.w && k <= seen.h);
                for a in (0..=90).map(|a| f64::from(a).to_radians()) {
                    let (px, py) = (seen.x - on.x + k - k * a.cos(), seen.y - on.y + k - k * a.sin());
                    assert!(px >= 10.0 || py >= 10.0 || (px - 10.0).hypot(py - 10.0) <= 10.0 + 1e-6, "{x} {y} {w}: {k}");
                }
            }
        }
    }

    #[test]
    fn a_window_is_found_in_its_shadow() {
        let line = |before: usize, window: u8, after: usize| [vec![90; before], vec![window; 50], vec![40; after]].concat();
        assert_eq!(solid(&line(10, 255, 32)), Some((10, 32)));
        assert_eq!(solid(&line(0, 230, 0)), Some((0, 0)));
        // All but see-through, nothing tells the two apart.
        assert_eq!(solid(&line(10, 30, 32)), None);
        assert_eq!(solid(&[]), None);
    }

    #[test]
    fn a_picture_with_the_apps_shadow_in_it_is_told_from_one_without() {
        assert_eq!(past((1600, 1201), (1600.0, 1200.0)), (1.0, 1.0));
        assert_eq!(past((1760, 1320), (1600.0, 1200.0)), (1.1, 1.1));
        // One taken before the window grew isn't.
        assert_eq!(past((800, 600), (1600.0, 1200.0)), (1.0, 1.0));
    }
}
