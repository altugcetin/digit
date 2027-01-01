//! A folder beside its desktop icon. Only the desktop ever asks for keyboard focus.
use super::*;
use crate::feel::{self, Feel};

const LIMIT: usize = 12;
const COLS: usize = 4;
const WIDTH: f64 = 88.0;
const HEIGHT: f64 = 78.0;
const SIZE: f64 = 44.0;
const INSET: f64 = 8.0;
const FOOT: f64 = 36.0;

pub(super) fn contents(path: &Path, cancel: &gio::Cancellable) -> Result<(Vec<FileData>, usize), String> {
    let mut first = BTreeMap::new();
    let mut more = 0;
    visit_files(path, Some(cancel), |file| {
        first.insert((!file.directory, file.label.to_lowercase(), file.name.clone()), file);
        if first.len() > LIMIT {
            first.pop_last();
            more += 1;
        }
    })?;
    Ok((first.into_values().collect(), more))
}

pub(super) fn beside(icon: Rect, (w, h): (f64, f64), (sw, sh): (i32, i32)) -> (i32, i32) {
    let right = icon.x + icon.w + INSET;
    let left = icon.x - INSET - w;
    let x = if right + w <= sw as f64 || sw as f64 - right > icon.x - INSET { right } else { left };
    let y = icon.y + (icon.h - h) / 2.0;
    (x.round().clamp(0.0, (sw as f64 - w).max(0.0)) as i32,
     y.round().clamp(0.0, (sh as f64 - h).max(0.0)) as i32)
}

#[derive(Default)]
pub(super) struct State {
    pub(super) dropping: bool,
    pending: Option<Pending>,
    card: Option<Rc<Card>>,
}

struct Pending {
    path: PathBuf,
    cancel: gio::Cancellable,
    task: glib::JoinHandle<()>,
}

impl State {
    fn cancel(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.cancel();
            pending.task.abort();
        }
    }
}

pub(super) fn close(d: &Rc<RefCell<Desktop>>) {
    let card = {
        let mut state = d.borrow_mut();
        state.preview.cancel();
        state.preview.card.take()
    };
    if let Some(card) = card {
        if let Some(timer) = card.timer.take() { timer.remove(); }
        card.window.destroy();
    }
}

pub(super) fn external_drag(d: &Rc<RefCell<Desktop>>) {
    d.borrow_mut().preview.dropping = true;
    if !d.borrow().preview.card.as_ref().is_some_and(|c| c.dragging.get()) {
        close(d);
    }
}

pub(super) fn validate(d: &Rc<RefCell<Desktop>>) {
    let gone = {
        let state = d.borrow();
        state.preview.card.as_ref().is_some_and(|c| !state.items.iter().any(|i|
            i.data.directory && i.data.path == c.path && i.data.id == c.id && state.visible(i)))
    };
    if gone { close(d); }
}

fn hovered(state: &Desktop) -> Option<&Item> {
    let (x, y) = state.hover?;
    if state.closed || crate::alone::away(&state.output) || state.preview.dropping || state.pointer_down || state.drag.is_some() || state.rubber.is_some()
        || state.renaming.is_some() || state.rename_pending.is_some() || popmenu::is_open()
        || !state.app.upgrade()?.prefs.borrow().desktop_folder_preview {
        return None;
    }
    let item = &state.items[state.hit(x, y)?];
    item.data.directory.then_some(item)
}

