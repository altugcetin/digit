use crate::app::App;
use crate::audio::{self, Ask};
use crate::compositor;
use crate::draw::{self, Face};
use crate::feel::{self, Feel, faint};
use crate::panel_corner;
use gtk::subclass::prelude::*;
use gtk::{cairo, gdk, glib, graphene, gsk, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::bluez;
use kit::corners::{Corner, Panel};
use kit::motion::{self, Tween};
use kit::nm;
use kit::palette::{RED, Rgb};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use zbus::OwnedObjectPath;
use edit::Section;

mod charge;
mod detail;
mod edit;
mod notes;
mod sound;
mod usage;

const W: f64 = 380.0;
use crate::metrics::{FILLET, PANEL_PAD as PAD, PANEL_RADIUS as RADIUS};
const TILE_H: f64 = 64.0;
const TILE_GAP: f64 = crate::metrics::GAP;
const SOUND: f64 = 44.0;
const HEAD: f64 = 34.0;
const ROW: f64 = 64.0;
const EMPTY: f64 = 56.0;
const WEATHER: f64 = 44.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tile {
    Network,
    Bluetooth,
    Quiet,
    Awake,
    Night,
    Keyboard,
    Power,
    Modes,
}

impl Tile {
    /// Whether it has details to unfold.
    fn unfolds(self) -> bool {
        matches!(self, Tile::Network | Tile::Bluetooth | Tile::Modes)
    }
}

pub(crate) fn ring(s: &gtk::Snapshot, cx: f64, cy: f64, r: f64, frac: f64, width: f32, track: Rgb, tint: Rgb) {
    let path = |frac: f64| {
        let pb = gsk::PathBuilder::new();
        let start = -std::f64::consts::FRAC_PI_2;
        let steps = (64.0 * frac).ceil().max(1.0) as usize;
        for k in 0..=steps {
            let a = start + frac * std::f64::consts::TAU * k as f64 / steps as f64;
            let (px, py) = ((cx + r * a.cos()) as f32, (cy + r * a.sin()) as f32);
            if k == 0 { pb.move_to(px, py) } else { pb.line_to(px, py) }
        }
        pb.to_path()
    };
    let stroke = gsk::Stroke::new(width);
    stroke.set_line_cap(gsk::LineCap::Round);
    s.append_stroke(&path(1.0), &stroke, &track.rgba());
    s.append_stroke(&path(frac.clamp(0.02, 1.0)), &stroke, &tint.rgba());
}

/// How much of its limits an agent has used, around (`cx`, `cy`): the shortest is the ring, the
/// next a thinner one inside it. Under it how much, and its name; once a limit is nearly used up
/// that one, and how long until it starts over. `w` wide.
#[allow(clippy::too_many_arguments)]
pub(crate) fn meter(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &crate::config::Config, c: &crate::agents::Meter, ink: Rgb, meta: Rgb, track: Rgb, cx: f64, cy: f64, w: f64) {
    let tint = |used: f64, ink: Rgb| if used >= 0.9 { RED } else { ink };
    for (l, (r, width, ink)) in c.limits.iter().zip([(23.0, 3.5, ink), (17.5, 2.5, meta)]) {
        ring(s, cx, cy, r, l.used, width, track, tint(l.used, ink));
    }
    draw::icon(s, widget, cfg, c.glyph, 16.0, false, ink, cx, cy);
    let tight = c.tight();
    let Some(shown) = tight.or(c.limits.first()) else { return };
    let name = if tight.is_some_and(|t| Some(t) != c.limits.first()) { format!("{} {}", c.name, shown.name) } else { c.name.clone() };
    for (text, px, face, color, at) in [(format!("{}%", (shown.used * 100.0).round()).as_str(), 13.0, Face::Number(560), ink, 39.0), (&name, 11.5, Face::Text(450), meta, 56.0), (tight.map_or("", |t| &t.left), 11.0, Face::Number(430), meta, 71.0)] {
        if !text.is_empty() {
            draw::text(s, widget, cfg, text, px, face, color, cx - w / 2.0 + 2.0, cy + at, w - 4.0, pango::Alignment::Center);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Tile(Tile),
    Mute,
    Slider,
    Clear,
    Row(usize),
    Close(usize),
    Detail(detail::D),
    /// The sound details: the chevron, an output or input device, an app's mute and slider.
    SoundMore,
    Out(usize),
    In(usize),
    AppMute(usize),
    AppLevel(usize),
    /// A battery ring, which shows that device's history; the history's span (true: a week).
    Battery(usize),
    Agent(usize),
    Span(bool),
    /// A System ring, which shows its history; the history's span (true: an hour).
    Usage(usize),
    Range(bool),
    /// At the top: the edit mode, and out of it again; back to the layout it comes with.
    Edit,
    Done,
    Reset,
    /// In the edit mode: something to move or hide, and the one in the hand.
    Item(edit::Item),
    Held(edit::Item),
}

#[derive(Clone, Default)]
struct Net {
    wifi: bool,
    wifi_on: bool,
    name: String,
    kind: String,
    online: bool,
}

/// How quickly a wheel glide closes in on its target (as `kit::scroll`), and how long a touchpad
/// fling coasts.
pub(crate) const WHEEL_TAU: f64 = 70_000.0;
pub(crate) const FLING_TAU: f64 = 325_000.0;

/// Scrolling still to travel; each frame takes a share of it, so it eases out.
#[derive(Default)]
pub(crate) struct Glide {
    pub(crate) left: f64,
    tau: f64,
    at: i64,
}

impl Glide {
    pub(crate) fn push(&mut self, dy: f64, tau: f64, now: i64) {
        // Turning back drops what was left in the old direction.
        if self.left * dy < 0.0 {
            self.left = 0.0;
        }
        if self.left == 0.0 {
            self.at = now;
        }
        self.left += dy;
        self.tau = tau;
    }

    /// The part to move by at `now`.
    pub(crate) fn take(&mut self, now: i64) -> f64 {
        let dt = (now - self.at).max(0) as f64;
        self.at = now;
        let mut part = self.left * (1.0 - (-dt / self.tau.max(1.0)).exp());
        if (self.left - part).abs() < 0.5 {
            part = self.left;
        }
        self.left -= part;
        part
    }

    pub(crate) fn stop(&mut self) {
        self.left = 0.0;
    }
}
const CELL: f64 = 96.0;
const PER_ROW: usize = 4;
/// The agent whose limits show under the rings, and how far they are out.
struct Agents {
    open: Option<String>,
    reveal: Tween,
}

/// How tall a cell of Agent usage is: a line taller while one tells when a limit starts over.
fn meter_height(cells: &[crate::agents::Meter]) -> f64 {
    if cells.iter().any(|c| c.tight().is_some()) { CELL + 12.0 } else { CELL }
}

struct State {
    app: Rc<App>,
    window: gtk::Window,
    canvas: Canvas,
    open: bool,
    max_h: f64,
    screen: (f64, f64),
    corner: Corner,
    /// Where the panel opens: its hot corner, or beside the bar button that opened it.
    mount: Mount,
    /// Runs once when the panel closes, so the bar button lets go of its held look.
    on_close: Option<Box<dyn FnOnce()>>,
    margins: [i32; 4],
    net: Net,
    bt: bluez::Snapshot,
    busy: Vec<String>,
    wifi: nm::Wifi,
    expand: Option<Tile>,
    reveal: Tween,
    joining: Option<String>,
    pass: Option<detail::Pass>,
    armed: Option<String>,
    /// When the mode turned on here for a while ends, and how many seconds that was.
    span: Option<(i64, i64)>,
    scanning: Option<String>,
    scan_round: u32,
    watch_gen: u32,
    rise: Tween,
    fade: Tween,
    height: Tween,
    scroll: f64,
    /// Scrolling still to travel and how fast it closes in, as in the apps (`kit::scroll`): a
    /// wheel notch adds a step that glides in; a touchpad fling coasts out more slowly.
    glide: Glide,
    hover: Option<Hit>,
    feel: Feel<Hit>,
    notes: notes::Notes,
    dragging: bool,
    hits: Vec<(Hit, f64, f64, f64, f64)>,
    slider: (f64, f64),
    region: (i32, i32, i32, i32),
    sound: sound::Sound,
    charge: charge::Charge,
    usage: usage::Usage,
    agents: Agents,
    ticking: bool,
    polling: bool,
    scrim: Option<gtk::Window>,
    /// The keyboard light, when the computer has one.
    kbd: Option<crate::brightness::Keyboard>,
    /// Presses of the keyboard light tile still on their way to logind, and when the last one
    /// got there: a reading taken before then would show the old level again.
    kbd_busy: u32,
    kbd_set: i64,
    /// The system's load, as `sysmon` last read it.
    stats: Option<crate::sysmon::Stats>,
    sampling: bool,
    /// What shows and in which order, and the mode that changes it.
    layout: kit::control::Layout,
    edit: edit::Edit,
    /// The room the notifications take, for what's below them.
    room: Tween,
}

#[derive(Clone)]
pub struct Control(Rc<RefCell<State>>);

pub fn show_on(app: &Rc<App>, output: Option<String>) {
    let existing = app.control.borrow().clone();
    let control = existing.unwrap_or_else(|| {
        let c = Control::new(app);
        *app.control.borrow_mut() = Some(c.clone());
        c
    });
    if !control.0.borrow().open {
        control.0.borrow_mut().mount = Mount::Corner;
        control.open_on(output);
    }
}

/// Opens Control Center with its sound details shown (`digit msg control sound`).
pub fn show_sound(app: &Rc<App>) {
    show_on(app, compositor::focused_output());
    if let Some(c) = app.control.borrow().clone() && !c.0.borrow().sound.open {
        c.set_edit(false);
        c.toggle_sound();
    }
}

/// Opens Control Center in its edit mode (`digit msg control edit`).
pub fn show_edit(app: &Rc<App>) {
    show_on(app, compositor::focused_output());
    if let Some(c) = app.control.borrow().clone() {
        c.set_edit(true);
    }
}

/// Opens Control Center with the list of modes unfolded (`digit msg control modes`).
pub fn show_modes(app: &Rc<App>) {
    show_on(app, compositor::focused_output());
    if let Some(c) = app.control.borrow().clone() && c.0.borrow().expand != Some(Tile::Modes) {
        c.set_edit(false);
        c.expand(Tile::Modes);
    }
}

/// Where Control Center opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mount {
    /// In its hot corner, against both screen edges.
    Corner,
    /// Hanging from the top bar against the screen's side edge, like the calendar
    /// on a notch. `left` is the side; `top` is where the bar ends.
    Hang { left: bool, top: f64 },
    /// A free card under the island, its right edge at `right` and its top at `top`.
    Card { right: f64, top: f64 },
}

/// The gap a card keeps from the screen's edges.
const CARD_AIR: f64 = 8.0;
use crate::metrics::CARD_DROP;

/// Opens or closes Control Center from a bar button whose right edge is at `right` and whose
/// bar ends at `below` (both in screen pixels). When the setting allows, the panel opens beside
/// that button: a card under the island, or hanging from a notch's bar like the calendar.
/// `on_close` runs once when the panel goes, so the button can stop looking pressed.
pub fn toggle_from(app: &Rc<App>, right: f64, below: f64, screen_w: f64, on_close: impl FnOnce() + 'static) {
    let mount = if !app.prefs.borrow().control_follows_button {
        Mount::Corner
    } else if app.floating() {
        Mount::Card { right, top: below }
    } else {
        Mount::Hang { left: right < screen_w / 2.0, top: if app.wide() { app.reserve() as f64 } else { below } }
    };
    let existing = app.control.borrow().clone();
    let control = existing.unwrap_or_else(|| {
        let c = Control::new(app);
        *app.control.borrow_mut() = Some(c.clone());
        c
    });
    if control.0.borrow().open {
        control.close();
    } else {
        {
            let mut s = control.0.borrow_mut();
            s.mount = mount;
            s.on_close = Some(Box::new(on_close));
        }
        control.open_on(compositor::focused_output());
    }
}

pub fn toggle(app: &Rc<App>) {
    let existing = app.control.borrow().clone();
    let control = existing.unwrap_or_else(|| {
        let c = Control::new(app);
        *app.control.borrow_mut() = Some(c.clone());
        c
    });
    control.toggle();
}

fn rounded(x: f64, y: f64, w: f64, h: f64, r: f64) -> gsk::RoundedRect {
    gsk::RoundedRect::from_rect(graphene::Rect::new(x as f32, y as f32, w as f32, h as f32), r as f32)
}

fn fill(s: &gtk::Snapshot, r: &gsk::RoundedRect, c: Rgb) {
    s.push_rounded_clip(r);
    s.append_color(&c.rgba(), r.bounds());
    s.pop();
}

/// The filled part of a slider's track, from its start; nothing at all when there's none.
fn bar_fill(s: &gtk::Snapshot, x: f64, mid: f64, w: f64, ink: Rgb) {
    if w >= 1.0 {
        fill(s, &rounded(x, mid - 3.0, w.max(6.0), 6.0, 3.0), ink);
    }
}

fn ago(at: i64) -> String {
    let d = (glib::real_time() / 1_000_000 - at).max(0);
    match d {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86399 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}

async fn read_net() -> Net {
    let mut net = Net::default();
    let Ok(conn) = crate::bus::system().await else { return net };
    let nm = |path: &str, iface: &'static str| zbus::Proxy::new_owned(conn.clone(), "org.freedesktop.NetworkManager", path.to_string(), iface);
    let Ok(root) = nm("/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager").await else { return net };
    net.wifi_on = root.get_property::<bool>("WirelessEnabled").await.unwrap_or(false);
    for dev in root.get_property::<Vec<OwnedObjectPath>>("Devices").await.unwrap_or_default() {
        if let Ok(d) = nm(dev.as_str(), "org.freedesktop.NetworkManager.Device").await {
            if d.get_property::<u32>("DeviceType").await.unwrap_or(0) == 2 {
                net.wifi = true;
            }
        }
    }
    net.online = root.get_property::<u32>("State").await.unwrap_or(0) >= 60;
    if let Ok(primary) = root.get_property::<OwnedObjectPath>("PrimaryConnection").await {
        if primary.as_str() != "/" {
            if let Ok(active) = nm(primary.as_str(), "org.freedesktop.NetworkManager.Connection.Active").await {
                net.name = active.get_property::<String>("Id").await.unwrap_or_default();
                net.kind = active.get_property::<String>("Type").await.unwrap_or_default();
            }
        }
    }
    net
}

async fn read_wifi() -> nm::Wifi {
    match crate::bus::system().await {
        Ok(conn) => nm::read(&conn).await,
        Err(_) => nm::Wifi::default(),
    }
}

async fn read_bt() -> bluez::Snapshot {
    match crate::bus::system().await {
        Ok(conn) => bluez::read(&conn).await,
        Err(_) => bluez::Snapshot::default(),
    }
}

impl Control {
    fn new(app: &Rc<App>) -> Self {
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some("digit-control"));
        panel_corner::anchor(&window, panel_corner::selected(app, Panel::Control, ""));
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::None);
        window.add_css_class("digit");
        let canvas: Canvas = glib::Object::new();
        window.set_child(Some(&canvas));
        let state = Rc::new(RefCell::new(State {
            app: app.clone(),
            window,
            canvas: canvas.clone(),
            open: false,
            max_h: 600.0,
            screen: (1920.0, 1080.0),
            corner: panel_corner::selected(app, Panel::Control, ""),
            mount: Mount::Corner,
            on_close: None,
            margins: [0; 4],
            net: Net::default(),
            bt: bluez::Snapshot::default(),
            busy: Vec::new(),
            wifi: nm::Wifi::default(),
            expand: None,
            reveal: Tween::still(0.0),
            joining: None,
            pass: None,
            armed: None,
            span: None,
            scanning: None,
            scan_round: 0,
            watch_gen: 0,
            rise: Tween::still(0.0),
            fade: Tween::still(0.0),
            height: Tween::still(0.0),
            scroll: 0.0,
            glide: Glide::default(),
            hover: None,
            feel: Feel::default(),
            notes: notes::Notes::default(),
            dragging: false,
            hits: Vec::new(),
            slider: (0.0, 0.0),
            region: (0, 0, 0, 0),
            sound: sound::Sound::default(),
            charge: charge::Charge::default(),
            usage: usage::Usage::default(),
            agents: Agents { open: None, reveal: Tween::still(0.0) },
            ticking: false,
            polling: false,
            scrim: None,
            kbd: None,
            kbd_busy: 0,
            kbd_set: 0,
            stats: None,
            sampling: false,
            layout: kit::control::Layout::default(),
            edit: edit::Edit::default(),
            room: Tween::still(0.0),
        }));
        *canvas.imp().state.borrow_mut() = Rc::downgrade(&state);
        let control = Control(state);
        control.wire();
        control
    }

    fn wire(&self) {
        let (window, canvas) = {
            let s = self.0.borrow();
            (s.window.clone(), s.canvas.clone())
        };
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&self.0);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(s) = weak.upgrade() else { return glib::Propagation::Proceed };
            let me = Control(s);
            if me.key(key, mods) {
                return glib::Propagation::Stop;
            }
            if matches!(key, gdk::Key::Escape | gdk::Key::space) {
                me.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(&self.0);
        drag.connect_drag_begin(move |_, x, y| {
            if let Some(s) = weak.upgrade() {
                let me = Control(s);
                let hit = me.hit(x, y);
                if let Some(h) = hit.filter(|h| !matches!(h, Hit::Slider | Hit::AppLevel(_))) {
                    me.0.borrow().feel.press(h, glib::monotonic_time());
                    me.kick();
                }
                match hit {
                    Some(Hit::Slider) => {
                        me.0.borrow_mut().dragging = true;
                        me.slide(x);
                    }
                    Some(Hit::AppLevel(i)) => me.grab_app(i, x),
                    Some(Hit::Item(item)) => me.grab(item, x, y),
                    _ => {}
                }
            }
        });
        let weak = Rc::downgrade(&self.0);
        drag.connect_drag_update(move |g, dx, dy| {
            if let (Some(s), Some((x, y))) = (weak.upgrade(), g.start_point()) {
                let me = Control(s);
                if me.editing() {
                    me.drag_to((x, y), (dx, dy));
                } else if me.0.borrow().dragging {
                    me.slide(x + dx);
                } else if me.sliding_app() {
                    me.slide_app(x + dx);
                }
            }
        });
        let weak = Rc::downgrade(&self.0);
        drag.connect_drag_end(move |g, dx, dy| {
            let Some(s) = weak.upgrade() else { return };
            let me = Control(s);
            me.0.borrow().feel.release(glib::monotonic_time());
            me.kick();
            let was = std::mem::replace(&mut me.0.borrow_mut().dragging, false);
            if was {
                return;
            }
            if me.sliding_app() {
                me.drop_app();
                return;
            }
            if me.drop_item() || dx.abs() > 6.0 || dy.abs() > 6.0 {
                return;
            }
            if let Some((x, y)) = g.start_point() {
                me.click(x, y);
            }
        });
        canvas.add_controller(drag);
        let menu = gtk::GestureClick::new();
        menu.set_button(gdk::BUTTON_SECONDARY);
        let weak = Rc::downgrade(&self.0);
        menu.connect_pressed(move |_, _, x, y| {
            let Some(s) = weak.upgrade() else { return };
            let me = Control(s);
            match me.hit(x, y) {
                Some(Hit::Tile(t @ (Tile::Network | Tile::Bluetooth | Tile::Modes))) | Some(Hit::Detail(detail::D::Expand(t))) => me.expand(t),
                _ => {}
            }
        });
        canvas.add_controller(menu);
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&self.0);
        motion.connect_motion(move |_, x, y| {
            if let Some(s) = weak.upgrade() {
                let me = Control(s);
                let h = me.hit(x, y);
                me.hover(h);
            }
        });
        let weak = Rc::downgrade(&self.0);
        motion.connect_leave(move |_| {
            if let Some(s) = weak.upgrade() {
                if s.try_borrow_mut().is_ok() {
                    Control(s).hover(None);
                }
            }
        });
        canvas.add_controller(motion);
        // "leave" mode: the panel folds shortly after the pointer leaves it.
        let away = gtk::EventControllerMotion::new();
        let gone = Rc::new(std::cell::Cell::new(0u64));
        let g = gone.clone();
        away.connect_enter(move |_, _, _| g.set(g.get() + 1));
        let weak = Rc::downgrade(&self.0);
        away.connect_leave(move |_| {
            let generation = gone.get() + 1;
            gone.set(generation);
            let (weak, gone) = (weak.clone(), gone.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(crate::app::LEAVE_MS), move || {
                let Some(s) = weak.upgrade() else { return };
                let fold = gone.get() == generation && s.try_borrow().is_ok_and(|s| s.open && !s.edit.on && s.app.prefs.borrow().control_close == "leave");
                if fold {
                    Control(s).close();
                }
            });
        });
        canvas.add_controller(away);
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::KINETIC);
        let weak = Rc::downgrade(&self.0);
        wheel.connect_scroll(move |c, _, dy| {
            if let Some(s) = weak.upgrade() {
                let smooth = kit::scroll::enabled();
                {
                    let mut st = s.borrow_mut();
                    let now = glib::monotonic_time();
                    if c.unit() == gdk::ScrollUnit::Wheel && smooth {
                        // A notch adds GTK's own wheel step to what is still to travel.
                        let step = st.max_h.powf(2.0 / 3.0);
                        st.glide.push(dy * step, WHEEL_TAU, now);
                    } else {
                        // Touchpads (or no smooth scrolling): follow the fingers exactly.
                        let step = if c.unit() == gdk::ScrollUnit::Wheel { st.max_h.powf(2.0 / 3.0) } else { 1.0 };
                        st.glide.stop();
                        st.scroll_by(dy * step);
                    }
                }
                Control(s).kick();
            }
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(&self.0);
        wheel.connect_decelerate(move |_, _, vy| {
            // Fingers lifted mid-swipe: coast on with the swipe's speed, slowing down.
            let Some(s) = weak.upgrade() else { return };
            if kit::scroll::enabled() {
                s.borrow_mut().glide.push(vy * FLING_TAU / 1e6, FLING_TAU, glib::monotonic_time());
                Control(s).kick();
            }
        });
        canvas.add_controller(wheel);
    }

    fn hover(&self, hit: Option<Hit>) {
        {
            let mut s = self.0.borrow_mut();
            if s.hover == hit {
                return;
            }
            s.hover = hit;
            // A row stays lit under its own buttons.
            let row = match hit {
                Some(Hit::Close(i)) => Some(Hit::Row(i)),
                Some(Hit::Detail(detail::D::Trust(i) | detail::D::Remove(i))) => Some(Hit::Detail(detail::D::Device(i))),
                Some(Hit::Detail(detail::D::Forget(i))) => Some(Hit::Detail(detail::D::Net(i))),
                Some(Hit::Detail(detail::D::Mode(i, s))) if s != 0 => Some(Hit::Detail(detail::D::Mode(i, 0))),
                _ => None,
            };
            let keys: Vec<Hit> = hit.into_iter().chain(row).collect();
            s.feel.hover(&keys, glib::monotonic_time());
        }
        self.kick();
    }

    pub fn changed(&self) {
        let open = self.0.borrow().open;
        if open {
            self.reposition();
        }
    }

    pub fn reposition(&self) {
        self.0.borrow_mut().reposition();
        self.resize();
        self.kick();
    }

    pub fn is_open(&self) -> bool {
        self.0.borrow().open
    }

    fn toggle(&self) {
        let open = self.0.borrow().open;
        if open { self.close() } else { self.open() }
    }

    fn open(&self) {
        self.0.borrow_mut().mount = Mount::Corner;
        self.open_on(compositor::focused_output());
    }

    fn open_on(&self, output: Option<String>) {
        {
            let mut s = self.0.borrow_mut();
            let monitor = crate::screens::for_output(output.as_deref());
            s.screen = monitor.as_ref().map(|m| (m.geometry().width() as f64, m.geometry().height() as f64)).unwrap_or((1920.0, 1080.0));
            if !s.window.is_visible() {
                s.window.set_monitor(monitor.as_ref());
            }
            s.reposition();
            s.open = true;
            s.feel.retain(|_| false);
            s.notes.reset();
            s.scroll = 0.0;
            s.glide.stop();
            s.fold();
            s.edit = edit::Edit::default();
            s.layout = kit::control::read(&crate::config::table());
            s.stats = crate::sysmon::latest();
            let now = glib::monotonic_time();
            s.rise.go(1.0, now, motion::PANEL_OPEN_MS, motion::SETTLE);
            s.fade.after(1.0, now, 60, 220, motion::STANDARD);
            s.window.set_keyboard_mode(KeyboardMode::Exclusive);
            if s.scrim.is_none() {
                let weak = Rc::downgrade(&self.0);
                s.scrim = Some(crate::paint::scrim(monitor.as_ref(), move || {
                    if let Some(s) = weak.upgrade() {
                        Control(s).close();
                    }
                }));
            }
        }
        self.resize();
        let window = self.0.borrow().window.clone();
        window.present();
        audio::ask(Ask::Read);
        // Read the sound devices and apps now, so the sound details open without a hitch.
        self.refresh_sound();
        self.poll();
        self.refresh();
        self.read_kbd();
        self.sample();
        self.kick();
    }

    /// While the panel is open: the system's load comes every two seconds (see `usage`), and
    /// the keyboard light is read again, as its own key may have changed it.
    fn sample(&self) {
        let app = self.0.borrow().app.clone();
        crate::sysmon::watch(&app, crate::sysmon::Watcher::Control, true);
        crate::agents::opened(&app, self.0.borrow().layout.sections.shows("agents"));
        if std::mem::replace(&mut self.0.borrow_mut().sampling, true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(std::time::Duration::from_secs(2)).await;
                let Some(s) = weak.upgrade() else { return };
                if !s.borrow().open {
                    s.borrow_mut().sampling = false;
                    return;
                }
                Control(s).read_kbd();
            }
        });
    }

    /// Opens the limits of agent `i`, closes them when they show already, or shows them instead of
    /// another's.
    fn agent(&self, i: usize) {
        let Some(name) = crate::agents::cells().get(i).map(|c| c.name.clone()) else { return };
        let now = glib::monotonic_time();
        let (ms, curve) = {
            let mut s = self.0.borrow_mut();
            let shown = s.agents.reveal.target() > 0.0;
            if shown && s.agents.open.as_ref() == Some(&name) {
                s.agents.reveal.go(0.0, now, motion::PANEL_CLOSE_MS, motion::LEAVE);
                (motion::PANEL_CLOSE_MS, motion::LEAVE)
            } else {
                s.agents.open = Some(name);
                if shown {
                    (260, motion::SETTLE)
                } else {
                    s.agents.reveal.go(1.0, now, motion::PANEL_OPEN_MS, motion::SETTLE);
                    (motion::PANEL_OPEN_MS, motion::SETTLE)
                }
            }
        };
        self.resize_with(ms, curve);
        self.kick();
    }

    /// How much the coding agents have used was read anew.
    pub fn agents(&self) {
        {
            let Ok(s) = self.0.try_borrow() else { return };
            if !s.open { return; }
            s.canvas.queue_draw();
        }
        self.resize();
    }

    /// A new reading of the system's load.
    pub fn usage(&self, stats: crate::sysmon::Stats) {
        let history = {
            let Ok(mut s) = self.0.try_borrow_mut() else { return };
            if !s.open {
                return;
            }
            // Drawn again even when the reading is the same: an open history moves on.
            s.stats = Some(stats);
            s.canvas.queue_draw();
            s.usage.open.is_some()
        };
        // Its line under the chart may have just come.
        if history {
            self.resize_with(260, motion::STANDARD);
        }
    }

    fn poll(&self) {
        if audio::live() || std::mem::replace(&mut self.0.borrow_mut().polling, true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
            let Some(s) = weak.upgrade() else { return glib::ControlFlow::Break };
            let mut st = s.borrow_mut();
            if !st.open || audio::live() {
                st.polling = false;
                return glib::ControlFlow::Break;
            }
            audio::ask(Ask::Heard);
            glib::ControlFlow::Continue
        });
    }

    fn close(&self) {
        {
            let mut s = self.0.borrow_mut();
            if !s.open {
                return;
            }
            s.open = false;
            s.edit.drag = None;
            s.pass = None;
            s.watch_gen += 1;
            let now = glib::monotonic_time();
            s.rise.go(0.0, now, motion::PANEL_CLOSE_MS, motion::LEAVE);
            s.fade.go(0.0, now, 180, motion::STANDARD);
            s.window.set_keyboard_mode(KeyboardMode::None);
            if let Some(scrim) = s.scrim.take() {
                scrim.destroy();
            }
            if let Some(f) = s.on_close.take() {
                glib::idle_add_local_once(f);
            }
            crate::sysmon::watch(&s.app, crate::sysmon::Watcher::Control, false);
        }
        self.stop_scan();
        self.kick();
    }

    fn refresh(&self) {
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            let (net, bt, wifi) = futures_util::join!(read_net(), read_bt(), read_wifi());
            let Some(s) = weak.upgrade() else { return };
            {
                let mut st = s.borrow_mut();
                st.net = net;
                st.bt = bt;
                st.wifi = wifi;
            }
            Control(s).changed();
        });
    }

    /// Reads the keyboard light off the main thread, as sysfs may ask the firmware.
    fn read_kbd(&self) {
        let weak = Rc::downgrade(&self.0);
        let asked = glib::monotonic_time();
        glib::spawn_future_local(async move {
            let kbd = gtk::gio::spawn_blocking(crate::brightness::keyboard).await.ok().flatten();
            let Some(s) = weak.upgrade() else { return };
            {
                let mut st = s.borrow_mut();
                if st.kbd_busy > 0 || asked < st.kbd_set || st.kbd == kbd {
                    return;
                }
                st.kbd = kbd;
            }
            Control(s).changed();
        });
    }

    /// Moves the keyboard light to its next level.
    fn press_kbd(&self) {
        let Some(mut kbd) = self.0.borrow().kbd.clone() else { return };
        kbd.level = kbd.next();
        let level = kbd.level;
        let app = {
            let mut st = self.0.borrow_mut();
            st.kbd = Some(kbd.clone());
            st.kbd_busy += 1;
            st.canvas.queue_draw();
            st.app.clone()
        };
        app.request(crate::app::Peek::Osd { icon: "keyboard", text: "Keyboard light".into(), level: Some(level as f64 / kbd.max.max(1) as f64) });
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            kbd.set(level).await;
            let Some(s) = weak.upgrade() else { return };
            let settled = {
                let mut st = s.borrow_mut();
                st.kbd_busy = st.kbd_busy.saturating_sub(1);
                st.kbd_set = glib::monotonic_time();
                st.kbd_busy == 0
            };
            // Shows where the light really is, also when logind turned the press down.
            if settled {
                Control(s).read_kbd();
            }
        });
    }

    fn resize(&self) {
        self.resize_with(260, motion::STANDARD);
    }

    fn resize_with(&self, ms: i64, curve: motion::Curve) {
        let mut s = self.0.borrow_mut();
        let now = glib::monotonic_time();
        // First, as rows that are swept away keep their room for a while.
        let app = s.app.clone();
        s.notes.sync(&app.history.borrow(), now);
        let room = s.notes_height();
        if s.height.target() < 1.0 { s.room.set(room) } else { s.room.go(room, now, ms, curve) }
        let target = s.content().min(s.max_h);
        if s.height.target() < 1.0 {
            s.height.set(target);
        } else if (s.height.target() - target).abs() > 0.5 {
            s.height.go(target, now, ms, curve);
        }
        let limit = (s.content() - s.max_h).max(0.0);
        s.scroll = s.scroll.min(limit);

    }

    fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        let s = self.0.borrow();
        if !s.placement(glib::monotonic_time()).contains(x, y) { return None; }
        s.hits.iter().rev().find(|(_, hx, hy, hw, hh)| x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh).map(|h| h.0)
    }

    fn slide(&self, x: f64) {
        let (x0, w) = self.0.borrow().slider;
        if w <= 0.0 {
            return;
        }
        let level = ((x - x0) / w).clamp(0.0, 1.0);
        let app = self.0.borrow().app.clone();
        let muted = app.volume.get().map(|v| v.1).unwrap_or(false);
        app.volume.set(Some((level, muted)));
        audio::ask(Ask::Level(level));
        app.request(crate::app::Peek::Volume { level, muted });
        self.0.borrow().canvas.queue_draw();
    }

    fn click(&self, x: f64, y: f64) {
        let app = self.0.borrow().app.clone();
        match self.hit(x, y) {
            Some(Hit::Tile(Tile::Modes)) => {
                if app.prefs.borrow().modes.last.is_none() && app.prefs.borrow().modes.active.is_none() {
                    self.expand(Tile::Modes);
                } else if let Err(text) = kit::modes::edit(|m| m.toggle(None)) {
                    app.request(crate::app::Peek::Note { text });
                }
            }
            Some(Hit::Tile(Tile::Quiet)) => {
                app.set_dnd(!app.dnd.get());
                app.request(crate::app::Peek::Mode { icon: "bedtime", label: "Do not disturb", on: app.dnd.get() });
                self.0.borrow().canvas.queue_draw();
            }
            Some(Hit::Tile(Tile::Awake)) => {
                let on = app.awake.borrow().as_ref().is_some_and(|a| a.on());
                crate::awake::set(&app, !on);
                app.request(crate::app::Peek::Mode { icon: "coffee", label: "Keep awake", on: !on });
                self.0.borrow().canvas.queue_draw();
            }
            Some(Hit::Tile(Tile::Night)) => {
                let on = crate::night::active(&app);
                crate::night::force(&app, !on);
                app.request(crate::app::Peek::Mode { icon: "light_mode", label: "Night Light", on: !on });
                self.0.borrow().canvas.queue_draw();
            }
            Some(Hit::Tile(Tile::Keyboard)) => self.press_kbd(),
            Some(Hit::Tile(Tile::Power)) => crate::powermode::step(&app),
            Some(Hit::Tile(Tile::Network)) => {
                let net = self.0.borrow().net.clone();
                if net.wifi {
                    self.set_property("org.freedesktop.NetworkManager", "/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager", "WirelessEnabled", !net.wifi_on);
                }
            }
            Some(Hit::Tile(Tile::Bluetooth)) => {
                let adapter = self.0.borrow().bt.chosen().cloned();
                if let Some(a) = adapter {
                    self.set_property("org.bluez", &a.path, "org.bluez.Adapter1", "Powered", !a.powered);
                }
            }
            Some(Hit::Mute) => {
                let (level, muted) = app.volume.get().unwrap_or((0.0, false));
                app.volume.set(Some((level, !muted)));
                audio::ask(Ask::Mute(!muted));
                app.request(crate::app::Peek::Volume { level, muted: !muted });
                self.0.borrow().canvas.queue_draw();
            }
            Some(Hit::Agent(i)) => self.agent(i),
            Some(Hit::Clear) => {
                let ids: Vec<u32> = app.history.borrow().iter().map(|n| n.id).collect();
                app.history.borrow_mut().clear();
                if let Some(n) = app.notify.borrow().as_ref() {
                    for id in ids {
                        n.closed(id, 2);
                    }
                }
                self.changed();
            }
            Some(Hit::Detail(d)) => self.act(d),
            Some(h @ (Hit::SoundMore | Hit::Out(_) | Hit::In(_) | Hit::AppMute(_) | Hit::AppLevel(_))) => self.sound_act(h),
            Some(h @ (Hit::Battery(_) | Hit::Span(_))) => self.charge_act(h),
            Some(h @ (Hit::Usage(_) | Hit::Range(_))) => self.usage_act(h),
            Some(Hit::Close(i)) => self.forget(i, false),
            Some(Hit::Row(i)) => self.forget(i, true),
            Some(Hit::Edit) => self.set_edit(true),
            Some(Hit::Done) => self.set_edit(false),
            Some(Hit::Reset) => self.reset_layout(),
            Some(Hit::Item(item)) => self.toggle_item(item),
            Some(Hit::Slider | Hit::Held(_)) | None => {
                if !self.inside(x, y) {
                    self.close();
                }
            }
        }
    }

    fn forget(&self, i: usize, activate: bool) {
        let app = self.0.borrow().app.clone();
        let Some(notice) = app.history.borrow().get(i).cloned() else { return };
        app.history.borrow_mut().remove(i);
        if let Some(n) = app.notify.borrow().as_ref() {
            if activate && n.has_default(notice.id) {
                n.clicked(notice.id);
            } else {
                n.closed(notice.id, 2);
            }
        }
        if activate {
            self.close();
        } else {
            self.changed();
        }
    }

    fn inside(&self, x: f64, y: f64) -> bool {
        let s = self.0.borrow();
        s.placement(glib::monotonic_time()).contains(x, y)
    }

    fn set_property(&self, dest: &'static str, path: &str, iface: &'static str, name: &'static str, value: bool) {
        let path = path.to_string();
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            if let Ok(conn) = crate::bus::system().await {
                if let Ok(p) = zbus::Proxy::new_owned(conn, dest, path, iface).await {
                    if let Err(e) = p.set_property(name, value).await {
                        eprintln!("digit: {iface}.{name}: {e}");
                    }
                }
            }
            if let Some(s) = weak.upgrade() {
                Control(s).refresh();
            }
        });
    }

    fn kick(&self) {
        let (canvas, already) = {
            let mut s = self.0.borrow_mut();
            let already = s.ticking;
            s.ticking = true;
            (s.canvas.clone(), already)
        };
        if already {
            return;
        }
        let weak: Weak<RefCell<State>> = Rc::downgrade(&self.0);
        canvas.add_tick_callback(move |w, clock| {
            let Some(state) = weak.upgrade() else { return glib::ControlFlow::Break };
            let Ok(mut s) = state.try_borrow_mut() else { return glib::ControlFlow::Continue };
            let busy = s.step(clock.frame_time());
            w.queue_draw();
            if busy {
                glib::ControlFlow::Continue
            } else {
                s.ticking = false;
                glib::ControlFlow::Break
            }
        });
    }
}

