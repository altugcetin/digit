mod accessories;
mod apps;
mod battery;
mod bluetooth;
mod calendars;
mod cheatsheet;
mod compositor;
mod defaults;
mod desktop;
mod displays;
mod drivers;
mod flatpak;
mod fw;
mod guard;
mod keyboard;
mod layouts;
mod modes;
mod niri;
mod overview;
mod pk;
mod prefs;
mod rgb;
mod rules;
mod screentime;
mod sorter;
mod search;
mod style;
mod system;
mod tiles;
mod ui;
mod updates;
mod wallpaper;
mod welcome;
mod wifi;
mod network;
#[cfg(test)]
mod tests;

use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;

/// Sidebar pages: id, name, icon and the group they're listed under.
pub(crate) const PAGES: [(&str, &str, &str, &str); 24] = [
    ("network", "Network", "language", "Connections"),
    ("bluetooth", "Bluetooth", "bluetooth", "Connections"),
    ("appearance", "Appearance", "palette", "Personalize"),
    ("dock", "Dock", "dock_to_bottom", "Personalize"),
    ("notch", "Notch and menu bar", "toolbar", "Personalize"),
    ("desktop", "Desktop", "wallpaper", "Personalize"),
    ("modes", "Modes", "tune", "Personalize"),
    ("calendars", "Calendars", "calendar_month", "Personalize"),
    ("spotlight", "Spotlight", "search", "Personalize"),
    ("compositor", "Windows", "select_window", "Workspace"),
    ("rules", "Window rules", "rule", "Workspace"),
    ("keyboard", "Keyboard", "keyboard", "Workspace"),
    ("mouse", "Mouse and touchpad", "mouse", "Workspace"),
    ("displays", "Displays", "monitor", "Workspace"),
    ("power", "Lock and power", "power_settings_new", "System"),
    ("accessories", "Accessories", "devices_other", "System"),
    ("screenshots", "Screenshots", "screenshot_region", "System"),
    ("recording", "Recording", "radio_button_checked", "System"),
    ("screentime", "Screen Time", "hourglass_top", "System"),
    ("files", "Files", "folder", "System"),
    ("apps", "Apps", "apps", "System"),
    ("updates", "Updates", "system_update_alt", "System"),
    ("drivers", "Drivers", "memory", "System"),
    ("overview", "About", "info", "System"),
];

pub(crate) fn page_name(id: &str) -> &'static str {
    PAGES.iter().find(|p| p.0 == id).map_or("", |p| p.1)
}

pub(crate) fn page_icon(id: &str) -> &'static str {
    PAGES.iter().find(|p| p.0 == id).map_or("settings", |p| p.2)
}

struct Shell {
    window: gtk::ApplicationWindow,
    stack: gtk::Stack,
    list: gtk::ListBox,
    find: gtk::SearchEntry,
    brand: gtk::DrawingArea,
    /// The page shown before a search, to go back to when it is cleared.
    current: RefCell<String>,
}

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

fn build_page(name: &str) -> gtk::Widget {
    match name {
        "accessories" => accessories::build(),
        "network" => wifi::build(),
        "bluetooth" => bluetooth::build(),
        "updates" => updates::build(),
        "apps" => apps::build(),
        "displays" => displays::build(),
        "drivers" => drivers::build(),
        "keyboard" => keyboard::build(),
        "mouse" => compositor::mouse_page(),
        "compositor" => compositor::build(),
        "rules" => rules::build(),
        "screentime" => screentime::build(),
        "appearance" => desktop::build(name, "Appearance", "How digit and its apps look. Changes apply right away."),
        "dock" => desktop::build(name, "Dock", ""),
        "notch" => desktop::build(name, "Notch and menu bar", "The notch, the bar beside it and the panels they open."),
        "modes" => modes::build(),
        "calendars" => calendars::build(),
        "desktop" => desktop::build(name, "Desktop", "The wallpaper, what sits on it behind your windows, and what the screen corners open."),
        "spotlight" => desktop::build(name, "Spotlight", &match kit::keybinds::shown("launcher") {
            Some(k) => format!("{k} searches apps, files, settings and the web."),
            None => "Searches apps, files, settings and the web.".into(),
        }),
        "power" => desktop::build(name, "Lock and power", ""),
        "screenshots" => desktop::build(name, "Screenshots", ""),
        "recording" => desktop::build(name, "Recording", "Changes apply the next time a recording starts."),
        "files" => desktop::build(name, "Files", ""),
        _ => overview::build(),
    }
}