pub(super) fn motion(d: &Rc<RefCell<Desktop>>, at: Option<(f64, f64)>, mods: gdk::ModifierType) {
    use gdk::ModifierType as M;
    let Ok(mut state) = d.try_borrow_mut() else { return };
    state.hover = at;
    let held = mods.intersects(M::BUTTON1_MASK | M::BUTTON2_MASK | M::BUTTON3_MASK | M::BUTTON4_MASK | M::BUTTON5_MASK);
    let folder = if held { None } else { hovered(&state) };
    let path = folder.map(|i| &i.data.path);
    let card = state.preview.card.clone();
    if let Some(card) = &card {
        if card.dragging.get() { return; }
        if Some(&card.path) == path {
            state.preview.cancel();
            drop(state);
            card.stay();
            return;
        }
    }
    if state.preview.pending.as_ref().map(|p| &p.path) == path {
        drop(state);
        if let Some(card) = card { card.leave(); }
        return;
    }
    let target = folder.map(|i| (i.data.path.clone(), i.data.id));
    state.preview.cancel();
    drop(state);
    if let Some(card) = card { card.leave(); }
    let Some((path, id)) = target else { return };
    let cancel = gio::Cancellable::new();
    let worker = cancel.clone();
    let weak = Rc::downgrade(d);
    let read = path.clone();
    let task = glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(500)).await;
        let valid = |d: &RefCell<Desktop>| hovered(&d.borrow()).is_some_and(|i| i.data.id == id && i.data.path == read);
        let Some(d) = weak.upgrade() else { return };
        if !valid(&d) {
            d.borrow_mut().preview.pending = None;
            return;
        }
        drop(d);
        let dir = read.clone();
        let result = gio::spawn_blocking(move || contents(&dir, &worker)).await;
        let Some(d) = weak.upgrade() else { return };
        d.borrow_mut().preview.pending = None;
        if valid(&d) && let Ok(Ok((files, more))) = result {
            show(&d, files, more);
        }
    });
    d.borrow_mut().preview.pending = Some(Pending { path, cancel, task });
}

struct Tile {
    file: FileData,
    icon: RefCell<gdk::Paintable>,
}

struct Card {
    desktop: std::rc::Weak<RefCell<Desktop>>,
    path: PathBuf,
    id: FileId,
    window: gtk::Window,
    paint: Paint,
    tiles: Vec<Tile>,
    footer: Option<String>,
    size: (f64, f64),
    feel: Feel<usize>,
    fade: Cell<Tween>,
    ticking: Rc<Cell<bool>>,
    timer: RefCell<Option<glib::SourceId>>,
    pressed: Cell<Option<usize>>,
    dragging: Cell<bool>,
}

impl Card {
    fn stay(self: &Rc<Self>) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
            let mut fade = self.fade.get();
            fade.go(1.0, glib::monotonic_time(), motion::DIALOG_OPEN_MS, motion::SETTLE);
            self.fade.set(fade);
            self.tick();
        }
    }

    fn leave(self: &Rc<Self>) {
        if self.dragging.get() { return; }
        if self.timer.borrow().is_some() { return; }
        if !motion::reduced() && !kit::effects::reduced() {
            let mut fade = self.fade.get();
            fade.after(0.0, glib::monotonic_time(), 150, motion::DIALOG_CLOSE_MS, motion::LEAVE);
            self.fade.set(fade);
            self.tick();
        }
        let weak = Rc::downgrade(self);
        self.timer.replace(Some(glib::timeout_add_local_once(Duration::from_millis((motion::paced(150) + motion::paced(motion::DIALOG_CLOSE_MS)) as u64), move || {
            let Some(card) = weak.upgrade() else { return };
            card.timer.take();
            if let Some(d) = card.desktop.upgrade() {
                // A different icon may already be counting down to its own preview.
                d.borrow_mut().preview.card = None;
                card.window.destroy();
            }
        })));
    }

    fn slot(&self, i: usize) -> Rect {
        if i == self.tiles.len() {
            return Rect { x: INSET, y: self.size.1 - FOOT - INSET, w: self.size.0 - 2.0 * INSET, h: FOOT };
        }
        Rect { x: INSET + (i % COLS) as f64 * WIDTH, y: INSET + (i / COLS) as f64 * HEIGHT, w: WIDTH, h: HEIGHT }
    }

    fn slots(&self) -> std::ops::Range<usize> {
        0..self.tiles.len() + usize::from(self.footer.is_some())
    }

    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.slots().find(|&i| self.slot(i).contains(x, y))
    }

    fn light(self: &Rc<Self>, at: Option<usize>) {
        self.feel.hover(at.as_slice(), glib::monotonic_time());
        self.tick();
    }

    fn tick(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        feel::run(&self.paint, &self.ticking, move |now| weak.upgrade().is_some_and(|c| !c.fade.get().settled(now) || c.feel.busy(now)));
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let Some(app) = self.desktop.upgrade().and_then(|d| d.try_borrow().ok()?.app.upgrade()) else { return };
        let now = glib::monotonic_time();
        let pal = app.palette_at(now);
        let (w, h) = self.size;
        let radius = 20.0 * app.round();
        s.push_opacity(self.fade.get().value(now));
        draw::fill(s, &draw::round(0.0, 0.0, w, h, radius), pal.body.alpha(1.0));
        if self.tiles.is_empty() {
            draw::text(s, &self.paint, &app.cfg, "Empty", 13.0, Face::Text(500), pal.ink_faint, 0.0, h / 2.0, w, pango::Alignment::Center);
        }
        for i in self.slots() {
            let Rect { x, y, w, h } = self.slot(i);
            draw::fill(s, &draw::round(x, y, w, h, (radius - INSET).max(0.0)), pal.ink_main.alpha(0.08 * self.feel.glow(i, now)));
            if let Some(tile) = self.tiles.get(i) {
                let icon = tile.icon.borrow().clone();
                fit(s, &icon, x + w / 2.0, y + 30.0);
                draw::text(s, &self.paint, &app.cfg, &tile.file.label, 12.0, Face::Text(520), pal.ink_main, x + 4.0, y + 64.0, w - 8.0, pango::Alignment::Center);
            } else if let Some(text) = &self.footer {
                draw::text(s, &self.paint, &app.cfg, text, 13.0, Face::Text(520), pal.ink_main, x, y + h / 2.0, w, pango::Alignment::Center);
            }
        }
        s.pop();
    }
}