/// The tiles to show of those the computer `has`: the ones not hidden, and `open`, whose details
/// were asked for (`digit msg control modes`).
fn tiles_of(order: &kit::control::Order, has: impl Fn(Tile) -> bool, open: Option<Tile>) -> Vec<Tile> {
    order.names().iter().filter(|n| order.shows(n) || open.is_some_and(|t| t.name() == **n)).filter_map(|n| Tile::of(n)).filter(|t| has(*t)).collect()
}

fn detail_row(tiles: &[Tile], expanded: Option<Tile>) -> usize {
    tiles.iter().position(|&tile| Some(tile) == expanded).unwrap_or(0) / 2
}

/// The space under a part of the panel, before the next.
fn gap(section: Section) -> f64 {
    match section {
        Section::System | Section::Batteries | Section::Agents => 6.0,
        Section::Volume => 16.0,
        Section::Weather | Section::Buttons | Section::Notes => 14.0,
    }
}

// Keep HEAD's height budget even for bottom corners, which have no top margin.
fn max_height(screen_h: f64) -> f64 {
    (screen_h - 38.0 - 2.0 * FILLET - 12.0).min(820.0)
}

impl State {
    fn reposition(&mut self) {
        match self.mount {
            Mount::Corner => {
                // The corner it has on the screen it opens on.
                let output = self.window.monitor().and_then(|m| m.connector()).map(|c| c.to_string()).unwrap_or_default();
                self.corner = panel_corner::selected(&self.app, Panel::Control, &output);
                self.margins = panel_corner::position(&self.window, self.corner);
                self.max_h = max_height(self.screen.1);
            }
            Mount::Hang { left, top } => {
                self.corner = if left { Corner::TopLeft } else { Corner::TopRight };
                panel_corner::anchor(&self.window, self.corner);
                let top = (top - FILLET).max(0.0);
                self.margins = [top as i32, 0, 0, 0];
                self.max_h = (self.screen.1 - top - 3.0 * FILLET - 12.0).clamp(200.0, 820.0);
            }
            Mount::Card { right, top } => {
                self.corner = Corner::TopLeft;
                panel_corner::anchor(&self.window, self.corner);
                let left = (right - W).clamp(CARD_AIR, (self.screen.0 - W - CARD_AIR).max(CARD_AIR));
                // The surface starts a drop higher, so the card falls in without being cut off.
                self.margins = [(top - CARD_DROP).max(0.0).round() as i32, left.round() as i32, 0, 0];
                self.max_h = (self.screen.1 - top - 2.0 * CARD_AIR).clamp(200.0, 820.0);
            }
        }
        if self.mount != Mount::Corner {
            for (edge, margin) in [Edge::Top, Edge::Left, Edge::Right, Edge::Bottom].into_iter().zip(self.margins) {
                self.window.set_margin(edge, margin);
            }
        }
        let (w, h) = self.wanted();
        let (w, h) = (w as i32, h as i32);
        self.window.set_default_size(w, h);
        self.canvas.set_size_request(w, h);
        self.hits.clear();
    }

