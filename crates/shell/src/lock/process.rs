//! One lock owner per Wayland display. The owner only writes to its status
//! socket. There is deliberately no command (especially no unlock command).
use super::*;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Phase {
    #[default]
    Idle,
    Starting,
    Locked,
    Revealing,
    Failed,
}

impl Phase {
    fn byte(self) -> u8 {
        match self {
            Self::Idle => b'U',
            Self::Starting => b'S',
            Self::Locked => b'L',
            Self::Revealing => b'R',
            Self::Failed => b'F',
        }
    }

    fn read(byte: u8) -> Self {
        match byte {
            b'U' => Self::Idle,
            b'S' => Self::Starting,
            b'L' => Self::Locked,
            b'R' => Self::Revealing,
            _ => Self::Failed,
        }
    }

    fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Locked | Self::Revealing)
    }
}

thread_local! {
    static SERVER: RefCell<Option<Server>> = const { RefCell::new(None) };
    static PHASE: Cell<Phase> = const { Cell::new(Phase::Idle) };
    static LAST_RESTORE: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    static ATTACHED: Cell<bool> = const { Cell::new(false) };
    static MONITOR: RefCell<Option<gio::FileMonitor>> = const { RefCell::new(None) };
    static LOOP: RefCell<Option<glib::MainLoop>> = const { RefCell::new(None) };
    static TRANSITION: RefCell<Option<Rc<Cell<Option<i64>>>>> = const { RefCell::new(None) };
}

/// The Wayland display's inode, which tells one session from the next.
fn display() -> u64 {
    let display = std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
    std::fs::metadata(glib::user_runtime_dir().join(display)).map_or(0, |m| m.ino())
}

fn path() -> PathBuf {
    glib::user_runtime_dir().join(format!("digit-lock-{}.sock", display()))
}

/// Whether the shell starts for the first time on this display. Later starts, after a crash or
/// an update, never count.
pub(super) fn first_start() -> bool {
    first(&glib::user_runtime_dir().join(format!("digit-login-{}", display())))
}

fn first(mark: &Path) -> bool {
    OpenOptions::new().create_new(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(mark).is_ok()
}

struct Server {
    guard: File,
    socket: PathBuf,
    listener: UnixListener,
    clients: Vec<UnixStream>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
        // A concurrently forked child can hold a copy until exec.
        let _ = self.guard.unlock();
    }
}

impl Server {
    fn bind(socket: &Path) -> io::Result<Option<Self>> {
        // Keep this inode across runs. Only the guard owner may clear a stale socket.
        let guard = OpenOptions::new().create(true).truncate(false).write(true)
            .mode(0o600).custom_flags(libc::O_NOFOLLOW).open(socket.with_extension("guard"))?;
        match guard.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        let _ = std::fs::remove_file(socket);
        let listener = UnixListener::bind(socket)?;
        listener.set_nonblocking(true)?;
        Ok(Some(Self { guard, socket: socket.into(), listener, clients: Vec::new() }))
    }