/// Opens a page by id, or a row on it by `page/row-name` ("dock/icon-size"), with the
/// section after another slash when two rows share a name ("appearance/surfaces/apps").
pub(crate) fn show(name: &str) {
    let mut parts = name.splitn(3, '/');
    let name = parts.next().unwrap_or_default();
    let row = parts.next().unwrap_or_default();
    let within = parts.next().filter(|s| !s.is_empty());
    // Pages that moved keep their old links working.
    let (name, row) = match name {
        "night" => ("displays", "night-light"),
        "wifi" => ("network", row),
        other => (other, row),
    };
    SHELL.with(|s| {
        let Some(s) = s.borrow().as_ref().map(|s| (s.stack.clone(), s.list.clone(), s.current.clone())) else { return };
        let (stack, list, current) = s;
        let name = if PAGES.iter().any(|p| p.0 == name) { name } else { "overview" };
        *current.borrow_mut() = name.to_string();
        // Optional tools may have been installed since the last visit.
        if matches!(name, "recording" | "accessories") && let Some(old) = stack.child_by_name(name) {
            stack.remove(&old);
        }
        if stack.child_by_name(name).is_none() {
            stack.add_named(&build_page(name), Some(name));
            kit::app::trim_later(1500);
        }
        stack.set_visible_child_name(name);
        let keep = name.to_string();
        let st = stack.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            let mut child = st.first_child();
            let mut gone = false;
            while let Some(c) = child {
                child = c.next_sibling();
                let page = st.page(&c);
                if page.name().is_some_and(|n| n != keep) && st.visible_child_name().is_some_and(|v| v == keep) {
                    st.remove(&c);
                    gone = true;
                }
            }
            if gone {
                kit::app::trim_later(300);
            }
        });
        let mut child = list.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            if let Ok(row) = c.downcast::<gtk::ListBoxRow>() {
                if row.widget_name() == name && !row.is_selected() {
                    list.select_row(Some(&row));
                }
            }
        }
    });
    if !row.is_empty() {
        search::reveal(name, within, row);
    }
}

/// The built widget of a page, while it is in the stack.
pub(crate) fn page_widget(name: &str) -> Option<gtk::Widget> {
    SHELL.with(|s| s.borrow().as_ref().and_then(|s| s.stack.child_by_name(name)))
}

/// Empties the search field without going back to the page shown before it.
pub(crate) fn clear_search() {
    let find = SHELL.with(|s| s.borrow().as_ref().map(|s| s.find.clone()));
    if let Some(f) = find {
        kit::tag::set(&f, "digit-quiet", true);
        f.set_text("");
        kit::tag::clear(&f, "digit-quiet");
    }
}

fn searched(entry: &gtk::SearchEntry) {
    if kit::tag::has(entry, "digit-quiet") {
        return;
    }
    let Some((stack, list, current)) = SHELL.with(|s| s.borrow().as_ref().map(|s| (s.stack.clone(), s.list.clone(), s.current.borrow().clone()))) else { return };
    let query = entry.text();
    if query.trim().is_empty() {
        show(&current);
        if let Some(old) = stack.child_by_name("search") {
            stack.remove(&old);
        }
        return;
    }
    list.unselect_all();
    search::update(&stack, &query);
}

const APP_ID: &str = "dev.digit.Settings";

fn brand() -> gtk::DrawingArea {
    let area = kit::pictures::brand(3.0, 34.0);
    area.set_halign(gtk::Align::Start);
    area.set_margin_start(12);
    area.set_margin_top(6);
    area.set_margin_bottom(18);
    area
}

fn refresh_brand() {
    kit::pictures::redraw_live();
    SHELL.with(|s| {
        if let Some(shell) = s.borrow().as_ref() {
            shell.brand.queue_draw();
        }
    });
}

fn control(icon: &str, kind: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&ui::sym(icon)));
    b.add_css_class("ctl");
    if !kind.is_empty() {
        b.add_css_class(kind);
    }
    b.set_valign(gtk::Align::Center);
    b
}