    /// Scrolls by `dy`, within the content.
    fn scroll_by(&mut self, dy: f64) {
        let limit = (self.content() - self.max_h).max(0.0);
        self.scroll = (self.scroll + dy).clamp(0.0, limit);
    }

    /// The surface each mount needs: room for the fillets it draws, and no more.
    fn wanted(&self) -> (f64, f64) {
        match self.mount {
            Mount::Corner => (W + FILLET, self.max_h + FILLET),
            Mount::Hang { .. } => (W, self.max_h + 2.0 * FILLET),
            Mount::Card { .. } => (W, self.max_h + CARD_DROP),
        }
    }

    fn surface_size(&self) -> (f64, f64) {
        let (w, h) = (self.canvas.width(), self.canvas.height());
        let wanted = self.wanted();
        (if w > 1 { w as f64 } else { wanted.0 }, if h > 1 { h as f64 } else { wanted.1 })
    }

    fn placement(&self, now: i64) -> panel_corner::Rect {
        self.placement_at(self.rise.value(now), self.height.value(now).max(1.0))
    }

    fn placement_at(&self, rise: f64, h: f64) -> panel_corner::Rect {
        let surface = self.surface_size();
        match self.mount {
            Mount::Corner => panel_corner::placement(self.corner, surface, (W, h), rise, FILLET),
            Mount::Hang { left, .. } => {
                // Slides in from the side edge it hangs on, as the calendar does.
                let mut r = panel_corner::placement(self.corner, surface, (W, h), 1.0, FILLET);
                r.y += FILLET;
                r.x += ((1.0 - rise) * W).round() * if left { -1.0 } else { 1.0 };
                r
            }
            Mount::Card { .. } => panel_corner::Rect { x: 0.0, y: (rise.clamp(0.0, 1.0) * CARD_DROP).round(), w: W, h },
        }
    }

