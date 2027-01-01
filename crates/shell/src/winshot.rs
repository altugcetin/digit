//! Still pictures of single windows, through ext-image-copy-capture on a connection of their own
//! off the main thread. A window that can't be pictured is simply never sent.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum, event_created_child};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{ext_foreign_toplevel_handle_v1 as handle, ext_foreign_toplevel_list_v1 as list};
use wayland_protocols::ext::image_capture_source::v1::client::{ext_foreign_toplevel_image_capture_source_manager_v1 as sources, ext_image_capture_source_v1 as source};
use wayland_protocols::ext::image_copy_capture::v1::client::{ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as copier, ext_image_copy_capture_session_v1 as session};

const TIMEOUT: Duration = Duration::from_secs(1);

/// A window to picture.
pub struct Want {
    pub id: u64,
    pub app_id: String,
    pub title: String,
}

pub struct Picture {
    pub id: u64,
    pub w: i32,
    pub h: i32,
    pub format: gtk::gdk::MemoryFormat,
    pub data: Vec<u8>,
}

/// What the compositor's toplevel list says of one window.
#[derive(Default)]
struct Top {
    handle: Option<handle::ExtForeignToplevelHandleV1>,
    app_id: String,
    title: String,
    identifier: String,
}

#[derive(Default)]
struct Job {
    id: u64,
    size: (u32, u32),
    format: Option<wl_shm::Format>,
    constrained: bool,
    ready: bool,
    over: bool,
}

#[derive(Default)]
struct St {
    shm: Option<wl_shm::WlShm>,
    list: Option<list::ExtForeignToplevelListV1>,
    sources: Option<sources::ExtForeignToplevelImageCaptureSourceManagerV1>,
    copier: Option<copier::ExtImageCopyCaptureManagerV1>,
    tops: Vec<Top>,
    jobs: Vec<Job>,
}