    fn accept(&mut self, phase: Phase) {
        // Observers never send data. Reclaim disconnected slots across shell restarts.
        self.clients.retain_mut(|client| matches!(client.read(&mut [0]), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        for _ in 0..16 {
            let Ok((mut stream, _)) = self.listener.accept() else { break };
            if self.clients.len() < 16 && stream.set_nonblocking(true).is_ok()
                && stream.write_all(&[phase.byte()]).is_ok() {
                self.clients.push(stream);
            }
        }
    }

    fn publish(&mut self, phase: Phase) {
        self.clients.retain_mut(|client| client.write_all(&[phase.byte()]).is_ok());
    }
}

pub(super) fn publish(phase: Phase) {
    PHASE.set(phase);
    SERVER.with_borrow_mut(|slot| {
        if let Some(server) = slot {
            server.publish(phase);
        }
    });
}

pub(super) fn end(success: bool) {
    publish(if success { Phase::Idle } else { Phase::Failed });
    LOOP.with_borrow(|main| {
        if let Some(main) = main {
            main.quit();
        }
    });
}

pub(super) fn worker() -> bool {
    LOOP.with_borrow(Option::is_some)
}

pub fn run() -> Result<(), String> {
    // Keep shell restarts (pkill -x digit) and terminal group signals away from the owner.
    // SAFETY: setsid affects only this process and the kernel copies the static C string.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"digit-lock".as_ptr());
        libc::setsid();
    }
    // Never fall back to X11. Only Wayland can grant the session lock.
    gdk::set_allowed_backends("wayland");
    crate::gpu::prepare();
    crate::outlive_terminal();
    gtk::init().map_err(|e| format!("Session locking unavailable on this display ({e})"))?;
    if !supported() { return Err("Session locking unavailable".into()); }
    let Some(server) = Server::bind(&path()).map_err(|e| e.to_string())? else {
        // A racing request may still be pending. Don't claim that it succeeded.
        let mut stream = observer(&path()).ok_or("Lock owner is unavailable")?;
        stream.set_nonblocking(false).map_err(|e| e.to_string())?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
        let mut byte = [0];
        while stream.read_exact(&mut byte).is_ok() {
            match Phase::read(byte[0]) {
                Phase::Starting => continue,
                Phase::Locked => return Ok(()),
                _ => break,
            }
        }
        return Err("Existing lock was not confirmed".into());
    };
    let fd = server.listener.as_raw_fd();
    SERVER.with_borrow_mut(|slot| *slot = Some(server));
    let main = glib::MainLoop::new(None, false);
    LOOP.with_borrow_mut(|slot| *slot = Some(main.clone()));
    publish(Phase::Starting);
    let listener = glib_unix::unix_fd_add_local(fd, glib::IOCondition::IN, |_, _| {
        SERVER.with_borrow_mut(|slot| {
            if let Some(server) = slot { server.accept(PHASE.get()); }
        });
        glib::ControlFlow::Continue
    });
    kit::motion::refresh();
    let app = App::new(crate::config::load(), None);
    if let Some(display) = gdk::Display::default() {
        crate::icons::install(&display);
        kit::style::live_glyphs(&display, draw::glyphs_changed);
    }
    // Ask for the real lock before any wallpaper decoding or compositor IPC.
    if acquire(&app) && PHASE.get().active() {
        crate::idle::sleep_watch(Rc::downgrade(&app));
        glib::idle_add_local_once({
            let app = app.clone();
            move || prepare_scene(&app)
        });
        main.run();
    }
    listener.remove();
    SERVER.with_borrow_mut(Option::take);
    if PHASE.get() == Phase::Idle {
        glib::MainContext::default().block_on(async {
            let _ = glib::future_with_timeout(Duration::from_millis(750), locked_hint(false)).await;
        });
    }
    if PHASE.get() == Phase::Idle { Ok(()) } else { Err("Could not acquire the session lock".into()) }
}

pub(super) fn active() -> bool { PHASE.get().active() }
pub(super) fn revealing() -> bool { PHASE.get() == Phase::Revealing }
pub(super) fn pending() -> bool { PHASE.get() == Phase::Starting }
pub(super) fn confirmed() -> bool { PHASE.get() == Phase::Locked }

pub fn status() -> &'static str {
    match PHASE.get() {
        Phase::Idle => "unlocked",
        Phase::Starting => "starting",
        Phase::Locked => "locked",
        Phase::Revealing => "unlocking",
        Phase::Failed => "failed",
    }
}

fn update(app: &Rc<App>, phase: Phase) {
    let old = PHASE.replace(phase);
    if old == phase { return; }
    match phase {
        Phase::Starting => cancel_preview(),
        Phase::Locked => {
            cancel_preview();
            crate::desk::hide();
        }
        Phase::Revealing => {
            let go = Rc::new(Cell::new(None));
            for monitor in kit::screens::all() {
                if !busy(app, &monitor) {
                    settle(app, &monitor, go.clone(), is_main(app, &monitor));
                }
            }
            TRANSITION.with_borrow_mut(|slot| *slot = Some(go));
        }
        Phase::Idle | Phase::Failed => {
            if let Some(go) = TRANSITION.with_borrow_mut(Option::take) {
                go.set(Some(i64::MAX));
            }
            crate::desk::show();
            crate::sysmon::wake(app);
            if phase == Phase::Failed {
                eprintln!("digit: locker unavailable or disconnected; lock state unknown");
                app.request(crate::app::Peek::Note { text: "Screen lock failed".into() });
            }
        }
    }
}

// Never wait on a full listen queue on the GTK thread. Check the kernel's
// peer credentials before accepting a compositor confirmation from the socket.
fn observer(path: &Path) -> Option<UnixStream> {
    let socket = gio::Socket::new(gio::SocketFamily::Unix, gio::SocketType::Stream, gio::SocketProtocol::Default).ok()?;
    socket.set_blocking(false);
    gio::prelude::SocketExt::connect(&socket, &gio::UnixSocketAddress::new(path), gio::Cancellable::NONE).ok()?;
    let peer = socket.credentials().ok()?;
    peer.is_same_user(&gio::Credentials::new()).ok()?;
    let pid = peer.unix_pid().ok()?;
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let ours = std::env::current_exe().ok()?;
    fn original(p: &Path) -> &[u8] {
        let bytes = p.as_os_str().as_encoded_bytes();
        bytes.strip_suffix(b" (deleted)").unwrap_or(bytes)
    }
    if original(&exe) != original(&ours) { return None; }
    Some(UnixStream::from(socket.as_fd().try_clone_to_owned().ok()?))
}