    /// The input region: the panel and the fillets it draws.
    fn envelope(&self, now: i64) -> panel_corner::Rect {
        let r = self.placement(now);
        match self.mount {
            Mount::Corner => panel_corner::envelope(self.corner, r, self.surface_size(), FILLET),
            Mount::Hang { .. } => {
                let y = (r.y - FILLET).max(0.0);
                panel_corner::Rect { x: r.x, y, w: r.w, h: (r.y + r.h + FILLET - y).max(0.0) }
            }
            Mount::Card { .. } => r,
        }
    }

    fn bt_on(&self) -> bool {
        self.bt.chosen().is_some_and(|a| a.powered)
    }

    /// Whether the computer has what `tile` is for.
    fn has(&self, tile: Tile) -> bool {
        match tile {
            Tile::Bluetooth => !self.bt.adapters.is_empty(),
            Tile::Awake => self.app.awake.borrow().is_some(),
            Tile::Keyboard => self.kbd.is_some(),
            Tile::Power => self.app.power.borrow().modes().is_some(),
            _ => true,
        }
    }

    /// Whether there is anything to show in `section`.
    fn fills(&self, section: Section) -> bool {
        match section {
            Section::Weather => self.app.weather.borrow().is_some(),
            Section::Batteries => !crate::batteries::list(&self.app).is_empty(),
            Section::Agents => crate::agents::any(),
            _ => true,
        }
    }

