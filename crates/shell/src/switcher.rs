//! Switching windows with a key held down (Alt+Tab): all of them or one app's, latest used first,
//! as live pictures where the compositor gives them and as app icons elsewhere.

use crate::app::App;
use crate::compositor;
use crate::draw::{self, Face};
use crate::paint::Paint;
use crate::winshot;
use gtk::{cairo, gdk, gio, glib, graphene, gsk, pango, prelude::*};
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use std::cell::RefCell;
use std::rc::Rc;

const PAD: f64 = 14.0;
const LABEL: f64 = 54.0;
const MARGIN: f64 = 24.0;
/// The least room left beside the panel on a narrow screen.
const ASIDE: f64 = 24.0;
const ICON: f64 = 60.0;
/// The box a picture fits in, and the icon on its lower edge that says whose window it is.
const PICTURE: (f64, f64) = (208.0, 118.0);
const BADGE: f64 = 34.0;
/// How often a window is pictured while the switcher is open.
const AGAIN: std::time::Duration = std::time::Duration::from_millis(50);
/// How long a picture takes to come in over its app's icon, in µs.
const ARRIVE: i64 = 140_000;

/// How each window is shown: the cell it has, and how many there are room for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    pictures: bool,
    cell: (f64, f64),
    max: usize,
}

impl Look {
    fn new(pictures: bool, screen: f64) -> Self {
        let (cell, most) = if pictures { ((PICTURE.0 + 24.0, PICTURE.1 + 12.0 + BADGE / 2.0 + 10.0), 7) } else { ((96.0, 96.0), 9) };
        let fit = ((screen - 2.0 * (PAD + ASIDE)) / cell.0).floor().max(1.0) as usize;
        Self { pictures, cell, max: fit.min(most) }
    }

    fn visible(&self, first: usize, n: usize) -> std::ops::Range<usize> {
        first.saturating_sub(1)..(first + self.max + 1).min(n)
    }

    fn size(&self) -> (f64, f64) {
        (self.max as f64 * self.cell.0 + 2.0 * (PAD + MARGIN), PAD + self.cell.1 + LABEL + 2.0 * MARGIN)
    }
}

struct Item {
    id: u64,
    want: Option<winshot::Want>,
    name: String,
    title: String,
    icon: Option<gdk::Paintable>,
    /// Width over height.
    aspect: f64,
    /// Its picture, and when it came.
    picture: Option<(gdk::Texture, i64)>,
}

impl Item {
    /// How far in its picture is.
    fn arrived(&self, now: i64) -> f64 {
        match &self.picture {
            Some(_) if motion::reduced() => 1.0,
            Some((_, at)) => motion::STANDARD.at((motion::since(*at, now, ARRIVE) as f64 / ARRIVE as f64).clamp(0.0, 1.0)),
            None => 0.0,
        }
    }
}

