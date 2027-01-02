use crate::app::App;
use crate::popmenu::{self, Row};
use gio_unix::DesktopAppInfo;
use gtk::{gdk, gio, glib, prelude::*};
use std::rc::Rc;

/// Which mark the menu bar shows at the top left (see `kit::logo`).
#[derive(Clone, PartialEq)]
enum Mark {
    Distro,
    Digit,
    /// The user's own picture: its file, when it was last changed, and whether it takes the
    /// bar's text color.
    Own(std::path::PathBuf, Option<std::time::SystemTime>, bool),
}

fn chosen() -> Mark {
    let t = crate::config::table();
    match kit::prefs::text(&t, kit::logo::KEY, "distro").as_str() {
        "digit" => Mark::Digit,
        "custom" => match kit::logo::file() {
            Some(path) => {
                let stamp = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                Mark::Own(path, stamp, kit::prefs::flag(&t, kit::logo::TINT, true))
            }
            None => Mark::Distro,
        },
        _ => Mark::Distro,
    }
}

thread_local! {
    static MARK: std::cell::RefCell<Mark> = std::cell::RefCell::new(chosen());
    /// The user's picture as last loaded, for its file and the screen scale.
    static OWN: std::cell::RefCell<Option<(Mark, i32, gtk::IconPaintable)>> = const { std::cell::RefCell::new(None) };
}

pub fn prefs_changed(app: &Rc<App>) {
    let mark = chosen();
    if MARK.with(|old| old.replace(mark.clone()) != mark) {
        app.redraw();
    }
}

/// Draws the Digit tile or the user's own picture; false leaves the distribution's logo.
pub fn logo(s: &gtk::Snapshot, app: &App, x: f64, y: f64, size: f64, scale: i32, ink: kit::palette::Rgb) -> bool {
    let mark = MARK.with(|m| m.borrow().clone());
    if let Mark::Own(path, _, tint) = &mark {
        let px = size.round() as i32;
        let picture = OWN.with(|own| {
            let mut own = own.borrow_mut();
            if !own.as_ref().is_some_and(|(m, k, _)| *m == mark && *k == scale) {
                let p = gtk::IconPaintable::for_file(&gio::File::for_path(path), px, scale);
                *own = Some((mark.clone(), scale, p));
            }
            own.as_ref().map(|(_, _, p)| p.clone())
        });
        let Some(picture) = picture else { return false };
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        let draw = || {
            s.save();
            s.translate(&at);
            picture.snapshot(s, size, size);
            s.restore();
        };
        if *tint {
            // Its shape in the bar's text color, like the other marks.
            s.push_mask(gtk::gsk::MaskMode::Alpha);
            draw();
            s.pop();
            s.append_color(&ink.rgba(), &gtk::graphene::Rect::new(x as f32, y as f32, size as f32, size as f32));
            s.pop();
        } else {
            draw();
        }
        return true;
    }
    if mark != Mark::Digit {
        return false;
    }
    let pal = app.palette_at(App::now());
    let tile = crate::draw::round(x, y, size, size, (size * 0.265 * app.round()).min(size / 2.0));
    crate::draw::fill(s, &tile, pal.accent);
    let cr = s.append_cairo(tile.bounds());
    let cell = size / 12.0;
    let (_, w, h) = kit::pixel::cells("d");
    cr.set_source_rgba(pal.on_accent.r, pal.on_accent.g, pal.on_accent.b, pal.on_accent.a);
    kit::pixel::trace(&cr, "d", cell, x + ((size - w as f64 * cell) / 2.0).round(), y + ((size - h as f64 * cell) / 2.0).round());
    let _ = cr.fill();
    true
}

fn spawn(argv: &[&str]) {
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let _ = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE);
}

fn blocking(f: impl FnOnce() + Send + 'static) {
    glib::spawn_future_local(async move {
        let _ = gio::spawn_blocking(f).await;
    });
}

pub fn system(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64) {
    // The keys each one is on now, as set in Settings > Keyboard.
    let keys = |id: &str| kit::keybinds::shown(id).unwrap_or_default();
    let (overview, output) = (app.clone(), monitor.as_ref().map(kit::screens::name));
    let rows = vec![
        Row::item("About This Computer", || spawn(&["digit-settings", "overview"])),
        Row::Sep,
        Row::item("System Settings…", || spawn(&["digit-settings"])).hint(&keys("settings")),
        Row::item("App Store…", || spawn(&["digit-store"])),
        Row::item("Files", || spawn(&["digit-files"])).hint(&keys("files")),
        Row::item("Overview", move || crate::spaces::show_on(&overview, output.clone())).hint(&keys("spaces")),
        Row::Sep,
        Row::item("Welcome Tour…", || spawn(&["digit-settings", "welcome"])),
        Row::Sep,
        Row::item("Lock Screen", || spawn(&["digitctl", "key", "lock"])).hint(&keys("lock")),
        Row::item("Log Out…", || spawn(&["digitctl", "key", "session"])).hint(&keys("session")),
    ];
    popmenu::show(app, monitor, x, y, &kit::distro::name(), rows);
}