    fn tiles(&self) -> Vec<Tile> {
        tiles_of(&self.layout.buttons, |t| self.has(t), self.expand)
    }

    /// The parts of the panel that show, from its top.
    fn sections(&self) -> Vec<Section> {
        let order = &self.layout.sections;
        // One whose details were asked for shows for them.
        let open = |s: Section| match s {
            Section::Buttons => self.expand.is_some(),
            Section::Volume => self.sound.open || self.sound.reveal.value(glib::monotonic_time()) > 0.0,
            _ => false,
        };
        order.names().iter().filter_map(|n| Section::of(n)).filter(|s| (order.shows(s.name()) || open(*s)) && self.fills(*s) && (*s != Section::Buttons || !self.tiles().is_empty())).collect()
    }

    /// Whatever is unfolded folds, at once.
    fn fold(&mut self) {
        self.expand = None;
        self.pass = None;
        self.reveal.set(0.0);
        self.sound.open = false;
        self.sound.reveal.set(0.0);
        self.charge.open = None;
        self.charge.reveal.set(0.0);
        self.usage.open = None;
        self.usage.reveal.set(0.0);
        self.agents.open = None;
        self.agents.reveal.set(0.0);
    }

    fn notes_height(&self) -> f64 {
        let n = self.app.history.borrow().len();
        if n == 0 { EMPTY } else { n as f64 * ROW }.max(self.notes.held())
    }

    fn section_height(&self, section: Section) -> f64 {
        match section {
            Section::Weather => WEATHER,
            Section::Buttons => {
                let rows = self.tiles().len().div_ceil(2) as f64;
                rows * TILE_H + (rows - 1.0).max(0.0) * TILE_GAP + self.expand.map(|t| self.detail_height(t) * self.reveal.target()).unwrap_or(0.0)
            }
            Section::System => HEAD + CELL + self.usage_height() * self.usage.reveal.target(),
            Section::Batteries => HEAD + crate::batteries::list(&self.app).len().div_ceil(PER_ROW) as f64 * CELL + self.charge_height() * self.charge.reveal.target(),
            Section::Agents => {
                let cells = crate::agents::cells();
                let card = cells.iter().find(|c| self.agents.open.as_deref() == Some(c.name.as_str())).map_or(0.0, |c| crate::agents::card_height(c.limits.len()));
                HEAD + cells.len().div_ceil(PER_ROW) as f64 * meter_height(&cells) + card * self.agents.reveal.target()
            }
            Section::Volume => SOUND + self.sound_height() * self.sound.reveal.target(),
            Section::Notes => HEAD + self.room.target(),
        }
    }

    fn content(&self) -> f64 {
        if self.edit.on {
            return 2.0 * PAD + self.edit_height();
        }
        let sections = self.sections();
        let top = if sections.first() == Some(&Section::Weather) { 0.0 } else { edit::TOP };
        let gaps = sections.iter().take(sections.len().saturating_sub(1)).map(|s| gap(*s)).sum::<f64>() + if top > 0.0 && !sections.is_empty() { edit::TOP_GAP } else { 0.0 };
        2.0 * PAD + top + gaps + sections.iter().map(|s| self.section_height(*s)).sum::<f64>()
    }

    fn step(&mut self, now: i64) -> bool {
        if self.reveal.target() == 0.0 && self.reveal.settled(now) {
            self.expand = None;
        }
        if self.charge.reveal.target() == 0.0 && self.charge.reveal.settled(now) {
            self.charge.open = None;
        }
        if self.agents.reveal.target() == 0.0 && self.agents.reveal.settled(now) {
            self.agents.open = None;
        }
        if self.usage.reveal.target() == 0.0 && self.usage.reveal.settled(now) {
            self.usage.open = None;
        }
        let r = if self.open {
            self.envelope(now).region()
        } else {
            cairo::RectangleInt::new(0, 0, 0, 0)
        };
        let rect = (r.x(), r.y(), r.width(), r.height());
        if rect != self.region && let Some(surface) = self.window.surface() {
            surface.set_input_region(Some(&cairo::Region::create_rectangle(&r)));
            self.region = rect;
        }
        if self.glide.left != 0.0 {
            let part = self.glide.take(now);
            let before = self.scroll;
            self.scroll_by(part);
            // Ran into the top or the bottom: nothing left to travel.
            if (self.scroll - before).abs() < 0.01 && part.abs() >= 0.01 {
                self.glide.stop();
            }
        }
        if self.notes.step(now) {
            // Swept away: the panel closes over the room they took.
            let target = self.content().min(self.max_h);
            self.height.go(target, now, 260, motion::STANDARD);
            self.room.go(self.notes_height(), now, 260, motion::STANDARD);
            self.scroll_by(0.0);
        }
        self.edit_step(now);
        let moving = self.feel.busy(now) || self.notes.busy(now) || self.edit.busy(now) || [&self.room, &self.rise, &self.fade, &self.height, &self.reveal, &self.sound.reveal, &self.charge.reveal, &self.charge.drawn, &self.usage.reveal, &self.usage.drawn, &self.agents.reveal].iter().any(|t| !t.settled(now)) || self.glide.left != 0.0 || self.app.palette_moving(now);
        if !moving && !self.open && self.window.is_visible() {
            let window = self.window.clone();
            glib::idle_add_local_once(move || window.set_visible(false));
            self.region = (0, 0, 0, 0);
            self.hits.clear();
            self.notes.reset();
            draw::forget(&self.canvas);
            App::trim();
        }
        moving
    }