fn header(window: &gtk::ApplicationWindow, layer: &gtk::Overlay) -> gtk::Widget {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.add_css_class("controls");
    bar.set_halign(gtk::Align::End);
    bar.set_valign(gtk::Align::Start);
    let min = control("remove", "");
    let max = control(if window.is_maximized() { "filter_none" } else { "crop_square" }, "");
    let close = control("close", "close");
    min.set_tooltip_text(Some("Minimize"));
    max.set_tooltip_text(Some("Maximize"));
    close.set_tooltip_text(Some("Close"));
    min.connect_clicked(|_| {
        glib::spawn_future_local(async {
            let moved = gio::spawn_blocking(|| kit::wm::minimize(APP_ID)).await.unwrap_or(false);
            if !moved {
                ui::fail("Nowhere to minimize to");
            }
        });
    });
    let w = window.clone();
    max.connect_clicked(move |_| {
        if w.is_maximized() {
            w.unmaximize();
        } else {
            w.maximize();
        }
    });
    let m = max.clone();
    window.connect_maximized_notify(move |w| {
        m.set_child(Some(&ui::sym(if w.is_maximized() { "filter_none" } else { "crop_square" })));
    });
    let w = window.clone();
    close.connect_clicked(move |_| w.close());
    if !kit::setup::installed() {
        let warning = gtk::Label::new(Some("!"));
        warning.add_css_class("session-warning");
        warning.set_valign(gtk::Align::Center);
        warning.set_margin_end(6);
        let session = kit::setup::kind().map_or("a Digit session".to_string(), |kind| format!("“{} with Digit”", kind.name()));
        let message = format!("You’re not in a Digit session.\nShell changes apply immediately. To use your saved shortcuts, window rules and display settings, choose {session} at login.");
        // Keep the hint inside Settings, including on layer-shell surfaces.
        warning.set_can_target(true);
        let hint = gtk::Label::new(Some(&message));
        hint.add_css_class("session-hint");
        hint.set_halign(gtk::Align::End);
        hint.set_valign(gtk::Align::Start);
        hint.set_margin_top(56);
        hint.set_margin_end(16);
        hint.set_wrap(true);
        hint.set_max_width_chars(42);
        hint.set_can_target(false);
        hint.set_visible(false);
        layer.add_overlay(&hint);
        let hover = gtk::EventControllerMotion::new();
        let show = hint.clone();
        hover.connect_enter(move |_, _, _| show.set_visible(true));
        hover.connect_leave(move |_| hint.set_visible(false));
        warning.add_controller(hover);
        warning.update_property(&[gtk::accessible::Property::Label(&message)]);
        bar.append(&warning);
    }
    // An overlay can't be minimized or maximized; it only closes.
    if !gtk4_layer_shell::LayerShell::is_layer_window(window) {
        bar.append(&min);
        bar.append(&max);
    }
    bar.append(&close);
    bar.upcast()
}

/// The main Settings window, while it is open.
pub fn main_window() -> Option<gtk::ApplicationWindow> {
    SHELL.with(|s| s.borrow().as_ref().map(|s| s.window.clone()))
}

/// A modal owns typing; the search field must not capture keys from behind it.
pub(crate) fn search_enabled(window: &gtk::Window, enabled: bool) {
    SHELL.with(|s| {
        if let Some(s) = s.borrow().as_ref().filter(|s| s.window.upcast_ref::<gtk::Window>() == window) {
            s.find.set_sensitive(enabled);
            s.find.set_key_capture_widget(if enabled { Some(window.upcast_ref::<gtk::Widget>()) } else { None });
        }
    });
}

/// Child indices keep focus on the same control when a settings page is rebuilt.
fn focus_path(page: &gtk::Widget) -> Option<Vec<usize>> {
    let mut widget = page.root()?.focus()?;
    let mut path = Vec::new();
    while widget != *page {
        let mut index = 0;
        let mut sibling = widget.prev_sibling();
        while let Some(w) = sibling { index += 1; sibling = w.prev_sibling(); }
        path.push(index);
        widget = widget.parent()?;
    }
    path.reverse();
    Some(path)
}

