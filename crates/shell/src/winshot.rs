//! Live pictures of single windows, through ext-image-copy-capture on a connection of their own off
//! the main thread. They stay in the graphics card's memory where the compositor and GTK can both
//! use it, and go through the computer's elsewhere. A window that can't be pictured is simply
//! never sent.

use crate::gbm::{self, Bo};
use gtk::{gdk, glib, prelude::*};
use std::collections::{HashMap, HashSet};
use std::os::unix::net::UnixDatagram;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum, event_created_child};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1 as params, zwp_linux_dmabuf_v1 as dmabuf};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{ext_foreign_toplevel_handle_v1 as handle, ext_foreign_toplevel_list_v1 as list};
use wayland_protocols::ext::image_capture_source::v1::client::{ext_foreign_toplevel_image_capture_source_manager_v1 as sources, ext_image_capture_source_v1 as source};
use wayland_protocols::ext::image_copy_capture::v1::client::{ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as copier, ext_image_copy_capture_session_v1 as session};

/// After this many failures in a row a window is left alone for a while: one that has just opened
/// or changes size can't be pictured at once.
const TRIES: usize = 5;
const REST: Duration = Duration::from_secs(1);
/// How long a window keeps its size before it's pictured at a new one.
const SETTLED: Duration = Duration::from_millis(60);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Full,
    /// A thumbnail with a maximum edge length.
    Mini(usize),
    /// A target width in physical pixels, keeping the original for zoom.
    Grid(usize),
    /// Check the original for changes, optionally feeding the strip as well.
    Probe(Option<usize>),
}

impl Kind {
    fn small(self) -> bool {
        self != Self::Full
    }
}

/// A window to picture, and again once `gap` has passed.
#[derive(Clone)]
pub struct Want {
    pub id: u64,
    pub app_id: String,
    pub title: String,
    /// See [`kit::wm::Win::stable`].
    pub stable: String,
    pub gap: Duration,
    /// The same while what's in it goes on changing, for a small one.
    pub busy: Duration,
    pub kind: Kind,
}

impl Want {
    fn key(&self) -> (u64, bool) {
        (self.id, self.kind.small())
    }
}

/// A picture in the computer's memory, four bytes a pixel without padding.
struct Pixels {
    w: i32,
    h: i32,
    format: gdk::MemoryFormat,
    data: glib::Bytes,
}

impl Pixels {
    fn texture(&self) -> gdk::Texture {
        gdk::MemoryTexture::new(self.w, self.h, self.format, &self.data, self.w as usize * 4).into()
    }
}

/// Keeps the compositor from copying into a buffer that's in use.
struct Lease(Arc<AtomicBool>);