fn attach(app: &Rc<App>) -> bool {
    if ATTACHED.get() { return true; }
    let Some(mut stream) = observer(&path()) else { return false };
    if stream.set_nonblocking(true).is_err() { return false; }
    ATTACHED.set(true);
    update(app, Phase::Starting);
    let app = app.clone();
    glib_unix::unix_fd_add_local(stream.as_raw_fd(), glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR, move |_, _| {
        let mut bytes = [0; 16];
        loop {
            match stream.read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => {
                    for &byte in &bytes[..n] {
                        update(&app, Phase::read(byte));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return glib::ControlFlow::Continue,
                Err(_) => break,
            }
        }
        ATTACHED.set(false);
        // Only the explicit unlocked event completes a lock. EOF can be a crash.
        let lost = matches!(PHASE.get(), Phase::Locked | Phase::Revealing);
        if active() { update(&app, Phase::Failed); }
        if lost && !attach(&app) && kit::wm::which() == kit::wm::Wm::Niri
            && LAST_RESTORE.get().is_none_or(|at| at.elapsed() >= Duration::from_secs(30)) {
            LAST_RESTORE.set(Some(std::time::Instant::now()));
            // niri accepts a new owner after the previous client died.
            request(&app);
        }
        glib::ControlFlow::Break
    });
    true
}

pub fn watch(app: &Rc<App>) {
    if let Ok(monitor) = gio::File::for_path(path()).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
        let weak = Rc::downgrade(app);
        monitor.connect_changed(move |_, _, _, _| {
            // Creation can be reported between bind and listen.
            let Some(app) = weak.upgrade() else { return };
            if !attach(&app) && path().exists() {
                glib::timeout_add_local_once(Duration::from_millis(50), move || { attach(&app); });
            }
        });
        MONITOR.with_borrow_mut(|slot| *slot = Some(monitor));
    }
    attach(app);
}

pub(super) fn request(app: &Rc<App>) -> bool {
    if active() { return !revealing(); }
    if worker() { return false; }
    if attach(app) { return true; }
    update(app, Phase::Starting);
    let argv: [&std::ffi::OsStr; 2] = ["/proc/self/exe".as_ref(), "lock".as_ref()];
    let Ok(child) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) else {
        update(app, Phase::Failed);
        return false;
    };
    let app = app.clone();
    glib::spawn_future_local(async move {
        let connect = Box::pin(async {
            for _ in 0..100 {
                if !pending() || attach(&app) { break; }
                glib::timeout_future(Duration::from_millis(50)).await;
            }
        });
        let wait = child.wait_future();
        let result = futures_util::future::select(connect, wait).await;
        if pending() && !attach(&app) { update(&app, Phase::Failed); }
        if let futures_util::future::Either::Left((_, wait)) = result { let _ = wait.await; }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locker_palette_refresh_never_enumerates_gtk_windows() {
        // No GTK display or main thread. Walking shell windows here would panic.
        let context = glib::MainContext::new();
        LOOP.with_borrow_mut(|slot| *slot = Some(glib::MainLoop::new(Some(&context), false)));
        assert!(worker());
        crate::paint::refresh_palette(0);
        LOOP.with_borrow_mut(Option::take);
    }

    #[test]
    fn one_owner_reconnects_without_accepting_commands() {
        let dir = std::env::temp_dir().join(format!("digit-lock-{}", glib::uuid_string_random()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("status.sock");
        drop(UnixListener::bind(&path).unwrap()); // stale socket from a crash
        let mut owner = Server::bind(&path).unwrap().unwrap();
        assert!(Server::bind(&path).unwrap().is_none());
        for _ in 0..20 {
            let mut client = observer(&path).unwrap();
            owner.accept(Phase::Starting);
            let mut byte = [0];
            client.read_exact(&mut byte).unwrap();
            assert_eq!(Phase::read(byte[0]), Phase::Starting);
            owner.publish(Phase::Locked);
            client.read_exact(&mut byte).unwrap();
            assert_eq!(Phase::read(byte[0]), Phase::Locked);
            client.write_all(b"U").unwrap();
        }
        let mut client = observer(&path).unwrap();
        owner.accept(Phase::Locked);
        assert_eq!(owner.clients.len(), 1);
        owner.publish(Phase::Revealing);
        owner.publish(Phase::Idle);
        let mut bytes = [0; 3];
        client.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"LRU");
        let inherited = owner.guard.try_clone().unwrap();
        drop(owner);
        assert!(!path.exists());
        assert!(Server::bind(&path).unwrap().is_some());
        drop(inherited);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_first_start_on_a_display_counts() {
        let dir = std::env::temp_dir().join(format!("digit-login-{}", glib::uuid_string_random()));
        std::fs::create_dir(&dir).unwrap();
        assert!(first(&dir.join("digit-login-7")));
        assert!(!first(&dir.join("digit-login-7")));
        // Another session has a display of its own.
        assert!(first(&dir.join("digit-login-8")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_compositor_confirmation_allows_sleep() {
        for phase in [Phase::Starting, Phase::Locked, Phase::Revealing, Phase::Failed, Phase::Idle] {
            publish(Phase::read(phase.byte()));
            assert_eq!(confirmed(), phase == Phase::Locked);
        }
        assert_eq!(Phase::read(b'?'), Phase::Failed);
    }
}