fn restore_page(page: &gtk::Widget, value: f64, focus: Option<Vec<usize>>) {
    let Some(scroll) = page.downcast_ref::<gtk::ScrolledWindow>() else { return };
    let target = focus.and_then(|path| {
        let mut widget = page.clone();
        for index in path {
            widget = widget.first_child()?;
            for _ in 0..index { widget = widget.next_sibling()?; }
        }
        Some(widget.downgrade())
    });
    let viewport = scroll.child().and_downcast::<gtk::Viewport>().map(|v| v.downgrade());
    let focused = std::rc::Rc::new(std::cell::Cell::new(false));
    let settled = std::rc::Rc::new(std::cell::Cell::new(false));
    // A new adjustment has no range until layout, and pictures that wrap keep changing the
    // page's height for a few frames. Put the place back on each change, before painting so
    // set_value can't be clamped to zero, until the page settles or the user scrolls. A page
    // that came back shorter (a row was removed) goes as far down as it now can.
    let until = glib::monotonic_time() + 600_000;
    let ours = std::rc::Rc::new(std::cell::Cell::new(false));
    {
        let (settled, ours) = (settled.clone(), ours.clone());
        let restored = focused.clone();
        scroll.vadjustment().connect_value_changed(move |adj| {
            if restored.get() && !ours.get() && (adj.value() - value).abs() > 1.0 {
                // Scrolled since the place was put back: leave it there.
                settled.set(true);
            }
        });
    }
    scroll.vadjustment().connect_changed(move |adj| {
        if settled.get() || glib::monotonic_time() > until || adj.page_size() <= 0.0 { return; }
        let place = value.min(adj.upper() - adj.page_size()).max(0.0);
        if !focused.replace(true) && let Some(target) = target.as_ref().and_then(|w| w.upgrade()) {
            let viewport = viewport.as_ref().and_then(|v| v.upgrade());
            let follow = viewport.as_ref().is_some_and(|v| v.is_scroll_to_focus());
            if let Some(v) = &viewport { v.set_scroll_to_focus(false); }
            target.grab_focus();
            if let Some(v) = &viewport { v.set_scroll_to_focus(follow); }
        }
        ours.set(true);
        adj.set_value(place);
        ours.set(false);
    });
}

pub(crate) fn reload(name: &str) {
    search::forget();
    SHELL.with(|s| {
        let Some(stack) = s.borrow().as_ref().map(|s| s.stack.clone()) else { return };
        let Some(old) = stack.child_by_name(name) else { return };
        let visible = stack.visible_child_name().is_some_and(|v| v == name);
        // The page in view keeps its place: its rows follow the masters where they are.
        if visible && REDUCTIONS.contains(&name) {
            desktop::refresh_controlled();
            return;
        }
        let value = old.downcast_ref::<gtk::ScrolledWindow>().map_or(0.0, |s| s.vadjustment().value());
        let focus = if visible { focus_path(&old) } else { None };
        stack.remove(&old);
        if visible {
            let page = build_page(name);
            restore_page(&page, value, focus);
            stack.add_named(&page, Some(name));
            stack.set_visible_child_name(name);
        }
    });
}

/// The pages with rows that Reduce motion or Reduce effects turn off.
const REDUCTIONS: [&str; 4] = ["appearance", "spotlight", "compositor", "notch"];

pub(crate) fn reload_reductions() {
    for name in REDUCTIONS {
        reload(name);
    }
}

fn watch(window: &gtk::ApplicationWindow) {
    let dir = gio::File::for_path(prefs::path().parent().map(|p| p.to_path_buf()).unwrap_or_default());
    let _ = std::fs::create_dir_all(prefs::path().parent().map(|p| p.to_path_buf()).unwrap_or_default());
    let Ok(monitor) = dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { return };
    let pending = std::rc::Rc::new(std::cell::Cell::new(false));
    monitor.connect_changed(move |_, file, other, _| {
        let hit = |f: &gio::File| f.basename().is_some_and(|b| b.as_os_str() == "config.toml");
        if !(hit(file) || other.is_some_and(hit)) || prefs::ours() || pending.replace(true) {
            return;
        }
        let pending = pending.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            pending.set(false);
            if !prefs::ours() {
                kit::motion::refresh();
                kit::effects::invalidate();
                // Pages made of settings show the new values; the others don't read config.toml.
                let visible = SHELL.with(|s| s.borrow().as_ref().map(|s| s.current.borrow().clone())).unwrap_or_default();
                SHELL.with(|s| {
                    if let Some(page) = s.borrow().as_ref().and_then(|s| s.stack.child_by_name("modes")) {
                        modes::refresh(&page);
                    }
                });
                reload_reductions();
                if !REDUCTIONS.contains(&visible.as_str()) && !desktop::sections(&visible).is_empty() && visible != "displays" {
                    reload(&visible);
                }
            }
        });
    });
    kit::tag::set(window, "digit-watch", monitor);
}