impl Lease {
    fn new(busy: &Arc<AtomicBool>) -> Self {
        busy.store(true, Ordering::Release);
        Self(busy.clone())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

enum Full {
    Memory(Pixels),
    /// On the graphics card.
    Card { size: (u32, u32), fourcc: u32, bo: Bo, lease: Lease },
}

/// GTK takes a texture drawn at less than half its size for one that needs all its smaller sizes
/// made, which takes long each time it's another one: that's what the small ones are for.
pub struct Picture {
    pub id: u64,
    pub small: bool,
    /// How large it was taken, in pixels.
    pub size: (u32, u32),
    full: Full,
    zoom: Option<Pixels>,
}

impl Picture {
    pub fn original(&self) -> Option<gdk::Texture> {
        self.zoom.as_ref().map(Pixels::texture)
    }

    /// Whether showing it takes next to no time.
    pub fn quick(&self) -> bool {
        self.small || matches!(self.full, Full::Card { .. })
    }

    /// None where the card's memory can't be used after all: from then on it isn't.
    pub fn texture(self) -> Option<gdk::Texture> {
        let (size, fourcc, bo, lease) = match self.full {
            Full::Memory(p) => return Some(p.texture()),
            Full::Card { size, fourcc, bo, lease } => (size, fourcc, bo, lease),
        };
        let mut b = gdk::DmabufTextureBuilder::new().set_width(size.0).set_height(size.1).set_fourcc(fourcc).set_modifier(bo.modifier).set_n_planes(bo.planes.len() as u32).set_premultiplied(true);
        for (i, p) in bo.planes.iter().enumerate() {
            // SAFETY: the texture's release below keeps the descriptor open until it's done.
            b = unsafe { b.set_fd(i as u32, p.fd.as_raw_fd()) }.set_stride(i as u32, p.stride).set_offset(i as u32, p.offset);
        }
        // SAFETY: the planes are those of one buffer with this size and format, and live until the
        // release, as does the lease on it.
        let texture = unsafe { b.build_with_release_func(move || drop((bo, lease))) };
        if let Err(e) = &texture {
            eprintln!("digit: window pictures go through memory: {e}");
            NO_CARD.store(true, Ordering::Relaxed);
        }
        texture.ok()
    }
}

/// Set once pictures can't stay on the graphics card.
static NO_CARD: AtomicBool = AtomicBool::new(false);
const ARGB: u32 = u32::from_le_bytes(*b"AR24");
const XRGB: u32 = u32::from_le_bytes(*b"XR24");
/// While there is a small picture of a window too, which tells whether anything changed in it, the
/// full one is only taken again until this long after it did.
const LINGER: Duration = Duration::from_millis(700);
/// One is shown, one may still be drawn from, and one is copied into.
const BUFFERS: usize = 4;
/// DRM_FORMAT_MOD_INVALID: a layout only the driver knows.
const UNTOLD: u64 = 0x00ff_ffff_ffff_ffff;

/// The formats and layouts GTK can show from the card's memory.
fn shown() -> Vec<(u32, u64)> {
    if NO_CARD.load(Ordering::Relaxed) || kit::effects::software() {
        return Vec::new();
    }
    let Some(formats) = gdk::Display::default().map(|d| d.dmabuf_formats()) else { return Vec::new() };
    (0..formats.n_formats()).map(|i| formats.format(i)).filter(|f| matches!(f.0, ARGB | XRGB)).collect()
}

/// What the compositor's toplevel list says of one window.
struct Top {
    handle: handle::ExtForeignToplevelHandleV1,
    app_id: String,
    title: String,
    identifier: String,
}

struct Job {
    want: Want,
    /// Which of the toplevels it is.
    top: handle::ExtForeignToplevelHandleV1,
    session: session::ExtImageCopyCaptureSessionV1,
    size: (u32, u32),
    format: Option<wl_shm::Format>,
    /// What the compositor can copy into on the card.
    card: Vec<(u32, Vec<u64>)>,
    constrained: bool,
    buffers: Vec<Buffer>,
    /// Which of them it copies into.
    into: usize,
    frame: Option<frame::ExtImageCopyCaptureFrameV1>,
    ready: bool,
    failed: bool,
    stopped: bool,
    fails: usize,
    over: bool,
    due: Instant,
    /// It has been pictured, or is being.
    begun: bool,
    /// Last GPU capture request, or last change to a picture in memory.
    at: Option<Instant>,
    /// Last time the strip was updated directly from the full SHM image.
    strip_at: Option<Instant>,
    /// When it last had another size told.
    resized: Option<Instant>,
    /// What was sent last: a window that looks the same isn't sent again.
    last: Option<glib::Bytes>,
}

impl Job {
    fn leave_frame(&mut self) {
        if let Some(frame) = self.frame.take() {
            frame.destroy();
        }
    }

    /// A window that changed size has everything told again, up to the next `Done`.
    fn told_anew(&mut self) {
        if std::mem::take(&mut self.constrained) {
            self.card.clear();
            self.fails = 0;
        }
    }

    fn leave_buffers(&mut self) {
        self.last = None;
        self.strip_at = None;
        self.at = None;
        self.buffers.drain(..).for_each(|b| b.buffer.destroy());
    }

    fn end(mut self) {
        self.leave_frame();
        self.leave_buffers();
        self.session.destroy();
    }
}

#[derive(Default)]
struct St {
    shm: Option<wl_shm::WlShm>,
    list: Option<list::ExtForeignToplevelListV1>,
    sources: Option<sources::ExtForeignToplevelImageCaptureSourceManagerV1>,
    copier: Option<copier::ExtImageCopyCaptureManagerV1>,
    dmabuf: Option<dmabuf::ZwpLinuxDmabufV1>,
    /// The card the compositor draws with.
    device: Option<u64>,
    tops: Vec<Top>,
    jobs: Vec<Job>,
}

/// How many are at it, and when the last ended, in ms since [`began`].
static RUNNING: AtomicUsize = AtomicUsize::new(0);
static ENDED: AtomicUsize = AtomicUsize::new(0);

fn began() -> Instant {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BEGAN.get_or_init(Instant::now)
}

/// Whether windows are being pictured, or were until just now: Hyprland tells of it as of sharing
/// the screen, and of its end half a second late.
pub fn busy() -> bool {
    let ended = ENDED.load(Ordering::Relaxed);
    RUNNING.load(Ordering::Relaxed) > 0 || ended > 0 && began().elapsed().as_millis() as usize <= ended + 1500
}

/// Pictures the windows asked for until it's dropped.
pub struct Live {
    asks: std::sync::mpsc::Sender<Vec<Want>>,
    wake: Option<UnixDatagram>,
    pub pictures: async_channel::Receiver<Picture>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.pictures.close();
        self.wake();
    }
}

impl Live {
    pub fn new(wants: Vec<Want>) -> Self {
        let (asks, asked) = std::sync::mpsc::channel();
        // A swipe can change the visible windows while Wayland is quiet.
        let (wake, signal) = UnixDatagram::pair().ok().and_then(|(tx, rx)| {
            tx.set_nonblocking(true).ok()?;
            rx.set_nonblocking(true).ok()?;
            Some((tx, rx))
        }).unzip();
        // What isn't taken yet holds up the next: pictures never pile up.
        let (tx, pictures) = async_channel::bounded(4);
        let shown = shown();
        began();
        RUNNING.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            let mut wants = wants;
            if run(&mut wants, &asked, signal.as_ref(), &shown, &tx).is_none() {
                // A compositor that doesn't take a buffer ends the connection.
                let again = !shown.is_empty() && !tx.is_closed() && !NO_CARD.swap(true, Ordering::Relaxed);
                if !again || run(&mut wants, &asked, signal.as_ref(), &[], &tx).is_none() {
                    eprintln!("digit: window pictures aren't available");
                }
            }
            ENDED.store((began().elapsed().as_millis() as usize).max(1), Ordering::Relaxed);
            RUNNING.fetch_sub(1, Ordering::Relaxed);
        });
        Self { asks, pictures, wake }
    }

    fn wake(&self) {
        if let Some(wake) = &self.wake { let _ = wake.send(&[1]); }
    }

    /// Pictures these from now on.
    pub fn ask(&self, wants: Vec<Want>) {
        let _ = self.asks.send(wants);
        self.wake();
    }
}

