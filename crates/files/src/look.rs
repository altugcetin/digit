mod markdown;

use crate::moved::Moved;
use crate::pane::{is_dir, kind, size_text, target_of};
use gtk::{gdk, gio, glib, pango, prelude::*};
use kit::motion::Tween;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub const DROP: f64 = kit::ui::SETTLE_DROP;
const MARGIN: i32 = 36;

struct Look {
    root: gtk::Box,
    card: gtk::Box,
    /// The card, grown out of the file it shows as it opens and back into it as it closes.
    zoom: Moved,
    /// How far it's grown. The one that set off last is the one that moves it.
    grown: std::rc::Rc<Cell<(u64, Tween)>>,
    stage: gtk::Box,
    /// The preview, coming in from the side of the file it moved to.
    shift: Moved,
    /// Where the file shown is in the view's order, and which move of the preview is the last.
    at: Cell<Option<u32>>,
    moves: std::rc::Rc<Cell<u64>>,
    /// When the card stops moving, for what's heavy to start (see `later`).
    calm: Cell<i64>,
    tools: gtk::Box,
    title: gtk::Label,
    sub: gtk::Label,
    shown: RefCell<Option<String>>,
    busy: RefCell<Option<Arc<AtomicBool>>>,
}

/// Files another program handed over to look at, as the desktop does with its icons: the card
/// shows on a layer of its own over that screen and steps through them by itself.
struct Handed {
    files: Vec<gio::File>,
    at: Cell<usize>,
    /// The icon the card grows out of, in the layer's coordinates, and which file it stands for.
    from: Option<(gtk::graphene::Rect, usize)>,
    window: gtk::Window,
    layer: gtk::Overlay,
    /// The screen's size: the layer has none until it's shown.
    room: (i32, i32),
    /// Held while the card shows: the program that asked waits until it closes, and is told how.
    asker: gio::ApplicationCommandLine,
    /// The card closed by opening what it showed, which takes the keyboard on its own.
    opened: Cell<bool>,
}

/// How a handed-over card went, which the program that asked is told as the exit status of the
/// `digit-files` it ran: a remote one ends with the card. This process, when the card was its own
/// command line, ends with the app (see `exit_status`), which its windows can keep open long
/// after: it also writes the status on a line of its output as the card goes (see `take_output`).
#[derive(Clone, Copy)]
enum Went {
    Closed,
    Opened,
    /// A newer card took its place.
    Replaced,
}

impl Went {
    fn status(self) -> u8 {
        match self {
            Went::Closed => 0,
            Went::Opened => 10,
            Went::Replaced => 11,
        }
    }

    fn tell(self, asker: &gio::ApplicationCommandLine) {
        use std::io::Write;
        let status = self.status();
        if asker.is_remote() {
            asker.set_exit_code(glib::ExitCode::from(status));
        } else {
            OWN.with(|o| o.set(Some(status)));
            // Closed once written: the program reading it then knows there's nothing more.
            if let Some(mut out) = OUT.with(|o| o.borrow_mut().take()) {
                let _ = writeln!(out, "{status}");
            }
        }
    }
}

/// How this process should end: how its own card went, when it was started to show one.
pub fn exit_status() -> Option<u8> {
    OWN.with(Cell::get)
}

thread_local! {
    /// How the card this process was started with went.
    static OWN: Cell<Option<u8>> = const { Cell::new(None) };
    /// Where this process's output went when it started, kept for that card's line alone.
    static OUT: RefCell<Option<std::fs::File>> = const { RefCell::new(None) };
    static LOOK: RefCell<Option<std::rc::Rc<Look>>> = const { RefCell::new(None) };
    static HANDED: RefCell<Option<std::rc::Rc<Handed>>> = const { RefCell::new(None) };
}

/// Keeps this process's output, which the program that started it to show a card reads how it
/// went from, for that alone: the output itself turns to /dev/null, so nothing this process
/// prints, or opens and leaves its output to, holds that program's pipe or writes into it.
fn take_output() {
    use std::os::fd::{AsFd, AsRawFd};
    let stdout = std::io::stdout();
    let lock = stdout.lock();
    let Ok(out) = lock.as_fd().try_clone_to_owned() else { return };
    if let Ok(null) = std::fs::OpenOptions::new().write(true).open("/dev/null") {
        // SAFETY: both descriptors are open for the call: `null` is owned here, and 1 is this
        // process's stdout, whose lock is held so nothing writes to it meanwhile. dup2 only
        // points 1 at /dev/null; std's handle keeps writing to 1.
        unsafe { libc::dup2(null.as_raw_fd(), 1) };
    }
    drop(lock);
    OUT.with(|o| *o.borrow_mut() = Some(std::fs::File::from(out)));
}