/// The title a page made by `ui::page` starts with.
fn page_title(page: &gtk::Widget) -> Option<gtk::Label> {
    let body = page.downcast_ref::<gtk::ScrolledWindow>()?.child().and_downcast::<gtk::Viewport>()?.child()?;
    body.first_child().and_downcast::<gtk::Label>().filter(|l| l.has_css_class("title"))
}

/// Keeps the window's width the same from page to page: how wide a page has to be depends on
/// what's on it (a theme's name, a shortcut), so one that doesn't fit scrolls sideways instead.
fn fit(page: &gtk::Widget) {
    if let Some(scroll) = page.downcast_ref::<gtk::ScrolledWindow>() {
        scroll.set_hscrollbar_policy(gtk::PolicyType::Automatic);
    }
}

fn window(app: &gtk::Application) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::builder().application(app).title("Settings").default_width(1080).default_height(720).build();
    window.connect_close_request(|_| {
        displays::revert_pending();
        glib::Propagation::Proceed
    });
    kit::scroll::smooth(&window);
    window.set_decorated(false);
    // Settings opens as a full-screen overlay unless it is set to open as a window.
    let overlay = !prefs::get_bool(&prefs::read(), "settings_window", false);
    if overlay {
        use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
        window.add_css_class("digit-dialog");
        window.init_layer_shell();
        window.set_namespace(Some("digit-settings"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
    } else {
        window.add_css_class("digit-settings");
    }
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
    side.add_css_class("side");
    side.set_size_request(232, -1);
    let top = gtk::WindowHandle::new();
    let brand = brand();
    top.set_child(Some(&brand));
    side.append(&top);
    let find = gtk::SearchEntry::new();
    find.add_css_class("search");
    find.add_css_class("side-search");
    find.set_placeholder_text(Some("Search settings"));
    side.append(&find);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    let mut group = "";
    for (id, label, icon, g) in PAGES {
        if g != group {
            let head = gtk::ListBoxRow::new();
            head.set_child(Some(&ui::text(g, "")));
            head.add_css_class("group");
            if group.is_empty() {
                head.add_css_class("first");
            }
            head.set_selectable(false);
            head.set_activatable(false);
            head.set_can_focus(false);
            list.append(&head);
            group = g;
        }
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        b.append(&ui::sym(icon));
        b.append(&ui::text(label, "name"));
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&b));
        row.set_widget_name(id);
        list.append(&row);
    }
    list.connect_row_selected(|_, row| {
        if let Some(r) = row {
            show(&r.widget_name());
        }
    });
    let pages = gtk::ScrolledWindow::new();
    // The list scrolls without a scrollbar.
    pages.set_policy(gtk::PolicyType::Never, gtk::PolicyType::External);
    pages.set_vexpand(true);
    pages.set_child(Some(&list));
    side.append(&pages);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.set_hexpand(true);
    // Room for the pages as they usually are; a wider one doesn't widen the window (see `fit`).
    content.set_size_request(672, -1);
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(kit::motion::paced(160) as u32);
    stack.set_vexpand(true);
    // The page's title and the window's buttons stay above the page, which scrolls under them.
    let title = ui::text("", "title");
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    head.add_css_class("page-bar");
    head.append(&title);
    let layer = gtk::Overlay::new();
    head.append(&header(&window, &layer));
    let strip = gtk::WindowHandle::new();
    strip.set_child(Some(&head));
    stack.connect_visible_child_notify(move |s| {
        let Some(page) = s.visible_child() else { return };
        fit(&page);
        if let Some(own) = page_title(&page) {
            own.set_visible(false);
            title.set_text(&own.text());
        }
    });
    let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main.append(&strip);
    main.append(&stack);
    layer.set_child(Some(&main));
    LAYER.with(|l| *l.borrow_mut() = Some(layer.clone()));
    content.append(&layer);
    content.append(&ui::activity());
    updates::show_progress();
    root.append(&side);
    root.append(&content);
    if overlay {
        let mon = gtk::gdk::Display::default().and_then(|d| d.monitors().item(0)).and_downcast::<gtk::gdk::Monitor>().map(|m| m.geometry());
        let (mw, mh) = mon.map(|g| (g.width(), g.height())).unwrap_or((1600, 900));
        // The size it was last resized to, or a default; never bigger than the screen.
        let (w, h) = kit::ui::remembered("settings_size").unwrap_or((1080.min(mw * 92 / 100), 720.min(mh * 88 / 100)));
        root.set_size_request(w.clamp(480, (mw - 32).max(480)), h.clamp(360, (mh - 32).max(360)));
        let (layer, backdrop) = ui::overlay_card(&root);
        window.set_child(Some(&layer));
        ui::overlay_handling(window.upcast_ref(), &backdrop, &root, Some("settings_size"));
        backdrop.set_opacity(0.0);
        ui::settle(&backdrop, &root, 0, true, || {});
        let closing = std::rc::Rc::new(std::cell::Cell::new(false));
        let root = root.clone();
        window.connect_close_request(move |w| {
            if closing.replace(true) {
                return glib::Propagation::Proceed;
            }
            let w = w.clone();
            ui::settle(&backdrop, &root, 0, false, move || w.close());
            glib::Propagation::Stop
        });
    } else {
        let layer = gtk::Overlay::new();
        layer.set_widget_name(ui::SHEET_LAYER);
        layer.set_child(Some(&root));
        window.set_child(Some(&layer));
    }
    let keys = gtk::EventControllerKey::new();
    let w = window.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        if overlay && key == gtk::gdk::Key::Escape {
            w.close();
            return glib::Propagation::Stop;
        }
        if key == gtk::gdk::Key::w && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) || key == gtk::gdk::Key::q && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    find.connect_search_changed(searched);
    find.connect_activate(|_| search::activate_first());
    // Esc empties the field first, then closes Settings like it does elsewhere.
    let w = window.clone();
    find.connect_stop_search(move |f| {
        if f.text().is_empty() {
            if overlay {
                w.close();
            }
        } else {
            f.set_text("");
        }
    });
    // Typing anywhere that isn't a text field starts a search.
    find.set_key_capture_widget(Some(&window));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let f = find.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        if key == gtk::gdk::Key::f && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
            f.grab_focus();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    SHELL.with(|s| *s.borrow_mut() = Some(Shell { window: window.clone(), stack, list, find, brand, current: RefCell::new("overview".into()) }));
    watch(&window);
    window
}