/// Whether the compositor hands out pictures of windows. Asks once, then remembers.
pub fn able() -> bool {
    static ABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ABLE.get_or_init(|| {
        let ask = || {
            let conn = Connection::connect_to_env().ok()?;
            let mut queue = conn.new_event_queue::<St>();
            let _registry = conn.display().get_registry(&queue.handle(), ());
            let mut st = St::default();
            queue.roundtrip(&mut st).ok()?;
            Some(st.shm.is_some() && st.list.is_some() && st.sources.is_some() && st.copier.is_some())
        };
        ask().unwrap_or(false)
    })
}

/// Which toplevel (by index) is each window: the one the compositor calls the same, where it tells
/// (and only that, as its title may have changed since), or else the same app and title, the one naming the window's
/// address among several such, else in order. A title that changed meanwhile still matches by address.
fn pair(wants: &[Want], tops: &[(&str, &str, &str)]) -> Vec<Option<usize>> {
    let mut used = vec![false; tops.len()];
    let mut out = vec![None; wants.len()];
    for (w, want) in wants.iter().enumerate() {
        if let Some(i) = tops.iter().position(|t| !want.stable.is_empty() && t.2 == want.stable) {
            used[i] = true;
            out[w] = Some(i);
        }
    }
    // Hyprland's are all as long, niri's are plain numbers.
    let number = |s: &str| s.parse::<u64>().is_ok();
    let told = |want: &Want| !want.stable.is_empty() && tops.iter().all(|t| t.2.len() == want.stable.len() || number(t.2) && number(&want.stable));
    for pass in 0..3 {
        for (w, want) in wants.iter().enumerate() {
            if out[w].is_some() || told(want) {
                continue;
            }
            let address = format!("{:x}", want.id);
            let found = tops.iter().enumerate().position(|(i, &(app, title, ident))| {
                let same = app == want.app_id && title == want.title;
                !used[i] && match pass {
                    0 => same && ident.contains(&address),
                    1 => same,
                    _ => app == want.app_id && ident.contains(&address),
                }
            });
            if let Some(i) = found {
                used[i] = true;
                out[w] = Some(i);
            }
        }
    }
    out
}

/// `data` (4 bytes a pixel, no padding) averaged down so that neither side is over `limit`.
fn shrink(data: &[u8], w: usize, h: usize, limit: usize) -> Option<(Vec<u8>, usize, usize)> {
    let k = w.max(h).div_ceil(limit.max(1)).max(1);
    average(data, w, h, k)
}

/// Average complete pixel groups. The most common grid scales have a
/// constant divisor so the compiler can vectorize the four channels.
fn average(data: &[u8], w: usize, h: usize, k: usize) -> Option<(Vec<u8>, usize, usize)> {
    if k <= 1 {
        return None;
    }
    let (sw, sh) = ((w / k).max(1), (h / k).max(1));
    if w >= k && h >= k {
        let scaled = match k {
            2 => Some(boxes::<2>(data, w, sw, sh)),
            3 => Some(boxes::<3>(data, w, sw, sh)),
            4 => Some(boxes::<4>(data, w, sw, sh)),
            _ => None,
        };
        if let Some(pixels) = scaled {
            return Some((pixels, sw, sh));
        }
    }
    // Of many pixels that become one, some will do.
    let skip = (k / 3).max(1);
    let mut out = vec![0; sw * sh * 4];
    for y in 0..sh {
        for x in 0..sw {
            let mut sum = [0u32; 4];
            let mut n = 0;
            for yy in (y * k..(y * k + k).min(h)).step_by(skip) {
                for xx in (x * k..(x * k + k).min(w)).step_by(skip) {
                    for (c, v) in sum.iter_mut().zip(&data[(yy * w + xx) * 4..][..4]) {
                        *c += *v as u32;
                    }
                    n += 1;
                }
            }
            for (o, c) in out[(y * sw + x) * 4..][..4].iter_mut().zip(sum) {
                *o = (c / n) as u8;
            }
        }
    }
    Some((out, sw, sh))
}

fn boxes<const K: usize>(data: &[u8], w: usize, sw: usize, sh: usize) -> Vec<u8> {
    let mut out = vec![0; sw * sh * 4];
    for (rows, row) in data.chunks_exact(w * 4 * K).zip(out.chunks_exact_mut(sw * 4)) {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut sum = [0u16; 4];
            for y in 0..K {
                let start = (y * w + x * K) * 4;
                for p in rows[start..start + K * 4].as_chunks::<4>().0 {
                    for c in 0..4 {
                        sum[c] += u16::from(p[c]);
                    }
                }
            }
            for c in 0..4 {
                pixel[c] = (sum[c] / (K * K) as u16) as u8;
            }
        }
    }
    out
}

/// Whether a window where something last `changed` then, and that was last pictured in full `at`,
/// looks as it did.
fn still(changed: Instant, at: Option<Instant>, now: Instant) -> bool {
    at.is_some_and(|at| at > changed && now.duration_since(changed) > LINGER)
}

/// The GDK name of a wl_shm format this reads.
fn memory(f: wl_shm::Format) -> Option<gdk::MemoryFormat> {
    use gdk::MemoryFormat as M;
    match f {
        wl_shm::Format::Argb8888 => Some(M::B8g8r8a8Premultiplied),
        wl_shm::Format::Xrgb8888 => Some(M::B8g8r8x8),
        wl_shm::Format::Abgr8888 => Some(M::R8g8b8a8Premultiplied),
        wl_shm::Format::Xbgr8888 => Some(M::R8g8b8x8),
        _ => None,
    }
}

/// What the compositor copies a window into.
struct Buffer {
    buffer: wl_buffer::WlBuffer,
    size: (u32, u32),
    place: Place,
    busy: Arc<AtomicBool>,
}