pub fn focused(app: &Rc<App>) -> Option<(kit::wm::Win, String, Option<usize>)> {
    let win = kit::wm::focused_window().or_else(|| kit::wm::windows().into_iter().max_by_key(|w| w.stamp))?;
    let entry = app.apps.find(&win.app_id);
    let name = app.apps.display_name(&win.app_id);
    Some((win, name, entry))
}

/// Leaves a window out of screen sharing or shows it again; `said` flashes it in the notch.
fn set_private(app: &Rc<App>, id: u64, on: bool, said: bool) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let done = gio::spawn_blocking(move || kit::wm::set_private(id, on)).await.unwrap_or(false);
        if done {
            // Hyprland doesn't tell of a changed tag.
            let mut list = app.running.borrow().clone();
            list.iter_mut().filter(|r| r.id == id).for_each(|r| r.private = on);
            app.set_running(list);
        }
        if said || !done {
            let (icon, text) = match (done, on) {
                (true, true) => ("visibility_off", "Hidden from sharing"),
                (true, false) => ("visibility", "Shown when sharing"),
                (false, true) => ("error", "Couldn't hide the window"),
                (false, false) => ("error", "Couldn't show the window"),
            };
            app.request(crate::app::Peek::Osd { icon, text: text.into(), level: None });
        }
    });
}

/// The shortcut: the focused window leaves screen sharing, or comes back to it.
pub fn hide_share(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let win = gio::spawn_blocking(|| {
            let id = kit::wm::active_window_id()?;
            kit::wm::windows().into_iter().find(|w| w.id == id)
        });
        if let Ok(Some(win)) = win.await && kit::wm::can_hide() {
            set_private(&app, win.id, !win.private, true);
        }
    });
}

pub fn app_menu(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64) -> bool {
    let Some((win, name, entry)) = focused(app) else { return false };
    let app = app.clone();
    glib::spawn_future_local(async move {
        let gtk = crate::appmenu::gtk_actions(&win.app_id).await;
        app_rows(&app, monitor, x, y, win, name, entry, gtk);
    });
    true
}

#[allow(clippy::too_many_arguments)]
fn app_rows(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64, win: kit::wm::Win, name: String, entry: Option<usize>, gtk: Option<crate::appmenu::Gtk>) {
    let mut rows = Vec::new();
    let has = |a: &str| gtk.as_ref().is_some_and(|g| g.actions.iter().any(|x| x == a));
    let act = |a: &str| {
        let g = gtk.as_ref().map(|g| (g.name.clone(), g.path.clone()));
        let a = a.to_string();
        move || {
            if let Some((n, p)) = g.clone() {
                crate::appmenu::activate(n, p, a.clone());
            }
        }
    };
    let profile = crate::appmenu::profile(&win.app_id);
    let send = crate::appmenu::can_send();
    if has("about") {
        rows.push(Row::item(format!("About {name}"), act("about")));
        rows.push(Row::Sep);
    }
    let pref = ["preferences", "prefs", "settings"].into_iter().find(|a| has(a));
    if let Some(p) = pref {
        rows.push(Row::item("Settings…", act(p)).hint("Ctrl+,"));
    } else if let Some(keys) = profile.settings.filter(|_| send) {
        let id = win.id;
        rows.push(Row::item("Settings…", move || crate::appmenu::send(id, keys)).hint(&crate::appmenu::hint(keys)));
    }
    if has("shortcuts") {
        rows.push(Row::item("Keyboard Shortcuts", act("shortcuts")).hint("Ctrl+?"));
    }
    if has("help") {
        rows.push(Row::item("Help", act("help")).hint("F1"));
    }
    if !rows.is_empty() && !matches!(rows.last(), Some(Row::Sep)) {
        rows.push(Row::Sep);
    }
    if let Some(i) = entry {
        let a = app.clone();
        rows.push(Row::item("New Window", move || {
            let list = a.apps.list();
            if let Some(e) = list.get(i) {
                a.apps.launch(e);
            }
        }));
        let list = app.apps.list();
        if let Some(d) = list.get(i).and_then(|e| e.info.downcast_ref::<DesktopAppInfo>().cloned()) {
            let actions: Vec<String> = d.list_actions().iter().map(|s| s.to_string()).collect();
            if !actions.is_empty() {
                rows.push(Row::Sep);
                for action in actions.into_iter().take(8) {
                    let label = d.action_name(&action).to_string();
                    let d = d.clone();
                    rows.push(Row::item(label, move || {
                        if let Some(display) = gdk::Display::default() {
                            let context = display.app_launch_context();
                            crate::apps::prepare(context.upcast_ref());
                            d.launch_action(&action, Some(&context));
                        }
                    }));
                }
            }
        }
        rows.push(Row::Sep);
    }
    if kit::wm::can_hide() {
        let (a, id, on) = (app.clone(), win.id, !win.private);
        let label = if on { "Hide from Screen Sharing" } else { "Show in Screen Sharing" };
        rows.push(Row::item(label, move || set_private(&a, id, on, false)).hint(&kit::keybinds::shown("hide-share").unwrap_or_default()));
    }
    let id = win.app_id.clone();
    rows.push(Row::item(format!("Hide {name}"), move || {
        let id = id.clone();
        blocking(move || {
            kit::wm::minimize(&id);
        });
    }));
    let a = app.clone();
    let key = entry.and_then(|i| app.apps.list().get(i).map(|e| e.id.clone())).unwrap_or_else(|| win.app_id.clone());
    let app_id = win.app_id.clone();
    let graceful = has("quit").then(|| act("quit"));
    rows.push(
        Row::item(format!("Quit {name}"), move || {
            if let Some(q) = &graceful {
                q();
                return;
            }
            let ids: Vec<u64> = kit::wm::windows().into_iter().filter(|w| w.app_id == app_id).map(|w| w.id).collect();
            crate::quit::quit(&a, &key, ids);
        })
        .danger()
        .hint("Ctrl+Q"),
    );
    popmenu::show(app, monitor, x, y, "", rows);
}