/// Pictures of `wants` as they come, scaled down until neither side is over `largest`.
pub fn capture(wants: Vec<Want>, largest: usize) -> async_channel::Receiver<Picture> {
    let (tx, rx) = async_channel::unbounded();
    if !wants.is_empty() {
        std::thread::spawn(move || {
            if run(&wants, largest, &tx).is_none() {
                eprintln!("digit: window pictures aren't available");
            }
        });
    }
    rx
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

/// Which toplevel (by index) is each window: the same app and title, the one naming the window's
/// address among several such, else in order. A title that changed meanwhile still matches by address.
fn pair(wants: &[Want], tops: &[(&str, &str, &str)]) -> Vec<Option<usize>> {
    let mut used = vec![false; tops.len()];
    let mut out = vec![None; wants.len()];
    for pass in 0..3 {
        for (w, want) in wants.iter().enumerate() {
            if out[w].is_some() {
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
fn shrink(data: Vec<u8>, w: usize, h: usize, limit: usize) -> (Vec<u8>, usize, usize) {
    let k = w.max(h).div_ceil(limit).max(1);
    if k == 1 {
        return (data, w, h);
    }
    let (sw, sh) = ((w / k).max(1), (h / k).max(1));
    let mut out = vec![0; sw * sh * 4];
    for y in 0..sh {
        for x in 0..sw {
            let mut sum = [0u32; 4];
            let mut n = 0;
            for yy in y * k..(y * k + k).min(h) {
                for xx in x * k..(x * k + k).min(w) {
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
    (out, sw, sh)
}

/// The GDK name of a wl_shm format this reads.
fn memory(f: wl_shm::Format) -> Option<gtk::gdk::MemoryFormat> {
    use gtk::gdk::MemoryFormat as M;
    match f {
        wl_shm::Format::Argb8888 => Some(M::B8g8r8a8Premultiplied),
        wl_shm::Format::Xrgb8888 => Some(M::B8g8r8x8),
        wl_shm::Format::Abgr8888 => Some(M::R8g8b8a8Premultiplied),
        wl_shm::Format::Xbgr8888 => Some(M::R8g8b8x8),
        _ => None,
    }
}

/// A shared-memory buffer the compositor copies a window into.
struct Shm {
    fd: OwnedFd,
    len: usize,
    buffer: wl_buffer::WlBuffer,
}

impl Shm {
    fn new(shm: &wl_shm::WlShm, qh: &QueueHandle<St>, (w, h): (u32, u32), format: wl_shm::Format) -> Option<Shm> {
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
        Some(Shm { fd, len, buffer })
    }

    fn read(&self) -> Option<Vec<u8>> {
        use std::io::Read;
        let mut data = Vec::with_capacity(self.len);
        std::fs::File::from(self.fd.try_clone().ok()?).take(self.len as u64).read_to_end(&mut data).ok()?;
        (data.len() == self.len).then_some(data)
    }
}

/// Handles events until there are some or `until` passes; false then, and when the connection fails.
fn pump(queue: &mut EventQueue<St>, st: &mut St, until: Instant) -> bool {
    match queue.dispatch_pending(st) {
        Ok(0) => {}
        r => return r.is_ok(),
    }
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() || queue.flush().is_err() {
        return false;
    }
    let Some(guard) = queue.prepare_read() else { return true };
    let mut fd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd, for a descriptor the guard keeps open.
    if unsafe { libc::poll(&mut fd, 1, left.as_millis().max(1) as i32) } <= 0 {
        return false;
    }
    guard.read().is_ok() && queue.dispatch_pending(st).is_ok()
}

fn run(wants: &[Want], largest: usize, tx: &async_channel::Sender<Picture>) -> Option<()> {
    let until = Instant::now() + TIMEOUT;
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
    let tops: Vec<(&str, &str, &str)> = st.tops.iter().map(|t| (t.app_id.as_str(), t.title.as_str(), t.identifier.as_str())).collect();
    let found = pair(wants, &tops);
    let mut sessions = Vec::new();
    for (want, at) in wants.iter().zip(found) {
        let Some(handle) = at.and_then(|i| st.tops[i].handle.clone()) else { continue };
        let i = st.jobs.len();
        st.jobs.push(Job { id: want.id, ..Default::default() });
        let source = sources.create_source(&handle, &qh, ());
        sessions.push(copier.create_session(&source, copier::Options::empty(), &qh, i));
        source.destroy();
    }
    let mut frames: Vec<Option<(frame::ExtImageCopyCaptureFrameV1, Shm)>> = sessions.iter().map(|_| None).collect();
    while st.jobs.iter().any(|j| !j.over) {
        for (i, job) in st.jobs.iter_mut().enumerate() {
            if job.over {
                continue;
            }
            if job.constrained && frames[i].is_none() {
                let Some(buffer) = job.format.and_then(|f| Shm::new(&shm, &qh, job.size, f)) else {
                    job.over = true;
                    continue;
                };
                let frame = sessions[i].create_frame(&qh, i);
                frame.attach_buffer(&buffer.buffer);
                frame.damage_buffer(0, 0, job.size.0 as i32, job.size.1 as i32);
                frame.capture();
                frames[i] = Some((frame, buffer));
            }
            if job.ready {
                job.over = true;
                let (w, h) = (job.size.0 as usize, job.size.1 as usize);
                let data = frames[i].as_ref().and_then(|(_, b)| b.read());
                if let (Some(data), Some(format)) = (data, job.format.and_then(memory)) {
                    let (data, w, h) = shrink(data, w, h, largest);
                    let _ = tx.send_blocking(Picture { id: job.id, w: w as i32, h: h as i32, format, data });
                }
            }
        }
        if st.jobs.iter().all(|j| j.over) || !pump(&mut queue, &mut st, until) {
            break;
        }
    }
    for (frame, buffer) in frames.into_iter().flatten() {
        frame.destroy();
        buffer.buffer.destroy();
    }
    for session in sessions {
        session.destroy();
    }
    let _ = conn.flush();
    Some(())
}

impl Dispatch<wl_registry::WlRegistry, ()> for St {
    fn event(s: &mut Self, r: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, .. } = e {
            match interface.as_str() {
                "wl_shm" => s.shm = Some(r.bind(name, 1, qh, ())),
                "ext_foreign_toplevel_list_v1" => s.list = Some(r.bind(name, 1, qh, ())),
                "ext_foreign_toplevel_image_capture_source_manager_v1" => s.sources = Some(r.bind(name, 1, qh, ())),
                "ext_image_copy_capture_manager_v1" => s.copier = Some(r.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<list::ExtForeignToplevelListV1, ()> for St {
    fn event(s: &mut Self, _: &list::ExtForeignToplevelListV1, e: list::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let list::Event::Toplevel { toplevel } = e {
            s.tops.push(Top { handle: Some(toplevel), ..Default::default() });
        }
    }

    event_created_child!(St, list::ExtForeignToplevelListV1, [list::EVT_TOPLEVEL_OPCODE => (handle::ExtForeignToplevelHandleV1, ())]);
}

impl Dispatch<handle::ExtForeignToplevelHandleV1, ()> for St {
    fn event(s: &mut Self, h: &handle::ExtForeignToplevelHandleV1, e: handle::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(top) = s.tops.iter_mut().find(|t| t.handle.as_ref() == Some(h)) else { return };
        match e {
            handle::Event::AppId { app_id } => top.app_id = app_id,
            handle::Event::Title { title } => top.title = title,
            handle::Event::Identifier { identifier } => top.identifier = identifier,
            _ => {}
        }
    }
}

impl Dispatch<session::ExtImageCopyCaptureSessionV1, usize> for St {
    fn event(s: &mut Self, _: &session::ExtImageCopyCaptureSessionV1, e: session::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(job) = s.jobs.get_mut(*i) else { return };
        match e {
            session::Event::BufferSize { width, height } => job.size = (width, height),
            session::Event::ShmFormat { format: WEnum::Value(f) } if memory(f).is_some() && job.format.is_none() => job.format = Some(f),
            session::Event::Done => job.constrained = true,
            session::Event::Stopped => job.over = true,
            _ => {}
        }
    }
}

impl Dispatch<frame::ExtImageCopyCaptureFrameV1, usize> for St {
    fn event(s: &mut Self, _: &frame::ExtImageCopyCaptureFrameV1, e: frame::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(job) = s.jobs.get_mut(*i) else { return };
        match e {
            frame::Event::Ready => job.ready = true,
            frame::Event::Failed { .. } => job.over = true,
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
ignore!(wl_shm::WlShm, wl_shm_pool::WlShmPool, wl_buffer::WlBuffer, sources::ExtForeignToplevelImageCaptureSourceManagerV1, source::ExtImageCaptureSourceV1, copier::ExtImageCopyCaptureManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    fn want(id: u64, title: &str) -> Want {
        Want { id, app_id: "term".into(), title: title.into() }
    }

    #[test]
    fn windows_pair_by_title_then_address_then_order() {
        let tops = [("term", "sh", "x-bb"), ("term", "vim", "x-cc"), ("term", "sh", "x-aa"), ("web", "sh", "x-dd")];
        assert_eq!(pair(&[want(0xaa, "sh"), want(0xbb, "sh"), want(0xee, "vim")], &tops), [Some(2), Some(0), Some(1)]);
        assert_eq!(pair(&[want(1, "sh"), want(2, "sh"), want(3, "sh")], &tops), [Some(0), Some(2), None]);
        assert_eq!(pair(&[want(0xcc, "renamed")], &tops), [Some(1)]);
    }

    #[test]
    fn large_pictures_are_averaged_down() {
        let data: Vec<u8> = [[0u8; 4], [100; 4], [200; 4], [100; 4]].concat();
        assert_eq!(shrink(data.clone(), 2, 2, 1), (vec![100; 4], 1, 1));
        assert_eq!(shrink(data.clone(), 2, 2, 2), (data, 2, 2));
    }
}