    fn tile_look(&self, tile: Tile) -> (&'static str, String, String, bool) {
        match tile {
            Tile::Network => {
                let n = &self.net;
                let icon = if n.kind.contains("wireless") { "wifi" } else if n.online { "lan" } else if n.wifi && n.wifi_on { "wifi_find" } else { "wifi_off" };
                let title = if n.wifi { "Wi-Fi" } else { "Network" };
                let state = if !n.name.is_empty() { n.name.clone() } else if n.wifi && !n.wifi_on { "Off".into() } else { "Not connected".into() };
                (icon, title.into(), state, if n.wifi { n.wifi_on } else { n.online })
            }
            Tile::Bluetooth => {
                let on = self.bt_on();
                let connected: Vec<String> = self.bt.devices.iter().filter(|d| d.connected).map(|d| d.name.clone()).collect();
                let state = if !on { "Off".into() } else if connected.is_empty() { "On".into() } else { connected.join(", ") };
                (if on { "bluetooth" } else { "bluetooth_disabled" }, "Bluetooth".into(), state, on)
            }
            Tile::Modes => {
                let modes = &self.app.prefs.borrow().modes;
                if let Some(mode) = modes.current() {
                    (mode.glyph(), mode.name.clone(), crate::modes::state(modes, mode), true)
                } else {
                    ("tune", "Modes".into(), "Off".into(), false)
                }
            }
            Tile::Quiet => {
                let on = self.app.dnd.get();
                ("bedtime", "Do not disturb".into(), if on { "On".into() } else { "Off".into() }, on)
            }
            Tile::Awake => {
                let on = self.app.awake.borrow().as_ref().is_some_and(|a| a.on());
                ("coffee", "Keep awake".into(), if on { "On".into() } else { "Off".into() }, on)
            }
            Tile::Night => {
                let on = crate::night::active(&self.app);
                let prefs = self.app.prefs.borrow();
                let state = match (on, prefs.night_light.as_str()) {
                    (true, "always") => "On".to_string(),
                    (true, "off") => "On until tomorrow".to_string(),
                    (true, _) => format!("On until {}", kit::clock::stored(&prefs.night_to)),
                    (false, "schedule") => format!("From {}", kit::clock::stored(&prefs.night_from)),
                    (false, "sunset") => "From sunset".to_string(),
                    _ => "Off".to_string(),
                };
                ("light_mode", "Night Light".into(), state, on)
            }
            Tile::Keyboard => {
                let (state, on) = self.kbd.as_ref().map_or(("Off".into(), false), |k| (k.label(), k.level > 0));
                ("keyboard", "Keyboard light".into(), state, on)
            }
            Tile::Power => {
                let p = self.app.power.borrow();
                let active = p.profiles.as_ref().map_or(kit::power::BALANCED, |m| m.active.as_str());
                let state = if p.low { "Power Saver, battery low".to_string() } else { kit::power::label(active).to_string() };
                (kit::power::glyph(active), "Power Mode".into(), state, active != kit::power::BALANCED)
            }
        }
    }

    /// An arrow that turns over as what it opens unfolds.
    #[allow(clippy::too_many_arguments)]
    fn chevron(&self, s: &gtk::Snapshot, key: Hit, open: f64, back: Rgb, ink: Rgb, cx: f64, cy: f64, now: i64) {
        feel::scaled(s, self.feel.scale(key, feel::SMALL, now), cx, cy, || {
            fill(s, &rounded(cx - 13.0, cy - 13.0, 26.0, 26.0, 13.0), faint(back, self.feel.glow(key, now)));
            feel::turned(s, 180.0 * open, cx, cy, || draw::icon(s, &self.canvas, &self.app.cfg, "expand_more", 18.0, false, ink, cx, cy));
        });
    }

    /// A tile at (`tx`, `ty`), `tile_w` wide; it answers the pointer as `key` does. `arrow`: with
    /// the one that unfolds its details.
    #[allow(clippy::too_many_arguments)]
    fn draw_tile(&self, s: &gtk::Snapshot, pal: &kit::palette::Palette, tile: Tile, key: Hit, (tx, ty, tile_w): (f64, f64, f64), arrow: bool, now: i64) {
        let (canvas, cfg) = (&self.canvas, &self.app.cfg);
        let (icon, title, state, on) = self.tile_look(tile);
        let lit = self.feel.on(Hit::Tile(tile), on, now);
        let base = pal.tile(0.06 + 0.05 * self.feel.glow(key, now));
        let (ink, sub) = (pal.on_accent.mix(pal.ink_main, lit), pal.on_accent.mix(pal.accent, 0.72).mix(pal.ink_meta, lit));
        let more = arrow && tile.unfolds();
        let text_w = tile_w - 62.0 - if more { 22.0 } else { 0.0 };
        let (ix, mid) = (tx + 30.0, ty + TILE_H / 2.0);
        feel::scaled(s, if arrow { self.feel.scale(key, feel::TILE, now) } else { 1.0 }, tx + tile_w / 2.0, mid, || {
            let shape = rounded(tx, ty, tile_w, TILE_H, (18.0 * self.app.round()).min(TILE_H / 2.0));
            feel::flood(s, &shape, base, pal.accent, lit, ix, mid);
            feel::scaled(s, self.feel.icon(Hit::Tile(tile), icon, now), ix, mid, || draw::icon(s, canvas, cfg, icon, 22.0, on, ink, ix, mid));
            draw::text(s, canvas, cfg, &title, 14.0, Face::Text(560), ink, tx + 54.0, ty + 24.0, text_w, pango::Alignment::Left);
            draw::text(s, canvas, cfg, &state, 12.5, Face::Text(420), sub, tx + 54.0, ty + 42.0, text_w, pango::Alignment::Left);
            if more {
                let open = if self.expand == Some(tile) { self.reveal.value(now).clamp(0.0, 1.0) } else { 0.0 };
                self.chevron(s, Hit::Detail(detail::D::Expand(tile)), open, pal.on_accent.alpha(0.18).mix(pal.ink_main.alpha(0.10), lit), sub, tx + tile_w - 20.0, mid, now);
            }
        });
    }