enum Place {
    Memory { fd: std::fs::File, len: usize, format: wl_shm::Format },
    Card { fourcc: u32, bo: Bo },
}

impl Buffer {
    /// On the card, in a format that `shown` and the compositor's `card` share.
    fn on_card(device: &gbm::Device, dmabuf: &dmabuf::ZwpLinuxDmabufV1, qh: &QueueHandle<St>, size: (u32, u32), card: &[(u32, Vec<u64>)], shown: &[(u32, u64)]) -> Option<Self> {
        let (fourcc, modifiers) = common(card, shown)?;
        let bo = device.buffer(size, fourcc, &modifiers)?;
        let params = dmabuf.create_params(qh, ());
        for (i, p) in bo.planes.iter().enumerate() {
            params.add(p.fd.as_fd(), i as u32, p.offset, p.stride, (bo.modifier >> 32) as u32, bo.modifier as u32);
        }
        let buffer = params.create_immed(size.0 as i32, size.1 as i32, fourcc, params::Flags::empty(), qh, ());
        params.destroy();
        Some(Self { buffer, size, place: Place::Card { fourcc, bo }, busy: Arc::default() })
    }

    fn in_memory(shm: &wl_shm::WlShm, qh: &QueueHandle<St>, (w, h): (u32, u32), format: wl_shm::Format) -> Option<Self> {
        let len = (w as usize).checked_mul(h as usize)?.checked_mul(4).filter(|&l| l > 0 && l <= i32::MAX as usize)?;
        // SAFETY: memfd_create returns a new descriptor that nothing else owns.
        let fd = unsafe {
            let raw = libc::memfd_create(c"digit-windows".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                return None;
            }
            OwnedFd::from_raw_fd(raw)
        };
        // SAFETY: sizes the descriptor owned above.
        if unsafe { libc::ftruncate(fd.as_raw_fd(), len as libc::off_t) } != 0 {
            return None;
        }
        let pool = shm.create_pool(fd.as_fd(), len as i32, qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, format, qh, ());
        pool.destroy();
        Some(Self { buffer, size: (w, h), place: Place::Memory { fd: fd.into(), len, format }, busy: Arc::default() })
    }
}

/// Whether `modifier` is one of NVIDIA's layouts that are compressed. GTK's Vulkan renderer can't
/// read those as they are: each picture then goes through OpenGL and the computer's memory.
fn compressed(modifier: u64) -> bool {
    modifier >> 56 == 0x03 && modifier >> 23 & 0b111 != 0
}

/// The first format of `card` with layouts that are in `shown` too, one with transparency before
/// others, and without the compressed ones where there are others.
fn common(card: &[(u32, Vec<u64>)], shown: &[(u32, u64)]) -> Option<(u32, Vec<u64>)> {
    [ARGB, XRGB].into_iter().find_map(|f| {
        let mut both: Vec<u64> = card.iter().filter(|c| c.0 == f).flat_map(|c| &c.1).copied().filter(|m| *m != UNTOLD && shown.contains(&(f, *m))).collect();
        if both.iter().any(|m| !compressed(*m)) {
            both.retain(|m| !compressed(*m));
        }
        (!both.is_empty()).then_some((f, both))
    })
}


/// Handles the events there are, waiting for some `until` then; false once the connection fails.
fn pump(queue: &mut EventQueue<St>, st: &mut St, signal: Option<&UnixDatagram>, until: Instant) -> bool {
    match queue.dispatch_pending(st) {
        Ok(0) => {}
        r => return r.is_ok(),
    }
    if queue.flush().is_err() {
        return false;
    }
    let Some(guard) = queue.prepare_read() else { return true };
    let left = until.saturating_duration_since(Instant::now());
    let poll = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut fds = [poll(guard.connection_fd().as_raw_fd()), poll(signal.map_or(-1, AsRawFd::as_raw_fd))];
    // SAFETY: both entries live through poll. The guard and signal own the
    // descriptors, and poll ignores a negative fd when there is no signal.
    match unsafe { libc::poll(fds.as_mut_ptr(), 2, left.as_millis() as i32 + 1) } {
        0 => true,
        n if n < 0 => std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted,
        _ => {
            if fds[1].revents != 0 && let Some(signal) = signal {
                while signal.recv(&mut [0]).is_ok() {}
            }
            fds[0].revents == 0 || guard.read().is_ok() && queue.dispatch_pending(st).is_ok()
        }
    }
}