fn fit(s: &gtk::Snapshot, icon: &gdk::Paintable, cx: f64, cy: f64) {
    let ratio = icon.intrinsic_aspect_ratio();
    let (w, h) = if ratio > 0.0 { (SIZE * ratio.min(1.0), SIZE / ratio.max(1.0)) } else { (SIZE, SIZE) };
    s.save();
    s.translate(&graphene::Point::new((cx - w / 2.0) as f32, (cy - h / 2.0) as f32));
    icon.snapshot(s, w, h);
    s.restore();
}

fn show(d: &Rc<RefCell<Desktop>>, files: Vec<FileData>, more: usize) {
    let (monitor, screen, icon, path, id, scale) = {
        let state = d.borrow();
        let Some(item) = hovered(&state) else { return };
        (state.monitor.clone(), (state.geometry.0, state.geometry.1), item.rect(glib::monotonic_time()),
            item.data.path.clone(), item.data.id, state.paint.scale_factor().max(1))
    };
    let w = files.len().clamp(2, COLS) as f64 * WIDTH + INSET * 2.0;
    let h = files.len().max(1).div_ceil(COLS) as f64 * HEIGHT + INSET * 2.0 + if more > 0 { FOOT } else { 0.0 };
    let (x, y) = beside(icon, (w, h), screen);
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Bottom);
    window.set_namespace(Some("digit-folder-preview"));
    window.set_monitor(Some(&monitor));
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_exclusive_zone(-1);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Top, true);
    window.set_margin(Edge::Left, x);
    window.set_margin(Edge::Top, y);
    window.add_css_class("digit");
    window.set_default_size(w as i32, h as i32);
    let paint = Paint::new(w as i32, h as i32);
    window.set_child(Some(&paint));
    let theme = gtk::IconTheme::for_display(&paint.display());
    let tiles = files.into_iter().map(|file| {
        let icon = file.icon.as_deref().and_then(|i| gio::Icon::for_string(i).ok())
            .unwrap_or_else(|| gio::ThemedIcon::new(if file.directory { "folder" } else { "text-x-generic" }).upcast());
        let icon = theme.lookup_by_gicon(&icon, SIZE as i32, scale, gtk::TextDirection::Ltr, gtk::IconLookupFlags::empty());
        Tile { file, icon: RefCell::new(icon.upcast()) }
    }).collect();
    let mut fade = Tween::still(0.0);
    if kit::effects::reduced() {
        fade.set(1.0);
    } else {
        fade.go(1.0, glib::monotonic_time(), motion::DIALOG_OPEN_MS, motion::SETTLE);
    }
    let card = Rc::new(Card {
        desktop: Rc::downgrade(d), path, id, window, paint, tiles, size: (w, h),
        footer: (more > 0).then(|| format!("Open in Files · {more} more")),
        feel: Feel::default(), fade: Cell::new(fade), ticking: Rc::default(), timer: RefCell::default(),
        pressed: Cell::default(), dragging: Cell::default(),
    });
    let weak = Rc::downgrade(&card);
    card.paint.on_draw(move |s| {
        if let Some(card) = weak.upgrade() { card.draw(s); }
    });
    controllers(&card);
    d.borrow_mut().preview.card = Some(card.clone());
    card.window.present();
    card.light(None);
    for (i, tile) in card.tiles.iter().enumerate() {
        let Some(kind) = tile.file.media.clone().filter(|kind| kit::thumbs::wanted(kind)) else { continue };
        let (weak, path, stamp) = (Rc::downgrade(&card), tile.file.path.clone(), tile.file.stamp);
        glib::spawn_future_local(async move {
            let Some(texture) = thumbs::made(&path, &kind, stamp, SIZE as i32 * scale).await else { return };
            if let Some(card) = weak.upgrade() {
                card.tiles[i].icon.replace(texture.upcast());
                card.paint.queue_draw();
            }
        });
    }
}