    fn draw(&mut self, s: &gtk::Snapshot, now: i64) {
        let rise = self.rise.value(now);
        if rise <= 0.001 {
            return;
        }
        let pal = self.app.palette_at(now);
        let app = self.app.clone();
        let cfg = &app.cfg;
        let canvas = self.canvas.clone();
        let history = app.history.borrow();
        self.notes.sync(&history, now);
        let h = self.height.value(now).max(1.0);
        let placed = self.placement(now);
        let shift = placed.y - self.placement_at(1.0, h).y;
        let rect = panel_corner::Rect { x: placed.x, y: placed.y - shift, w: W, h };
        let right = rect.x + W;
        let bottom = rect.y + h;
        s.save();
        s.translate(&graphene::Point::new(0.0, shift as f32));
        let radius = RADIUS * self.app.round();
        let card = matches!(self.mount, Mount::Card { .. });
        if card {
            s.push_opacity(rise.clamp(0.0, 1.0));
        }
        match self.mount {
            Mount::Corner => {
                panel_corner::slab(s, self.corner, rect, radius, FILLET, pal.body);
                s.push_rounded_clip(&panel_corner::clip(self.corner, rect, radius, FILLET));
            }
            Mount::Hang { left, .. } => {
                let bar = self.app.wide();
                panel_corner::hang(s, rect, left, bar, radius, FILLET, pal.body);
                s.push_rounded_clip(&panel_corner::hang_clip(rect, left, bar, radius));
            }
            Mount::Card { .. } => {
                let body = draw::round(rect.x, rect.y, W, h, radius);
                fill(s, &body, pal.body);
                s.push_rounded_clip(&body);
            }
        }
        s.push_opacity(self.fade.value(now).clamp(0.0, 1.0));
        let left = right - W;
        let x0 = left + PAD;
        let inner = W - 2.0 * PAD;
        // Whole pixels, so text stays crisp while it scrolls.
        let mut y = bottom - h + PAD - self.scroll.round();
        let mut hits: Vec<(Hit, f64, f64, f64, f64)> = Vec::new();
        s.push_opacity(self.edit.swap.value(now).clamp(0.0, 1.0));
        let sections = if self.edit.on { Vec::new() } else { self.sections() };
        if self.edit.on {
            self.draw_edit(s, &pal, x0, y, shift, now, &mut hits);
        } else if sections.first() == Some(&Section::Weather) {
            self.draw_pencil(s, &pal, x0 + inner, y + WEATHER / 2.0, shift, now, &mut hits);
        } else {
            let today = glib::DateTime::now_local().and_then(|d| d.format("%A, %-d %B")).map(|t| t.to_string()).unwrap_or_default();
            draw::text(s, &canvas, cfg, &today, 17.0, Face::Text(560), pal.ink_main, x0 + 4.0, y + edit::TOP / 2.0, inner - 48.0, pango::Alignment::Left);
            self.draw_pencil(s, &pal, x0 + inner, y + edit::TOP / 2.0, shift, now, &mut hits);
            y += edit::TOP + edit::TOP_GAP;
        }
        for (k, section) in sections.into_iter().enumerate() {
            match section {
                Section::Weather => {
                    if let Some(wx) = self.app.weather.borrow().clone() {
                        let inner = if k == 0 { inner - 44.0 } else { inner };
                        let mid = y + 22.0;
                        draw::icon(s, &canvas, cfg, crate::weather::glyph(wx.code, wx.day), 30.0, true, pal.ink_main, x0 + 20.0, mid);
                        let temp = format!("{}°", wx.temp.round());
                        let tw = draw::width(&canvas, cfg, &temp, 28.0, Face::Number(500)).ceil();
                        draw::text(s, &canvas, cfg, &temp, 28.0, Face::Number(500), pal.ink_main, x0 + 44.0, mid, tw + 2.0, pango::Alignment::Left);
                        let tx = x0 + 52.0 + tw;
                        draw::text(s, &canvas, cfg, crate::weather::describe(wx.code), 14.0, Face::Text(560), pal.ink_main, tx, mid - 9.0, inner - (tx - x0), pango::Alignment::Left);
                        let sub = format!("{}  ·  H {}°  L {}°", wx.place, wx.hi.round(), wx.lo.round());
                        draw::text(s, &canvas, cfg, &sub, 12.5, Face::Text(420), pal.ink_meta, tx, mid + 10.0, inner - (tx - x0), pango::Alignment::Left);
                    }
                    y += WEATHER;
                }
                Section::Buttons => {
                    let tiles = self.tiles();
                    let tile_w = (inner - TILE_GAP) / 2.0;
                    let row = detail_row(&tiles, self.expand);
                    let opened = match self.expand {
                        Some(t) => self.draw_detail(s, now, t, x0, y + TILE_H + row as f64 * (TILE_H + TILE_GAP), inner, shift, &mut hits),
                        None => 0.0,
                    };
                    for (i, tile) in tiles.iter().enumerate() {
                        let tx = x0 + (i % 2) as f64 * (tile_w + TILE_GAP);
                        let ty = y + (i / 2) as f64 * (TILE_H + TILE_GAP) + if i / 2 > row { opened } else { 0.0 };
                        self.draw_tile(s, &pal, *tile, Hit::Tile(*tile), (tx, ty, tile_w), true, now);
                        hits.push((Hit::Tile(*tile), tx, ty + shift, tile_w, TILE_H));
                        if tile.unfolds() {
                            hits.push((Hit::Detail(detail::D::Expand(*tile)), tx + tile_w - 35.0, ty + TILE_H / 2.0 - 15.0 + shift, 30.0, 30.0));
                        }
                    }
                    let rows = tiles.len().div_ceil(2) as f64;
                    y += rows * TILE_H + (rows - 1.0).max(0.0) * TILE_GAP + opened;
                }
                Section::System => {
                    draw::text(s, &canvas, cfg, "System", 14.0, Face::Text(600), pal.ink_main, x0, y + HEAD / 2.0, 220.0, pango::Alignment::Left);
                    y += HEAD;
                    let cw = inner / PER_ROW as f64;
                    let st = self.stats.unwrap_or_default();
                    let hot = |v: f64, warn: f64| if v >= warn { RED } else { pal.ink_main };
                    let cells: [(&str, &str, f64, String, Rgb); 4] = [
                        ("memory", "CPU", st.cpu, format!("{}%", (st.cpu * 100.0).round()), hot(st.cpu, 0.9)),
                        ("memory_alt", "Memory", st.mem, if st.total > 0.0 { format!("{:.1} GB", st.used) } else { "–".into() }, hot(st.mem, 0.9)),
                        ("developer_board", "GPU", st.gpu.unwrap_or(0.0), st.gpu.map(|g| format!("{}%", (g * 100.0).round())).unwrap_or_else(|| "–".into()), hot(st.gpu.unwrap_or(0.0), 0.95)),
                        ("device_thermostat", "Temp", (st.temp.unwrap_or(0.0) / 100.0).clamp(0.0, 1.0), st.temp.map(|t| format!("{}°", t.round())).unwrap_or_else(|| "–".into()), hot(st.temp.unwrap_or(0.0) / 100.0, 0.85)),
                    ];
                    for (i, (glyph, name, frac, value, tint)) in cells.iter().enumerate() {
                        let cx = x0 + cw * i as f64 + cw / 2.0;
                        let cy = y + 28.0;
                        let key = Hit::Usage(i);
                        let chosen = self.usage.reveal.target() > 0.0 && self.usage.open == Some(i);
                        let lit = 0.10 * self.feel.on(key, chosen, now) + 0.07 * self.feel.glow(key, now);
                        feel::scaled(s, self.feel.scale(key, feel::SMALL, now), cx, cy, || {
                            fill(s, &rounded(cx - 26.0, cy - 26.0, 52.0, 52.0, 26.0), pal.tile(0.05));
                            fill(s, &rounded(cx - 26.0, cy - 26.0, 52.0, 52.0, 26.0), pal.ink_main.alpha(lit));
                            ring(s, cx, cy, 22.0, *frac, 3.5, pal.ink_main.alpha(0.12), *tint);
                            draw::icon(s, &canvas, cfg, glyph, 19.0, false, pal.ink_main, cx, cy);
                            draw::text(s, &canvas, cfg, value, 13.0, Face::Number(560), pal.ink_main, cx - cw / 2.0 + 3.0, cy + 39.0, cw - 6.0, pango::Alignment::Center);
                            draw::text(s, &canvas, cfg, name, 11.5, Face::Text(450), pal.ink_meta, cx - cw / 2.0 + 3.0, cy + 56.0, cw - 6.0, pango::Alignment::Center);
                        });
                        hits.push((key, cx - cw / 2.0, y + shift, cw, CELL));
                    }
                    y += CELL;
                    y += self.draw_usage(s, now, x0, y, inner, shift, &mut hits);
                }
                Section::Batteries => {
                    let gadgets = crate::batteries::list(&self.app);
                    draw::text(s, &canvas, cfg, "Batteries", 14.0, Face::Text(600), pal.ink_main, x0, y + HEAD / 2.0, 220.0, pango::Alignment::Left);
                    y += HEAD;
                    let cw = inner / PER_ROW as f64;
                    for (i, g) in gadgets.iter().enumerate() {
                        let cx = x0 + cw * (i % PER_ROW) as f64 + cw / 2.0;
                        let row = y + (i / PER_ROW) as f64 * CELL;
                        let cy = row + 28.0;
                        let key = Hit::Battery(i);
                        let chosen = self.charge.reveal.target() > 0.0 && self.charge.open.as_deref() == Some(g.id.as_str());
                        let lit = 0.10 * self.feel.on(key, chosen, now) + 0.07 * self.feel.glow(key, now);
                        feel::scaled(s, self.feel.scale(key, feel::SMALL, now), cx, cy, || {
                            fill(s, &rounded(cx - 26.0, cy - 26.0, 52.0, 52.0, 26.0), pal.ink_main.alpha(lit));
                            crate::batteries::cell(s, &canvas, cfg, &pal, g, cx, cy, cw, true, true);
                        });
                        hits.push((key, cx - cw / 2.0, row + shift, cw, CELL));
                    }
                    y += gadgets.len().div_ceil(PER_ROW) as f64 * CELL;
                    y += self.draw_charge(s, now, x0, y, inner, shift, &mut hits);
                }
                Section::Agents => {
                    draw::text(s, &canvas, cfg, "Agent usage", 14.0, Face::Text(600), pal.ink_main, x0, y + HEAD / 2.0, 220.0, pango::Alignment::Left);
                    y += HEAD;
                    let cells = crate::agents::cells();
                    let (cw, tall) = (inner / PER_ROW as f64, meter_height(&cells));
                    for (i, c) in cells.iter().enumerate() {
                        let (cx, row) = (x0 + cw * ((i % PER_ROW) as f64 + 0.5), y + (i / PER_ROW) as f64 * tall);
                        let (cy, key) = (row + 28.0, Hit::Agent(i));
                        let chosen = self.agents.reveal.target() > 0.0 && self.agents.open.as_deref() == Some(c.name.as_str());
                        let lit = 0.10 * self.feel.on(key, chosen, now) + 0.07 * self.feel.glow(key, now);
                        feel::scaled(s, self.feel.scale(key, feel::SMALL, now), cx, cy, || {
                            fill(s, &rounded(cx - 27.0, cy - 27.0, 54.0, 54.0, 27.0), pal.tile(0.05));
                            fill(s, &rounded(cx - 27.0, cy - 27.0, 54.0, 54.0, 27.0), pal.ink_main.alpha(lit));
                            meter(s, &canvas, cfg, c, pal.ink_main, pal.ink_meta, pal.ink_main.alpha(0.12), cx, cy, cw);
                        });
                        hits.push((key, cx - cw / 2.0, row + shift, cw, tall));
                    }
                    y += cells.len().div_ceil(PER_ROW) as f64 * tall;
                    if let Some(c) = cells.iter().find(|c| self.agents.open.as_deref() == Some(c.name.as_str())) {
                        y += crate::agents::card(s, &canvas, cfg, crate::chart::Colors::panel(&pal), self.app.round(), c, x0, y, inner, self.agents.reveal.value(now).clamp(0.0, 1.0));
                    }
                }
                Section::Volume => {
                    let (level, muted) = self.app.volume.get().unwrap_or((0.0, false));
                    let mid = y + SOUND / 2.0;
                    let quiet = self.feel.on(Hit::Mute, muted, now);
                    let speaker = if muted { "volume_off" } else if level < 0.01 { "volume_mute" } else if level < 0.5 { "volume_down" } else { "volume_up" };
                    let mx = x0 + 18.0;
                    feel::scaled(s, self.feel.scale(Hit::Mute, feel::SMALL, now), mx, mid, || {
                        fill(s, &rounded(x0, mid - 18.0, 36.0, 36.0, 18.0), pal.tile(0.06 + 0.06 * self.feel.glow(Hit::Mute, now)));
                        feel::scaled(s, self.feel.icon(Hit::Mute, if muted { "muted" } else { "sound" }, now), mx, mid, || {
                            draw::icon(s, &canvas, cfg, speaker, 20.0, true, pal.ink_meta.mix(pal.ink_main, quiet), mx, mid)
                        });
                    });
                    hits.push((Hit::Mute, x0, mid - 18.0 + shift, 36.0, 36.0));
                    let sx = x0 + 50.0;
                    let sw = inner - 50.0 - 48.0 - 30.0;
                    let shown = level.clamp(0.0, 1.0);
                    let track = rounded(sx, mid - 3.0, sw, 6.0, 3.0);
                    fill(s, &track, pal.ink_main.alpha(0.15));
                    let fill_ink = pal.ink_meta.mix(pal.accent, quiet);
                    // Muted, it runs dry; the knob keeps the level it comes back to.
                    bar_fill(s, sx, mid, sw * shown * (1.0 - quiet), fill_ink);
                    let knob_r = 7.0 + 2.0 * self.feel.on(Hit::Slider, self.dragging || self.hover == Some(Hit::Slider), now);
                    fill(s, &rounded(sx + sw * shown - knob_r, mid - knob_r, 2.0 * knob_r, 2.0 * knob_r, knob_r), fill_ink);
                    draw::text(s, &canvas, cfg, &format!("{}%", (level * 100.0).round()), 13.0, Face::Number(500), pal.ink_meta, sx + sw + 8.0, mid, 40.0, pango::Alignment::Right);
                    hits.push((Hit::Slider, sx - 10.0, mid - 14.0 + shift, sw + 20.0, 28.0));
                    self.slider = (sx, sw);
                    self.draw_sound_more(s, now, x0 + inner - 15.0, mid, shift, &mut hits);
                    y += SOUND;
                    y += self.draw_sound(s, now, x0, y, inner, shift, &mut hits);
                }
                Section::Notes => {
                    draw::text(s, &canvas, cfg, "Notifications", 14.0, Face::Text(600), pal.ink_main, x0, y + HEAD / 2.0, 200.0, pango::Alignment::Left);
                    if !history.is_empty() {
                        let cw = draw::width(&canvas, cfg, "Clear", 13.0, Face::Text(500)) + 20.0;
                        let cx = x0 + inner - cw;
                        feel::scaled(s, self.feel.scale(Hit::Clear, feel::PILL, now), cx + cw / 2.0, y + HEAD / 2.0, || {
                            fill(s, &rounded(cx, y + 4.0, cw, HEAD - 8.0, (HEAD - 8.0) / 2.0), faint(pal.tile(0.08), self.feel.glow(Hit::Clear, now)));
                            draw::text(s, &canvas, cfg, "Clear", 13.0, Face::Text(500), pal.ink_meta, cx + 10.0, y + HEAD / 2.0, cw - 20.0, pango::Alignment::Left);
                        });
                        hits.push((Hit::Clear, cx, y + 4.0 + shift, cw, HEAD - 8.0));
                    }
                    y += HEAD;
                    let none = if history.is_empty() { 1.0 - self.notes.leaving(now) } else { 0.0 };
                    if none > 0.01 {
                        draw::text(s, &canvas, cfg, "No notifications", 13.5, Face::Text(420), faint(pal.ink_faint, none), x0, y + EMPTY / 2.0, inner, pango::Alignment::Center);
                    }
                    let aside = if self.corner.is_left() { -1.0 } else { 1.0 };
                    for row in self.notes.rows(&history, now) {
                        let ry = y + row.at;
                        if ry > bottom || ry + ROW < bottom - h {
                            continue;
                        }
                        s.push_opacity(row.shown);
                        s.save();
                        s.translate(&graphene::Point::new((aside * 64.0 * (1.0 - row.shown) * f64::from(u8::from(row.index.is_none()))).round() as f32, 0.0));
                        self.draw_note(s, &pal, row.notice, row.index, x0, ry, inner, now);
                        s.restore();
                        s.pop();
                        if let Some(i) = row.index {
                            let rx = x0 + inner - 36.0;
                            hits.push((Hit::Row(i), x0 - 6.0, ry + 2.0 + shift, inner + 12.0, ROW - 4.0));
                            hits.push((Hit::Close(i), rx + 4.0, ry + ROW / 2.0 - 14.0 + shift, 28.0, 28.0));
                        }
                    }
                    y += self.room.value(now);
                }
            }
            y += gap(section);
        }
        s.pop();
        s.pop();
        s.pop();
        if card {
            s.pop();
        }
        s.restore();
        let floor = bottom - h + shift;
        self.hits = hits.into_iter().filter(|(_, _, hy, _, hh)| hy + hh > floor && *hy < bottom + shift).collect();
        panel_corner::screen_mask(s, &self.app, self.corner, self.surface_size(), self.margins);
    }
}