/// None when there was nothing to picture with, or the connection failed.
fn run(wants: &mut Vec<Want>, asked: &std::sync::mpsc::Receiver<Vec<Want>>, signal: Option<&UnixDatagram>, shown: &[(u32, u64)], tx: &async_channel::Sender<Picture>) -> Option<()> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue = conn.new_event_queue::<St>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut st = St::default();
    queue.roundtrip(&mut st).ok()?;
    // The toplevels, then what each says of itself.
    queue.roundtrip(&mut st).ok()?;
    let (shm, sources, copier) = (st.shm.clone()?, st.sources.clone()?, st.copier.clone()?);
    st.list.as_ref()?;
    let mut device: Option<Option<gbm::Device>> = None;
    let mut scratch = Vec::new();
    let mut present = HashSet::new();
    let mut cards = HashSet::new();
    let mut changes = HashMap::new();
    let probes = |list: &[Want]| list.iter().filter_map(|w| match w.kind {
        Kind::Probe(limit) => Some((w.id, (limit, w.gap))),
        _ => None,
    }).collect::<HashMap<_, _>>();
    let mut watch = probes(wants);
    while !tx.is_closed() {
        if let Some(next) = asked.try_iter().last() {
            *wants = next;
            watch = probes(wants);
            let by_key: HashMap<_, _> = wants.iter().enumerate().map(|(i, w)| (w.key(), i)).collect();
            for job in st.jobs.extract_if(.., |j| by_key.get(&j.want.key()).is_none_or(|&i| {
                let w = &wants[i];
                w.kind != j.want.kind || w.stable != j.want.stable || w.app_id != j.want.app_id
            })) {
                job.end();
            }
            st.jobs.sort_by_key(|j| by_key[&j.want.key()]);
            for job in &mut st.jobs {
                let want = &wants[by_key[&job.want.key()]];
                if job.begun && !job.over && want.gap != job.want.gap {
                    let next = Instant::now() + want.gap;
                    job.due = if want.gap > job.want.gap { next } else { job.due.min(next) };
                }
                job.want = want.clone();
            }
        }
        // A separate probe is useful only when GTK gets a GPU buffer. In
        // memory the full job already compares the exact pixels on each read.
        cards.clear();
        cards.extend(st.jobs.iter().filter(|j| j.want.kind == Kind::Full && j.buffers.iter().any(|b| matches!(b.place, Place::Card { .. }))).map(|j| j.want.id));
        st.jobs.extract_if(.., |j| matches!(j.want.kind, Kind::Probe(_)) && !cards.contains(&j.want.id)).for_each(Job::end);
        present.clear();
        present.extend(st.jobs.iter().map(|j| j.want.key()));
        for small in [false, true] {
            let new: Vec<Want> = wants.iter().filter(|w| {
                w.kind.small() == small && !present.contains(&w.key()) && (!matches!(w.kind, Kind::Probe(_)) || cards.contains(&w.id))
            }).cloned().collect();
            if new.is_empty() {
                continue;
            }
            let free: Vec<&Top> = st.tops.iter().filter(|t| !st.jobs.iter().any(|j| j.want.kind.small() == small && j.top == t.handle)).collect();
            let found = pair(&new, &free.iter().map(|t| (t.app_id.as_str(), t.title.as_str(), t.identifier.as_str())).collect::<Vec<_>>());
            let found: Vec<_> = new.into_iter().zip(found).filter_map(|(w, i)| Some((w, free[i?].handle.clone()))).collect();
            for (want, top) in found {
                let source = sources.create_source(&top, &qh, ());
                let session = copier.create_session(&source, copier::Options::empty(), &qh, want.key());
                source.destroy();
                let due = Instant::now();
                st.jobs.push(Job { want, top, session, size: (0, 0), format: None, card: Vec::new(), constrained: false, buffers: Vec::new(), into: 0, frame: None, ready: false, failed: false, stopped: false, fails: 0, over: false, due, begun: false, at: None, strip_at: None, resized: None, last: None });
            }
        }
        // Given up on for now: from the start once it has rested.
        let now = Instant::now();
        for job in &mut st.jobs {
            if std::mem::take(&mut job.stopped) {
                (job.over, job.due) = (true, now + REST);
            }
        }
        st.jobs.extract_if(.., |j| j.over && j.due <= now).for_each(Job::end);
        let mut next = now + Duration::from_millis(50);
        changes.clear();
        changes.extend(st.jobs.iter().filter(|j| matches!(j.want.kind, Kind::Probe(_)) && !j.over).filter_map(|j| Some((j.want.id, j.at?))));
        // Admit a 4K picture or several smaller ones per batch. Established
        // live streams keep their own cadence even during a large first load.
        const BATCH: u64 = 3840 * 2160;
        let mut pixels = 0;
        for job in &mut st.jobs {
            if job.over {
                continue;
            }
            if std::mem::take(&mut job.failed) {
                job.leave_frame();
                job.leave_buffers();
                // What's asked for meanwhile doesn't put it off.
                job.begun = false;
                job.fails += 1;
                // Maybe it only can't copy to the card.
                if job.fails + 1 == TRIES {
                    job.card.clear();
                }
                job.over = job.fails >= TRIES;
                job.due = Instant::now() + if job.over { REST } else { Duration::from_millis(50) };
            }
            if std::mem::take(&mut job.ready) {
                job.leave_frame();
                job.fails = 0;
                if let Some(picture) = job.picture(&mut scratch)
                    && tx.send_blocking(picture).is_err()
                {
                    break;
                }
            }
            let now = Instant::now();
            let probe = watch.get(&job.want.id).filter(|_| job.want.kind == Kind::Full && !cards.contains(&job.want.id));
            if let Some(&(Some(limit), gap)) = probe
                && let Some(changed) = job.at
                && job.strip_at.is_none_or(|at| at < changed)
            {
                let due = job.strip_at.map_or(now, |at| at + gap);
                if due > now {
                    next = next.min(due);
                } else if let Some(picture) = job.thumbnail(limit) {
                    job.strip_at = Some(now);
                    if tx.send_blocking(picture).is_err() { break; }
                }
            }
            if let Some(at) = job.resized {
                // Hyprland hands out a picture when it next draws the screen, and draws it for that
                // only for the first of a session: under something still that may take seconds.
                (job.over, job.due) = (at + SETTLED <= now, now);
                next = next.min(if job.over { now } else { at + SETTLED });
                continue;
            }
            if job.frame.is_none() && job.constrained && !job.over {
                // One of another size is pictured anew at once, however long it was to wait.
                let same = job.buffers.iter().all(|b| b.size == job.size);
                if same && job.due > now {
                    next = next.min(job.due);
                    continue;
                }
                if job.want.kind == Kind::Full && same && changes.get(&job.want.id).is_some_and(|&c| still(c, job.at, now)) {
                    continue;
                }
                if !job.begun && job.want.kind.small() {
                    let size = u64::from(job.size.0) * u64::from(job.size.1);
                    if pixels > 0 && pixels + size > BATCH {
                        next = next.min(now + Duration::from_millis(2));
                        continue;
                    }
                    pixels += size;
                }
                let on_card = !job.want.kind.small() && !job.card.is_empty() && !shown.is_empty() && !NO_CARD.load(Ordering::Relaxed);
                if job.buffers.iter().any(|b| b.size != job.size || matches!(b.place, Place::Card { .. }) && !on_card) {
                    job.leave_buffers();
                }
                if let Some(free) = job.buffers.iter().position(|b| !b.busy.load(Ordering::Acquire)) {
                    job.into = free;
                } else if job.buffers.len() < BUFFERS {
                    let card = if on_card { device.get_or_insert_with(|| st.device.and_then(gbm::Device::open)).as_ref().zip(st.dmabuf.as_ref()) } else { None };
                    let buffer = card.and_then(|(device, dmabuf)| Buffer::on_card(device, dmabuf, &qh, job.size, &job.card, shown));
                    let Some(buffer) = buffer.or_else(|| Buffer::in_memory(&shm, &qh, job.size, job.format?)) else {
                        (job.over, job.due) = (true, now + REST);
                        continue;
                    };
                    job.buffers.push(buffer);
                    job.into = job.buffers.len() - 1;
                } else {
                    // All are still shown.
                    next = next.min(now + Duration::from_millis(4));
                    continue;
                }
                let frame = job.session.create_frame(&qh, job.want.key());
                frame.attach_buffer(&job.buffers[job.into].buffer);
                // The one SHM buffer is read, never modified, between captures.
                // The compositor knows its own damage since the previous frame.
                let gpu = matches!(job.buffers[job.into].place, Place::Card { .. });
                if gpu || job.buffers.len() > 1 || job.last.is_none() {
                    frame.damage_buffer(0, 0, job.size.0 as i32, job.size.1 as i32);
                }
                frame.capture();
                job.frame = Some(frame);
                // What changed a moment ago likely goes on.
                let changing = job.at.is_some_and(|at| now.duration_since(at) < LINGER);
                job.due = now + if gpu || changing { job.want.busy } else { probe.map_or(job.want.gap, |p| p.1) };
                job.begun = true;
                if gpu {
                    job.at = Some(now);
                }
            }
        }
        if !pump(&mut queue, &mut st, signal, next) {
            return None;
        }
    }
    for job in st.jobs.drain(..) {
        job.end();
    }
    let _ = conn.flush();
    Some(())
}

