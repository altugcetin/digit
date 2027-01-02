use crate::app::{App, Ending, Peek, Timing};
use crate::config::Dock;
use kit::motion::{self, Tween};
use kit::palette::{GREEN, RED, Rgb};
use crate::draw::{self, Face};
use crate::audio::{self, Ask};
use crate::metrics::{CARD_RADIUS, GAP as GAP_CONTROLS, PANEL_PAD};
use crate::{blur, media};
use kit::shape;
use edit::Section;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{cairo, gdk, glib, graphene, gsk, pango};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

mod edit;
mod hide;
mod input;
mod island;
mod phone;
mod scroll;
mod sheet;
mod tray;
mod devices;

const WIDTH: f64 = 860.0;
const ROOM: f64 = 420.0;
const CENTRE: f64 = 116.0;
const CX: f64 = WIDTH / 2.0;
const SHEET_W: f64 = 780.0;
const OPEN_DEPTH: f64 = 153.0;
/// Extra room above an open Dynamic Island's content, so its top edge matches the sides.
const ISLAND_PAD: f64 = 9.0;
const SIDE_PAD: f64 = 22.0;
const LEFT: f64 = CX - SHEET_W / 2.0 + SIDE_PAD;
const RIGHT: f64 = CX + SHEET_W / 2.0 - SIDE_PAD;
/// The open sheet's depth while it's being arranged.
const EDIT_DEPTH: f64 = 229.0;
/// From one of the privacy lights to the next.
const LIGHT: f64 = 12.0;
/// From one of the Nook tab's buttons to the next.
const PITCH: f64 = 52.0;
const FILES_W: f64 = 452.0;
const TILE: f64 = 82.0;
/// The files' count and Clear, beside them.
const FILES_END: f64 = 44.0;
const PHONE_W: f64 = 300.0;
const NOTE: f64 = 38.0;

/// From one device's card to the next.
const DEVICE: f64 = 64.0;
const ROLL: i64 = 260_000;
/// Space between the workspace pill and the island's sides when the pill widens it.
const PILL_MARGIN: f64 = 14.0;
const MORPH_MS: i64 = 680;
const MORPH: motion::Curve = motion::GENTLE;
const ORANGE: Rgb = Rgb::new(1.0, 0.62, 0.04);
const PURPLE: Rgb = Rgb::new(0.75, 0.35, 0.95);
const ACTION_BLUE: Rgb = Rgb::new(0.04, 0.52, 1.0);

/// Wayland reports the actual surface scale in 120ths. Pad only the transparent
/// bottom edge, leaving the visible header, exclusive zone and drop target alone.
/// A short output ends the surface at the screen edge instead.
fn surface_height(header: f64, scale: f64, available: i32) -> i32 {
    let ticks = (scale * 120.0).round() as i64;
    let min = (header + ROOM).ceil() as i32;
    let aligned = (min..min + 120).find(|&h| (h as i64 * ticks) % 120 == 0).unwrap_or(min);
    if available > 0 { aligned.min(available) } else { aligned }
}

#[derive(Clone, Copy, PartialEq)]
enum Hot {
    Control(usize),
    Seek,
    Volume,
    Tab(usize),
    Gear,
    Power,
    Tool(usize),
    Day(usize),
    Tile(usize),
    Remove(usize),
    Clear,
    Device(usize),
    Sender(usize),
    CallMute,
    CallOpen,
    CallSwitch,
    PhoneAction(usize),
    PhoneSwitch,
    PhoneDismiss(usize),
    Action(usize),
    Lights,
    Edit,
    Done,
    Reset,
    /// In the edit mode: something to move or hide, and the one in the hand.
    Item(edit::Item),
    Held(edit::Item),
    /// Not a target: whether a button has anything to do, for its dimming.
    Live(edit::Tool),
    Hide(Section),
}