fn handed() -> Option<std::rc::Rc<Handed>> {
    HANDED.with(|h| h.borrow().clone())
}

/// Shows `files` from another program, starting at `at`, on `output` (a connector name), grown
/// out of `from` (x, y, width, height on that screen) when given. `asker` waits until it closes.
pub fn hand(app: &gtk::Application, asker: gio::ApplicationCommandLine, files: Vec<gio::File>, at: usize, from: Option<[f32; 4]>, output: Option<&str>) {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    if files.is_empty() {
        return;
    }
    if !asker.is_remote() {
        take_output();
    }
    // One card at a time: a newer one replaces it at once.
    if let Some(look) = LOOK.with(|l| l.borrow_mut().take()) {
        cancel(&look);
        remove(&look.root, HANDED.with(|h| h.borrow_mut().take()), Went::Replaced);
    }
    let display = gdk::Display::default();
    let monitor = display.as_ref().and_then(|d| {
        let monitors: Vec<gdk::Monitor> = d.monitors().iter::<gdk::Monitor>().filter_map(Result::ok).collect();
        monitors.iter().find(|m| output.is_some_and(|o| m.connector().as_deref() == Some(o))).or(monitors.first()).cloned()
    });
    let window = gtk::Window::new();
    window.set_application(Some(app));
    window.init_layer_shell();
    window.set_namespace(Some("digit-look"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_exclusive_zone(-1);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.set_monitor(monitor.as_ref());
    window.add_css_class("look-layer");
    let layer = gtk::Overlay::new();
    let under = gtk::Box::new(gtk::Orientation::Vertical, 0);
    under.set_hexpand(true);
    under.set_vexpand(true);
    layer.set_child(Some(&under));
    window.set_child(Some(&layer));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|_, key, _, _| {
        match key {
            gdk::Key::Escape | gdk::Key::space => close(),
            gdk::Key::Left | gdk::Key::Up => step(-1),
            gdk::Key::Right | gdk::Key::Down => step(1),
            gdk::Key::Return | gdk::Key::KP_Enter => open_shown(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    let room = monitor.map(|m| (m.geometry().width(), m.geometry().height())).unwrap_or((1280, 800));
    let at = at.min(files.len() - 1);
    let from = from.map(|[x, y, w, h]| (gtk::graphene::Rect::new(x, y, w, h), at));
    HANDED.with(|h| *h.borrow_mut() = Some(std::rc::Rc::new(Handed { files, at: Cell::new(at), from, window: window.clone(), layer, room, asker, opened: Cell::new(false) })));
    window.present();
    show();
}

/// Moves a handed-over card to the file `by` before or after the one it shows.
fn step(by: isize) {
    let Some(h) = handed() else { return };
    let at = h.at.get().saturating_add_signed(by).min(h.files.len() - 1);
    if at != h.at.get() {
        h.at.set(at);
        update();
    }
}

/// The file the card shows, with what the view knows of it, and where it is in the view's order.
fn current() -> Option<(gio::FileInfo, Option<u32>)> {
    if let Some(h) = handed() {
        let file = h.files.get(h.at.get())?.clone();
        let info = file.query_info(crate::pane::ATTRS, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE).ok()?;
        info.set_attribute_object("standard::file", &file);
        if is_dir(&info) {
            crate::art::give(&info, file.path().and_then(|p| kit::foldericon::read(&p)).as_deref());
        }
        return Some((info, Some(h.at.get() as u32)));
    }
    let p = crate::active()?;
    let info = p.selected().first()?.clone();
    Some((info, p.selected_position()))
}

/// Opens what the card shows, and closes it.
fn open_shown() {
    match handed() {
        Some(h) => {
            if let Some(file) = h.files.get(h.at.get()) {
                h.opened.set(true);
                match file.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
                    gio::FileType::Directory | gio::FileType::Mountable => crate::open_folder(file),
                    _ => crate::open_handed(file),
                }
            }
        }
        None => {
            if let Some(p) = crate::active() {
                p.open_selected();
            }
        }
    }
    close();
}

/// Stops what the card was still loading.
fn cancel(look: &Look) {
    if let Some(b) = look.busy.borrow_mut().take() {
        b.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Takes the card away: from its window, or with the layer it was handed over on, telling the
/// program that handed it over how it `went`.
fn remove(root: &gtk::Box, handed: Option<std::rc::Rc<Handed>>, went: Went) {
    match handed {
        Some(h) => {
            h.layer.remove_overlay(root);
            h.window.destroy();
            let went = if h.opened.get() { Went::Opened } else { went };
            went.tell(&h.asker);
        }
        None => crate::overlay_remove(root),
    }
}

pub fn open() -> bool {
    LOOK.with(|l| l.borrow().is_some())
}

pub fn toggle() {
    if open() {
        close();
    } else {
        show();
    }
}

pub fn close() {
    let look = LOOK.with(|l| l.borrow_mut().take());
    if let Some(l) = look {
        cancel(&l);
        l.root.set_can_target(false);
        let spot = spot();
        let handed = HANDED.with(|h| h.borrow_mut().take());
        let (root, stage) = (l.root.clone(), l.stage.clone());
        let done = move || {
            kit::ui::clear(&stage);
            remove(&root, handed, Went::Closed);
            kit::app::trim_later(600);
        };
        // Back into the file it shows, while that shows in the view; else as every dialog goes.
        match spot {
            Some(spot) if !kit::motion::reduced() => {
                l.zoom.grow_from(Some((spot.0, &spot.1)));
                grow(&l, false, done);
            }
            _ => play(&l.root, &l.card, MARGIN, false, done),
        }
    }
}

/// Where the selected file's picture is in the window, while it shows in the view; for files
/// handed over, the icon given, while the card shows the file it stands for.
fn spot() -> Option<(gtk::graphene::Rect, gtk::Widget)> {
    if let Some(h) = handed() {
        return h.from.filter(|(_, at)| *at == h.at.get()).map(|(rect, _)| (rect, h.layer.clone().upcast()));
    }
    let window = crate::window()?;
    let rect = crate::active()?.selected_spot(&window)?;
    Some((rect, window.upcast()))
}

/// Quick Look growing out of the file it shows (`opening`), or back into it, then `done`.
fn grow(look: &Look, opening: bool, done: impl FnOnce() + 'static) {
    let now = glib::monotonic_time();
    look.calm.set(now + kit::motion::paced_us(360_000));
    // Closed while it still opens, it goes back from where it is.
    let (turn, mut t) = look.grown.get();
    let turn = turn + 1;
    if opening {
        t.go(1.0, now, 360, kit::motion::SETTLE);
    } else {
        t.go(0.0, now, 240, kit::motion::LEAVE);
    }
    look.grown.set((turn, t));
    let grown = look.grown.clone();
    let (zoom, done) = (look.zoom.downgrade(), Cell::new(Some(done)));
    let step = move |root: &gtk::Widget, now: i64| {
        let v = t.value(now);
        if let Some(zoom) = zoom.upgrade() {
            zoom.set_grown(v);
        }
        // It shows as it starts to grow, and goes as it's nearly back.
        root.set_opacity((v * 1.6).min(1.0));
        t.settled(now)
    };
    step(look.root.upcast_ref(), now);
    look.root.add_tick_callback(move |root, clock| {
        if grown.get().0 != turn { return glib::ControlFlow::Break; }
        if !step(root.upcast_ref(), clock.frame_time()) {
            return glib::ControlFlow::Continue;
        }
        if let Some(f) = done.take() {
            f();
        }
        glib::ControlFlow::Break
    });
}

/// The preview of the file the selection moved to comes in from its side: `ahead`, from the
/// right.
fn slide_in(look: &Look, ahead: bool) {
    let n = look.moves.get() + 1;
    look.moves.set(n);
    let now = glib::monotonic_time();
    look.calm.set(look.calm.get().max(now + kit::motion::paced_us(220_000)));
    let mut t = Tween::still(0.0);
    t.go(1.0, now, 220, kit::motion::STANDARD);
    let reach = if ahead { 28.0 } else { -28.0 };
    let (stage, shift) = (look.stage.downgrade(), look.shift.downgrade());
    let mine = look.moves.clone();
    let step = move |now: i64| {
        let v = t.value(now);
        if let (Some(stage), Some(shift)) = (stage.upgrade(), shift.upgrade()) {
            shift.set_dx(reach * (1.0 - v));
            stage.set_opacity(v);
        }
        t.settled(now)
    };
    step(now);
    look.shift.add_tick_callback(move |_, clock| {
        // A newer move takes over.
        if mine.get() != n || step(clock.frame_time()) { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
    });
}

/// Quick Look and every Files dialog share the shell-like settle; `margin` is the card's resting margin.
pub fn play(root: &gtk::Box, card: &gtk::Box, margin: i32, opening: bool, done: impl FnOnce() + 'static) {
    kit::ui::settle(root, card, margin, opening, done);
}

/// The size a picture of `size` shows at within `room`, never larger than it is, keeping its
/// shape; all of `room` when the size isn't known.
fn fitted(size: Option<(i32, i32)>, room: (i32, i32)) -> (i32, i32) {
    let Some((w, h)) = size.filter(|(w, h)| *w > 0 && *h > 0) else { return room };
    let k = (room.0 as f64 / w as f64).min(room.1 as f64 / h as f64).min(1.0);
    (((w as f64 * k).round() as i32).max(160), ((h as f64 * k).round() as i32).max(120))
}

/// The pixel size `path`'s header gives, if it can be read within `wait`: the file may sit on a
/// slow disk or a network mount, and the window doesn't wait longer. Late, the picture takes
/// its shape once it's loaded.
fn quick_size(path: std::path::PathBuf, wait: std::time::Duration) -> Option<(i32, i32)> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("digit-look-size".into())
        .spawn(move || {
            let _ = tx.send(gtk::gdk_pixbuf::Pixbuf::file_info(&path).map(|(_, w, h)| (w, h)));
        })
        .ok()?;
    rx.recv_timeout(wait).ok().flatten()
}

fn show() {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("look-backdrop");
    root.set_hexpand(true);
    root.set_vexpand(true);
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("look");
    // Out of the selected file, while it shows; else as every dialog comes.
    let from = spot().filter(|_| !kit::motion::reduced());
    let drop = if from.is_some() { 0 } else { DROP as i32 };
    card.set_margin_top(MARGIN + drop);
    card.set_margin_bottom(MARGIN - drop);
    card.set_margin_start(48);
    card.set_margin_end(48);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    head.add_css_class("look-head");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
    col.set_hexpand(true);
    let title = kit::ui::text("", "name");
    title.set_ellipsize(pango::EllipsizeMode::Middle);
    let sub = kit::ui::text("", "sub");
    col.append(&title);
    col.append(&sub);
    head.append(&col);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tools.set_visible(false);
    head.append(&tools);
    let openb = kit::ui::button("Open", "accent");
    openb.connect_clicked(|_| open_shown());
    head.append(&openb);
    let x = kit::app::control("close", "");
    x.connect_clicked(|_| close());
    head.append(&x);
    card.append(&head);
    let stage = gtk::Box::new(gtk::Orientation::Vertical, 0);
    stage.add_css_class("stage");
    stage.set_vexpand(true);
    stage.set_hexpand(true);
    let shift = Moved::new(&stage);
    card.append(&shift);
    let zoom = Moved::new(&card);
    // In the middle of the window, as the card was before it grew.
    zoom.set_halign(gtk::Align::Center);
    zoom.set_valign(gtk::Align::Center);
    zoom.set_hexpand(true);
    zoom.set_vexpand(true);
    root.append(&zoom);
    let click = gtk::GestureClick::new();
    let c2 = card.clone();
    click.connect_released(move |g, _, x, y| {
        let Some(w) = g.widget() else { return };
        let inside = w.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|p| p == c2 || p.is_ancestor(&c2));
        if !inside {
            close();
        }
    });
    root.add_controller(click);
    root.set_opacity(0.0);
    let look = std::rc::Rc::new(Look { root: root.clone(), card: card.clone(), zoom, grown: std::rc::Rc::new(Cell::new((0, Tween::still(0.0)))), stage, shift, at: Cell::new(None), moves: std::rc::Rc::default(), calm: Cell::new(0), tools, title, sub, shown: RefCell::new(None), busy: RefCell::new(None) });
    LOOK.with(|l| *l.borrow_mut() = Some(look.clone()));
    match handed() {
        Some(h) => h.layer.add_overlay(&root),
        None => crate::overlay_add(&root),
    }
    match from {
        Some((rect, of)) => {
            look.zoom.grow_from(Some((rect, &of)));
            grow(&look, true, || {});
        }
        None => play(&root, &card, MARGIN, true, || {}),
    }
    update();
}

/// Whether text of the type `ct` is prose, which wraps, rather than code or data, which doesn't.
fn prose(ct: &str) -> bool {
    matches!(ct, "text/plain" | "text/markdown" | "text/x-markdown" | "text/x-log" | "text/rtf" | "text/x-readme")
}

/// Runs `f` once the card stopped moving, a frame after.
fn later(look: &Look, f: impl FnOnce() + 'static) {
    let wait = (look.calm.get() - glib::monotonic_time()).max(0) / 1000 + 30;
    glib::timeout_add_local_once(std::time::Duration::from_millis(wait as u64), f);
}

fn showing(stage: &gtk::Box, uri: &str) -> bool {
    LOOK.with(|l| l.borrow().as_ref().is_some_and(|look| look.stage == *stage && look.shown.borrow().as_deref() == Some(uri)))
}

pub fn update() {
    let Some(look) = LOOK.with(|l| l.borrow().clone()) else { return };
    let Some((info, now_at)) = current() else {
        close();
        return;
    };
    let Some(file) = target_of(&info) else { return };
    let uri = file.uri().to_string();
    if look.shown.borrow().as_deref() == Some(uri.as_str()) {
        return;
    }
    let before = look.shown.replace(Some(uri.clone()));
    // Moved to another file while open: its preview comes in from that side.
    if let (Some(_), Some(was), Some(at)) = (before, look.at.replace(now_at), now_at)
        && was != at
        && !kit::motion::reduced()
    {
        slide_in(&look, at > was);
    }
    cancel(&look);
    kit::ui::clear(&look.stage);
    kit::ui::clear(&look.tools);
    look.tools.set_visible(false);
    look.title.set_text(&info.display_name());
    let size = if is_dir(&info) { String::new() } else { format!(" · {}", size_text(info.size().max(0) as u64)) };
    look.sub.set_text(&format!("{}{size}", kind(&info)));
    let ct = info.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_default();
    let (w, h) = match handed() {
        Some(h) => h.room,
        None => crate::window().map(|w| (w.width(), w.height())).unwrap_or((1000, 700)),
    };
    let (maxw, maxh) = ((w as f64 * 0.78) as i32, (h as f64 * 0.70) as i32);
    if is_dir(&info) {
        let img = gtk::Image::new();
        crate::art::set(&img, &info, 196);
        look.stage.append(&img);
        let l = kit::ui::text("Counting…", "sub");
        l.set_halign(gtk::Align::Center);
        look.stage.append(&l);
        let stop = crate::ops::sizes(file, move |bytes, count| l.set_text(&format!("{count} items · {}", size_text(bytes))));
        *look.busy.borrow_mut() = Some(stop);
        return;
    }
    if ct.starts_with("image/") && file.is_native() {
        let pic = gtk::Picture::new();
        // As big as the picture shows, so no empty band runs beside or above it.
        let room = (maxw.min(900), maxh.min(640));
        let (fw, fh) = fitted(file.path().and_then(|p| quick_size(p, std::time::Duration::from_millis(60))), room);
        pic.set_size_request(fw, fh);
        pic.set_content_fit(gtk::ContentFit::Contain);
        pic.set_overflow(gtk::Overflow::Hidden);
        look.stage.append(&pic);
        let path = file.path();
        let (bw, bh) = (maxw * pic.scale_factor(), maxh * pic.scale_factor());
        glib::spawn_future_local(async move {
            let tex = gio::spawn_blocking(move || {
                let pb = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path?, bw.max(64), bh.max(64), true).ok()?;
                let pb = pb.apply_embedded_orientation().unwrap_or(pb);
                let format = if pb.has_alpha() { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                Some(gdk::MemoryTexture::new(pb.width(), pb.height(), format, &pb.read_pixel_bytes(), pb.rowstride() as usize).upcast::<gdk::Texture>())
            })
            .await
            .ok()
            .flatten();
            if let Some(t) = tex {
                // A photo turned by its camera's note: its shape is known only now.
                let (tw, th) = fitted(Some((t.width(), t.height())), room);
                if (tw, th) != (fw, fh) {
                    pic.set_size_request(tw, th);
                }
                pic.set_paintable(Some(&t));
            }
        });
        return;
    }
    if ct.starts_with("video/") {
        // The player starts once the card stopped moving: setting it up holds everything up a
        // moment, which would stutter its growing. Meanwhile, and until its first frame is
        // ready, the video's picture shows where it plays.
        let size = (maxw.min(960), maxh.min(560));
        let held = gtk::Overlay::new();
        held.set_size_request(size.0, size.1);
        let still = gtk::Picture::new();
        still.set_content_fit(gtk::ContentFit::Contain);
        held.set_child(Some(&still));
        let (pic, icon) = (still.clone(), info.icon());
        crate::thumbs::texture_for(&file, &info, move |t| match t {
            Some(t) => pic.set_paintable(Some(&t)),
            // No picture of it: its icon, as large as the shown file's.
            None => {
                let theme = gtk::IconTheme::for_display(&pic.display());
                let icon = icon.unwrap_or_else(|| gio::ThemedIcon::new("video-x-generic").upcast());
                pic.set_paintable(Some(&theme.lookup_by_gicon(&icon, 256, pic.scale_factor(), gtk::TextDirection::None, gtk::IconLookupFlags::empty())));
                pic.set_content_fit(gtk::ContentFit::ScaleDown);
            }
        });
        look.stage.append(&held);
        let (stage, uri) = (look.stage.clone(), uri.clone());
        later(&look, move || {
            if !showing(&stage, &uri) {
                return;
            }
            let v = gtk::Video::for_file(Some(&file));
            v.set_autoplay(true);
            v.set_size_request(size.0, size.1);
            v.set_opacity(0.0);
            held.add_overlay(&v);
            let shown = v.downgrade();
            let reveal = move || {
                if let Some(v) = shown.upgrade() {
                    v.set_opacity(1.0);
                    still.set_visible(false);
                }
            };
            match v.media_stream() {
                Some(m) if !m.is_prepared() => {
                    let once = Cell::new(Some(reveal));
                    m.connect_prepared_notify(move |m| {
                        if m.is_prepared() && let Some(f) = once.take() {
                            f();
                        }
                    });
                }
                _ => reveal(),
            }
        });
        return;
    }
    if let Some(path) = file.path().filter(|_| ct.starts_with("audio/")) {
        let stage = look.stage.clone();
        let opened_for = uri.clone();
        let calm = look.calm.get();
        glib::spawn_future_local(async move {
            let opened = gio::spawn_blocking(move || crate::audio::open(&path)).await.ok().and_then(Result::ok);
            if !showing(&stage, &opened_for) {
                return;
            }
            let Some((source, audio)) = opened else {
                stage.append(&kit::ui::text("Can't read this file", "sub"));
                return;
            };
            // As for a video: the player starts once the card stopped moving.
            let wait = (calm - glib::monotonic_time()).max(0) / 1000;
            glib::timeout_future(std::time::Duration::from_millis(wait as u64)).await;
            if !showing(&stage, &opened_for) {
                return;
            }
            let media = gtk::MediaFile::for_input_stream(&crate::audio::Tagless::new(source, audio));
            let v = gtk::Video::for_media_stream(Some(&media));
            v.set_autoplay(true);
            v.set_size_request(maxw.min(960), 120);
            stage.append(&v);
        });
        return;
    }
    let texty = ct.starts_with("text/") || ["application/json", "application/xml", "application/javascript", "application/x-shellscript", "application/toml", "application/x-yaml", "application/x-desktop", "application/sql", "application/x-php", "application/x-perl", "application/x-ruby", "application/x-python"].contains(&ct.as_str()) || ct.ends_with("+xml") || ct.ends_with("+json");
    let md = markdown::matches(&ct, &info.name());
    if texty || md {
        let view = gtk::TextView::new();
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.set_monospace(!md);
        view.add_css_class("look-text");
        // Room around the text, and a little between its lines.
        view.set_left_margin(16);
        view.set_right_margin(16);
        view.set_top_margin(14);
        view.set_bottom_margin(14);
        view.set_pixels_below_lines(2);
        view.set_pixels_inside_wrap(2);
        let tab = view.create_pango_layout(Some("    ")).pixel_size().0;
        let mut tabs = pango::TabArray::new(1, true);
        tabs.set_tab(0, pango::TabAlign::Left, tab.max(1));
        view.set_tabs(&tabs);
        // Prose wraps at the edge; code keeps its lines and scrolls across.
        let prose = md || prose(&ct);
        view.set_wrap_mode(if prose { gtk::WrapMode::WordChar } else { gtk::WrapMode::None });
        let sc = gtk::ScrolledWindow::new();
        sc.add_css_class("look-scroll");
        sc.set_overflow(gtk::Overflow::Hidden);
        sc.set_hscrollbar_policy(if prose && !md { gtk::PolicyType::Never } else { gtk::PolicyType::Automatic });
        sc.set_size_request(maxw.min(900), maxh.min(620));
        sc.set_child(Some(&view));
        look.stage.append(&sc);
        let (f, stage, tools, calm) = (file.clone(), look.stage.clone(), look.tools.clone(), look.calm.get());
        glib::spawn_future_local(async move {
            let loaded = gio::spawn_blocking(move || {
                use std::io::Read;
                let path = f.path()?;
                let mut buf = Vec::new();
                std::fs::File::open(path).ok()?.take(256 * 1024).read_to_end(&mut buf).ok()?;
                let source = String::from_utf8_lossy(&buf).replace('\0', "�");
                let preview = md.then(|| markdown::parse(&source)).flatten();
                Some((source, preview))
            }).await.ok().flatten();
            // In once the card stopped moving: laying a long text out holds everything up.
            let wait = (calm - glib::monotonic_time()).max(0) / 1000;
            glib::timeout_future(std::time::Duration::from_millis(wait as u64)).await;
            if !showing(&stage, &uri) || !view.is_ancestor(&stage) { return; }
            match loaded {
                Some((source, Some(doc))) => markdown::show(&view, &tools, doc, source),
                Some((source, None)) => {
                    view.set_monospace(true);
                    view.buffer().set_text(&source);
                }
                None => view.buffer().set_text("Can't read this file"),
            }
        });
        return;
    }
    let img = gtk::Image::from_gicon(&info.icon().unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic").upcast()));
    img.set_pixel_size(256);
    look.stage.append(&img);
    let im = img.clone();
    crate::thumbs::texture_for(&file, &info, move |t| {
        if let Some(t) = t {
            im.set_paintable(Some(&t));
        }
    });
    if let Some(app) = gio::AppInfo::default_for_type(&ct, false) {
        let l = kit::ui::text(&format!("Opens with {}", app.display_name()), "sub");
        l.set_halign(gtk::Align::Center);
        look.stage.append(&l);
    }
}

#[cfg(test)]
mod tests {
    use super::{fitted, quick_size};

    #[test]
    fn a_picture_s_size_comes_from_its_header_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("digit-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("p.png");
        gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, 30, 20).unwrap().savev(&png, "png", &[]).unwrap();
        assert_eq!(quick_size(png, std::time::Duration::from_secs(5)), Some((30, 20)));
        assert_eq!(quick_size(dir.join("missing.png"), std::time::Duration::from_secs(5)), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_shows_in_its_own_shape_and_never_blown_up() {
        assert_eq!(fitted(Some((1800, 900)), (900, 640)), (900, 450), "wide: as wide as the room");
        assert_eq!(fitted(Some((600, 1200)), (900, 640)), (320, 640), "tall: as tall as the room");
        assert_eq!(fitted(Some((400, 300)), (900, 640)), (400, 300), "small: its own size");
        assert_eq!(fitted(None, (900, 640)), (900, 640));
        assert_eq!(fitted(Some((16, 16)), (900, 640)), (160, 120), "a tiny one still gets a card to sit in");
    }
}