impl State {
    /// One notification; one that's leaving has no `index` and answers nothing.
    #[allow(clippy::too_many_arguments)]
    fn draw_note(&self, s: &gtk::Snapshot, pal: &kit::palette::Palette, n: &crate::app::Notice, index: Option<usize>, x0: f64, ry: f64, inner: f64, now: i64) {
        let (canvas, cfg) = (&self.canvas, &self.app.cfg);
        let mid = ry + ROW / 2.0;
        let (lit, close, press) = index.map_or((0.0, 0.0, 1.0), |i| {
            (self.feel.glow(Hit::Row(i), now), self.feel.glow(Hit::Close(i), now), self.feel.scale(Hit::Row(i), feel::ROW, now))
        });
        feel::scaled(s, press, x0 + inner / 2.0, mid, || {
            if lit > 0.01 {
                fill(s, &rounded(x0 - 6.0, ry + 2.0, inner + 12.0, ROW - 4.0, 14.0), faint(pal.tile(0.07), lit));
            }
            let icon_box = rounded(x0 + 2.0, mid - 16.0, 32.0, 32.0, 9.0);
            match &n.icon {
                Some(p) => {
                    s.push_rounded_clip(&icon_box);
                    s.save();
                    s.translate(&graphene::Point::new(icon_box.bounds().x(), icon_box.bounds().y()));
                    p.snapshot(s, 32.0, 32.0);
                    s.restore();
                    s.pop();
                }
                None => {
                    fill(s, &icon_box, pal.raised);
                    draw::icon(s, canvas, cfg, "notifications", 18.0, true, pal.ink_meta, x0 + 18.0, mid);
                }
            }
            let tx = x0 + 46.0;
            let tw = inner - 46.0 - 44.0;
            let line2 = if n.body.is_empty() { &n.app } else { &n.body };
            draw::text(s, canvas, cfg, &n.summary, 14.0, Face::Text(560), pal.ink_main, tx, ry + 22.0, tw, pango::Alignment::Left);
            draw::text(s, canvas, cfg, line2, 12.5, Face::Text(420), pal.ink_meta, tx, ry + 42.0, tw, pango::Alignment::Left);
            let rx = x0 + inner - 36.0;
            if lit < 0.99 {
                draw::text(s, canvas, cfg, &ago(n.at), 12.0, Face::Number(450), faint(pal.ink_faint, 1.0 - lit), rx - 4.0, ry + 22.0, 40.0, pango::Alignment::Right);
            }
            if lit > 0.01 {
                let give = index.map_or(1.0, |i| self.feel.scale(Hit::Close(i), feel::SMALL, now));
                s.push_opacity(lit);
                feel::scaled(s, give, rx + 18.0, mid, || {
                    fill(s, &rounded(rx + 4.0, mid - 14.0, 28.0, 28.0, 14.0), pal.tile(0.08 + 0.06 * close));
                    draw::icon(s, canvas, cfg, "close", 16.0, false, pal.ink_sec, rx + 18.0, mid);
                });
                s.pop();
            }
        });
    }
}

mod imp {
    use super::State;
    use gtk::subclass::prelude::*;
    use gtk::{glib, prelude::*};
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};

    #[derive(Default)]
    pub struct Canvas {
        pub(super) state: RefCell<Weak<RefCell<State>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "DigitControl";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(state) = self.state.borrow().upgrade() else { return };
            let Ok(mut s) = state.try_borrow_mut() else {
                self.obj().queue_draw();
                return;
            };
            let now = self.obj().frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
            s.draw(snapshot, now);
            // Something it drew has changed since the last time, and goes on from here.
            if !s.ticking && (s.feel.busy(now) || s.notes.busy(now)) {
                let weak = Rc::downgrade(&state);
                glib::idle_add_local_once(move || {
                    if let Some(state) = weak.upgrade() {
                        super::Control(state).kick();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_unfold_below_the_row_of_their_tile() {
        use Tile::*;
        let mut order = kit::control::Layout::default().buttons;
        assert_eq!(tiles_of(&order, |_| true, None), [Network, Bluetooth, Quiet, Awake, Night, Keyboard, Power, Modes]);
        for mask in 0..16 {
            let has = |t: Tile| [Bluetooth, Awake, Keyboard, Power].iter().position(|o| *o == t).is_none_or(|i| mask & (1 << i) != 0);
            let tiles = tiles_of(&order, has, None);
            assert_eq!(tiles.last(), Some(&Modes));
            assert_eq!(detail_row(&tiles, Some(Modes)), tiles.len().div_ceil(2) - 1);
            assert_eq!(detail_row(&tiles, Some(Network)), 0);
            if tiles.contains(&Bluetooth) { assert_eq!(detail_row(&tiles, Some(Bluetooth)), 0); }
        }
        // Moved to the front, and hidden but for when its details are asked for.
        order.place("modes", 0, &kit::control::BUTTONS);
        assert_eq!(detail_row(&tiles_of(&order, |_| true, None), Some(Modes)), 0);
        order.toggle("modes");
        assert!(!tiles_of(&order, |_| true, None).contains(&Modes));
        assert!(tiles_of(&order, |_| true, Some(Modes)).contains(&Modes));
    }

    #[test]
    fn default_corner_keeps_heads_unscaled_size_and_height_limit() {
        assert_eq!(W + FILLET, 394.0);
        for (screen_h, expected_max, expected_surface_h) in [(1080.0, 820.0, 834.0), (894.0, 816.0, 830.0), (720.0, 642.0, 656.0), (600.0, 522.0, 536.0)] {
            let max_h = max_height(screen_h);
            assert_eq!(max_h, expected_max);
            let surface = (W + FILLET, max_h + FILLET);
            assert_eq!(surface, (394.0, expected_surface_h));
            assert_eq!(panel_corner::margins(Corner::BottomRight), [0; 4]);
            // HEAD drew at right = W + FILLET, bottom = max_h + FILLET.
            assert_eq!(panel_corner::placement(Corner::BottomRight, surface, (W, max_h), 1.0, FILLET),
                panel_corner::Rect { x: FILLET, y: FILLET, w: 380.0, h: expected_max });
            for corner in Corner::ALL {
                let rect = panel_corner::placement(corner, surface, (W, max_h), 1.0, FILLET);
                assert_eq!(rect.x, if corner.is_left() { 0.0 } else { FILLET });
                assert_eq!(rect.y, if corner.is_top() { 0.0 } else { FILLET });
            }
        }
    }
}