impl Job {
    fn thumbnail(&self, limit: usize) -> Option<Picture> {
        let buffer = self.buffers.get(self.into)?;
        let Place::Memory { format, .. } = buffer.place else { return None };
        let data = self.last.as_ref()?;
        let (w, h) = buffer.size;
        let (data, w, h) = shrink(data, w as usize, h as usize, limit)
            .map_or_else(|| (data.clone(), w as i32, h as i32), |(d, w, h)| (glib::Bytes::from_owned(d), w as i32, h as i32));
        let pixels = Pixels { w, h, format: memory(format)?, data };
        Some(Picture { id: self.want.id, small: true, size: buffer.size, full: Full::Memory(pixels), zoom: None })
    }

    /// What was just copied, if it's anything new.
    fn picture(&mut self, scratch: &mut Vec<u8>) -> Option<Picture> {
        let buffer = self.buffers.get(self.into)?;
        let (fd, len, format) = match &buffer.place {
            Place::Card { fourcc, bo } => return Some(Picture { id: self.want.id, small: false, size: buffer.size, zoom: None, full: Full::Card { size: buffer.size, fourcc: *fourcc, bo: bo.clone(), lease: Lease::new(&buffer.busy) } }),
            Place::Memory { fd, len, format } => (fd, *len, memory(*format)?),
        };
        scratch.resize(len, 0);
        std::os::unix::fs::FileExt::read_exact_at(fd, scratch, 0).ok()?;
        let (pixels, zoom) = snapshot(self.want.kind, scratch, buffer.size, format, &mut self.last)?;
        let now = Instant::now();
        self.at = Some(now);
        self.due = self.due.min(now + self.want.busy);
        if self.want.kind == Kind::Probe(None) {
            return None;
        }
        Some(Picture { id: self.want.id, small: self.want.kind.small(), size: buffer.size, full: Full::Memory(pixels), zoom })
    }
}

/// Miniatures share one full-size scratch buffer. All other jobs compare the
/// original pixels, including changes too small to show in a thumbnail.
fn snapshot(kind: Kind, scratch: &mut Vec<u8>, size: (u32, u32), format: gdk::MemoryFormat, last: &mut Option<glib::Bytes>) -> Option<(Pixels, Option<Pixels>)> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let same = |data: &[u8]| last.as_ref().is_some_and(|l| l.as_ref() == data);
    if !matches!(kind, Kind::Mini(_)) && same(scratch) {
        return None;
    }
    let scaled = match kind {
        Kind::Mini(limit) | Kind::Probe(Some(limit)) => shrink(scratch, w, h, limit),
        Kind::Grid(width) => average(scratch, w, h, w / width.max(1)),
        Kind::Full | Kind::Probe(None) => None,
    };
    if matches!(kind, Kind::Mini(_)) && same(scaled.as_ref().map_or(scratch.as_slice(), |s| &s.0)) {
        return None;
    }
    let pixels = |data, w: usize, h: usize| Pixels { w: w as i32, h: h as i32, format, data };
    let mut zoom = None;
    let picture = match scaled {
        Some((data, sw, sh)) => {
            let small = pixels(glib::Bytes::from_owned(data), sw, sh);
            if matches!(kind, Kind::Mini(_)) {
                *last = Some(small.data.clone());
            } else {
                let original = glib::Bytes::from_owned(std::mem::take(scratch));
                if matches!(kind, Kind::Grid(_)) {
                    zoom = Some(pixels(original.clone(), w, h));
                }
                *last = Some(original);
            }
            small
        }
        None => {
            let original = glib::Bytes::from_owned(std::mem::take(scratch));
            *last = Some(original.clone());
            pixels(original, w, h)
        }
    };
    Some((picture, zoom))
}

