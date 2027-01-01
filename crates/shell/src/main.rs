mod alone;
mod app;
mod appgrid;
mod appmenu;
mod apps;
mod art;
mod auth;
mod bars;
mod audio;
mod awake;
mod blur;
mod bluetooth;
mod brightness;
mod bus;
mod calendar;
mod chart;
mod child;
mod clip;
mod compositor;
mod config;
mod confignote;
mod control;
mod corners;
mod datepop;
mod batteries;
mod battchart;
mod batterylog;
mod batterywidget;
mod desk;
mod deskcards;
mod deskicons;
mod devices;
mod dock;
mod downloads;
mod draw;
mod emoji;
mod feel;
mod filemanager;
mod free;
mod gamebar;
mod glide;
mod glow;
mod gpu;
mod gsr;
mod hooks;
mod icons;
mod images;
mod idle;
mod intro;
mod ipc;
mod launcher;
mod lyrics;
mod lyricwall;
mod lyricwidget;
mod layouts;
mod lift;
mod lock;
mod media;
mod menus;
mod metrics;
mod modes;
mod morph;
mod network;
mod night;
mod notch;
mod notify;
mod nvml;
mod paint;
mod panel_corner;
mod phone;
mod picker;
mod polkit;
mod menubar;
mod popmenu;
mod power;
mod powermode;
mod privacy;
mod rgb;
mod prism;
mod providers;
mod quit;
mod screens;
mod screentime;
mod session;
mod shade;
mod share;
mod sni;
mod snow;
mod snapzone;
mod spaces;
mod spectrum;
mod stash;
mod strip;
mod switcher;
#[path = "../../kit/src/shell_exit.rs"]
mod shell_exit;
mod syschart;
mod sysmon;
mod theming;
mod tray;
mod wallpaper;
mod weather;

use app::App;
use gtk::{gdk, gio, glib, prelude::*};
use std::rc::Rc;

kit::layer_shell_first!();

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => println!("{}", kit::doctor::version()),
        Some("doctor") => match &args[1..] {
            [] => print!("{}", kit::doctor::collect().text()),
            [flag] if flag == "--json" => println!("{}", kit::doctor::collect().json()),
            [flag] if flag == "--help" => println!("usage: digit doctor [--json]"),
            _ => {
                eprintln!("usage: digit doctor [--json]");
                std::process::exit(2);
            }
        },
        Some("msg") => match ipc::send(&args[1..]) {
            Ok(reply) => println!("{reply}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        Some("lock") if args.len() == 1 => run_lock(),
        Some("release") => {
            hooks::run("stop", &[]);
        }
        Some("theme") => theme_cli(&args[1..]),
        Some("wallpaper") => wallpaper_cli(&args[1..]),
        Some("key") => key_cli(&args[1..]),
        Some("auth") => auth::helper(args.get(1).is_some_and(|a| a == auth::KEYRING)),
        Some("supervise") if args.len() == 1 => {
            // Compatibility with existing session files. Replace this GTK process.
            use std::os::unix::process::CommandExt;
            let ctl = std::env::current_exe().map(|p| p.with_file_name("digitctl")).unwrap_or_else(|_| "digitctl".into());
            let err = std::process::Command::new(ctl).arg("supervise").exec();
            eprintln!("digit supervise: {err}");
            std::process::exit(1);
        }
        Some("--supervised") if args.len() == 1 => run(true),
        None => run(false),
        Some(other) => {
            eprintln!("digit: unknown command {other}\nusage: digit [--version | doctor [--json] | lock | supervise | release | key ACTION | theme [--scheme NAME] [IMAGE] | wallpaper IMAGE | msg open|close|toggle|note <words>]");
            std::process::exit(2);
        }
    }
}