impl Hot {
    fn index(self) -> usize {
        match self {
            Hot::Control(i) => i,
            Hot::CallMute => 0,
            Hot::CallOpen => 1,
            Hot::CallSwitch => 10,
            Hot::Action(_) => 8,
            Hot::Seek => 3,
            Hot::Volume => 4,
            Hot::Tab(i) => if i < 2 { 5 + i } else { 11 },
            Hot::Gear => 7,
            Hot::Day(_) | Hot::Tile(_) | Hot::Remove(_) | Hot::Clear | Hot::Device(_) | Hot::Tool(_) | Hot::Sender(_) | Hot::PhoneAction(_) | Hot::PhoneSwitch | Hot::PhoneDismiss(_) | Hot::Lights | Hot::Edit | Hot::Power | Hot::Done | Hot::Reset | Hot::Item(_) | Hot::Held(_) | Hot::Live(_) | Hot::Hide(_) => 9,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Nook,
    Tray,
    Phone,
}

const TABS: [(Tab, &str, &str); 3] = [(Tab::Nook, "lightbulb", "Nook"), (Tab::Tray, "inbox", "Tray"), (Tab::Phone, "smartphone", "Phone")];

#[derive(Clone, Copy, PartialEq)]
enum Landing {
    Files,
    Device(usize),
    Sender(usize),
}

enum DropLanding {
    Files,
    Device(crate::share::Device),
    Sender(crate::share::Sender),
}

impl DropLanding {
    fn capture(landing: Landing) -> Self {
        let devices = crate::share::devices();
        match landing {
            Landing::Device(i) => devices.get(i).cloned().map_or(Self::Files, Self::Device),
            Landing::Sender(i) => crate::share::senders().get(i).cloned().map_or(Self::Files, Self::Sender),
            Landing::Files => Self::Files,
        }
    }
}

struct Tuner {
    icon: Rect,
    track: Rect,
    label: f64,
}

#[derive(Clone, Debug, PartialEq)]
enum Head {
    Idle(bool),
    Call,
    Open,
    Peek(Peek),
}

impl Head {
    fn same(&self, other: &Head) -> bool {
        match (self, other) {
            (Head::Peek(a), Head::Peek(b)) => a.same_kind(b),
            _ => self == other,
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Previous,
    Toggle,
    Next,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    fn graphene(&self) -> graphene::Rect {
        graphene::Rect::new(self.x as f32, self.y as f32, self.w as f32, self.h as f32)
    }
}

struct Player {
    art: Rect,
    info_x: f64,
    info_w: f64,
    top: f64,
    /// Generous hit area around the progress bar for click/drag seeking.
    seek: Rect,
    controls: [(Rect, Action); 3],
}

struct View {
    app: Rc<App>,
    window: gtk::Window,
    canvas: Canvas,
    bars: crate::bars::Bars,
    output: String,
    open: bool,
    hovered: bool,
    dwell: u64,
    leave: u64,
    w: Tween,
    depth: Tween,
    r: Tween,
    fade: Tween,
    sheet: Tween,
    back: Tween,
    meter: Tween,
    art_scale: Tween,
    head: Head,
    want: Head,
    shown: Vec<char>,
    was: Vec<char>,
    roll: Vec<Option<i64>>,
    region: (i32, i32, i32, i32),
    effect: Option<(blur::Effect, wayland_client::backend::ObjectId)>,
    pal: std::cell::Cell<kit::palette::Palette>,
    frost: Vec<(i32, i32, i32, i32)>,
    /// With GTK 4.23.3 and newer, which owns the surface's blur: a pane under the menu bar's band.
    panes: blur::Frost,
    ticking: bool,
    /// How many characters the call's clock had when the island was last sized for it.
    call_len: Cell<usize>,
    /// Fraction of the track under the pointer while the progress bar is being dragged.
    scrub: Option<f64>,
    fill: Tween,
    timed: bool,
    pointer: Option<(f64, f64)>,
    hot: Option<Hot>,
    glow: [Tween; 12],
    feel: crate::feel::Feel<Hot>,
    /// The open notch shows the player instead of the call it would normally show; cleared when the call ends.
    media_over_call: std::cell::Cell<bool>,
    /// Scrolling over the workspace dots: wheel travel not yet turned into a step, and the
    /// workspace the last step went to (with when), since the compositor reports it later.
    space_scroll: Cell<f64>,
    /// The workspace pill when it shows in the notch instead of beside the logo.
    pill: crate::strip::Spaces,
    space_aim: Cell<Option<(u64, i64)>>,
    /// Fades the media spot back in after flipping between the call and the player.
    flip: Tween,
    tuning: bool,
    tune: Tween,
    sliding: bool,
    /// The privacy lights, in the order of `Lights::shown`.
    lights: [Tween; 4],
    /// What the recorder does or last did, for its light to fade out as it was.
    taping: std::cell::Cell<crate::gsr::Mode>,
    hush: Tween,
    panel_triggers: Vec<gtk::Window>,
    /// When it last came down from over everything (see `lift`).
    lowered: Cell<i64>,
    /// Catches clicks elsewhere while the notch is open in "click" mode; the notch itself is cut out of it.
    scrim: Option<gtk::Window>,
    tab: Tab,
    day: i32,
    /// The tabs side by side, and which of them is in view, on its way from one to another.
    pages: Vec<Tab>,
    page: Tween,
    /// What it shows, as arranged in the edit mode.
    layout: kit::notch::Layout,
    edit: edit::Edit,
    /// How far the open tab's lists are scrolled.
    scrolls: [scroll::Scroll; 3],
    landing: Option<Landing>,
    dropping: bool,
    /// The part the files dragged over it would land on.
    land: crate::feel::Feel<Landing>,
    /// The tray's files on their way to their places.
    tiles: tray::Tiles,
    sweeps: devices::Sweeps,
    badge: RefCell<Option<(String, Option<gdk::Paintable>)>>,
    strip: Option<crate::strip::Strip>,
    span: i32,
    float: Tween,
    widen: Tween,
    grown: bool,
    monitor: gdk::Monitor,
    menu: Tween,
    glass: Tween,
    /// The shade under the menu bar.
    shadow: Tween,
    opener: Option<Rc<dyn Fn(crate::strip::Zone, u32)>>,
    /// A notice over a fullscreen app shows here: the notch drawn again on a surface of the
    /// Overlay layer that clicks go through, mapped only while it shows. Moving the notch itself
    /// up and down leaves Hyprland drawing the whole bar over the app afterwards.
    above: bool,
    over: Option<(gtk::Window, Canvas)>,
    /// The frame clock animating the notch is the notice surface's: the notch's own may get no
    /// frames while a fullscreen app covers it.
    tick_over: bool,
    /// How far the notice surface has come in: the notch slides down from the edge and back up,
    /// the Dynamic Island (or reduced motion) fades in and out.
    over_in: Tween,
    /// How far the left and right of the menu bar, and the notch, are out of sight (see `hide`).
    bar_away: [Tween; 2],
    notch_away: Tween,
    /// How much the left and right of the bar lie on a piece of their own, over windows.
    card: [Tween; 2],
    /// The part the pointer is on, which keeps it there.
    near: Option<hide::Part>,
    /// The hidden part the pointer rests at, and until it comes back.
    aim: Option<(hide::Part, glib::SourceId)>,
    /// How far the bar's sides reach into the screen, as last given to the input region.
    ends: [i32; 2],
    /// Until they hide.
    calm: Option<glib::SourceId>,
}

#[derive(Clone)]
pub struct Notch(Rc<RefCell<View>>);

impl Notch {
    pub fn new(app: &Rc<App>, monitor: &gdk::Monitor) -> Self {
        let header = app.header();
        let wide = app.wide();
        let floating = app.floating();
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        window.set_namespace(Some("digit"));
        window.set_anchor(Edge::Top, true);
        window.set_exclusive_zone(app.zone());
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_monitor(Some(monitor));
        window.add_css_class("digit");
        let bar = wide || app.menubar();
        let span = if bar { monitor.geometry().width().max(WIDTH as i32) } else { WIDTH as i32 };
        let h = surface_height(header, monitor.scale(), monitor.geometry().height());
        window.set_default_size(span, h);
        let canvas = Canvas::default();
        canvas.set_size_request(WIDTH as i32, h);
        let bars = crate::bars::Bars::default();
        bars.set_visible(false);
        let layer = gtk::Overlay::new();
        layer.set_child(Some(&canvas));
        layer.add_overlay(&bars);
        let strip = Some(crate::strip::Strip::new(app, header, WIDTH));
        let panes = match &strip {
            Some(st) => {
                st.set_size_request(span, h);
                st.set_hexpand(true);
                layer.set_halign(gtk::Align::Center);
                layer.set_valign(gtk::Align::Start);
                let root = gtk::Overlay::new();
                root.set_child(Some(st));
                root.add_overlay(&layer);
                let (frosted, panes) = blur::Frost::wrap(&root);
                window.set_child(Some(&frosted));
                panes
            }
            None => {
                let (frosted, panes) = blur::Frost::wrap(&layer);
                window.set_child(Some(&frosted));
                panes
            }
        };
        crate::spectrum::watch(app, &bars);
        let clock: Vec<char> = app.clock.borrow().chars().collect();
        let view = Rc::new(RefCell::new(View {
            app: app.clone(),
            window: window.clone(),
            canvas: canvas.clone(),
            bars: bars.clone(),
            output: monitor.connector().map(|c| c.to_string()).unwrap_or_default(),
            open: false,
            hovered: false,
            dwell: 0,
            leave: 0,
            w: Tween::still(CENTRE),
            depth: Tween::still(0.0),
            r: Tween::still(14.0),
            fade: Tween::still(1.0),
            sheet: Tween::still(0.0),
            back: Tween::still(0.0),
            meter: Tween::still(0.0),
            art_scale: Tween::still(1.0),
            head: Head::Idle(false),
            want: Head::Idle(false),
            roll: vec![None; clock.len()],
            was: clock.clone(),
            shown: clock,
            region: (0, 0, 0, 0),
            effect: None,
            pal: std::cell::Cell::new(app.palette.get()),
            frost: Vec::new(),
            panes,
            ticking: false,
            call_len: Cell::new(0),
            scrub: None,
            fill: Tween::still(1.0),
            timed: true,
            pointer: None,
            hot: None,
            glow: [Tween::still(0.0); 12],
            feel: crate::feel::Feel::default(),
            media_over_call: std::cell::Cell::new(false),
            space_scroll: Cell::new(0.0),
            pill: crate::strip::Spaces::default(),
            space_aim: Cell::new(None),
            flip: Tween::still(1.0),
            tuning: false,
            tune: Tween::still(0.0),
            sliding: false,
            lights: [Tween::still(0.0); 4],
            taping: std::cell::Cell::new(crate::gsr::Mode::Record),
            hush: Tween::still(1.0),
            panel_triggers: Vec::new(),
            lowered: Cell::new(i64::MIN / 2),
            scrim: None,
            tab: Tab::Nook,
            day: 0,
            pages: vec![Tab::Nook],
            page: Tween::still(0.0),
            layout: kit::notch::read(&crate::config::table()),
            edit: edit::Edit::default(),
            scrolls: Default::default(),
            landing: None,
            dropping: false,
            land: Default::default(),
            tiles: Default::default(),
            sweeps: Default::default(),
            badge: RefCell::new(None),
            strip,
            span: WIDTH as i32,
            float: Tween::still(if floating { 1.0 } else { 0.0 }),
            widen: Tween::still(if wide { 1.0 } else { 0.0 }),
            grown: bar,
            monitor: monitor.clone(),
            menu: Tween::still(if app.menubar() { 1.0 } else { 0.0 }),
            glass: Tween::still(0.0),
            shadow: Tween::still(if shadowed(&app.prefs.borrow()) { 1.0 } else { 0.0 }),
            opener: None,
            above: false,
            over: None,
            tick_over: false,
            over_in: Tween::still(0.0),
            bar_away: [Tween::still(0.0); 2],
            notch_away: Tween::still(0.0),
            card: [Tween::still(if app.prefs.borrow().bar_solid { 1.0 } else { 0.0 }); 2],
            near: None,
            aim: None,
            ends: [-1; 2],
            calm: None,
        }));
        *canvas.imp().view.borrow_mut() = Rc::downgrade(&view);
        let notch = Notch(view);
        notch.wire();
        window.present();
        {
            let mut v = notch.0.borrow_mut();
            v.panel_triggers = crate::panel_corner::triggers(app, monitor);
        }
        notch.refresh();
        notch
    }

    fn wire(&self) {
        let canvas = self.0.borrow().canvas.clone();
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&self.0);
        motion.connect_enter(move |_, x, y| {
            if let Some(v) = weak.upgrade() {
                let y = lifted(&v, y);
                Notch(v).point(Some((x, y)));
            }
        });
        let weak = Rc::downgrade(&self.0);
        motion.connect_motion(move |_, x, y| {
            if let Some(v) = weak.upgrade() {
                let y = lifted(&v, y);
                Notch(v).point(Some((x, y)));
            }
        });
        let weak = Rc::downgrade(&self.0);
        motion.connect_leave(move |_| {
            if let Some(v) = weak.upgrade() {
                let notch = Notch(v);
                notch.point(None);
                notch.hover(false);
            }
        });
        canvas.add_controller(motion);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES | gtk::EventControllerScrollFlags::KINETIC);
        let weak = Rc::downgrade(&self.0);
        scroll.connect_scroll(move |c, dx, dy| {
            if weak.upgrade().is_some_and(|v| {
                let notch = Notch(v);
                notch.scroll_list(dx, dy, c.unit() == gdk::ScrollUnit::Wheel) || dy != 0.0 && (notch.wheel(dy) || notch.scroll_spaces_at_pointer(dy))
            }) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        let weak = Rc::downgrade(&self.0);
        scroll.connect_decelerate(move |_, vx, vy| {
            if let Some(v) = weak.upgrade() {
                Notch(v).fling_list(vx, vy);
            }
        });
        canvas.add_controller(scroll);
        // Hyprland offers MOVE as the only action before any negotiation; files are still only read.
        let target = gtk::DropTargetAsync::new(None, gdk::DragAction::COPY | gdk::DragAction::MOVE);
        target.connect_accept(|_, drop| kit::notch::read(&crate::config::table()).tabs.shows("tray") && crate::tray::accepts_drop(drop));
        let host: gtk::Widget = self.0.borrow().window.child().unwrap_or_else(|| canvas.clone().upcast());
        let to_canvas = {
            let (host, canvas) = (host.downgrade(), canvas.downgrade());
            move |x: f64, y: f64| host.upgrade().zip(canvas.upgrade()).and_then(|(host, canvas)| host.compute_point(&canvas, &graphene::Point::new(x as f32, y as f32))).map(|p| (p.x() as f64, p.y() as f64)).unwrap_or((x, y))
        };
        // Hyprland says a drag comes in at the middle of the surface, wherever it is. Where it moves
        // from there is right, so that's what opens the notch.
        target.connect_drag_enter(|_, _, _, _| gdk::DragAction::COPY);
        let weak = Rc::downgrade(&self.0);
        let map = to_canvas.clone();
        target.connect_drag_motion(move |_, _, x, y| {
            let over = weak.upgrade().is_some_and(|v| {
                let (x, y) = map(x, y);
                let y = lifted(&v, y);
                Notch(v).drag_motion(x, y)
            });
            if over { gdk::DragAction::COPY } else { gdk::DragAction::empty() }
        });
        let weak = Rc::downgrade(&self.0);
        target.connect_drag_leave(move |_, _| {
            if let Some(v) = weak.upgrade() {
                Notch(v).drag_leave();
            }
        });
        let weak = Rc::downgrade(&self.0);
        let map = to_canvas.clone();
        target.connect_drop(move |_, drop, x, y| {
            let Some(v) = weak.upgrade() else { return false };
            // On the menu bar beside the notch, which takes nothing.
            if !v.borrow().dropping {
                drop.finish(gdk::DragAction::empty());
                return true;
            }
            let (x, y) = map(x, y);
            let landing = {
                let y = lifted(&v, y);
                let mut view = v.borrow_mut();
                let at = view.landing_at(x, y).unwrap_or(Landing::Files);
                view.dropping = false;
                view.aim_drop(None, App::now());
                DropLanding::capture(at)
            };
            Notch(v.clone()).kick();
            let weak = Rc::downgrade(&v);
            let drop = drop.clone();
            glib::spawn_future_local(async move {
                let paths = crate::tray::receive_drop(&drop).await;
                let ok = weak.upgrade().is_some_and(|v| Notch(v).dropped(paths, landing));
                drop.finish(if ok { gdk::DragAction::COPY } else { gdk::DragAction::empty() });
            });
            true
        });
        host.add_controller(target);
        self.wire_hiding(&host);
        let source = gtk::DragSource::new();
        source.set_actions(gdk::DragAction::COPY);
        let weak = Rc::downgrade(&self.0);
        source.connect_prepare(move |src, x, y| {
            let v = weak.upgrade()?;
            let y = lifted(&v, y);
            let i = Notch(v).tile_at(x, y)?;
            let path = crate::tray::path(i)?;
            if let Some(icon) = crate::tray::icon(i) {
                src.set_icon(Some(&icon), 24, 24);
            }
            let list = gdk::FileList::from_array(&[gtk::gio::File::for_path(path)]);
            Some(gdk::ContentProvider::for_value(&list.to_value()))
        });
        canvas.add_controller(source);
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(&self.0);
        click.connect_released(move |_, _, x, y| {
            if let Some(v) = weak.upgrade() {
                let y = lifted(&v, y);
                Notch(v).click(x, y);
            }
        });
        let weak = Rc::downgrade(&self.0);
        click.connect_pressed(move |_, _, x, y| {
            if let Some(v) = weak.upgrade() {
                let y = lifted(&v, y);
                Notch(v).press(x, y);
            }
        });
        let weak = Rc::downgrade(&self.0);
        click.connect_end(move |_, _| {
            if let Some(v) = weak.upgrade() {
                Notch(v).release();
            }
        });
        canvas.add_controller(click);
        let drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(&self.0);
        drag.connect_drag_begin(move |g, x, y| {
            if let Some(v) = weak.upgrade() {
                let y = lifted(&v, y);
                if Notch(v).begin_drag(x, y) {
                    g.set_state(gtk::EventSequenceState::Claimed);
                }
            }
        });
        let weak = Rc::downgrade(&self.0);
        drag.connect_drag_update(move |g, dx, dy| {
            if let (Some(v), Some((x, y))) = (weak.upgrade(), g.start_point()) {
                let y = lifted(&v, y);
                let notch = Notch(v);
                if notch.drag_item((x, y), (dx, dy)) {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    return;
                }
                notch.move_drag(x + dx);
            }
        });
        let weak = Rc::downgrade(&self.0);
        drag.connect_drag_end(move |g, dx, _| {
            if let (Some(v), Some((x, _))) = (weak.upgrade(), g.start_point()) {
                let notch = Notch(v);
                notch.drop_item();
                notch.end_drag(x + dx);
            }
        });
        canvas.add_controller(drag);
        let strip = self.0.borrow().strip.clone();
        if let Some(st) = strip {
            let weak = Rc::downgrade(&self.0);
            st.follow(move |now| {
                let v = weak.upgrade()?;
                let v = v.try_borrow().ok()?;
                Some(v.look(now))
            });
            let weak = Rc::downgrade(&self.0);
            st.on_resize(move |w| {
                let Some(v) = weak.upgrade() else { return };
                let notch = Notch(v);
                let fresh = notch.0.try_borrow_mut().map(|mut v| {
                    v.span = w;
                    v.region = (0, 0, 0, 0);
                });
                if fresh.is_ok() {
                    notch.kick();
                } else {
                    glib::idle_add_local_once(move || {
                        if let Ok(mut v) = notch.0.try_borrow_mut() {
                            v.span = w;
                            v.region = (0, 0, 0, 0);
                        }
                        notch.kick();
                    });
                }
            });
            use crate::strip::Zone;
            let weak = Rc::downgrade(&self.0);
            let target = st.downgrade();
            let open_menu: Rc<dyn Fn(Zone, u32)> = Rc::new(move |zone: Zone, button: u32| {
                let Some(target) = target.upgrade() else { return };
                let Some(v) = weak.upgrade() else { return };
                if zone == Zone::Spaces {
                    // A dot in the workspace pill switches to its workspace.
                    let picked = target.hovered_space().and_then(|i| v.borrow().spaces().0.get(i).cloned());
                    if let Some(space) = picked {
                        glib::spawn_future_local(async move {
                            // The empty one after the last may not exist yet: make it on this screen.
                            let _ = gtk::gio::spawn_blocking(move || if space.filled || space.active { kit::wm::focus_space(space.id) } else { kit::wm::focus_space_index(space.idx, &space.output) }).await;
                        });
                    }
                    return;
                }
                let (app, below, monitor, origin, bare) = {
                    let v = v.borrow();
                    // The notch window is centred on its monitor: where its x = 0 lands.
                    let origin = (v.monitor.geometry().width() as f64 - v.window.width() as f64) / 2.0;
                    (v.app.clone(), v.band(App::now()) + 5.0, Some(v.monitor.clone()), origin, v.bare().then(|| v.output.clone()))
                };
                let Some(left) = target.zone_x(zone) else { return };
                target.hold(Some(zone));
                let held = target.downgrade();
                crate::popmenu::then(move || {
                    let Some(held) = held.upgrade() else { return };
                    if held.held() == Some(zone) {
                        held.hold(None);
                    }
                });
                let later = match zone {
                    Zone::Logo => {
                        crate::menubar::system(&app, monitor, left, below);
                        false
                    }
                    Zone::App if bare.is_some() => {
                        crate::menubar::desktop_menu(&app, monitor, left, below);
                        false
                    }
                    Zone::Menu(i) if let Some(output) = &bare => {
                        crate::menubar::desktop_section(&app, monitor, output, left, below, i as usize);
                        false
                    }
                    Zone::App => crate::menubar::app_menu(&app, monitor, left, below),
                    Zone::Menu(i) => {
                        crate::menubar::section(&app, monitor, left, below, i as usize);
                        false
                    }
                    Zone::Win => {
                        crate::menubar::window_menu(&app, monitor, left, below);
                        false
                    }
                    Zone::Date => {
                        // Docked under a notch, the panel keeps the pill's own gap below it.
                        let y = if app.floating() { below } else { target.under_pill().unwrap_or(below) };
                        crate::datepop::show(&app, monitor, origin + target.zone_end(zone).unwrap_or(left), y);
                        false
                    }
                    Zone::Tray(i) => {
                        match button {
                            3 => crate::sni::menu(&app, i as usize, monitor, left, below),
                            2 => crate::sni::activate(&app, i as usize, monitor, left, below, true),
                            _ => crate::sni::activate(&app, i as usize, monitor, left, below, false),
                        }
                        true
                    }
                    _ => false,
                };
                if !later {
                    crate::popmenu::settle();
                }
            });
            self.0.borrow_mut().opener = Some(open_menu.clone());
            let menu_zone = |z: Option<Zone>| matches!(z, Some(Zone::Logo | Zone::App | Zone::Menu(_) | Zone::Win));
            let motion = gtk::EventControllerMotion::new();
            let hover = st.downgrade();
            let slide = open_menu.clone();
            let cornered = Rc::new(Cell::new(None));
            let motion_cornered = cornered.clone();
            let weak = Rc::downgrade(&self.0);
            motion.connect_motion(move |_, x, y| {
                let Some(hover) = hover.upgrade() else { return };
                let full = hover.width() as f64 >= hover.root().map(|r| r.width() as f64).unwrap_or(0.0) - 1.0;
                let corner = if full && y <= 1.5 {
                    if x <= 1.5 { Some(kit::corners::Corner::TopLeft) }
                    else if x >= hover.width() as f64 - 1.5 { Some(kit::corners::Corner::TopRight) }
                    else { None }
                } else { None };
                let previous = motion_cornered.replace(corner);
                if let Some(corner) = corner && previous != Some(corner) && let Some(v) = weak.upgrade() {
                    let (app, output) = { let v = v.borrow(); (v.app.clone(), v.output.clone()) };
                    crate::panel_corner::activate(&app, &output, corner);
                }
                let zone = hover.zone_at(x, y);
                hover.hover(zone);
                if menu_zone(zone) && hover.held().is_some() && hover.held() != zone && (crate::popmenu::is_open() || crate::datepop::is_open()) {
                    if let Some(z) = zone {
                        slide(z, 1);
                    }
                }
            });
            let hover = st.downgrade();
            motion.connect_leave(move |_| {
                let Some(hover) = hover.upgrade() else { return };
                cornered.set(None);
                hover.hover(None);
            });
            st.add_controller(motion);
            let click = gtk::GestureClick::new();
            click.set_button(0);
            let pressed: Rc<Cell<Option<Zone>>> = Rc::new(Cell::new(None));
            let was = pressed.clone();
            let target = st.downgrade();
            click.connect_pressed(move |_, _, x, y| {
                let Some(target) = target.upgrade() else { return };
                target.press(target.zone_at(x, y));
                was.set(if crate::popmenu::is_open() || crate::datepop::is_open() { target.held() } else { None });
            });
            let target = st.downgrade();
            click.connect_end(move |_, _| {
                if let Some(target) = target.upgrade() {
                    target.release();
                }
            });
            let weak = Rc::downgrade(&self.0);
            let target = st.downgrade();
            click.connect_released(move |g, _, x, y| {
                let Some(target) = target.upgrade() else { return };
                let Some(v) = weak.upgrade() else { return };
                let notch = Notch(v);
                let app = notch.0.borrow().app.clone();
                let zone = target.zone_at(x, y);
                let button = g.current_button();
                if zone.is_some() && zone == pressed.take() {
                    crate::popmenu::close();
                    crate::datepop::close();
                    target.hold(None);
                    return;
                }
                match zone {
                    Some(z) if menu_zone(Some(z)) || matches!(z, Zone::Tray(_) | Zone::Date | Zone::Spaces) => open_menu(z, button),
                    Some(Zone::Status) => {
                        // Beside the button: the same origin and bar bottom the menus use.
                        let (below, screen_w, origin) = {
                            let v = notch.0.borrow();
                            let screen_w = v.monitor.geometry().width() as f64;
                            (v.band(App::now()) + 5.0, screen_w, (screen_w - v.window.width() as f64) / 2.0)
                        };
                        // A card lines up with the bar's right end, as far right as the screen allows.
                        let right = screen_w - origin.max(0.0);
                        target.hold(Some(Zone::Status));
                        let held = target.downgrade();
                        let below = if app.floating() { below } else { target.under_pill().unwrap_or(below) };
                        crate::control::toggle_from(&app, right, below, screen_w, move || {
                            if let Some(held) = held.upgrade() && held.held() == Some(Zone::Status) {
                                held.hold(None);
                            }
                        });
                        if !app.control.borrow().as_ref().is_some_and(|c| c.is_open()) {
                            target.hold(None);
                        }
                    }
                    _ => {}
                }
            });
            st.add_controller(click);
            // Scrolling over the workspace pill steps to the previous or next workspace.
            let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            let weak = Rc::downgrade(&self.0);
            let target = st.downgrade();
            scroll.connect_scroll(move |_, _, dy| {
                let over = target.upgrade().is_some_and(|t| t.hot() == Some(Zone::Spaces));
                if over && let Some(v) = weak.upgrade() {
                    Notch(v).scroll_spaces(dy);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            st.add_controller(scroll);
        }
        let weak = Rc::downgrade(&self.0);
        self.0.borrow().window.connect_realize(move |window| {
            if let Some(v) = weak.upgrade() {
                Notch(v).kick();
            }
            // The monitor may initially report an integer scale. Use the
            // compositor's preferred fractional scale once the surface has it.
            if let Some(surface) = window.surface() {
                Self::align_height_later(weak.clone());
                let weak = weak.clone();
                surface.connect_scale_notify(move |_| Self::align_height_later(weak.clone()));
            }
        });
        let weak = Rc::downgrade(&self.0);
        self.0.borrow().window.connect_unmap(move |_| {
            let Some(v) = weak.upgrade() else { return };
            let Ok(mut v) = v.try_borrow_mut() else { return };
            let app = v.app.clone();
            if let (Some((effect, _)), Some(blur)) = (v.effect.take(), app.blur.as_ref()) {
                blur.detach(effect);
            }
            v.frost.clear();
        });
    }

    fn align_height_later(weak: Weak<RefCell<View>>) {
        glib::idle_add_local_once(move || {
            let Some(view) = weak.upgrade() else { return };
            {
                let mut v = view.borrow_mut();
                if v.canvas.height_request() == v.surface_height() {
                    return;
                }
                let wide = v.grown;
                v.grow(wide);
            }
            Notch(view).kick();
        });
    }

    pub fn output(&self) -> String {
        self.0.borrow().output.clone()
    }

    /// Where the notch comes to rest, for the startup animation to close onto; none under a bar.
    pub fn rest(&self) -> Option<crate::intro::Rest> {
        let v = self.0.borrow();
        let float = v.float.target().clamp(0.0, 1.0);
        (v.app.dock() == Dock::Screen).then(|| crate::intro::Rest { top: v.lift_at(float), width: v.w.target(), depth: v.header() + v.depth.target().max(0.0), radius: v.r.target(), float })
    }

    pub fn destroy(&self) {
        let (window, canvas, open, app) = {
            let v = self.0.borrow();
            (v.window.clone(), v.canvas.clone(), v.open, v.app.clone())
        };
        if open {
            app.set_open(false);
        }
        draw::forget(&canvas);
        if let Some(st) = self.0.borrow().strip.as_ref() {
            draw::forget(st);
        }
        let calm = self.0.borrow_mut().calm.take();
        if let Some(id) = calm {
            id.remove();
        }
        let triggers = std::mem::take(&mut self.0.borrow_mut().panel_triggers);
        for trigger in triggers {
            trigger.destroy();
        }
        let scrim = self.0.borrow_mut().scrim.take();
        if let Some(c) = scrim {
            c.destroy();
        }
        let over = self.0.borrow_mut().over.take();
        if let Some((w, c)) = over {
            draw::forget(&c);
            w.destroy();
        }
        let effect = self.0.borrow_mut().effect.take();
        if let (Some((effect, _)), Some(blur)) = (effect, app.blur.as_ref()) {
            blur.detach(effect);
        }
        window.destroy();
    }

    pub fn refresh_corners(&self) {
        let (app, monitor, old) = {
            let mut v = self.0.borrow_mut();
            (v.app.clone(), v.monitor.clone(), std::mem::take(&mut v.panel_triggers))
        };
        for window in old { window.destroy(); }
        self.0.borrow_mut().panel_triggers = crate::panel_corner::triggers(&app, &monitor);
    }

    /// Shows it over the workspaces that cover the screen while they're open (`on`).
    pub fn lift(&self, on: bool) {
        let v = self.0.borrow();
        let now = App::now();
        if !on {
            v.lowered.set(now);
        }
        v.window.set_layer(if on { Layer::Overlay } else { v.bar_layer(now) });
    }

    /// A fullscreen app covers the screen or no longer does: under it, or back to its own layer.
    pub fn relayer(&self) {
        let Ok(v) = self.0.try_borrow() else { return };
        let (layer, to) = (v.window.layer(), v.bar_layer(App::now()));
        if layer != Layer::Overlay && layer != to {
            v.window.set_layer(to);
        }
    }

    pub fn surface(&self) -> Option<gdk::Surface> {
        self.0.borrow().window.surface()
    }

    /// Follows a send that went on, in step with it so nothing of it is missed.
    pub fn sharing(&self) {
        if let Ok(mut v) = self.0.try_borrow_mut() {
            if !v.open {
                return;
            }
            v.cards_step(App::now());
            v.canvas.queue_draw();
        }
        self.kick();
    }

    pub fn redraw(&self) {
        let resize = {
            let v = self.0.borrow();
            v.canvas.queue_draw();
            if let Some(st) = &v.strip {
                st.queue_draw();
            }
            // The call's clock gains a digit (9:59 to 10:00, 59:59 to 1:00:00): the island is
            // sized again, or the time runs out of it.
            let len = if v.app.call.borrow().is_some() { v.call_time(App::now()).len() } else { 0 };
            len > 0 && v.call_len.replace(len) != len
        };
        if resize {
            self.refresh();
        }
    }

    pub fn restyle(&self) {
        let app = self.0.borrow().app.clone();
        let (wide, floating, reserve, header) = (app.wide(), app.floating(), app.zone(), app.header());
        {
            let mut v = self.0.borrow_mut();
            let now = App::now();
            v.window.set_exclusive_zone(reserve);
            let bar = wide || app.menubar();
            if bar && (!v.grown || v.canvas.height_request() != v.surface_height()) {
                v.grow(true);
            }
            v.menu.go(if app.menubar() { 1.0 } else { 0.0 }, now, MORPH_MS, MORPH);
            v.widen.go(if wide { 1.0 } else { 0.0 }, now, MORPH_MS, MORPH);
            v.float.go(if floating { 1.0 } else { 0.0 }, now, MORPH_MS, MORPH);
            let head = v.target(now);
            let (w, depth, r) = v.geometry(&head, now);
            let r = v.rounded(r, depth);
            v.w.go(w, now, MORPH_MS, MORPH);
            v.r.go(r, now, MORPH_MS, MORPH);
            if let Some(st) = &v.strip {
                st.set_header(header);
            }
            v.region = (0, 0, 0, 0);
        }
        self.refresh();
    }

    pub fn redraw_strip(&self) {
        if let Some(st) = self.0.borrow().strip.as_ref() {
            st.queue_draw();
        }
    }

    pub fn redraw_wings(&self) {
        let v = self.0.borrow();
        if v.bars.is_visible() {
            v.bars.set(&v.app.spectrum.borrow());
        }
    }

    pub fn open_zone(&self, zone: crate::strip::Zone, button: u32) -> bool {
        let opener = self.0.borrow().opener.clone();
        match opener {
            Some(f) => {
                self.with_bar(zone, move || f(zone, button));
                true
            }
            None => false,
        }
    }

    pub fn restrip(&self) {
        if let Ok(v) = self.0.try_borrow() {
            if let Some(st) = &v.strip {
                st.queue_draw();
            }
        }
    }

    pub fn is_open(&self) -> bool {
        self.0.borrow().open
    }

    pub fn show_phone(&self) {
        let app = self.0.borrow().app.clone();
        crate::phone::refresh(&app);
        if self.is_open() {
            self.switch_tab(Tab::Phone);
        } else {
            self.0.borrow_mut().tab = Tab::Phone;
            self.set_open(true);
        }
    }

    pub fn show_tray(&self) {
        if self.is_open() {
            self.switch_tab(Tab::Tray);
        } else {
            self.0.borrow_mut().tab = Tab::Tray;
            self.set_open(true);
        }
    }

    pub fn hovered(&self) -> bool {
        self.0.try_borrow().is_ok_and(|v| v.hovered)
    }

    pub fn set_open(&self, open: bool) {
        let mut closed_scrim = None;
        let app = {
            let mut v = self.0.borrow_mut();
            if v.open == open {
                return;
            }
            v.open = open;
            v.dwell += 1;
            v.leave += 1;
            if open {
                v.feel.retain(|_| false);
            }
            if !open {
                v.tuning = false;
                v.sliding = false;
                v.tune.go(0.0, App::now(), 160, motion::FAST_EFFECTS);
                if !v.dropping {
                    v.tab = Tab::Nook;
                }
                v.day = 0;
                v.scrolls = Default::default();
                v.edit = edit::Edit::default();
            }
            if open {
                v.layout = kit::notch::read(&crate::config::table());
                // It opens on its tab, with nothing to slide from.
                let tab = v.tab;
                v.turn(tab, App::now());
                let at = v.page.target();
                v.page.set(at);
            }
            if open && v.app.prefs.borrow().notch_close == "click" && v.scrim.is_none() {
                let weak = Rc::downgrade(&self.0);
                v.scrim = Some(crate::paint::scrim(Some(&v.monitor), move || {
                    if let Some(v) = weak.upgrade() {
                        Notch(v).set_open(false);
                    }
                }));
                v.region = (0, 0, 0, 0);
            } else if !open {
                closed_scrim = v.scrim.take();
            }
            v.app.clone()
        };
        if let Some(scrim) = closed_scrim {
            scrim.destroy();
        }
        if open {
            crate::calendar::refresh(&app);
            crate::privacy::look(&app);
            if self.0.borrow().tab == Tab::Tray {
                crate::share::scan(&app);
            }
        }
        app.set_open(open);
        self.refresh();
    }

    pub fn refresh(&self) {
        let start_dwell = {
            let Ok(mut v) = self.0.try_borrow_mut() else {
                let weak = Rc::downgrade(&self.0);
                glib::idle_add_local_once(move || {
                    if let Some(v) = weak.upgrade() {
                        Notch(v).refresh();
                    }
                });
                return;
            };
            if let Some(st) = &v.strip {
                st.queue_draw();
            }
            v.retarget()
        };
        if start_dwell {
            self.dwell();
        }
        self.settle_away();
        self.kick();
    }

}

const POINT: Face = Face::Text(560);
const REST: Face = Face::Text(450);

/// Whether the menu bar with the backdrop `look` lies on a shade: "clear" has none, and "glass"
/// only where Reduce effects leaves it out.
fn shadowed(prefs: &crate::config::Prefs) -> bool {
    match prefs.menubar_look.as_str() {
        _ if prefs.bar_solid => false,
        "clear" => false,
        "glass" => kit::effects::reduced(),
        _ => true,
    }
}

impl View {
    fn header(&self) -> f64 {
        self.app.header()
    }

    fn target(&self, now: i64) -> Head {
        if self.open {
            return Head::Open;
        }
        if let Some(p) = self.app.peek.borrow().clone() {
            return Head::Peek(p);
        }
        if self.app.call.borrow().is_some() {
            return Head::Call;
        }
        Head::Idle(self.app.media.borrow().wings(now))
    }

    fn clock_width(&self) -> f64 {
        let text: String = self.shown.iter().collect();
        self.text_width(&text, 16.0, Face::Number(500)).max(self.text_width("00:00", 16.0, Face::Number(500)))
    }

    fn centre(&self) -> f64 {
        let clock = CENTRE + (self.clock_width() - self.text_width("00:00", 16.0, Face::Number(500))).max(0.0);
        // A workspace pill wider than the clock widens the island while it shows.
        if self.pill.showing() { clock.max(self.pill.width() + 2.0 * PILL_MARGIN) } else { clock }
    }

    /// The workspace pill shows in the notch: chosen in Settings, or when there is no top bar to
    /// hold it.
    fn pill_in_notch(&self) -> bool {
        self.app.prefs.borrow().notch_spaces || !self.bar_spaces()
    }

    fn note_buttons(&self, peek: &Peek) -> Vec<(Rect, String)> {
        let Peek::Notification { actions, .. } = peek else { return Vec::new() };
        if actions.is_empty() {
            return Vec::new();
        }
        let top = match self.app.dock() {
            Dock::Screen => 0.0,
            Dock::Bar => self.header(),
        };
        let half = self.w.target() / 2.0;
        let (x0, x1) = (CX - half + PANEL_PAD, CX + half - PANEL_PAD);
        let gap = GAP_CONTROLS;
        let n = actions.len() as f64;
        let bw = ((x1 - x0) - gap * (n - 1.0)) / n;
        // Buttons keep the note's side padding at the bottom too.
        let y = top + peek.height() - PANEL_PAD - 34.0;
        actions.iter().enumerate().map(|(i, (_, label))| (Rect { x: x0 + i as f64 * (bw + gap), y, w: bw, h: 34.0 }, label.clone())).collect()
    }

    fn hot_at(&self, x: f64, y: f64, now: i64) -> Option<Hot> {
        if !self.open {
            if let Head::Peek(p @ Peek::Notification { .. }) = &self.head {
                return self.note_buttons(p).iter().position(|(r, _)| r.contains(x, y)).map(Hot::Action);
            }
            return None;
        }
        if self.volume_zone(now).is_some_and(|z| z.contains(x, y)) {
            return Some(Hot::Volume);
        }
        if self.lights_rect().is_some_and(|r| r.contains(x, y)) {
            return Some(Hot::Lights);
        }
        if self.edit.on {
            return self.edit_at(x, y, now);
        }
        if self.power_rect(now).contains(x, y) {
            return Some(Hot::Power);
        }
        if self.gear_rect(now).contains(x, y) {
            return Some(Hot::Gear);
        }
        if self.pencil_rect(now).contains(x, y) {
            return Some(Hot::Edit);
        }
        if let Some(i) = self.tab_rects().iter().position(|(r, _, _)| r.contains(x, y)) {
            return Some(Hot::Tab(i));
        }
        match self.tab {
            Tab::Nook => {
                if self.can_switch(now) && self.switch_rect().contains(x, y) {
                    return Some(Hot::CallSwitch);
                }
                if self.showing_call(now) && self.span(Section::Media).is_some() {
                    let (mute, open) = self.call_buttons();
                    if mute.contains(x, y) {
                        return Some(Hot::CallMute);
                    }
                    if open.contains(x, y) {
                        return Some(Hot::CallOpen);
                    }
                }
                if let Some(i) = (0..self.tools().len()).find(|&i| self.tool_rect(i).contains(x, y)) {
                    return Some(Hot::Tool(i));
                }
                if let Some(i) = self.day_rects().iter().position(|(r, _)| r.contains(x, y)) {
                    return Some(Hot::Day(i));
                }
                let p = self.player(now)?;
                if let Some(i) = p.controls.iter().position(|(r, _)| r.contains(x, y)) {
                    return Some(Hot::Control(i));
                }
                let m = self.app.media.borrow();
                (p.seek.contains(x, y) && m.timing == Timing::Timed && m.can_seek).then_some(Hot::Seek)
            }
            Tab::Phone => {
                let phone = crate::phone::phone()?;
                if crate::phone::next().is_some() && self.phone_switch_rect().contains(x, y) {
                    return Some(Hot::PhoneSwitch);
                }
                if !phone.reachable {
                    return None;
                }
                if let Some(i) = (0..crate::phone::actions().len()).find(|&i| self.phone_action_rect(i).contains(x, y)) {
                    return Some(Hot::PhoneAction(i));
                }
                if !self.phone_section_rect().contains(x, y) {
                    return None;
                }
                let first = crate::phone::call().is_some() as usize;
                (0..phone.notes.len()).find(|&i| phone.notes[i].dismissable && self.dismiss_rect(first + i).contains(x, y)).map(Hot::PhoneDismiss)
            }
            Tab::Tray => {
                if self.tiles_rect().contains(x, y) {
                    for i in 0..crate::tray::len() {
                        if self.remove_rect(i).contains(x, y) {
                            return Some(Hot::Remove(i));
                        }
                        if self.tile_rect(i).contains(x, y) {
                            return Some(Hot::Tile(i));
                        }
                    }
                }
                if crate::tray::len() > 0 && self.clear_rect().contains(x, y) {
                    return Some(Hot::Clear);
                }
                match self.card_at(x, y)? {
                    Landing::Device(i) => (crate::tray::len() > 0).then_some(Hot::Device(i)),
                    Landing::Sender(i) => Some(Hot::Sender(i)),
                    Landing::Files => None,
                }
            }
        }
    }

    /// A card or tile corner in the open sheet: `radius` at the default Roundness, following the
    /// notch's own roundness and never past a pill.
    fn corner(&self, radius: f64, h: f64) -> f32 {
        crate::metrics::scaled(radius, self.app.notch_round(), h) as f32
    }

    fn body_top(&self) -> f64 {
        self.header() + 10.0
    }

    fn tab_rects(&self) -> Vec<(Rect, &'static str, &'static str)> {
        let mid = self.header() / 2.0;
        let mut x = CX - SHEET_W / 2.0 + 14.0;
        let mut out = Vec::with_capacity(TABS.len());
        for (_, icon, label) in self.tabs() {
            let w = 40.0 + self.text_width(label, 14.0, POINT).ceil() + 12.0;
            out.push((Rect { x, y: mid - 13.0, w, h: 26.0 }, icon, label));
            x += w + 6.0;
        }
        out
    }

    /// Slides to `tab` from wherever the sheet is.
    fn turn(&mut self, tab: Tab, now: i64) {
        let mut pages: Vec<Tab> = self.tabs().iter().map(|t| t.0).collect();
        // A hidden one can be open as well (`digit msg`, a dragged file).
        for t in [self.tab, tab] {
            if !pages.contains(&t) {
                pages.push(t);
            }
        }
        self.page.go(pages.iter().position(|t| *t == tab).unwrap_or(0) as f64, now, 360, motion::STANDARD);
        self.pages = pages;
        self.tab = tab;
    }

    /// The highlight behind the open tab, which slides along with the sheet, and how much of it shows.
    fn tab_pill(&self, now: i64) -> Option<(Rect, f64)> {
        let (tabs, rects) = (self.tabs(), self.tab_rects());
        let rect = |i: usize| self.pages.get(i).and_then(|p| tabs.iter().position(|t| t.0 == *p)).map(|i| rects[i].0);
        let at = self.page.value(now).max(0.0);
        let (i, t) = (at as usize, at.fract());
        match (rect(i), rect(i + 1)) {
            (Some(a), Some(b)) => Some((Rect { x: a.x + (b.x - a.x) * t, w: a.w + (b.w - a.w) * t, ..a }, 1.0)),
            (Some(a), None) => Some((a, 1.0 - t)),
            (None, Some(b)) => Some((b, t)),
            _ => None,
        }
    }

    /// The power menu's button, last in the row.
    fn power_rect(&self, now: i64) -> Rect {
        let r1 = self.wings(&Head::Open, now).3;
        let mid = self.header() / 2.0;
        Rect { x: r1 - 22.0, y: mid - 13.0, w: 26.0, h: 26.0 }
    }

    fn gear_rect(&self, now: i64) -> Rect {
        let p = self.power_rect(now);
        Rect { x: p.x - 30.0, ..p }
    }

    /// The pencil before the gear.
    fn pencil_rect(&self, now: i64) -> Rect {
        let g = self.gear_rect(now);
        Rect { x: g.x - 30.0, ..g }
    }

    fn over_body(&self, x: f64, y: f64, now: i64) -> bool {
        let half = self.w.value(now).max(self.w.target()) / 2.0 + 4.0;
        let depth = self.header() + self.depth.value(now).max(self.depth.target());
        (x - CX).abs() <= half && y <= depth
    }

    fn landing_at(&self, x: f64, y: f64) -> Option<Landing> {
        if !self.open || self.tab != Tab::Tray {
            return None;
        }
        Some(self.card_at(x, y).unwrap_or(Landing::Files))
    }

    fn badge_icon(&self) -> Option<gdk::Paintable> {
        let player = self.app.media.borrow().player.clone();
        let mut cache = self.badge.borrow_mut();
        if cache.as_ref().is_none_or(|(k, _)| *k != player) {
            let scale = self.window.scale_factor().max(1);
            *cache = Some((player.clone(), draw::app_icon(&self.app.apps, &player, 26, scale)));
        }
        cache.as_ref().and_then(|(_, p)| p.clone())
    }

    fn island_width(&self, summary: &str, body: &str) -> f64 {
        let size = if body.is_empty() { 36.0 } else { 46.0 };
        let title = self.text_width(summary, 16.0, Face::Text(600));
        let line = self.text_width(body, 15.0, REST);
        let stamp = self.text_width("now", 14.0, REST);
        (18.0 + size + 14.0 + (title + 12.0 + stamp).max(line) + 22.0).clamp(340.0, 580.0)
    }

    /// The top bar shows the workspace row beside its logo, so the notch leaves the dots out.
    fn bar_spaces(&self) -> bool {
        self.strip.is_some() && (self.app.wide() || self.app.menubar())
    }

    fn spaces(&self) -> (Vec<crate::compositor::Space>, usize) {
        let all = self.app.spaces.borrow();
        let list: Vec<_> = all.iter().filter(|s| s.output == self.output && (s.filled || s.active)).cloned().collect();
        // None is while the desktop shows: past the end, so no dot is marked.
        let active = list.iter().position(|s| s.active).unwrap_or(list.len());
        (with_next(list, &all, &self.output), active)
    }


    fn room(&self) -> f64 {
        let n = self.app.lights.borrow().count();
        if n == 0 { 0.0 } else { 8.0 + LIGHT * n as f64 }
    }

    /// Left edge for a leading icon or disc `size` tall: as far from the shape's left edge as
    /// from its top and bottom. `l0` is the left wing's start (12 px in from the edge).
    fn lead(&self, l0: f64, size: f64) -> f64 {
        l0 - 12.0 + ((self.header() - size) / 2.0).max(0.0)
    }

    /// Applies the notch roundness to a corner radius. A closed notch can grow no rounder
    /// than a pill; an open one has more room.
    fn rounded(&self, r: f64, depth: f64) -> f64 {
        let limit = if depth > 0.0 { 60.0 } else { (self.header() / 2.0).floor() };
        (r * self.app.notch_round()).clamp(0.0, limit.max(r))
    }

    fn geometry(&self, head: &Head, _now: i64) -> (f64, f64, f64) {
        let room = 2.0 * self.room();
        match head {
            Head::Idle(media) => {
                // The cover sits in the left wing and the wave on the right, like the iPhone's island.
                let (left, right): (f64, f64) = if *media { (28.0, 8.0 + crate::bars::W as f64) } else { (0.0, 0.0) };
                let side = left.max(right);
                (self.centre() + room + if side > 0.0 { 2.0 * (side - 8.0).max(0.0) } else { 0.0 }, 0.0, self.idle_r())
            }
            Head::Peek(p @ Peek::Notification { summary, body, .. }) => {
                let depth = match self.app.dock() {
                    Dock::Screen => (p.height() - self.header()).max(0.0),
                    Dock::Bar => p.height(),
                };
                (self.island_width(summary, body) + room, depth, p.radius())
            }
            // The device's name sits in the right wing, which grows to hold it (up to a point; past
            // that it ends in "…"), so it never runs into the clock.
            Head::Peek(Peek::Output { name, .. }) => {
                let wing = (self.text_width(name, 14.0, POINT) + 28.0).clamp(Peek::Output { name: String::new(), icon: "" }.wing(), 260.0);
                (self.centre() + room + 2.0 * wing, 0.0, self.idle_r())
            }
            Head::Peek(p @ Peek::Osd { text, level: None, .. }) => {
                // As wide as its text, which stays clear of the clock.
                let wing = (self.text_width(text, 15.0, POINT) + 28.0).clamp(p.wing(), 260.0);
                (self.centre() + room + 2.0 * wing, 0.0, self.idle_r())
            }
            Head::Peek(p) => (self.centre() + room + 2.0 * p.wing(), 0.0, self.idle_r()),
            Head::Call => {
                // Size for the widest digits of the current length, so the island holds still
                // while the seconds tick (it only grows when a digit is added).
                let time = self.call_time(App::now());
                let widest = ['0', '8'].iter().map(|d| self.text_width(&time.chars().map(|c| if c.is_ascii_digit() { *d } else { c }).collect::<String>(), 15.0, Face::Number(560))).fold(0.0, f64::max);
                let left = 30.0 + widest.max(self.text_width("0:00", 15.0, Face::Number(560))).ceil();
                let right = 12.0 + crate::bars::W as f64;
                (self.centre() + room + 2.0 * (left.max(right) - 8.0).max(0.0), 0.0, self.idle_r())
            }
            Head::Open => (SHEET_W, if self.edit.on { EDIT_DEPTH } else { OPEN_DEPTH } + ISLAND_PAD * self.float.target().clamp(0.0, 1.0), 26.0),
        }
    }

    fn retarget(&mut self) -> bool {
        let now = App::now();
        let timed = self.app.media.borrow().timing == Timing::Timed;
        if timed && !self.timed {
            self.fill.set(0.0);
            self.fill.go(1.0, now, 520, motion::EMPHASIZED_DECEL);
        }
        self.timed = timed;
        let clock: Vec<char> = self.app.clock.borrow().chars().collect();
        if clock != self.shown {
            let mut roll = vec![None; clock.len()];
            if clock.len() == self.shown.len() {
                let mut k = 0;
                for i in (0..clock.len()).rev() {
                    if clock[i] != self.shown[i] {
                        roll[i] = Some(now + k * 40_000);
                        k += 1;
                    }
                }
            }
            self.was = std::mem::replace(&mut self.shown, clock);
            self.roll = roll;
        }
        // Before sizing the island: a workspace pill in the notch can widen it.
        {
            let (list, active) = self.spaces();
            let always = self.app.prefs.borrow().bar_spaces;
            let in_notch = self.pill_in_notch();
            let filled: Vec<bool> = list.iter().map(|s| s.filled).collect();
            if let Some(st) = &self.strip {
                st.set_spaces(if in_notch { Vec::new() } else { filled.clone() }, active, always && !in_notch);
            }
            self.pill.update(if in_notch { filled } else { Vec::new() }, active, false, now);
        }
        let want = self.target(now);
        self.rise(&want);
        let was_peek = matches!(self.want, Head::Peek(_));
        let (w, depth, r) = self.geometry(&want, now);
        let r = self.rounded(r, depth);
        let (ms, curve) = if self.open {
            (500, motion::DEFAULT_SPATIAL)
        } else if depth > 0.0 || self.depth.target() > 0.0 && matches!(want, Head::Peek(_)) {
            (440, motion::DEFAULT_SPATIAL)
        } else if matches!(want, Head::Peek(_)) {
            (350, motion::FAST_SPATIAL)
        } else {
            (450, motion::RETURN_SPATIAL)
        };
        self.w.go(w, now, ms, curve);
        self.depth.go(depth, now, ms, curve);
        self.r.go(r, now, ms, curve);
        if self.open && self.sheet.target() < 1.0 {
            self.sheet.after(1.0, now, ms * 11 / 20, 220, motion::STANDARD);
        } else if !self.open {
            self.sheet.go(0.0, now, 90, motion::FAST_EFFECTS);
        }
        self.back.go(if matches!(want, Head::Peek(_)) { 1.0 } else { 0.0 }, now, 200, motion::STANDARD);
        let hush = if self.app.dock() == Dock::Screen && matches!(want, Head::Peek(Peek::Notification { .. })) { 0.0 } else { 1.0 };
        if self.hush.target() != hush {
            if hush == 0.0 {
                self.hush.go(0.0, now, 120, motion::FAST_EFFECTS);
            } else {
                self.hush.after(1.0, now, 180, 260, motion::STANDARD);
            }
        }
        let gauge = match &want {
            Head::Peek(Peek::Volume { level, .. }) => Some((*level, matches!(self.head, Head::Peek(Peek::Volume { .. })))),
            Head::Peek(Peek::Osd { level: Some(level), .. }) => Some((*level, matches!(self.head, Head::Peek(Peek::Osd { level: Some(_), .. })))),
            _ => None,
        };
        if let Some((level, same)) = gauge {
            if !same {
                self.meter.set(level);
            }
            self.meter.go(level.clamp(0.0, 1.0), now, 200, motion::STANDARD);
        }
        {
            let lights = self.app.lights.borrow();
            for (light, on) in self.lights.iter_mut().zip(lights.shown()) {
                light.go(if on { 1.0 } else { 0.0 }, now, 320, motion::STANDARD);
            }
            if let Some(mode) = lights.record {
                self.taping.set(mode);
            }
        }
        let playing = self.app.media.borrow().playing;
        self.art_scale.go(if playing { 1.0 } else { 0.85 }, now, 400, motion::DEFAULT_SPATIAL);
        if self.head.same(&want) {
            self.head = want.clone();
            if self.fade.target() < 1.0 {
                self.fade.go(1.0, now, 200, motion::STANDARD);
            }
        } else if self.fade.target() > 0.0 {
            self.fade.go(0.0, now, 110, motion::FAST_EFFECTS);
        }
        let now_peek = matches!(want, Head::Peek(_));
        self.want = want;
        was_peek && !now_peek && self.hovered && !self.open && self.app.prefs.borrow().hover
    }

    fn step(&mut self, now: i64) -> bool {
        if self.fade.target() == 0.0 && self.fade.settled(now) {
            self.head = self.want.clone();
            let shape_left = self.w.left_ms(now).max(self.depth.left_ms(now));
            self.fade.at(1.0, now, now + shape_left * 400, 200, motion::STANDARD);
        }
        if self.above {
            let slides = self.over_slides();
            if matches!(&self.want, Head::Peek(p) if p.over_fullscreen()) {
                if self.over_in.target() < 1.0 {
                    let (ms, curve) = if slides { (320, motion::SETTLE) } else { (160, motion::STANDARD) };
                    self.over_in.go(1.0, now, ms, curve);
                }
            } else if self.over_in.target() > 0.0 {
                let (ms, curve) = if slides { (motion::PANEL_CLOSE_MS, motion::LEAVE) } else { (280, motion::STANDARD) };
                self.over_in.go(0.0, now, ms, curve);
            } else if self.over_in.settled(now) {
                self.set_above(false);
            }
            if let Some((_, c)) = &self.over {
                c.set_opacity(if slides { 1.0 } else { self.over_in.value(now).clamp(0.0, 1.0) });
            }
        }
        let scrolling = self.scroll_step(now);
        let sending = self.open && self.cards_step(now);
        self.update_region(now);
        self.update_frost(now);
        self.place_bars(now);
        if self.grown && !self.app.wide() && !self.app.menubar() && self.widen.target() == 0.0 && self.widen.settled(now) && self.menu.settled(now) {
            self.grow(false);
        }
        let wide = self.widen.value(now).max(self.menu.value(now));
        if self.bar_away.iter().chain(&self.card).any(|t| !t.settled(now)) || !self.widen.settled(now) || !self.menu.settled(now) || !self.glass.settled(now) || !self.shadow.settled(now) || !self.float.settled(now) || wide > 0.0 && (!self.w.settled(now) || !self.r.settled(now)) {
            if let Some(st) = &self.strip {
                st.queue_draw();
            }
            crate::shade::changed();
        } else if self.bar_hidden(0) && self.bar_hidden(1) && let Some(st) = self.strip.as_ref().filter(|s| s.drawn()) {
            // Once more, for nothing of it to stay.
            st.queue_draw();
        }
        let glass = if self.glassy() { 1.0 } else { 0.0 };
        if self.glass.target() != glass {
            self.glass.go(glass, now, 360, motion::STANDARD);
        }
        let shadow = if shadowed(&self.app.prefs.borrow()) { 1.0 } else { 0.0 };
        if self.shadow.target() != shadow {
            self.shadow.go(shadow, now, 360, motion::STANDARD);
        }
        let tweens = [&self.w, &self.depth, &self.r, &self.fade, &self.sheet, &self.back, &self.meter, &self.art_scale, &self.fill, &self.tune, &self.hush, &self.page, &self.flip, &self.float, &self.widen, &self.menu, &self.glass, &self.shadow, &self.over_in, &self.notch_away];
        let moving = self.feel.busy(now) || self.land.busy(now) || self.tiles.step(now) || tweens.into_iter().chain(&self.bar_away).chain(&self.card).chain(self.glow.iter()).chain(self.lights.iter()).any(|t| !t.settled(now));
        let rolling = !motion::reduced() && self.roll.iter().flatten().any(|t| motion::since(*t, now, ROLL) < ROLL);
        let showing = self.pill.showing();
        let pill = self.pill.step(now);
        if showing != self.pill.showing() && !self.open {
            // The pill folded away: the island goes back to the clock's width.
            let (w, _, _) = self.geometry(&self.want.clone(), now);
            self.w.go(w, now, 450, motion::RETURN_SPATIAL);
            let view = self.canvas.imp().view.borrow().clone();
            glib::idle_add_local_once(move || {
                if let Some(v) = view.upgrade() {
                    Notch(v).settle_away();
                }
            });
        }
        moving || rolling || pill || scrolling || sending || self.edit.busy(now) || self.app.palette_moving(now)
    }

    fn call_time(&self, now: i64) -> String {
        let since = self.app.call.borrow().as_ref().map_or(now, |c| c.since);
        let t = ((now - since).max(0) / 1_000_000) as u64;
        if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
    }

    fn place_bars(&self, now: i64) {
        let call = matches!(self.head, Head::Call);
        let shift = self.notch_shift(now);
        let show = !self.open && (matches!(self.head, Head::Idle(true)) || call) && !(self.notch_hidden() && self.notch_away.settled(now));
        if show {
            let (_, _, _, r1) = self.wings(&self.head, now);
            let mid = self.header() / 2.0;
            let x = (r1 - crate::bars::W as f64).round() as i32;
            // At the screen's edge it can go no further up, so it's gone by then.
            let y = (mid + self.body_lift(now) - crate::bars::H as f64 / 2.0 - shift).round().max(0.0) as i32;
            if self.bars.margin_start() != x {
                self.bars.set_margin_start(x);
            }
            if self.bars.margin_top() != y {
                self.bars.set_margin_top(y);
            }
            let pal = self.pal.get();
            let tint = if call { Some(GREEN) } else { self.app.media.borrow().tint };
            self.bars.ink(tint.map_or(pal.ink_sec, |t| legible(t, &pal)));
            self.bars.set_opacity(self.fade.value(now).clamp(0.0, 1.0) * (1.0 - 2.0 * self.notch_away.value(now)).clamp(0.0, 1.0));
            if !self.bars.is_visible() {
                self.bars.set(&self.app.spectrum.borrow());
            }
        }
        if self.bars.is_visible() != show {
            self.bars.set_visible(show);
        }
    }

    /// A notice about the computer comes down over a fullscreen app: the notch goes up to the
    /// Overlay layer while it shows, with the menu bar beside it hidden, and back down after.
    fn rise(&mut self, want: &Head) {
        let notice = |h: &Head| matches!(h, Head::Peek(p) if p.over_fullscreen());
        // Asked once as a notice comes in, not on each refresh while it shows.
        if notice(want) && !notice(&self.want) && !self.above && self.app.prefs.borrow().fullscreen_peeks && kit::wm::fullscreen_on(&self.output) {
            self.set_above(true);
        }
    }

    fn set_above(&mut self, above: bool) {
        self.above = above;
        self.over_in = Tween::still(0.0);
        if above && self.over.is_none() {
            self.over = Some(self.over_surface());
        }
        if let Some((window, canvas)) = &self.over {
            window.set_visible(above);
            canvas.queue_draw();
        }
    }

    /// The docked notch slides down from the edge; the floating Dynamic Island fades.
    fn over_slides(&self) -> bool {
        !self.app.floating() && !motion::reduced()
    }

    /// How far up the notch is drawn on `canvas`: off the top edge while the notice surface
    /// slides in or out, and on the notch's own surface while it hides.
    fn over_shift(&self, canvas: &Canvas, now: i64) -> f64 {
        if canvas == &self.canvas {
            return self.notch_shift(now);
        }
        if !self.over_slides() {
            return 0.0;
        }
        let tall = self.header() + self.depth.value(now).max(0.0) + self.body_lift(now) + 2.0;
        (1.0 - self.over_in.value(now).clamp(0.0, 1.0)) * tall.ceil()
    }

    fn surface_height(&self) -> i32 {
        let scale = self.window.surface().map_or_else(|| self.monitor.scale(), |s| s.scale());
        surface_height(self.header(), scale, self.monitor.geometry().height())
    }

    fn over_surface(&self) -> (gtk::Window, Canvas) {
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some("digit-notice"));
        window.set_anchor(Edge::Top, true);
        // Right at the top edge, whatever the bar reserves.
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_monitor(Some(&self.monitor));
        window.add_css_class("digit");
        let h = self.surface_height();
        window.set_default_size(WIDTH as i32, h);
        let canvas = Canvas::default();
        canvas.set_size_request(WIDTH as i32, h);
        canvas.set_can_target(false);
        *canvas.imp().view.borrow_mut() = self.canvas.imp().view.borrow().clone();
        window.set_child(Some(&canvas));
        window.connect_map(|w| {
            if let Some(surface) = w.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });
        (window, canvas)
    }

    fn off(&self) -> i32 {
        (self.span - WIDTH as i32).max(0) / 2
    }

    fn grow(&mut self, wide: bool) {
        self.grown = wide;
        let span = if wide { self.monitor.geometry().width().max(WIDTH as i32) } else { WIDTH as i32 };
        let h = self.surface_height();
        self.canvas.set_size_request(WIDTH as i32, h);
        if let Some((window, canvas)) = &self.over {
            window.set_default_size(WIDTH as i32, h);
            canvas.set_size_request(WIDTH as i32, h);
        }
        if let Some(st) = &self.strip {
            st.set_size_request(span, h);
        }
        self.window.set_default_size(span, h);
        self.region = (0, 0, 0, 0);
    }

    fn bar_layer(&self, now: i64) -> Layer {
        crate::panel_corner::bar_layer(self.app.covered(&self.output), self.window.layer(), now - self.lowered.get())
    }

    fn lift(&self, now: i64) -> f64 {
        self.lift_at(self.float.value(now))
    }

    /// Where the content sits below the shape's top: the float lift, plus the island's top
    /// padding while it is open.
    fn content_lift(&self, now: i64) -> f64 {
        // Peeks (notifications and the like) are laid out in their own height; only the open
        // sheet gets the island's extra top padding.
        let open = if matches!(self.head, Head::Open) || self.open { (self.depth.value(now).max(0.0) / OPEN_DEPTH).clamp(0.0, 1.0) } else { 0.0 };
        self.body_lift(now) + ISLAND_PAD * self.float.value(now).clamp(0.0, 1.0) * open
    }

    fn body_lift(&self, now: i64) -> f64 {
        self.lift_at(self.float.value(now))
    }

    /// The island floats one compositor gap below the screen edge, with or without a menu bar.
    fn lift_at(&self, float: f64) -> f64 {
        self.app.lift() * float.clamp(0.0, 1.0)
    }

    fn band(&self, now: i64) -> f64 {
        let bar = (self.menu.value(now) * (1.0 - self.widen.value(now))).clamp(0.0, 1.0);
        self.header() + self.lift(now) * (1.0 + bar)
    }

    fn idle_r(&self) -> f64 {
        if self.app.floating() { (self.header() / 2.0).floor() } else { 14.0 }
    }

    fn update_region(&mut self, now: i64) {
        let w = self.w.value(now).max(self.w.target()) + 12.0;
        let lift = self.lift_at(self.float.value(now).max(self.float.target()));
        let band = self.band(now).max(self.header() + 2.0 * lift * self.menu.target() * (1.0 - self.widen.target())).ceil() as i32;
        let body = lift;
        let h = self.header() + lift.max(body) + self.depth.value(now).max(self.depth.target());
        let rect = ((CX - w / 2.0).floor() as i32 + self.off(), 0, w.ceil() as i32, h.ceil() as i32);
        let ends = self.bar_ends();
        if rect == self.region && ends == self.ends {
            return;
        }
        if let Some(surface) = self.window.surface() {
            let region = cairo::Region::create();
            let span = self.span.max(WIDTH as i32);
            let whole = ends == [-1; 2];
            // Where they hide, the top edge of the screen is left to bring them back, and what
            // shows takes no more clicks from the windows under it than it has to.
            if !whole || self.notch_hidden() {
                let _ = region.union_rectangle(&cairo::RectangleInt::new(0, 0, span, hide::EDGE_PX));
                if !whole {
                    let _ = region.union_rectangle(&cairo::RectangleInt::new(0, 0, ends[0], band));
                    let _ = region.union_rectangle(&cairo::RectangleInt::new(span - ends[1], 0, ends[1], band));
                }
            }
            if !self.notch_hidden() {
                let _ = region.union_rectangle(&cairo::RectangleInt::new(rect.0, rect.1, rect.2, rect.3));
            }
            if self.app.dock() == Dock::Screen && whole {
                let _ = region.union_rectangle(&cairo::RectangleInt::new(self.off(), 0, WIDTH as i32, (self.header() + lift) as i32));
            }
            if (self.app.wide() || self.app.menubar()) && self.span > WIDTH as i32 && whole {
                let _ = region.union_rectangle(&cairo::RectangleInt::new(0, 0, span, band));
            }
            surface.set_input_region(Some(&region));
            if let Some((window, scrim)) = self.scrim.as_ref().and_then(|w| Some((w, w.surface()?))) {
                let geo = self.monitor.geometry();
                let full = cairo::Region::create_rectangle(&cairo::RectangleInt::new(0, 0, geo.width(), geo.height()));
                let hole = region.copy();
                hole.translate((geo.width() - self.window.width()) / 2, 0);
                let _ = full.subtract(&hole);
                scrim.set_input_region(Some(&full));
                // The compositor hears of it with the next frame, which a still window has none of.
                if let Some(child) = window.child() {
                    child.queue_draw();
                }
            }
            self.region = rect;
            self.ends = ends;
        }
    }

    fn frosted(&self) -> bool {
        self.app.palette.get().body.a < 1.0
    }

    fn glassy(&self) -> bool {
        !kit::effects::reduced() && self.app.menubar() && !self.app.wide() && !self.app.prefs.borrow().bar_solid && self.app.prefs.borrow().menubar_look == "glass"
    }

    fn update_frost(&mut self, now: i64) {
        // Reduced effects draw the menu bar and panels solid, without the compositor's blur.
        if kit::effects::reduced() {
            self.panes.place(None, (0.0, 0.0));
            if let (Some((effect, _)), Some(blur)) = (self.effect.take(), self.app.blur.as_ref()) {
                blur.detach(effect);
                self.frost.clear();
            }
            return;
        }
        let band = self.glass.value(now) > 0.02 || self.glass.target() > 0.5;
        let Some(blur) = self.app.blur.as_ref() else {
            // GTK owns the blur: lay the pane under the band.
            let bounds = (self.window.width() as f64, self.window.height() as f64);
            let bar = if self.app.dock() == Dock::Screen && band && self.span > WIDTH as i32 { self.glass_panes(now) } else { Vec::new() };
            let bar = bar.first().map(|r| (r.0 as f64, r.1 as f64, r.2 as f64, r.3 as f64));
            self.panes.place(bar, bounds);
            return;
        };
        if self.app.dock() != Dock::Screen || (!self.frosted() && !band && self.frost.is_empty()) {
            return;
        }
        let Some(surface) = self.window.surface() else { return };
        let Some(current) = blur::Blur::surface_id(&surface) else { return };
        if self.effect.as_ref().is_some_and(|(_, id)| *id != current) {
            if let Some((old, _)) = self.effect.take() {
                blur.detach(old);
            }
            self.frost.clear();
        }
        if self.effect.is_none() {
            self.effect = blur.attach(&surface);
        }
        let Some((effect, _)) = self.effect.as_ref() else { return };
        let depth = self.header() + self.depth.value(now).max(0.0);
        let f = self.float.value(now).clamp(0.0, 1.0);
        let off = self.off();
        let mut rects = if self.frosted() {
            shape::rows(CX, self.body_lift(now) - self.notch_shift(now).round(), self.w.value(now), depth, self.r.value(now), 6.0 * (1.0 - f), 0.0).into_iter().map(|(x, y, w, h)| (x + off, y, w, h)).collect()
        } else {
            Vec::new()
        };
        if band && self.span > WIDTH as i32 {
            rects.extend(self.glass_panes(now));
        }
        if self.frosted() {
            rects.extend(self.card_panes(now));
        }
        if rects != self.frost {
            blur.set(effect, &rects);
            self.frost = rects;
        }
    }

    fn layout(&self, text: &str, px: f64, face: Face) -> pango::Layout {
        draw::shaped(&self.canvas, &self.app.cfg, text, px, face)
    }

    fn text_width(&self, text: &str, px: f64, face: Face) -> f64 {
        draw::width(&self.canvas, &self.app.cfg, text, px, face)
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&self, s: &gtk::Snapshot, text: &str, px: f64, face: Face, color: Rgb, x: f64, mid: f64, width: f64, align: pango::Alignment) {
        draw::text(s, &self.canvas, &self.app.cfg, text, px, face, color, x, mid, width, align);
    }

    fn icon(&self, s: &gtk::Snapshot, name: &str, px: f64, fill: bool, color: Rgb, cx: f64, mid: f64) {
        draw::icon(s, &self.canvas, &self.app.cfg, name, px, fill, color, cx, mid);
    }

    fn draw(&self, canvas: &Canvas, s: &gtk::Snapshot) {
        let now = canvas.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        self.pal.set(self.app.palette_at(now));
        if let Some(st) = &self.strip {
            if self.app.palette_moving(now) {
                st.queue_draw();
            }
        }
        let pal = self.pal.get();
        let header = self.header();
        let width = self.w.value(now);
        let sheet = self.depth.value(now).max(0.0);
        let lift = self.body_lift(now);
        let f = self.float.value(now).clamp(0.0, 1.0);
        let wide = self.widen.value(now).clamp(0.0, 1.0);
        let (top, depth) = match self.app.dock() {
            Dock::Bar => (header, sheet),
            Dock::Screen => (lift, header + sheet),
        };
        let radius = self.r.value(now);
        let fillet = 6.0 * (1.0 - f);
        let parts = if pal.body.a >= 1.0 || f > 0.001 { shape::island_parts(CX, top, width, depth, radius, fillet, radius * f) } else { None };
        let path = if parts.is_none() { shape::docked(CX, top, width, depth, radius, fillet) } else { None };

        let clip_to = |s: &gtk::Snapshot| match (&parts, &path) {
            (Some((rr, _)), _) => {
                s.push_rounded_clip(rr);
                true
            }
            (None, Some(p)) => {
                s.push_fill(p, gsk::FillRule::Winding);
                true
            }
            _ => false,
        };
        if let Some(p) = &parts {
            draw::slab(s, p, pal.body);
        }
        if let Some(p) = &path {
            s.append_fill(p, gsk::FillRule::Winding, &pal.body.rgba());
        }
        if wide > 0.01 && sheet > 1.0 && self.app.dock() == Dock::Screen {
            if let Some((_, Some(coves))) = shape::docked_parts(CX, header, width, sheet, radius, 6.0 * wide) {
                s.append_fill(&coves, gsk::FillRule::Winding, &pal.body.rgba());
            }
        }
        let clip = self.app.dock() == Dock::Screen && clip_to(s);
        s.save();
        s.translate(&graphene::Point::new(0.0, self.content_lift(now) as f32));
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        if fade > 0.01 {
            s.push_opacity(fade);
            self.draw_head(s, now);
            s.pop();
        }
        self.draw_clock(s, now);
        self.draw_lights(s, now);
        s.restore();
        if clip {
            s.pop();
        }
        let shown = self.sheet.value(now).clamp(0.0, 1.0);
        if sheet > 1.0 && shown > 0.01 && clip_to(s) {
            s.save();
            s.translate(&graphene::Point::new(0.0, self.content_lift(now) as f32));
            s.push_opacity(shown);
            self.draw_sheet(s, now);
            self.draw_uses(s, now);
            s.pop();
            s.restore();
            s.pop();
        }
    }

}

mod imp {
    use super::View;
    use gtk::subclass::prelude::*;
    use gtk::{glib, prelude::*};
    use std::cell::RefCell;
    use std::rc::Weak;

    #[derive(Default)]
    pub struct Canvas {
        pub(super) view: RefCell<Weak<RefCell<View>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "DigitCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(view) = self.view.borrow().upgrade() else { return };
            let Ok(v) = view.try_borrow() else {
                self.obj().queue_draw();
                return;
            };
            let now = self.obj().frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
            let shift = v.over_shift(&self.obj(), now);
            if shift > 0.0 {
                if !(v.notch_hidden() && v.notch_away.settled(now)) {
                    crate::draw::wipe(snapshot, self.obj().width() as f64, v.header(), now);
                }
                snapshot.save();
                snapshot.translate(&gtk::graphene::Point::new(0.0, -shift.round() as f32));
            }
            v.draw(&self.obj(), snapshot);
            if shift > 0.0 {
                snapshot.restore();
            }
            // Something it drew has changed since the last time, and goes on from here.
            let now = self.obj().frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
            if !v.ticking && v.feel.busy(now) {
                let weak = std::rc::Rc::downgrade(&view);
                glib::idle_add_local_once(move || {
                    if let Some(view) = weak.upgrade() {
                        super::Notch(view).kick();
                    }
                });
            }
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Canvas {
    fn default() -> Self {
        glib::Object::new()
    }
}

fn lifted(v: &Rc<RefCell<View>>, y: f64) -> f64 {
    y - v.try_borrow().map(|v| v.content_lift(App::now())).unwrap_or(0.0)
}

fn legible(tint: Rgb, pal: &kit::palette::Palette) -> Rgb {
    let mut c = tint;
    for k in 1..=6 {
        if kit::palette::apca(c, pal.body).abs() >= 48.0 {
            return c;
        }
        c = tint.mix(pal.ink_main, 1.0 - 0.15 * k as f64);
    }
    c
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_edge_lands_on_whole_pixels_at_fractional_scales() {
        assert_eq!(surface_height(34.0, 1.25, 864), 456);
        assert_eq!(surface_height(34.0, 5.0 / 3.0, 648), 456);
        assert_eq!(surface_height(34.0, 1.0, 1080), 454);
        for header in 26..=64 {
            for ticks in 30..=480 {
                let h = surface_height(header as f64, ticks as f64 / 120.0, 1080);
                let min = header + ROOM as i32;
                assert!(h >= min);
                assert_eq!(h * ticks % 120, 0, "{header} at {ticks}/120");
                assert!((min..h).all(|smaller| smaller * ticks % 120 != 0));
            }
        }
    }

    #[test]
    fn transparent_padding_stops_at_the_bottom_of_short_outputs() {
        assert_eq!(surface_height(34.0, 2.5, 432), 432);
        assert_eq!(surface_height(34.0, 1.25, 455), 455);
        assert_eq!(surface_height(34.0, 1.25, 0), 456);
    }

}

/// The workspaces in use on `output`, and when the active one is the last of them and has
/// windows, an empty one after it: the place a step to the right goes. niri keeps that empty
/// workspace already; on Hyprland it's the next number no other screen is using.
fn with_next(mut list: Vec<crate::compositor::Space>, all: &[crate::compositor::Space], output: &str) -> Vec<crate::compositor::Space> {
    let Some(last) = list.last().filter(|s| s.active && s.filled).cloned() else { return list };
    let next = all.iter().filter(|s| s.output == output && s.idx > last.idx && !s.filled).min_by_key(|s| s.idx).cloned();
    let next = next.unwrap_or_else(|| {
        let mut idx = last.idx + 1;
        while all.iter().any(|s| s.idx == idx) {
            idx += 1;
        }
        crate::compositor::Space { id: idx, idx, output: output.to_string(), active: false, focused: false, filled: false, covered: false, tiled: false, full: false }
    });
    list.push(next);
    list
}

#[cfg(test)]
mod next_space_tests {
    use super::with_next;
    use crate::compositor::Space;

    fn space(idx: u64, output: &str, active: bool, filled: bool) -> Space {
        Space { id: idx, idx, output: output.into(), active, focused: active, filled, covered: false, tiled: false, full: false }
    }

    fn shown(all: &[Space], output: &str) -> Vec<u64> {
        let list: Vec<Space> = all.iter().filter(|s| s.output == output && (s.filled || s.active)).cloned().collect();
        with_next(list, all, output).iter().map(|s| s.idx).collect()
    }

    #[test]
    fn the_last_workspace_in_use_shows_an_empty_one_after_it() {
        let mut all: Vec<Space> = (1..=4).map(|i| space(i, "DP-1", i == 4, true)).collect();
        assert_eq!(shown(&all, "DP-1"), [1, 2, 3, 4, 5]);
        all[3].active = false;
        all[2].active = true;
        assert_eq!(shown(&all, "DP-1"), [1, 2, 3, 4], "only on the rightmost");
    }

    #[test]
    fn an_empty_active_workspace_adds_nothing_more() {
        let mut all: Vec<Space> = (1..=4).map(|i| space(i, "DP-1", false, true)).collect();
        all.push(space(5, "DP-1", true, false));
        assert_eq!(shown(&all, "DP-1"), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn niris_trailing_empty_workspace_is_the_one_shown() {
        let mut all: Vec<Space> = (1..=3).map(|i| space(i, "eDP-1", i == 3, true)).collect();
        all.push(Space { id: 42, idx: 4, output: "eDP-1".into(), active: false, focused: false, filled: false, covered: false, tiled: false, full: false });
        let list: Vec<Space> = all.iter().filter(|s| s.filled || s.active).cloned().collect();
        assert_eq!(with_next(list, &all, "eDP-1").last().map(|s| s.id), Some(42));
    }

    #[test]
    fn a_number_another_screen_uses_is_skipped() {
        let mut all: Vec<Space> = (1..=2).map(|i| space(i, "DP-1", i == 2, true)).collect();
        all.push(space(3, "HDMI-A-1", true, true));
        assert_eq!(shown(&all, "DP-1"), [1, 2, 4]);
    }
}