impl Dispatch<wl_registry::WlRegistry, ()> for St {
    fn event(s: &mut Self, r: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = e {
            match interface.as_str() {
                "wl_shm" => s.shm = Some(r.bind(name, 1, qh, ())),
                "ext_foreign_toplevel_list_v1" => s.list = Some(r.bind(name, 1, qh, ())),
                "ext_foreign_toplevel_image_capture_source_manager_v1" => s.sources = Some(r.bind(name, 1, qh, ())),
                "zwp_linux_dmabuf_v1" if version >= 3 => s.dmabuf = Some(r.bind(name, 3, qh, ())),
                "ext_image_copy_capture_manager_v1" => s.copier = Some(r.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<list::ExtForeignToplevelListV1, ()> for St {
    fn event(s: &mut Self, _: &list::ExtForeignToplevelListV1, e: list::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let list::Event::Toplevel { toplevel } = e {
            s.tops.push(Top { handle: toplevel, app_id: String::new(), title: String::new(), identifier: String::new() });
        }
    }

    event_created_child!(St, list::ExtForeignToplevelListV1, [list::EVT_TOPLEVEL_OPCODE => (handle::ExtForeignToplevelHandleV1, ())]);
}

impl Dispatch<handle::ExtForeignToplevelHandleV1, ()> for St {
    fn event(s: &mut Self, h: &handle::ExtForeignToplevelHandleV1, e: handle::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let handle::Event::Closed = e {
            s.tops.retain(|t| &t.handle != h);
            s.jobs.extract_if(.., |j| &j.top == h).for_each(Job::end);
            h.destroy();
            return;
        }
        let Some(top) = s.tops.iter_mut().find(|t| &t.handle == h) else { return };
        match e {
            handle::Event::AppId { app_id } => top.app_id = app_id,
            handle::Event::Title { title } => top.title = title,
            handle::Event::Identifier { identifier } => top.identifier = identifier,
            _ => {}
        }
    }
}

impl Dispatch<session::ExtImageCopyCaptureSessionV1, (u64, bool)> for St {
    fn event(s: &mut Self, session: &session::ExtImageCopyCaptureSessionV1, e: session::Event, key: &(u64, bool), _: &Connection, _: &QueueHandle<Self>) {
        if let session::Event::DmabufDevice { device } = &e {
            s.device = device.as_slice().try_into().ok().map(u64::from_ne_bytes);
            return;
        }
        let Some(job) = s.jobs.iter_mut().find(|j| j.want.key() == *key && &j.session == session) else { return };
        match e {
            session::Event::DmabufFormat { format, modifiers } => {
                job.told_anew();
                job.card.push((format, modifiers.as_chunks().0.iter().map(|m| u64::from_ne_bytes(*m)).collect()));
            }
            session::Event::BufferSize { width, height } => {
                job.told_anew();
                if job.begun && job.size != (width, height) && !crate::compositor::niri_running() {
                    job.resized = Some(Instant::now());
                }
                job.size = (width, height);
            }
            session::Event::ShmFormat { format: WEnum::Value(f) } if memory(f).is_some() && job.format.is_none() => job.format = Some(f),
            session::Event::Done => job.constrained = true,
            session::Event::Stopped => job.stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<frame::ExtImageCopyCaptureFrameV1, (u64, bool)> for St {
    fn event(s: &mut Self, frame: &frame::ExtImageCopyCaptureFrameV1, e: frame::Event, key: &(u64, bool), _: &Connection, _: &QueueHandle<Self>) {
        let Some(job) = s.jobs.iter_mut().find(|j| j.want.key() == *key && j.frame.as_ref() == Some(frame)) else { return };
        match e {
            frame::Event::Ready => job.ready = true,
            frame::Event::Failed { .. } => job.failed = true,
            _ => {}
        }
    }
}

macro_rules! ignore {
    ($($t:ty),*) => {
        $(impl Dispatch<$t, ()> for St {
            fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        })*
    };
}
ignore!(dmabuf::ZwpLinuxDmabufV1, params::ZwpLinuxBufferParamsV1, wl_shm::WlShm, wl_shm_pool::WlShmPool, wl_buffer::WlBuffer, sources::ExtForeignToplevelImageCaptureSourceManagerV1, source::ExtImageCaptureSourceV1, copier::ExtImageCopyCaptureManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    fn want(id: u64, title: &str) -> Want {
        Want { id, app_id: "term".into(), title: title.into(), stable: String::new(), gap: Duration::ZERO, busy: Duration::ZERO, kind: Kind::Full }
    }

    #[test]
    fn windows_pair_by_title_then_address_then_order() {
        let tops = [("term", "sh", "x-bb"), ("term", "vim", "x-cc"), ("term", "sh", "x-aa"), ("web", "sh", "x-dd")];
        assert_eq!(pair(&[want(0xaa, "sh"), want(0xbb, "sh"), want(0xee, "vim")], &tops), [Some(2), Some(0), Some(1)]);
        assert_eq!(pair(&[want(1, "sh"), want(2, "sh"), want(3, "sh")], &tops), [Some(0), Some(2), None]);
        assert_eq!(pair(&[want(0xcc, "renamed")], &tops), [Some(1)]);
    }

    #[test]
    fn a_window_the_compositor_names_is_only_ever_that_one() {
        let tops = [("kitty", "~", "18000202"), ("kitty", "kitty", "18000009")];
        let named = |stable: &str| Want { stable: stable.into(), ..want(1, "kitty") };
        assert_eq!(pair(&[named("18000202"), named("18000009")], &tops), [Some(0), Some(1)]);
        // One that isn't in the list yet takes no other's place.
        assert_eq!(pair(&[named("18000300")], &tops), [None]);
        // niri's are numbers, not all as long.
        let tops = [("kitty", "kitty", "9"), ("kitty", "~", "10")];
        assert_eq!(pair(&[named("10"), named("9"), named("11")], &tops), [Some(1), Some(0), None]);
    }

    #[test]
    fn a_window_is_pictured_in_full_while_it_changes_and_once_after() {
        let t = Instant::now();
        let ms = |ms| t + Duration::from_millis(ms);
        assert!(!still(t, None, ms(5000)), "never yet");
        assert!(!still(t, Some(ms(300)), ms(330)), "it may go on changing");
        assert!(still(t, Some(ms(300)), ms(1000)));
        assert!(!still(ms(2000), Some(ms(300)), ms(5000)), "not since it changed");
    }

    #[test]
    fn a_format_on_the_card_is_one_both_sides_know() {
        let card = [(XRGB, vec![1, 2]), (ARGB, vec![3, 4, 5])];
        assert_eq!(common(&card, &[(XRGB, 2), (ARGB, 5), (ARGB, 4)]), Some((ARGB, vec![4, 5])));
        assert_eq!(common(&card, &[(XRGB, 2), (ARGB, 2)]), Some((XRGB, vec![2])));
        assert_eq!(common(&card, &[]), None);
        // NVIDIA's compressed layouts only when there's nothing else.
        let (plain, packed) = (0x0300_0000_0060_6014, 0x0300_0000_00e0_8014);
        let card = [(ARGB, vec![packed, plain])];
        assert_eq!(common(&card, &[(ARGB, packed), (ARGB, plain)]), Some((ARGB, vec![plain])));
        assert_eq!(common(&card, &[(ARGB, packed)]), Some((ARGB, vec![packed])));
        assert_eq!(common(&[], &[(ARGB, 1)]), None);
    }

    #[test]
    fn a_buffer_is_free_again_once_nothing_shows_it() {
        let busy = Arc::default();
        let lease = Lease::new(&busy);
        assert!(busy.load(Ordering::Acquire));
        drop(lease);
        assert!(!busy.load(Ordering::Acquire));
    }

    #[test]
    fn full_and_zoom_keep_the_exact_frame_while_miniatures_reuse_the_read_buffer() {
        let format = gdk::MemoryFormat::B8g8r8a8Premultiplied;
        let data: Vec<u8> = (0..96).collect();
        for kind in [Kind::Full, Kind::Grid(2), Kind::Grid(5), Kind::Mini(3), Kind::Probe(None), Kind::Probe(Some(3))] {
            let mut last = None;
            let mut buffer = data.clone();
            let (picture, zoom) = snapshot(kind, &mut buffer, (6, 4), format, &mut last).unwrap();
            match kind {
                Kind::Grid(2) => {
                    assert_eq!((picture.w, picture.h), (2, 1));
                    assert_eq!(zoom.unwrap().data.as_ref(), data);
                }
                Kind::Mini(_) => {
                    assert_eq!(buffer, data);
                    assert_eq!(last.as_ref().unwrap().len(), 3 * 2 * 4);
                }
                Kind::Probe(Some(_)) => assert_eq!((picture.w, picture.h), (3, 2)),
                _ => assert_eq!(picture.data.as_ref(), data),
            }
            assert!(snapshot(kind, &mut data.clone(), (6, 4), format, &mut last).is_none());
            let mut changed = data.clone();
            changed[0] += 1;
            // One bit hidden by averaging still changes the zoom and wakes a full capture.
            assert_eq!(snapshot(kind, &mut changed, (6, 4), format, &mut last).is_some(), !matches!(kind, Kind::Mini(_)));
        }
    }

    #[test]
    fn optimized_averages_match_each_channel_even_on_odd_sizes() {
        for k in [2, 3, 4] {
            let (w, h) = (31, 19);
            let data: Vec<u8> = (0..w * h * 4).map(|i| (i * 37) as u8).collect();
            let (scaled, sw, sh) = average(&data, w, h, k).unwrap();
            assert_eq!((sw, sh), (w / k, h / k));
            for (i, &value) in scaled.iter().enumerate() {
                let start = (i / 4 / sw * w + i / 4 % sw) * k * 4 + i % 4;
                let sum: usize = (0..k*k).map(|j| data[start + (j / k * w + j % k) * 4] as usize).sum();
                assert_eq!(value as usize, sum / (k * k));
            }
        }
    }

    #[test]
    fn large_pictures_are_averaged_down() {
        let data: Vec<u8> = [[0u8; 4], [100; 4], [200; 4], [100; 4]].concat();
        assert_eq!(shrink(&data, 2, 2, 1), Some((vec![100; 4], 1, 1)));
        assert_eq!(shrink(&data, 2, 2, 2), None);
    }
}