fn controllers(card: &Rc<Card>) {
    let motion = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(card);
    motion.connect_enter(move |_, x, y| {
        let Some(card) = weak.upgrade() else { return };
        card.stay();
        if let Some(d) = card.desktop.upgrade() {
            d.borrow_mut().preview.cancel();
        }
        card.light(card.hit(x, y));
    });
    let weak = Rc::downgrade(card);
    motion.connect_motion(move |_, x, y| {
        if let Some(card) = weak.upgrade() { card.light(card.hit(x, y)); }
    });
    let weak = Rc::downgrade(card);
    motion.connect_leave(move |_| {
        if let Some(card) = weak.upgrade() {
            card.light(None);
            card.leave();
        }
    });
    card.paint.add_controller(motion);

    let click = gtk::GestureClick::new();
    click.set_button(1);
    let weak = Rc::downgrade(card);
    click.connect_pressed(move |_, _, x, y| {
        if let Some(card) = weak.upgrade() { card.pressed.set(card.hit(x, y)); }
    });
    let weak = Rc::downgrade(card);
    click.connect_released(move |_, _, x, y| {
        let Some(card) = weak.upgrade() else { return };
        let Some(i) = card.pressed.take() else { return };
        if card.dragging.get() || card.hit(x, y) != Some(i) { return; }
        let Some(d) = card.desktop.upgrade() else { return };
        let app = d.borrow().app.upgrade();
        close(&d);
        release_keyboard();
        if let Some(tile) = card.tiles.get(i) {
            open(app.as_ref(), &tile.file);
        } else {
            show_files(&card.path);
        }
    });
    card.paint.add_controller(click);

    let source = gtk::DragSource::new();
    source.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
    let weak = Rc::downgrade(card);
    source.connect_prepare(move |_, x, y| {
        let card = weak.upgrade()?;
        let i = card.hit(x, y)?;
        let file = gio::File::for_path(&card.tiles.get(i)?.file.path);
        card.pressed.set(Some(i));
        Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&[file]).to_value()))
    });
    let weak = Rc::downgrade(card);
    source.connect_drag_begin(move |_, drag| {
        let Some(card) = weak.upgrade() else { return };
        card.dragging.set(true);
        card.stay();
        let Some(i) = card.pressed.take() else { return };
        let icon = card.tiles[i].icon.borrow().clone();
        let s = gtk::Snapshot::new();
        fit(&s, &icon, SIZE / 2.0, SIZE / 2.0);
        if let Some(p) = s.to_paintable(Some(&graphene::Size::new(SIZE as f32, SIZE as f32))) {
            kit::drag::set_icon(drag, &p, (SIZE as i32 / 2, SIZE as i32 / 2));
        }
    });
    // The destination owns the transfer, including removal of the original.
    let weak = Rc::downgrade(card);
    source.connect_drag_end(move |_, _, _| {
        if let Some(card) = weak.upgrade() && let Some(d) = card.desktop.upgrade() {
            close(&d);
        }
    });
    card.paint.add_controller(source);
}