pub fn section(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64, index: usize) {
    let Some((win, _, _)) = focused(app) else { return };
    let profile = crate::appmenu::profile(&win.app_id);
    let Some((_, items)) = profile.menus.get(index) else { return };
    let send = crate::appmenu::can_send();
    let id = win.id;
    let rows = items
        .iter()
        .map(|(label, keys)| {
            if label.is_empty() {
                Row::Sep
            } else {
                let keys: &'static str = keys;
                Row::item(*label, move || crate::appmenu::send(id, keys)).hint(&crate::appmenu::hint(keys)).off(!send)
            }
        })
        .collect();
    popmenu::show(app, monitor, x, y, "", rows);
}

/// The desktop's menus, after the one under its name.
pub const DESKTOP: [&str; 2] = ["File", "Go"];

/// The menu under "Desktop", which stands in the app's place while no window shows.
pub fn desktop_menu(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64) {
    let a = app.clone();
    let rows = vec![
        Row::item("Change Wallpaper", move || crate::picker::toggle(&a)).hint(&kit::keybinds::shown("wallpaper").unwrap_or_default()),
        Row::Sep,
        Row::item("Desktop Settings…", || spawn(&["digit-settings", "desktop"])),
        Row::item("Display Settings…", || spawn(&["digit-settings", "displays"])),
    ];
    popmenu::show(app, monitor, x, y, "", rows);
}

pub fn desktop_section(app: &Rc<App>, monitor: Option<gdk::Monitor>, output: &str, x: f64, y: f64, index: usize) {
    let rows = match DESKTOP.get(index) {
        Some(&"File") => crate::deskicons::file_rows(app, output),
        Some(_) => go_rows(),
        None => return,
    };
    popmenu::show(app, monitor, x, y, "", rows);
}

/// The user's folders, and Trash.
fn go_rows() -> Vec<Row> {
    use glib::UserDirectory as Dir;
    let home = glib::home_dir();
    let at = home.clone();
    let mut rows = vec![Row::item("Home", move || crate::deskicons::show_files(&at))];
    for (name, dir) in [("Desktop", Dir::Desktop), ("Documents", Dir::Documents), ("Downloads", Dir::Downloads), ("Pictures", Dir::Pictures), ("Music", Dir::Music), ("Videos", Dir::Videos)] {
        // A folder that's turned off is set to the home folder.
        if let Some(path) = glib::user_special_dir(dir).filter(|p| *p != home && p.is_dir()) {
            rows.push(Row::item(name, move || crate::deskicons::show_files(&path)));
        }
    }
    rows.push(Row::Sep);
    rows.push(Row::item("Trash", || spawn(&["digit-files", "trash:///"])));
    rows
}

pub fn window_menu(app: &Rc<App>, monitor: Option<gdk::Monitor>, x: f64, y: f64) {
    let Some((win, _, _)) = focused(app) else { return };
    let id = win.id;
    let act = |a: kit::wm::WinAct| move || blocking(move || {
        kit::wm::window_act(id, a);
    });
    let multi = gdk::Display::default().is_some_and(|d| d.monitors().n_items() > 1);
    let app_id = win.app_id.clone();
    let rows = vec![
        Row::item("Fullscreen", act(kit::wm::WinAct::Fullscreen)),
        Row::item("Maximize", act(kit::wm::WinAct::Maximize)),
        Row::item(if win.floating { "Tile" } else { "Float" }, act(kit::wm::WinAct::Float)),
        Row::item("Center", act(kit::wm::WinAct::Center)),
        Row::item("Move to Next Display", act(kit::wm::WinAct::NextOutput)).off(!multi),
        Row::Sep,
        Row::item("Minimize", move || {
            let id = app_id.clone();
            blocking(move || {
                kit::wm::minimize(&id);
            });
        }),
        Row::item("Close Window", move || blocking(move || {
            kit::wm::close(id);
        }))
        .danger(),
    ];
    popmenu::show(app, monitor, x, y, if win.title.is_empty() { "Window" } else { win.title.as_str() }, rows);
}