fn present(app: &gtk::Application, page: Option<&str>) {
    // "widget:system", from a right click on the desktop: that widget's settings.
    if let Some(id) = page.and_then(|p| p.strip_prefix("widget:")) {
        open_widget(app, id);
        return;
    }
    if page == Some("shortcuts") {
        if let Some(display) = gtk::gdk::Display::default() {
            kit::style::live_with(&display, style::css, refresh_brand);
        }
        cheatsheet::toggle(app);
        return;
    }
    if page == Some("welcome") {
        if let Some(display) = gtk::gdk::Display::default() {
            if SHELL.with(|s| s.borrow().is_none()) {
                kit::style::live_with(&display, style::css, refresh_brand);
            }
        }
        welcome::open(app);
        return;
    }
    let existing = SHELL.with(|s| s.borrow().as_ref().map(|s| s.window.clone()));
    let window = existing.unwrap_or_else(|| {
        if let Some(display) = gtk::gdk::Display::default() {
            kit::style::live_with(&display, style::css, refresh_brand);
        }
        window(app)
    });
    // "?words" opens Settings searching for them, as Spotlight's "set" key does.
    match page.and_then(|p| p.strip_prefix('?')) {
        Some(words) => {
            if let Some(find) = SHELL.with(|s| s.borrow().as_ref().map(|s| s.find.clone())) {
                find.set_text(words);
                find.grab_focus();
                find.set_position(-1);
            }
        }
        // "uninstall:firefox.desktop", from the app grid's menu, removes that app as the Apps
        // page's button does, with its checks and confirmation.
        None if page.is_some_and(|p| p.starts_with("uninstall:")) => {
            apps::request_uninstall(page.and_then(|p| p.strip_prefix("uninstall:")).unwrap_or_default());
            show("apps");
        }
        None => show(page.unwrap_or("overview")),
    }
    window.present();
}