/// When digit was started from a terminal that later closes, stdout/stderr point at a dead
/// pty. Apps we launch inherit them, and Rust apps (LACT, …) panic on their first log line,
/// so once the terminal hangs up both go to ~/.cache/digit/shell.log instead.
fn outlive_terminal() {
    use std::io::IsTerminal;
    for (fd, tty) in [(1, std::io::stdout().is_terminal()), (2, std::io::stderr().is_terminal())] {
        if !tty {
            continue;
        }
        glib_unix::unix_fd_add_local(fd, glib::IOCondition::HUP | glib::IOCondition::ERR, move |fd, _| {
            let dir = glib::user_cache_dir().join("digit");
            let _ = std::fs::create_dir_all(&dir);
            let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("shell.log"));
            let file = file.or_else(|_| std::fs::OpenOptions::new().write(true).open("/dev/null"));
            if let Ok(file) = file {
                // SAFETY: both are open descriptors; dup2 only makes `fd` (stdout or stderr) point where `file` does.
                unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&file), fd) };
            }
            glib::ControlFlow::Break
        });
    }
}

/// Started from the compositor, digit's stderr is /dev/null and GTK's warnings are lost; then they
/// also go to ~/.cache/digit/shell.log, with when they came, so drawing faults leave a trace.
/// Through GLib's log writer rather than fd 2, so apps digit starts keep their quiet stderr.
/// The log starts over (keeping one old copy) whenever it passes a megabyte, as it's written too.
fn log_to_file() {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() {
        return;
    }
    let dir = glib::user_cache_dir().join("digit");
    let _ = std::fs::create_dir_all(&dir);
    let Some(mut log) = Log::open(dir.join("shell.log")) else { return };
    let stamp = || glib::DateTime::now_local().ok().and_then(|d| d.format("%F %T").ok()).map(|s| s.to_string()).unwrap_or_default();
    let env = |key| std::env::var(key).unwrap_or_default();
    log.write(&format!("\n{} digit {} started: GSK_RENDERER={} GDK_DISABLE={}\n", stamp(), env!("CARGO_PKG_VERSION"), env("GSK_RENDERER"), env("GDK_DISABLE")));
    let log = std::sync::Arc::new(std::sync::Mutex::new(log));
    let out = log.clone();
    glib::log_set_writer_func(move |level, fields| {
        if !matches!(level, glib::LogLevel::Debug | glib::LogLevel::Info) {
            let field = |key: &str| fields.iter().find(|f| f.key() == key).and_then(|f| f.value_str()).unwrap_or("");
            // GDK warns of this every few seconds on NVIDIA; it says nothing.
            let noise = field("MESSAGE").contains("gdk_frame_timings_throttling_hint");
            if !noise && let Ok(mut log) = out.lock() {
                log.write(&format!("{} {}-{:?}: {}\n", stamp(), field("GLIB_DOMAIN"), level, field("MESSAGE")));
            }
        }
        glib::log_writer_default(level, fields)
    });
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Ok(mut log) = log.lock() {
            log.write(&format!("{} panic: {info}\n", stamp()));
        }
        previous(info);
    }));
}

/// shell.log, with one old copy beside it once it passes `Log::MAX`.
struct Log {
    path: std::path::PathBuf,
    file: Option<std::fs::File>,
    size: u64,
}

impl Log {
    const MAX: u64 = 1 << 20;

    fn open(path: std::path::PathBuf) -> Option<Self> {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
        let size = file.metadata().map_or(0, |m| m.len());
        Some(Log { path, file: Some(file), size })
    }

    fn write(&mut self, line: &str) {
        use std::io::Write;
        if self.size > Self::MAX
            && let Some(file) = &self.file
        {
            if std::fs::rename(&self.path, self.path.with_extension("log.old")).is_ok() {
                self.file = None;
            } else {
                // No room for the old copy: start over in place, and only try again a megabyte on.
                let _ = file.set_len(0);
                self.size = 0;
            }
        }
        // Opened again after starting over, and tried again with each line while that fails.
        if self.file.is_none() {
            self.file = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).ok();
            self.size = self.file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
        }
        if let Some(file) = self.file.as_mut()
            && file.write_all(line.as_bytes()).is_ok()
        {
            self.size += line.len() as u64;
        }
    }
}

#[cfg(test)]
mod restart_tests {
    #[test]
    fn the_restart_waits_for_this_shell_and_quotes_its_path() {
        let script = super::restart_script(42, std::path::Path::new("/home/a b/it's/digit"));
        assert_eq!(script, "while kill -0 42 2>/dev/null; do sleep 0.05; done; exec '/home/a b/it'\\''s/digit'");
    }
}