struct State {
    app: Rc<App>,
    window: gtk::Window,
    paint: Paint,
    open: bool,
    look: Look,
    items: Vec<Item>,
    selected: usize,
    fade: Tween,
    pick: Tween,
    shift: Tween,
    ticking: bool,
    /// What pictures the windows while it's open.
    live: Option<winshot::Live>,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static ONE: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

/// `same`: between the windows of the app in front. While the switcher is open, either steps.
pub fn key(app: &Rc<App>, by: i32, same: bool) {
    let st = ONE.with(|one| one.borrow_mut().get_or_insert_with(|| build(app)).clone());
    let open = st.borrow().open;
    if open {
        step(&st, by);
    } else {
        show(&st, by, same);
    }
}

fn build(app: &Rc<App>) -> Shared {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("digit-switcher"));
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::None);
    window.add_css_class("digit");
    let paint = Paint::new(1, 1);
    window.set_child(Some(&paint));
    let st = Rc::new(RefCell::new(State {
        app: app.clone(),
        window: window.clone(),
        paint: paint.clone(),
        open: false,
        look: Look::new(false, 1920.0),
        items: Vec::new(),
        selected: 0,
        fade: Tween::still(0.0),
        pick: Tween::still(0.0),
        shift: Tween::still(0.0),
        ticking: false,
        live: None,
    }));
    let weak = Rc::downgrade(&st);
    paint.on_draw(move |s| {
        if let Some(st) = weak.upgrade() {
            if let Ok(st) = st.try_borrow() {
                st.draw(s);
            }
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(&st);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(st) = weak.upgrade() else { return glib::Propagation::Proceed };
        let back = mods.contains(gdk::ModifierType::SHIFT_MASK) || key == gdk::Key::ISO_Left_Tab;
        match key {
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab => step(&st, if back { -1 } else { 1 }),
            gdk::Key::Right | gdk::Key::Down => step(&st, 1),
            gdk::Key::Left | gdk::Key::Up => step(&st, -1),
            gdk::Key::Escape => close(&st),
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => commit(&st),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    let weak = Rc::downgrade(&st);
    keys.connect_key_released(move |_, key, _, _| {
        if matches!(key, gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Meta_L | gdk::Key::Meta_R | gdk::Key::Super_L | gdk::Key::Super_R | gdk::Key::Control_L | gdk::Key::Control_R) {
            if let Some(st) = weak.upgrade() {
                commit(&st);
            }
        }
    });
    window.add_controller(keys);
    let weak = Rc::downgrade(&st);
    window.connect_is_active_notify(move |w| {
        if !w.is_active() {
            return;
        }
        let weak = weak.clone();
        glib::idle_add_local_once(move || {
            if let (false, Some(st)) = (held(), weak.upgrade()) {
                commit(&st);
            }
        });
    });
    let motion = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(&st);
    motion.connect_motion(move |_, x, y| {
        if let Some(st) = weak.upgrade() {
            let at = st.borrow().cell_at(x, y);
            if let Some(i) = at {
                select(&st, i);
            }
        }
    });
    paint.add_controller(motion);
    let click = gtk::GestureClick::new();
    let weak = Rc::downgrade(&st);
    click.connect_released(move |_, _, x, y| {
        if let Some(st) = weak.upgrade() {
            let at = st.borrow().cell_at(x, y);
            match at {
                Some(i) => {
                    select(&st, i);
                    commit(&st);
                }
                None => close(&st),
            }
        }
    });
    paint.add_controller(click);
    st
}

/// Which of `windows`, latest used first, are offered: all, or those of the first one's app.
fn offered(mut windows: Vec<kit::wm::Win>, same: bool) -> Vec<kit::wm::Win> {
    if same {
        let front = windows.first().map(|w| w.app_id.clone());
        windows.retain(|w| Some(&w.app_id) == front.as_ref());
    }
    windows
}

fn show(st: &Shared, by: i32, same: bool) {
    let windows = offered(kit::wm::placed(), same);
    // With one window of the app there is nothing to switch to.
    if windows.is_empty() || (same && windows.len() < 2) {
        return;
    }
    let output = st.borrow().app.spaces.borrow().iter().find(|sp| sp.focused).map(|sp| sp.output.clone());
    let monitor = crate::screens::for_output(output.as_deref());
    let wants = {
        let mut s = st.borrow_mut();
        let pictures = s.app.prefs.borrow().switcher_pictures && winshot::able();
        let scale = monitor.as_ref().map_or(1, |m| m.scale_factor()).max(1);
        s.look = Look::new(pictures, monitor.as_ref().map_or(1920.0, |m| m.geometry().width() as f64));
        let (w, h) = s.look.size();
        s.paint.set_size_request(w as i32, h as i32);
        s.window.set_default_size(w as i32, h as i32);
        let apps = s.app.apps.clone();
        s.items = windows
            .into_iter()
            .map(|w| Item {
                id: w.id,
                // Until a new one comes: of some none does.
                picture: if pictures && !w.private { crate::kept::of(w.id, &w.stable, &w.app_id).map(|p| (p, 0)) } else { None },
                want: (pictures && !w.private).then(|| winshot::Want {
                    id: w.id, app_id: w.app_id.clone(), title: w.title.clone(), stable: w.stable, gap: AGAIN, busy: AGAIN,
                    kind: winshot::Kind::Mini((PICTURE.0 * 2.0) as usize * scale as usize),
                }),
                name: apps.display_name(&w.app_id),
                icon: draw::app_icon(&apps, &w.app_id, ICON as i32, scale),
                aspect: w.rect.filter(|r| r.2 > 0.0 && r.3 > 0.0).map_or(1.6, |r| r.2 / r.3),
                title: w.title,
            })
            .collect();
        let n = s.items.len();
        s.selected = if n < 2 { 0 } else if by < 0 { n - 1 } else { 1 };
        let selected = s.selected;
        let first = first_for(selected, n, s.look.max);
        s.pick.set(selected as f64);
        s.shift.set(first);
        s.open = true;
        s.fade.go(1.0, App::now(), 160, motion::STANDARD);
        if !s.window.is_visible() {
            s.window.set_monitor(monitor.as_ref());
        }
        s.window.set_keyboard_mode(KeyboardMode::Exclusive);
        s.wants(first as usize)
    };
    picture(st, wants);
    let window = st.borrow().window.clone();
    window.present();
    region(st);
    kick(st);
    let weak = Rc::downgrade(st);
    glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        let Some(st) = weak.upgrade() else { return glib::ControlFlow::Break };
        let (open, active) = {
            let s = st.borrow();
            (s.open, s.window.is_active())
        };
        if !open {
            return glib::ControlFlow::Break;
        }
        if active && !held() {
            commit(&st);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Puts the pictures of `wants` in as they come.
fn picture(st: &Shared, wants: Vec<winshot::Want>) {
    if wants.is_empty() && !st.borrow().items.iter().any(|item| item.want.is_some()) {
        return;
    }
    // Twice what is drawn: scaled down by whole steps, it stays sharp.
    let live = winshot::Live::new(wants);
    let pictures = live.pictures.clone();
    st.borrow_mut().live = Some(live);
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        while let Ok(p) = pictures.recv().await {
            let Some(st) = weak.upgrade() else { return };
            {
                let mut s = st.borrow_mut();
                if pictures.is_closed() { return; }
                let Some(item) = s.items.iter_mut().find(|i| i.id == p.id) else { continue };
                let Some(texture) = p.texture() else { continue };
                item.aspect = texture.width() as f64 / texture.height() as f64;
                let came = item.picture.as_ref().map_or_else(glib::monotonic_time, |p| p.1);
                item.picture = Some((texture, came));
            }
            kick(&st);
        }
    });
}

/// The keys that can hold the switcher open.
const HOLDS: gdk::ModifierType = gdk::ModifierType::ALT_MASK.union(gdk::ModifierType::SUPER_MASK).union(gdk::ModifierType::META_MASK).union(gdk::ModifierType::CONTROL_MASK);

fn modifiers() -> gdk::ModifierType {
    gdk::Display::default().and_then(|d| d.default_seat()).and_then(|s| s.keyboard()).map_or(gdk::ModifierType::empty(), |k| k.modifier_state())
}

/// Whether a key that opened the switcher is still down.
fn held() -> bool {
    modifiers().intersects(HOLDS)
}

fn first_for(selected: usize, n: usize, max: usize) -> f64 {
    if n <= max {
        return 0.0;
    }
    (selected as f64 - (max as f64 - 1.0) / 2.0).clamp(0.0, (n - max) as f64).round()
}

fn select(st: &Shared, i: usize) {
    {
        let mut s = st.borrow_mut();
        if !s.open || i == s.selected || i >= s.items.len() {
            return;
        }
        s.selected = i;
        let now = App::now();
        let first = first_for(i, s.items.len(), s.look.max);
        if first != s.shift.target() && let Some(live) = &s.live {
            live.ask(s.wants(first as usize));
        }
        s.pick.go(i as f64, now, 260, motion::EMPHASIZED_DECEL);
        s.shift.go(first, now, 260, motion::EMPHASIZED_DECEL);
    }
    kick(st);
}

fn step(st: &Shared, by: i32) {
    let next = {
        let s = st.borrow();
        let n = s.items.len() as i32;
        if n == 0 {
            return;
        }
        (s.selected as i32 + by).rem_euclid(n) as usize
    };
    select(st, next);
}

fn commit(st: &Shared) {
    let id = {
        let s = st.borrow();
        if !s.open {
            return;
        }
        s.items.get(s.selected).map(|i| i.id)
    };
    if id.is_some() {
        compositor::hold_focus();
    }
    close(st);
    if let Some(id) = id {
        glib::spawn_future_local(async move {
            let _ = gio::spawn_blocking(move || compositor::focus_after_panel(id)).await;
        });
    }
}

fn close(st: &Shared) {
    {
        let mut s = st.borrow_mut();
        if !s.open {
            return;
        }
        s.open = false;
        s.live = None;
        s.fade.go(0.0, App::now(), 130, motion::FAST_EFFECTS);
        s.window.set_keyboard_mode(KeyboardMode::None);
    }
    region(st);
    kick(st);
}

fn region(st: &Shared) {
    let s = st.borrow();
    let Some(surface) = s.window.surface() else { return };
    let r = if s.open {
        let (x, y, w, h) = s.panel();
        cairo::Region::create_rectangle(&cairo::RectangleInt::new(x as i32, y as i32, w.ceil() as i32, h.ceil() as i32))
    } else {
        cairo::Region::create()
    };
    surface.set_input_region(Some(&r));
}

fn kick(st: &Shared) {
    let paint = {
        let mut s = st.borrow_mut();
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
        let busy = [&s.fade, &s.pick, &s.shift].iter().any(|t| !t.settled(now)) || s.items.iter().any(|i| i.picture.is_some() && i.arrived(now) < 1.0);
        if busy {
            return glib::ControlFlow::Continue;
        }
        s.ticking = false;
        if !s.open && s.window.is_visible() {
            let window = s.window.clone();
            s.items.clear();
            draw::forget(&s.paint);
            drop(s);
            window.set_visible(false);
            glib::idle_add_local_once(move || {
                let idle = ONE.with(|one| one.borrow().as_ref().is_some_and(|st| st.try_borrow().is_ok_and(|s| !s.open)));
                if idle {
                    let gone = ONE.with(|one| one.borrow_mut().take());
                    window.destroy();
                    drop(gone);
                    App::trim();
                }
            });
            App::trim();
        }
        glib::ControlFlow::Break
    });
}

impl State {
    /// One either side so the next step already has a picture.
    fn wants(&self, first: usize) -> Vec<winshot::Want> {
        self.items[self.look.visible(first, self.items.len())].iter().filter_map(|item| item.want.clone()).collect()
    }

    fn panel(&self) -> (f64, f64, f64, f64) {
        let shown = self.items.len().clamp(1, self.look.max) as f64;
        let w = (shown * self.look.cell.0 + 2.0 * PAD).max(300.0);
        ((self.look.size().0 - w) / 2.0, MARGIN, w, PAD + self.look.cell.1 + LABEL)
    }

    fn cell_at(&self, x: f64, y: f64) -> Option<usize> {
        let (px, py, pw, _) = self.panel();
        let cell = self.look.cell;
        if y < py + PAD || y > py + PAD + cell.1 {
            return None;
        }
        let row = self.items.len().min(self.look.max) as f64 * cell.0;
        let left = px + (pw - row) / 2.0;
        if x < left || x >= left + row {
            return None;
        }
        let i = ((x - left) / cell.0 + self.shift.target()).floor() as usize;
        (i < self.items.len()).then_some(i)
    }

    fn icon(&self, s: &gtk::Snapshot, item: &Item, (x, y): (f64, f64), size: f64, pal: &kit::palette::Palette) {
        let (x, y) = ((x - size / 2.0).round(), (y - size / 2.0).round());
        match &item.icon {
            Some(p) => draw::paintable(s, p, x, y, size),
            None => draw::monogram(s, &self.paint, &self.app.cfg, &item.name, x, y, size, pal.raised, pal.ink_main),
        }
    }

    /// A window in its cell at `x`, `y`: its app's icon until the picture is in, then the picture
    /// with the icon on its lower edge.
    fn window(&self, s: &gtk::Snapshot, item: &Item, (x, y): (f64, f64), now: i64, pal: &kit::palette::Palette) {
        let (bw, bh) = PICTURE;
        let w = bw.min(bh * item.aspect).max(BADGE * 1.5).round();
        let h = bh.min(w / item.aspect).max(BADGE).round();
        let middle = x + self.look.cell.0 / 2.0;
        // Pictures stand on one line, whatever their height.
        let (left, top) = ((middle - w / 2.0).round(), (y + 12.0 + bh - h).round());
        let shape = draw::round(left, top, w, h, 10.0 * self.app.round());
        let t = item.arrived(now);
        if t < 1.0 {
            draw::fill(s, &shape, pal.ink_main.alpha(0.07));
            s.push_opacity(1.0 - t);
            self.icon(s, item, (middle, top + h / 2.0), ICON.min(h - 8.0), pal);
            s.pop();
        }
        if let Some((texture, _)) = item.picture.as_ref().filter(|_| t > 0.0) {
            s.push_opacity(t);
            s.push_rounded_clip(&shape);
            s.append_scaled_texture(texture, gsk::ScalingFilter::Trilinear, &graphene::Rect::new(left as f32, top as f32, w as f32, h as f32));
            s.pop();
            self.icon(s, item, (middle, top + h - 2.0), BADGE, pal);
            s.pop();
        }
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        if fade < 0.003 || self.items.is_empty() {
            return;
        }
        let pal = self.app.palette_at(now);
        let cfg = &self.app.cfg;
        let (px, py, pw, ph) = self.panel();
        let (cw, ch) = self.look.cell;
        let shape = draw::round(px, py, pw, ph, 28.0);
        s.push_opacity(fade);
        draw::fill(s, &shape, pal.body);
        s.push_rounded_clip(&shape);
        let row = self.items.len().min(self.look.max) as f64 * cw;
        let left = px + (pw - row) / 2.0;
        let shift = self.shift.value(now);
        let hx = left + (self.pick.value(now) - shift) * cw;
        let inset = if self.look.pictures { 2.0 } else { 6.0 };
        draw::fill(s, &draw::round(hx + inset, py + PAD + inset, cw - 2.0 * inset, ch - 2.0 * inset, 22.0), pal.ink_main.alpha(0.13));
        for (i, item) in self.items.iter().enumerate() {
            let cx = left + (i as f64 - shift) * cw;
            if cx + cw < px || cx > px + pw {
                continue;
            }
            if self.look.pictures {
                self.window(s, item, (cx, py + PAD), now, &pal);
            } else {
                self.icon(s, item, (cx + cw / 2.0, py + PAD + ch / 2.0), ICON, &pal);
            }
        }
        if let Some(item) = self.items.get(self.selected) {
            let ly = py + PAD + ch + 14.0;
            let center = pango::Alignment::Center;
            draw::text(s, &self.paint, cfg, &item.name, 15.0, Face::Text(600), pal.ink_main, px + PAD, ly, pw - 2.0 * PAD, center);
            draw::text(s, &self.paint, cfg, &item.title, 13.0, Face::Text(450), pal.ink_meta, px + 2.0 * PAD, ly + 21.0, pw - 4.0 * PAD, center);
        }
        s.pop();
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_only_visible_switcher_items_and_the_next_step() {
        let look = Look::new(true, 1920.0);
        assert_eq!(look.visible(0, 2), 0..2);
        assert_eq!(look.visible(0, 40), 0..8);
        assert_eq!(look.visible(16, 40), 15..24);
        assert_eq!(look.visible(33, 40), 32..40);
    }

    #[test]
    fn one_apps_windows_are_those_of_the_one_in_front() {
        let window = |id, app: &str| kit::wm::Win { id, app_id: app.into(), ..Default::default() };
        let all = || vec![window(1, "foot"), window(2, "files"), window(3, "foot")];
        let ids = |same| offered(all(), same).iter().map(|w| w.id).collect::<Vec<_>>();
        assert_eq!(ids(false), [1, 2, 3]);
        assert_eq!(ids(true), [1, 3]);
    }

    #[test]
    fn the_panel_fits_the_screen_and_the_chosen_window_stays_in_it() {
        for screen in [360.0, 1080.0, 1366.0, 1920.0, 5120.0] {
            for pictures in [false, true] {
                let look = Look::new(pictures, screen);
                assert!(look.max >= 1 && look.max as f64 * look.cell.0 + 2.0 * PAD <= screen, "{screen} {look:?}");
                for n in 1..20 {
                    for at in 0..n {
                        let first = first_for(at, n, look.max) as usize;
                        assert!((first..first + look.max).contains(&at));
                    }
                }
            }
        }
    }
}