/// Widget `id`'s settings: over Settings when it's open, else on their own, a sheet over the
/// dimmed screen that closes with Escape, its close button or a click beside it.
fn open_widget(app: &gtk::Application, id: &str) {
    let group = desktop::widget_actions();
    if let Some(window) = SHELL.with(|s| s.borrow().as_ref().map(|s| s.window.clone())) {
        window.present();
        desktop::open_widget_sheet(window.upcast_ref(), id, &group);
        return;
    }
    let Some((sheet, close)) = desktop::widget_sheet(id, &group) else { return };
    if let Some(display) = gtk::gdk::Display::default() {
        kit::style::live_with(&display, style::css, refresh_brand);
    }
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    let window = gtk::ApplicationWindow::new(app);
    window.set_title(Some("Widget settings"));
    window.add_css_class("digit-dialog");
    window.init_layer_shell();
    window.set_namespace(Some("digit-settings"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    let (layer, backdrop) = kit::ui::overlay_card(&sheet);
    window.set_child(Some(&layer));
    ui::overlay_handling(window.upcast_ref(), &backdrop, &sheet, None);
    let w = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() { w.close(); }
    });
    let keys = gtk::EventControllerKey::new();
    let w = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key != gtk::gdk::Key::Escape {
            return glib::Propagation::Proceed;
        }
        if let Some(w) = w.upgrade() { w.close(); }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    window.present();
}

kit::layer_shell_first!();

fn main() -> glib::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--prepare-session") {
        return match kit::setup::prepare(&std::env::args().nth(2).unwrap_or_default()) {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    // The switch for NVIDIA's variables, for scripts and before the first login.
    if std::env::args().nth(1).as_deref() == Some("--nvidia-env") {
        let on = match std::env::args().nth(2).as_deref() {
            Some("on") => true,
            Some("off") => false,
            _ => {
                eprintln!("Usage: digit-settings --nvidia-env on|off");
                return glib::ExitCode::FAILURE;
            }
        };
        return match prefs::set("nvidia_env", toml::Value::Boolean(on)) {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    if matches!(std::env::args().nth(1).as_deref(), Some("--hypr-setup" | "--niri-setup")) {
        println!("Log out and select Hyprland with Digit or niri with Digit.");
        return glib::ExitCode::SUCCESS;
    }
    // Spotlight asks for the settings index this way when it has none or it is out of date.
    if std::env::args().nth(1).as_deref() == Some("--index") {
        if gtk::init().is_err() {
            return glib::ExitCode::FAILURE;
        }
        search::refresh();
        return glib::ExitCode::SUCCESS;
    }
    if std::env::args().nth(1).as_deref() == Some("--sync") {
        return match kit::setup::sync_all() {
            Ok(_) => glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("--hypr-sync") {
        return match kit::hyprconf::apply() {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    kit::app::lean("DIGIT_SETTINGS_RENDERER");
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    app.connect_startup(|_| gtk::Window::set_default_icon_name(APP_ID));
    // A package or RGB update can keep the app alive after its last window closes.
    // Reopening Settings must build a fresh window in that case.
    app.connect_window_removed(|_, window| {
        if main_window().as_ref().is_some_and(|w| w.upcast_ref::<gtk::Window>() == window) {
            SHELL.with(|s| s.take());
            LAYER.with(|l| l.take());
        }
    });
    app.connect_shutdown(|_| displays::revert_pending());
    app.connect_command_line(|app, cmd| {
        let args = cmd.arguments();
        let page = args.get(1).and_then(|a| a.to_str().map(str::to_string));
        present(app, page.as_deref());
        glib::ExitCode::SUCCESS
    });
    app.run()
}

thread_local! {
    static LAYER: std::cell::RefCell<Option<gtk::Overlay>> = const { std::cell::RefCell::new(None) };
}

/// The overlay over the page area, where in-window dialogs sit.
pub fn layer() -> Option<gtk::Overlay> {
    LAYER.with(|l| l.borrow().clone())
}