#[cfg(test)]
mod log_tests {
    use super::Log;

    #[test]
    fn the_log_starts_over_once_it_passes_a_megabyte_keeping_one_old_copy() {
        let dir = std::env::temp_dir().join(format!("digit-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shell.log");
        std::fs::write(&path, vec![b'x'; Log::MAX as usize]).unwrap();
        let mut log = Log::open(path.clone()).unwrap();
        log.write("over\n");
        log.write("fresh\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh\n");
        assert_eq!(std::fs::metadata(dir.join("shell.log.old")).unwrap().len(), Log::MAX + 5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_log_comes_back_once_it_can_be_opened_again() {
        let dir = std::env::temp_dir().join(format!("digit-log-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("shell.log");
        let mut log = Log { path: path.clone(), file: None, size: 0 };
        log.write("lost\n");
        assert!(!path.exists());
        std::fs::create_dir_all(&dir).unwrap();
        log.write("back\n");
        log.write("again\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "back\nagain\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_log_that_cannot_keep_an_old_copy_starts_over_in_place() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("digit-log-stuck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shell.log");
        std::fs::write(&path, vec![b'x'; Log::MAX as usize + 1]).unwrap();
        let mut log = Log::open(path.clone()).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root renames in a read-only folder all the same.
        let stuck = std::fs::File::create(dir.join("probe")).is_err();
        log.write("fresh\n");
        log.write("more\n");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if stuck {
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh\nmore\n");
            assert!(!dir.join("shell.log.old").exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

fn run(supervised: bool) {
    if ipc::running() {
        eprintln!("digit is already running");
        std::process::exit(1);
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if !std::env::split_paths(&path).any(|p| p == dir) {
            let joined = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&path)));
            if let Ok(joined) = joined {
                // SAFETY: the first thing `run` does, before GTK or any thread that could read the environment.
                unsafe { std::env::set_var("PATH", joined) };
            }
        }
    }
    kit::app::tune_malloc();
    gpu::prepare();
    log_to_file();
    gtk::init().expect("digit: no display");
    let css = gtk::CssProvider::new();
    css.load_from_string("window.digit:drop(active), window.digit *:drop(active), window.digit *:drop(active):focus { box-shadow: none; outline: none; border-color: transparent; }");
    let display = gdk::Display::default().expect("digit: no display");
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    // A user stylesheet (gtk-4.0/gtk.css, loaded at USER priority) can set a background
    // on every window (.background) and paint over the shell's layer surfaces. Keep the
    // transparent window backgrounds one step above user styles so they always win.
    let backgrounds = gtk::CssProvider::new();
    backgrounds.load_from_string("window.digit, window.digit.background { background: transparent; } window.digit-wallpaper, window.digit-wallpaper.background { background: black; }");
    gtk::style_context_add_provider_for_display(&display, &backgrounds, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
    deskicons::style(&display);
    icons::install(&display);
    kit::style::live_glyphs(&display, draw::glyphs_changed);

    let cfg = config::load();
    kit::motion::refresh();
    let gtk_owns_blur = (gtk::major_version(), gtk::minor_version(), gtk::micro_version()) >= (4, 23, 3);
    let frost = if cfg.dock == config::Dock::Screen && !gtk_owns_blur { blur::Blur::new(&display) } else { None };
    let app = App::new(cfg, frost);
    *app.awake.borrow_mut() = awake::Awake::new(&display);
    if app.cfg.icon_theme.is_some() {
        icons::theme(app.cfg.icon_theme.as_deref());
    }
    if app.cfg.wallpaper {
        let initial = wallpaper::current().or_else(wallpaper::found)
            .or_else(|| app.cfg.wallpapers.values().find(|p| std::path::Path::new(p).is_file()).cloned())
            .or_else(wallpaper::bundled);
        if let Some(path) = initial {
            wallpaper::remember(&path);
            app.wallpapers.set(path);
        }
    }
    modes::apply(&app, None, &app.prefs.borrow().modes);
    modes::watch(&app);
    // Before anything of the desktop is drawn.
    let login = lock::at_login(&app);
    place(&app);
    let (scheme, image) = (app.cfg.scheme.clone(), app.wallpapers.theme_image());
    glib::spawn_future_local(async move {
        let _ = gio::spawn_blocking(move || theming::refresh(None, &scheme, image, false)).await;
    });
    load_palette(&app);
    watch_palette(&app);
    rgb::start();
    match login {
        // The lock screen's unlock animation opens the desktop instead.
        Some(true) => (),
        // The notch takes notes only once it's up.
        Some(false) => {
            let app = app.clone();
            glib::timeout_add_local_once(std::time::Duration::from_secs(4), move || app.request(app::Peek::Note { text: "Screen lock failed".into() }));
        }
        None => intro::play(&app),
    }
    let monitors = display.monitors();
    let weak = Rc::downgrade(&app);
    monitors.connect_items_changed(move |_, _, _, _| {
        if let Some(app) = weak.upgrade() {
            place(&app);
            let later = std::rc::Rc::downgrade(&app);
            glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                if let Some(app) = later.upgrade() {
                    night::apply(&app);
                    desk::apply(&app);
                    deskicons::apply(&app);
                    batterywidget::apply(&app);
                    deskcards::apply(&app);
                    lyricwidget::apply(&app);
                    glow::apply(&app);
                    snow::apply(&app);
                    shade::apply(&app);
                    corners::apply(&app);
                }
            });
        }
    });
    media::Players::start(&app);
    audio::start(&app);
    dock::apply(&app);
    privacy::start(&app);
    gsr::restore(&app);
    gamebar::restore(&app);
    power::start(&app);
    powermode::start(&app);
    bluetooth::start(&app);
    let refresh_devices = devices::start(&app);
    watch_config(&app, refresh_devices);
    batterylog::start(&app);
    phone::refresh(&app);
    // An update may bring new default shortcuts; regenerate digit's part of the Hyprland
    // config and have Hyprland read it again if anything changed.
    glib::spawn_future_local(async {
        if let Ok(Err(e)) = gtk::gio::spawn_blocking(kit::setup::sync_all).await {
            eprintln!("digit: {e}");
        }
    });
    lock::watch(&app);
    idle::start(&app);
    network::start(&app);
    brightness::watch_keyboard();
    glib::spawn_future_local(brightness::restore_keyboard(false));
    screentime::start(&app);
    sysmon::start(&app);
    night::start(&app);
    sni::start(&app);
    weather::start(&app);
    draw::set_raster(app.prefs.borrow().desktop_raster);
    desk::apply(&app);
    deskicons::apply(&app);
    batterywidget::apply(&app);
    deskcards::apply(&app);
    lyricwidget::apply(&app);
    glow::apply(&app);
    snow::apply(&app);
    shade::apply(&app);
    corners::apply(&app);
    if app.cfg.clipboard {
        clip::start(&app);
    }
    picker::slideshow(&app);
    if app.cfg.wallpaper { wallpaper::watch_layout(&app); }
    if !kit::theme::state_dir().join("onboarded").exists() {
        glib::timeout_add_local_once(std::time::Duration::from_millis(2500), || {
            let argv: [&std::ffi::OsStr; 2] = ["digit-settings".as_ref(), "welcome".as_ref()];
            let _ = gtk::gio::Subprocess::newv(&argv, gtk::gio::SubprocessFlags::STDOUT_SILENCE | gtk::gio::SubprocessFlags::STDERR_SILENCE);
        });
    }
    ipc::serve(&app);
    filemanager::start();
    if app.cfg.notifications {
        notify::start(&app);
    }
    if app.cfg.polkit {
        polkit::start(&app);
    }
    theming::changed(false);
    if app.cfg.wallpaper && !app.wallpapers.is_empty() {
        app.wallpapers.when_ready(|| hooks::spawn("start"));
    } else {
        hooks::spawn("start");
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        hooks::run("stop", &[]);
        previous(info);
    }));

    outlive_terminal();
    let main_loop = glib::MainLoop::new(None, false);
    MAIN_LOOP.with(|m| *m.borrow_mut() = Some(main_loop.clone()));
    for signal in [libc_signal::TERM, libc_signal::INT] {
        let main_loop = main_loop.clone();
        glib_unix::unix_signal_add_local(signal, move || {
            main_loop.quit();
            glib::ControlFlow::Break
        });
    }
    main_loop.run();
    sysmon::save(&app, true);
    batterylog::flush(&app);
    screentime::flush();
    kit::atomic::finish_behind(std::time::Duration::from_secs(2));
    let _ = std::fs::remove_file(ipc::socket());
    if let Some(n) = app.notify.borrow().as_ref() {
        n.release_name();
    }
    polkit::stop();
    kit::wm::release_pointer_focus();
    hooks::run("stop", &[]);
    for n in app.notches.borrow().iter() {
        n.destroy();
    }
    app.wallpapers.destroy();
    if RESTART.get() {
        if supervised { std::process::exit(shell_exit::RESTART); }
        start_again();
    }
}

thread_local! {
    static MAIN_LOOP: std::cell::RefCell<Option<glib::MainLoop>> = const { std::cell::RefCell::new(None) };
    static RESTART: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Ends the shell as it ends on SIGTERM, and starts it again once this one is gone.
pub fn restart() {
    RESTART.set(true);
    MAIN_LOOP.with(|m| m.borrow().as_ref().map(glib::MainLoop::quit));
}

/// What starts the shell again: waits for this process to exit, then runs the program it was
/// started from (installed anew, perhaps, which is what a restart is often for).
fn restart_script(pid: u32, program: &std::path::Path) -> String {
    let quoted = format!("'{}'", program.display().to_string().replace('\'', "'\\''"));
    format!("while kill -0 {pid} 2>/dev/null; do sleep 0.05; done; exec {quoted}")
}

fn start_again() {
    // A binary replaced while running reads as "digit (deleted)"; its folder is the same.
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let program = dir.map_or_else(|| std::path::PathBuf::from("digit"), |d| d.join("digit"));
    let script = restart_script(std::process::id(), &program);
    if !kit::wm::spawn_sh(&script) && let Err(e) = std::process::Command::new("sh").args(["-c", &script]).spawn() {
        eprintln!("digit: could not start again: {e}");
    }
}

mod libc_signal {
    pub const INT: i32 = 2;
    pub const TERM: i32 = 15;
}

/// Scale or mode changes keep the monitor but change its logical size; the notch, bar and
/// wallpaper are sized when built, so that monitor's surfaces are rebuilt.
fn watch_monitor(app: &Rc<App>, monitor: &gdk::Monitor) {
    if kit::tag::has(monitor, "digit-watched") {
        return;
    }
    kit::tag::set(monitor, "digit-watched", true);
    let pending = Rc::new(std::cell::Cell::new(0u32));
    for prop in ["geometry", "scale-factor", "scale"] {
        let (weak, pending) = (Rc::downgrade(app), pending.clone());
        monitor.connect_notify_local(Some(prop), move |m, _| {
            let generation = pending.get() + 1;
            pending.set(generation);
            let (weak, pending, output) = (weak.clone(), pending.clone(), m.connector().map(|c| c.to_string()).unwrap_or_default());
            glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                if pending.get() == generation {
                    if let Some(app) = weak.upgrade() {
                        reshape(&app, &output);
                    }
                }
            });
        });
    }
}

fn reshape(app: &Rc<App>, output: &str) {
    let stale: Vec<notch::Notch> = {
        let mut list = app.notches.borrow_mut();
        let (drop, keep): (Vec<_>, Vec<_>) = list.drain(..).partition(|n| n.output() == output);
        *list = keep;
        drop
    };
    for n in stale {
        n.destroy();
    }
    place(app);
    dock::apply(app);
    night::apply(app);
    desk::apply(app);
    deskicons::apply(app);
    batterywidget::apply(app);
    deskcards::apply(app);
    lyricwidget::apply(app);
    glow::apply(app);
    snow::apply(app);
    shade::apply(app);
    corners::apply(app);
}

fn place(app: &Rc<App>) {
    let monitors = kit::screens::all();
    for m in &monitors {
        watch_monitor(app, m);
    }
    if app.cfg.wallpaper {
        let had_monitors = !app.wallpapers.monitors().is_empty();
        let before = app.wallpapers.theme_image();
        app.wallpapers.place(&monitors);
        if had_monitors && before != app.wallpapers.theme_image() { retheme(app); }
        let picker = app.picker.borrow().clone();
        if let Some(picker) = picker { picker.refresh_layout(); }
    }
    if !app.notches.borrow().is_empty() {
        dock::apply(app);
    }
    let wanted: Vec<gdk::Monitor> = monitors
        .into_iter()
        .filter(|m| {
            let name = m.connector().map(|c| c.to_string()).unwrap_or_default();
            app.cfg.outputs.is_empty() || app.cfg.outputs.contains(&name)
        })
        .collect();
    let names: Vec<String> = wanted.iter().map(|m| m.connector().map(|c| c.to_string()).unwrap_or_default()).collect();
    let stale: Vec<notch::Notch> = {
        let mut list = app.notches.borrow_mut();
        let (keep, drop): (Vec<_>, Vec<_>) = list.drain(..).partition(|n| names.contains(&n.output()));
        *list = keep;
        drop
    };
    for n in stale {
        n.destroy();
    }
    for monitor in wanted {
        let name = monitor.connector().map(|c| c.to_string()).unwrap_or_default();
        if app.notches.borrow().iter().any(|n| n.output() == name) {
            continue;
        }
        let notch = notch::Notch::new(app, &monitor);
        app.notches.borrow_mut().push(notch);
    }
    awake::keep(app);
}

fn theme_preferences(prefs: &toml::Table) -> Vec<Option<toml::Value>> {
    ["theme_gtk", "theme_qt", "gtk_theme", "qt_theme", "qt_colors", "icon_theme", "cursor_theme", "cursor_size"].iter().map(|key| prefs.get(*key).cloned()).collect()
}

fn watch_config(app: &Rc<App>, refresh_devices: async_channel::Sender<()>) {
    let prefs = kit::prefs::read();
    let themes = Rc::new(std::cell::RefCell::new(theme_preferences(&prefs)));
    let disabled = Rc::new(std::cell::RefCell::new(prefs.get(kit::device_support::DISABLED).cloned()));
    let _ = std::fs::create_dir_all(config::dir());
    glib::timeout_add_seconds_local_once(3, confignote::check);
    let dir = gio::File::for_path(config::dir());
    let Ok(monitor) = dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { return };
    let weak = Rc::downgrade(app);
    let pending = Rc::new(std::cell::Cell::new(false));
    monitor.connect_changed(move |_, file, other, _| {
        let ours = |f: &gio::File| f.basename().is_some_and(|b| b.as_os_str() == "config.toml");
        if !ours(file) && !other.is_some_and(ours) {
            return;
        }
        if pending.replace(true) {
            return;
        }
        let weak = weak.clone();
        let pending = pending.clone();
        let themes = themes.clone();
        let disabled = disabled.clone();
        let refresh_devices = refresh_devices.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(90), move || {
            pending.set(false);
            if let Some(app) = weak.upgrade() {
                confignote::check();
                let prefs = kit::prefs::read();
                let support = prefs.get(kit::device_support::DISABLED);
                if disabled.borrow().as_ref() != support {
                    disabled.replace(support.cloned());
                    let _ = refresh_devices.try_send(());
                }
                let next = theme_preferences(&prefs);
                let before = themes.replace(next.clone());
                if before[..6] != next[..6] { theming::changed(before[5] != next[5]); }
                if before[6..] != next[6..] { theming::cursor_changed(); }
                app.apply_prefs(config::Prefs::from(&config::load()));
                picker::prefs_changed(&app);
            }
        });
    });
    app.kept.borrow_mut().push(monitor.upcast());
    calendar::watch(app);
}

fn run_lock() {
    if let Err(e) = lock::run() {
        eprintln!("digit lock: {e}");
        std::process::exit(1);
    }
}

fn key_cli(args: &[String]) {
    let action = args.first().cloned().unwrap_or_default();
    if ipc::running() && ipc::send(&["key".to_string(), action.clone()]).is_ok_and(|r| r == "ok") {
        return;
    }
    if action == "lock" { return run_lock(); }
    if audio::Ask::parse(&action).is_some_and(audio::once) {
        return;
    }
    // A media key the shell didn't take: playerctl's most recent player, as before.
    if let Some(cmd) = media::Command::from_key(&action) {
        if let Err(e) = std::process::Command::new("playerctl").arg(cmd.playerctl()).status() {
            eprintln!("digit: playerctl: {e}");
        }
        return;
    }
    hooks::run("key", &[&action]);
}

fn wallpaper_cli(args: &[String]) {
    let Some(path) = args.first().map(|p| std::fs::canonicalize(p).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone())) else {
        eprintln!("usage: digit wallpaper IMAGE");
        std::process::exit(2);
    };
    if ipc::running() {
        match ipc::send(&["wallpaper".to_string(), path]) {
            Ok(reply) => println!("{reply}"),
            Err(e) => eprintln!("{e}"),
        }
        return;
    }
    if !wallpaper::remember(&path) {
        eprintln!("digit: {path} is not a file");
        std::process::exit(1);
    }
    theme_cli(&[]);
}

fn theme_cli(args: &[String]) {
    let cfg = config::load();
    let mut scheme: Option<String> = None;
    let mut image = None;
    let mut words = args.iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "--scheme" => scheme = words.next().cloned(),
            other => image = Some(other.to_string()),
        }
    }
    if scheme.as_deref().is_some_and(|s| !kit::theme::SCHEMES.contains(&s)) {
        eprintln!("digit: schemes: {}", kit::theme::SCHEMES.join(", "));
        std::process::exit(2);
    }
    match theming::refresh(scheme.as_deref(), &cfg.scheme, image, true) {
        Some(t) => println!("{} {} {}", t.scheme, t.source, t.wallpaper),
        None => {
            eprintln!("digit: no wallpaper to read");
            std::process::exit(1);
        }
    }
}

fn load_palette(app: &Rc<App>) {
    let roles = kit::theme::load().and_then(|t| t.shell_roles()).or_else(kit::palette::gtk_roles);
    if let Some(roles) = roles {
        app.set_roles(roles);
    }
}

pub(crate) fn retheme(app: &Rc<App>) {
    let scheme = app.cfg.scheme.clone();
    let image = app.wallpapers.theme_image();
    app.retheming.set(true);
    let weak = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let fresh = gio::spawn_blocking(move || theming::refresh(None, &scheme, image, false)).await.ok().flatten();
        let Some(app) = weak.upgrade() else { return };
        if fresh.is_none() {
            app.retheming.set(false);
            return;
        }
        theming::changed(false);
        let wait = (app.wallpapers.remaining_ms() as f64 * 0.45) as u64;
        drop(app);
        glib::timeout_future(std::time::Duration::from_millis(wait)).await;
        if let Some(app) = weak.upgrade() {
            load_palette(&app);
            glib::timeout_future(std::time::Duration::from_millis(400)).await;
            app.retheming.set(false);
            App::trim();
        }
    });
}

fn watch(app: &Rc<App>, dir: std::path::PathBuf, name: Option<&'static str>, on: fn(&Rc<App>)) {
    let Ok(monitor) = gio::File::for_path(&dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { return };
    let weak = Rc::downgrade(app);
    monitor.connect_changed(move |_, file, other, _| {
        let hit = |f: Option<&gio::File>| f.and_then(|f| f.basename()).is_some_and(|b| name.is_none_or(|n| b.to_string_lossy() == n));
        if hit(Some(file)) || hit(other) {
            if let Some(app) = weak.upgrade() {
                on(&app);
            }
        }
    });
    app.kept.borrow_mut().push(monitor.upcast());
}

fn watch_palette(app: &Rc<App>) {
    let _ = std::fs::create_dir_all(kit::theme::state_dir());
    watch(app, kit::theme::state_dir(), Some("theme.json"), |app| {
        if !app.retheming.get() {
            load_palette(app);
            theming::restyle();
        }
    });
    watch(app, kit::palette::gtk_dir(), None, |app| {
        if kit::theme::load().is_none() {
            load_palette(app);
        }
    });
}
