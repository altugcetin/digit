use crate::{desktop, prefs, ui};
use gtk::{glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn widgets(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    let mut result = vec![root.as_ref().clone()];
    let mut child = root.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        result.extend(widgets(&c));
    }
    result
}

fn host() -> (gtk::Window, gtk::Overlay) {
    let window = gtk::Window::new();
    let layer = gtk::Overlay::new();
    layer.set_widget_name(ui::SHEET_LAYER);
    layer.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
    window.set_child(Some(&layer));
    (window, layer)
}

/// These widgets are never presented: the tests do not open windows on the desktop.
#[test]
fn settings_controls_and_dialogs() {
    // Exercise real settings writes in a child with its own config and a failing theme command.
    if std::env::var_os("DIGIT_SETTINGS_UI_TEST").is_none() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("digit-settings-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("digit"), "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(bin.join("digit"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "tests::settings_controls_and_dialogs", "--nocapture"])
            .env("DIGIT_SETTINGS_UI_TEST", "1")
            .env_remove("DIGIT_SESSION")
            .env_remove("DESKTOP_SESSION")
            .env_remove("XDG_SESSION_DESKTOP")
            .env_remove("NIRI_CONFIG")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .env("NIRI_SOCKET", dir.join("unused-socket"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CACHE_HOME", dir.join("cache"))
            .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
        let foreign = cmd.status().unwrap();
        let own = cmd.env("DIGIT_SESSION", "niri").status().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(foreign.success() && own.success());
        return;
    }
    if let Err(e) = gtk::init() {
        eprintln!("Skipping GTK checks without a display: {e}");
        return;
    }
    crate::sorter::tests::rows_are_put_in_order_by_dragging();
    // A foreign session gets one hover warning, never a page that blocks edits.
    let window = gtk::ApplicationWindow::default();
    let header_layer = gtk::Overlay::new();
    let controls = crate::header(&window, &header_layer);
    header_layer.set_child(Some(&controls));
    window.set_child(Some(&header_layer));
    let warning = controls.first_child().unwrap();
    if std::env::var_os("DIGIT_SESSION").is_some() {
        assert!(warning.has_css_class("ctl"));
        assert!(!widgets(&controls).iter().any(|w| w.has_css_class("session-warning")));
        window.destroy();
        return;
    }
    assert!(warning.has_css_class("session-warning"));
    let hint = header_layer.last_child().unwrap().downcast::<gtk::Label>().unwrap();
    assert!(hint.text().contains("choose “niri with Digit” at login"));
    assert!(warning.can_target() && !hint.can_target());
    let motion = warning.observe_controllers().iter::<glib::Object>()
        .find_map(|c| c.ok()?.downcast::<gtk::EventControllerMotion>().ok()).unwrap();
    assert!(!hint.get_visible());
    motion.emit_by_name::<()>("enter", &[&5.0_f64, &5.0_f64]);
    assert!(hint.get_visible());
    motion.emit_by_name::<()>("leave", &[]);
    assert!(!hint.get_visible());
    assert!(warning.next_sibling().unwrap().has_css_class("ctl"));
    window.destroy();
    for (page, control) in [(crate::compositor::build(), "Border width"), (crate::keyboard::build(), "Typing"), (crate::rules::build(), "New rule")] {
        assert!(widgets(&page).iter().filter_map(|w| w.downcast_ref::<gtk::Label>()).any(|l| l.text() == control), "{control}");
    }
    // A custom scale is only staged after accepting the preview.
    for accept in [false, true] {
        let (window, layer) = host();
        let staged = Rc::new(Cell::new(None));
        let result = staged.clone();
        let picker = crate::displays::test_scale_picker(move |value, custom| result.set(Some((value, custom))));
        layer.set_child(Some(&picker));
        let previous = picker.selected();
        picker.set_selected(picker.model().unwrap().n_items() - 1);
        assert_eq!(picker.selected(), previous);
        let root = layer.last_child().unwrap();
        let input = widgets(&root).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
        let button = |name: &str| widgets(&root).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.label().as_deref() == Some(name)).unwrap();
        input.set_text("0");
        assert!(!button("Set Scale").is_sensitive());
        input.emit_activate();
        assert_eq!(staged.get(), None);
        input.set_text("1,75");
        assert!(widgets(&root).iter().filter_map(|w| w.downcast_ref::<gtk::Label>()).any(|l| l.text().contains("166.67% · 1152 × 648")));
        if accept { input.emit_activate(); } else { button("Cancel").emit_clicked(); }
        assert_eq!(staged.get(), accept.then_some((5.0 / 3.0, true)));
        window.destroy();
    }
    // Modes save each change at once, and a refresh keeps an open card and its focus.
    let modes = crate::modes::build();
    let read = || kit::modes::Modes::read(&prefs::read()).unwrap();
    let button = |label: &str| widgets(&modes).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.label().as_deref() == Some(label)).unwrap();
    button("Add").emit_clicked();
    assert_eq!(read().profiles.last().unwrap().name, "New mode");
    let name = widgets(&modes).into_iter().filter_map(|w| w.downcast::<gtk::Entry>().ok())
        .find(|e| e.text() == "New mode").expect("a new mode opens for editing");
    name.set_text("Deep work");
    name.emit_activate();
    let saved = read();
    assert!(saved.find("Deep work").is_some() && saved.find("New mode").is_none());
    crate::modes::refresh(&modes);
    assert!(name.is_ancestor(&modes), "renaming must not rebuild the open card");
    let sky = widgets(&modes).into_iter().filter_map(|w| w.downcast::<gtk::ToggleButton>().ok())
        .find(|b| b.has_css_class("swatch") && b.tooltip_text().as_deref() == Some("Sky")).unwrap();
    sky.set_active(true);
    assert_eq!(read().find("Deep work").unwrap().accent.as_deref(), Some("#4fb3ff"));
    assert_eq!(prefs::read().get("ui_accent"), None, "a mode's accent leaves the usual one alone");
    // The new mode is the last card, so its head switch is the last one of its kind.
    let on = widgets(&modes).into_iter().filter_map(|w| w.downcast::<ui::Switch>().ok())
        .filter(|s| s.tooltip_text().as_deref() == Some("Turn on until you turn it off")).last().unwrap();
    on.set_active(true);
    assert_eq!(read().current().map(|m| m.name.as_str()), Some("Deep work"));
    kit::modes::edit(|m| m.select(None, None)).unwrap();
    crate::modes::refresh(&modes);
    assert!(!on.is_active(), "a mode turned off elsewhere shows off");
    assert_eq!(read().current(), None, "showing an outside change must not write it back");

    // The shell asks for a widget's settings by the name they go under ("battery").
    for name in kit::deskwidget::WIDGETS {
        assert!(desktop::widget_sheet(name, &desktop::widget_actions()).is_some(), "no settings sheet for the widget {name}");
    }
    // A rebuilt page must wait for allocation rather than lose its saved offset.
    let window = gtk::Window::new();
    let (page, body) = ui::page("Motion", "");
    assert_eq!(crate::page_title(page.upcast_ref()).map(|l| l.text()).as_deref(), Some("Motion"), "the bar over the page takes its title from it");
    let wide = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    wide.set_size_request(2000, -1);
    body.append(&wide);
    crate::fit(page.upcast_ref());
    assert!(page.measure(gtk::Orientation::Horizontal, -1).0 < 200, "a wide page must not widen the window");
    body.remove(&wide);
    let switch = ui::Switch::new();
    body.append(&switch);
    window.set_child(Some(&page));
    gtk::prelude::GtkWindowExt::set_focus(&window, Some(&switch));
    let path = crate::focus_path(page.upcast_ref()).expect("focused switch belongs to the page");
    let (next, body) = ui::page("Motion", "");
    let switch = ui::Switch::new();
    switch.set_active(true);
    body.append(&switch);
    crate::restore_page(next.upcast_ref(), 420.0, Some(path));
    window.set_child(Some(&next));
    let adj = next.vadjustment();
    adj.configure(0.0, 0.0, 100.0, 1.0, 10.0, 100.0);
    assert_eq!(adj.value(), 0.0, "an unallocated range cannot restore the offset");
    adj.configure(0.0, 0.0, 400.0, 1.0, 10.0, 100.0);
    assert_eq!(adj.value(), 300.0, "a short range goes as far down as it can, and keeps waiting");
    adj.configure(0.0, 0.0, 1000.0, 1.0, 10.0, 100.0);
    assert_eq!(adj.value(), 420.0);
    assert_eq!(gtk::prelude::GtkWindowExt::focus(&window), Some(switch.clone().upcast()));
    assert!(switch.is_active());
    adj.set_value(250.0);
    adj.set_upper(1100.0);
    assert_eq!(adj.value(), 250.0, "later layouts must leave scrolling alone");
    window.destroy();

    // Closing with reduced motion must complete even without a mapped frame clock.
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let closed = Rc::new(Cell::new(false));
    kit::motion::apply(true);
    let scroll = gtk::ScrolledWindow::new();
    scroll.vadjustment().configure(0.0, 0.0, 1400.0, 1.0, 10.0, 200.0);
    crate::search::glide(&scroll, 800.0);
    assert_eq!(scroll.vadjustment().value(), 800.0, "reduced motion must reveal a search result immediately");
    let done = closed.clone();
    kit::ui::settle(&root, &card, 0, false, move || done.set(true));
    assert_eq!(root.opacity(), 0.0);
    let context = glib::MainContext::default();
    while context.pending() {
        context.iteration(false);
    }
    assert!(closed.get(), "closing must not wait for an animation frame");
    kit::motion::apply(false);

    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    let bar = ui::segmented(&["Old", "New"], 0, move |_| { count.set(count.get() + 1); false });
    let buttons: Vec<_> = widgets(&bar).into_iter().filter_map(|w| w.downcast::<gtk::ToggleButton>().ok()).collect();
    buttons[1].set_active(true);
    assert!(buttons[0].is_active());
    assert!(!buttons[1].is_active());
    assert_eq!(calls.get(), 1, "restoring a selection must not try to save again");

    // A row standing alone turns its switch, whichever of the two got its place first.
    let click = |row: &gtk::Box| {
        for g in row.observe_controllers().iter::<glib::Object>().flatten().filter_map(|c| c.downcast::<gtk::GestureClick>().ok()) {
            g.emit_by_name::<()>("released", &[&1i32, &0f64, &0f64]);
        }
    };
    let deck = ui::card();
    let first = ui::Switch::new();
    let (row, end) = ui::row(None, "Name", "What it does");
    end.append(&first);
    deck.append(&row);
    let (later, end) = ui::row(None, "Name", "What it does");
    deck.append(&later);
    end.append(&ui::Switch::new());
    assert!(row.has_css_class("toggle") && later.has_css_class("toggle"));
    row.size_allocate(&gtk::Allocation::new(0, 0, 400, 60), -1);
    click(&row);
    assert!(first.is_active(), "a click on the row turns it");
    first.set_sensitive(false);
    click(&row);
    assert!(first.is_active(), "a switch that can't be turned stays");
    // Choices open in the same place under every row. Without a window the list itself stays shut.
    for (labels, beside) in [(&["On", "Off"][..], 0), (&["The focused screen", "A window"][..], 90)] {
        let (row, end) = ui::row(None, "Name", "What it does");
        let pick = kit::ui::dropdown(labels, 0);
        if beside > 0 { end.append(&gtk::Box::builder().width_request(beside).build()); }
        end.append(&pick);
        row.size_allocate(&gtk::Allocation::new(0, 0, 600, 60), -1);
        let list = widgets(&pick).into_iter().find_map(|w| w.downcast::<gtk::Popover>().ok()).unwrap();
        pick.first_child().unwrap().set_state_flags(gtk::StateFlags::CHECKED, false);
        let (at, (x, y)) = (pick.compute_bounds(&row).unwrap(), list.offset());
        assert_eq!(((at.x() + at.width()) as i32 + x, (at.y() + at.height()) as i32 + y), (row.width(), row.height() + 6));
    }
    // A row without a subtitle gets one while something else turns it off.
    let (row, _) = ui::row(None, "Name", "");
    let said = |row: &gtk::Box| crate::desktop::sub_label(row.upcast_ref()).filter(|l| l.get_visible()).map(|l| l.text().to_string());
    for why in [Some("Off while Reduce motion is on"), None, Some("Off while Reduce effects is on")] {
        crate::desktop::say_controlled(&row, why, "");
        assert_eq!((said(&row).as_deref(), row.is_sensitive()), (why, why.is_none()));
    }
    // In a list the row may do something else.
    let list = ui::list();
    let (row, end) = ui::row(None, "Name", "");
    end.append(&ui::Switch::new());
    list.append(&row);
    assert!(!row.has_css_class("toggle"));

    // Rows keep their places at every width: one to a line, controls at the end, level with the
    // words. What's folded away takes no gap.
    let deck = ui::card();
    let rows: Vec<_> = (0..3).map(|i| {
        let (row, end) = ui::row(None, "Name", "Words enough that they need a line of their own to be read");
        end.set_size_request(if i == 1 { 240 } else { 40 }, 20);
        deck.append(&row);
        if i == 0 { deck.append(&gtk::Revealer::builder().child(&gtk::Label::new(Some("Folded"))).build()); }
        (row, end)
    }).collect();
    let least = deck.measure(gtk::Orientation::Horizontal, -1).0;
    for width in [least, 500, 700, 1400] {
        let height = deck.measure(gtk::Orientation::Vertical, width).1;
        deck.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
        let mut below = 0;
        for (row, end) in &rows {
            let place = row.compute_bounds(&deck).unwrap();
            assert_eq!((place.x() as i32, place.y() as i32, place.width() as i32), (0, below, width));
            below += place.height() as i32 + crate::tiles::GAP;
            let (words, at) = (end.prev_sibling().unwrap().compute_bounds(row).unwrap(), end.compute_bounds(row).unwrap());
            assert!(at.x() >= words.x() + words.width(), "beside the words at {width}");
            assert!((at.center().y() - words.center().y()).abs() <= 1.0);
            assert!(words.width() >= 150.0);
        }
        assert_eq!(height, below - crate::tiles::GAP);
    }
    // Accent swatches wrap as a group and never stretch into pills.
    let css = gtk::CssProvider::new();
    css.load_from_string(&crate::style::css());
    let display = gtk::gdk::Display::default().unwrap();
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let colors = ui::card();
    desktop::accent_swatches(&colors, "wallpaper", false, |_| false);
    let dots: Vec<_> = widgets(&colors).into_iter().filter_map(|w| w.downcast::<gtk::ToggleButton>().ok()).collect();
    assert_eq!(dots.len(), kit::style::ACCENTS.len());
    for width in [1038, 400] {
        let height = colors.measure(gtk::Orientation::Vertical, width).1;
        colors.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
        let bounds: Vec<_> = dots.iter().map(|d| d.compute_bounds(&colors).unwrap()).collect();
        for b in &bounds {
            assert_eq!(b.width(), b.height(), "round at {width}: {b:?}");
            assert!(b.width() >= 22. && b.width() <= 32.);
            assert!(b.y() >= 0. && b.y() + b.height() <= height as f32);
        }
        assert_eq!(bounds[0].y() == bounds.last().unwrap().y(), width == 1038);
    }
    dots[1].set_active(true);
    assert!(dots[0].is_active() && !dots[1].is_active());
    // Modes add a Default swatch. Its undo icon must also fit without the glyph font.
    let modes = ui::card();
    desktop::accent_swatches(&modes, "", true, |_| true);
    let height = modes.measure(gtk::Orientation::Vertical, 1038).1;
    modes.size_allocate(&gtk::Allocation::new(0, 0, 1038, height), -1);
    let default = widgets(&modes).into_iter().find_map(|w| w.downcast::<gtk::ToggleButton>().ok()).unwrap();
    let bounds = default.compute_bounds(&modes).unwrap();
    assert!(default.is_active());
    assert_eq!(bounds.width(), bounds.height());
    assert!((22.0..=32.0).contains(&bounds.width()));
    gtk::style_context_remove_provider_for_display(&display, &css);

    // Sliders line up under each other, and only give up length once the words have no more to.
    let sliders: Vec<_> = ["", "Short", "Words enough that they need a line of their own to be read, and then some more of it"].into_iter().map(|sub| {
        let (row, end) = ui::row(Some("info"), "Name", sub);
        let slider = ui::slim(&gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.1), 240);
        end.append(&slider);
        (row, slider)
    }).collect();
    let least = sliders.iter().map(|(row, _)| row.measure(gtk::Orientation::Horizontal, -1).0).max().unwrap();
    for (width, long) in [(least, 120), (least + 60, 180), (least + 120, 240), (900, 240)] {
        for (row, slider) in &sliders {
            // Also in a row left taller than it needs to be.
            for spare in [0, 12] {
                row.size_allocate(&gtk::Allocation::new(0, 0, width, row.measure(gtk::Orientation::Vertical, width).1 + spare), -1);
                assert_eq!(slider.width(), long, "at {width}");
            }
            let words = widgets(row).into_iter().find(|w| w.is::<gtk::Box>() && w.hexpands()).unwrap();
            assert_eq!(row.measure(gtk::Orientation::Vertical, width).1, words.measure(gtk::Orientation::Vertical, words.width()).1.max(slider.measure(gtk::Orientation::Vertical, long).1).max(row.first_child().unwrap().measure(gtk::Orientation::Vertical, -1).1), "no taller than what's in it at {width}");
        }
    }

    let sw = ui::Switch::new();
    ui::bind_switch(&sw, true, |_| false);
    sw.set_active(false);
    assert!(sw.is_active());

    let entry = gtk::Entry::new();
    entry.set_text("/old");
    let saved = Rc::new(RefCell::new(Vec::new()));
    let writes = saved.clone();
    ui::bind_entry(&entry, |s| if s.starts_with('/') { Ok(()) } else { Err("Use an absolute path".into()) }, move |s| {
        writes.borrow_mut().push(s.to_string());
        s != "/rejected"
    });
    entry.set_text("/rejected");
    entry.emit_activate();
    assert_eq!(entry.text(), "/old");
    entry.set_text("relative");
    entry.emit_activate();
    assert!(entry.has_css_class("error"));
    assert_eq!(saved.borrow().len(), 1);
    let folder = format!("/{}", "long-folder/".repeat(20));
    entry.set_text(&folder);
    entry.emit_activate();
    assert_eq!(entry.text(), folder);
    assert!(!entry.has_css_class("error"));
    assert_eq!(saved.borrow().last(), Some(&folder));
    // Saving in a pause while typing leaves the caret and a space typed last alone.
    entry.set_text("/my new ");
    entry.set_position(3);
    entry.emit_activate();
    assert_eq!((entry.text().as_str(), entry.position()), ("/my new ", 3));
    assert_eq!(saved.borrow().last().map(String::as_str), Some("/my new"));

    for (mode, warmth, hours) in [("off", false, false), ("sunset", true, false), ("schedule", true, true), ("always", true, false)] {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let mut table = toml::Table::new();
        table.insert("night_light".into(), toml::Value::String(mode.into()));
        desktop::night_light(&body, &table);
        for (name, expected) in [("Warmth", warmth), ("From", hours), ("Until", hours)] {
            let label = widgets(&body).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|w| w.text() == name).unwrap();
            let row = label.parent().unwrap().parent().unwrap();
            assert_eq!(row.is_sensitive(), expected, "{name} in {mode}");
        }
    }

    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    desktop::night_light(&body, &toml::Table::new());
    let mode = widgets(&body).into_iter().find_map(|w| w.downcast::<gtk::DropDown>().ok()).unwrap();
    let inputs: Vec<_> = widgets(&body).into_iter().filter_map(|w| w.downcast::<gtk::Entry>().ok()).filter(|w| w.placeholder_text().is_some()).collect();
    assert_eq!(inputs.len(), 2);
    mode.set_selected(2); // Custom hours applies without rebuilding the page.
    assert!(inputs.iter().all(|w| w.is_sensitive()));
    mode.set_selected(3); // Always on keeps warmth, disables the custom times.
    assert!(inputs.iter().all(|w| !w.is_sensitive()));

    let accepted_config = std::fs::read(prefs::path()).unwrap();
    let damaged = "[broken";
    std::fs::write(prefs::path(), damaged).unwrap();
    mode.set_selected(2);
    assert_eq!(mode.selected(), 3);
    assert!(inputs.iter().all(|w| !w.is_sensitive()));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let row = desktop::toggle(&body, "test", "Test switch", "", "test_switch", true);
    let sw = widgets(&row).into_iter().find_map(|w| w.downcast::<ui::Switch>().ok()).unwrap();
    sw.set_active(false);
    assert!(sw.is_active());
    desktop::choice(&body, "test", "Test choice", "", "test_choice", &[("a", "A"), ("b", "B")], "a");
    let buttons: Vec<_> = widgets(&body).into_iter().filter_map(|w| w.downcast::<gtk::ToggleButton>().ok()).collect();
    buttons[1].set_active(true);
    assert!(buttons[0].is_active());
    let tiles = desktop::corners(&body, "test", "Test corners", "", "test_corners", 1.0);
    let buttons: Vec<_> = widgets(&tiles).into_iter().filter_map(|w| w.downcast::<gtk::ToggleButton>().ok()).collect();
    buttons[0].set_active(true);
    assert!(buttons[2].is_active());
    let row = desktop::slider(&body, "test", "Test slider", "", "test_slider", (0.0, 10.0, 1.0), 5.0, 5.0, 0);
    let scale = widgets(&row).into_iter().find_map(|w| w.downcast::<gtk::Scale>().ok()).unwrap();
    let reset = widgets(&row).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok()).find(|b| b.tooltip_text().as_deref() == Some("Reset to default")).unwrap();
    let label = widgets(&row).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|l| l.tooltip_text().as_deref() == Some("Double-click to type a value")).unwrap();
    assert!(!reset.is_sensitive());
    assert_eq!(reset.opacity(), 0.0);
    scale.set_value(8.0);
    assert!(reset.is_sensitive());
    assert_eq!(label.text(), "8");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let context = glib::MainContext::default();
    while scale.value() != 5.0 && std::time::Instant::now() < deadline {
        context.iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(scale.value(), 5.0);
    assert_eq!(label.text(), "5");
    assert!(!reset.is_sensitive(), "failed saves must restore the reset state too");
    assert_eq!(std::fs::read_to_string(prefs::path()).unwrap(), damaged);
    std::fs::write(prefs::path(), accepted_config).unwrap();

    scale.set_value(8.0);
    reset.emit_clicked();
    assert_eq!(scale.value(), 5.0, "reset uses the slider's default");
    assert!(!reset.is_sensitive());
    assert_eq!(reset.opacity(), 0.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while prefs::get_f64(&prefs::read(), "test_slider", -1.0) != 5.0 && std::time::Instant::now() < deadline {
        context.iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(prefs::get_f64(&prefs::read(), "test_slider", -1.0), 5.0, "reset must save through the debounce");

    let slot = label.parent().unwrap().downcast::<gtk::Stack>().unwrap();
    let entry = widgets(&row).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
    let click = label.observe_controllers().iter::<glib::Object>().filter_map(Result::ok).find_map(|c| c.downcast::<gtk::GestureClick>().ok()).unwrap();
    click.emit_by_name::<()>("pressed", &[&1i32, &0.0f64, &0.0f64]);
    assert_eq!(slot.visible_child_name().as_deref(), Some("value"));
    click.emit_by_name::<()>("pressed", &[&2i32, &0.0f64, &0.0f64]);
    assert_eq!(slot.visible_child_name().as_deref(), Some("entry"));
    assert_eq!(entry.text(), "5");
    assert_eq!(entry.selection_bounds(), Some((0, 1)));
    entry.set_text("7,4");
    entry.emit_activate();
    assert_eq!(scale.value(), 7.0, "typed values accept decimal commas and round to the step");
    assert_eq!(label.text(), "7");
    assert_eq!(slot.visible_child_name().as_deref(), Some("value"));
    assert!(reset.is_sensitive());

    let focus = entry.observe_controllers().iter::<glib::Object>().filter_map(Result::ok).find_map(|c| c.downcast::<gtk::EventControllerFocus>().ok()).unwrap();
    for (text, expected) in [("99", 10.0), ("-99", 0.0), ("invalid", 0.0), ("NaN", 0.0), ("inf", 0.0)] {
        click.emit_by_name::<()>("pressed", &[&2i32, &0.0f64, &0.0f64]);
        entry.set_text(text);
        focus.emit_by_name::<()>("leave", &[]);
        assert_eq!(scale.value(), expected);
        assert_eq!(slot.visible_child_name().as_deref(), Some("value"));
    }
    click.emit_by_name::<()>("pressed", &[&2i32, &0.0f64, &0.0f64]);
    entry.set_text("9");
    let keys = entry.observe_controllers().iter::<glib::Object>().filter_map(Result::ok).find_map(|c| c.downcast::<gtk::EventControllerKey>().ok()).unwrap();
    assert!(keys.emit_by_name::<bool>("key-pressed", &[&gtk::gdk::Key::Escape, &0u32, &gtk::gdk::ModifierType::empty()]));
    focus.emit_by_name::<()>("leave", &[]);
    assert_eq!(scale.value(), 0.0, "Escape cancels even when focus leaves afterward");
    assert_eq!(slot.visible_child_name().as_deref(), Some("value"));

    assert!(prefs::set("snap_frame", toml::Value::String("Ocean".into())).is_ok());
    let screenshot_page = desktop::build("screenshots", "Screenshots", "");
    assert!(!widgets(&screenshot_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).any(|l| l.text() == "Background frame"));
    let folder = widgets(&screenshot_page).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
    let new_path = format!("/{}", "screenshots/".repeat(12));
    folder.set_text(&new_path);
    folder.emit_activate();
    assert_eq!(prefs::get_str(&prefs::read(), "snap_dir", ""), new_path);
    assert_eq!(prefs::get_str(&prefs::read(), "snap_frame", ""), "Ocean");
    assert!(widgets(&screenshot_page).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok()).any(|b| b.label().as_deref() == Some("Choose…")));

    let wallpaper_page = desktop::build("desktop", "Desktop", "");
    let folder_row = widgets(&wallpaper_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|l| l.text() == "Wallpaper folder").unwrap().parent().unwrap().parent().unwrap();
    let folder = widgets(&folder_row).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
    assert!(folder.text().is_empty(), "an empty folder keeps the default search locations");
    assert!(widgets(&folder_row).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok()).any(|b| b.label().as_deref() == Some("Choose…")));
    let wall_dir = glib::user_cache_dir().join("wallpapers");
    std::fs::create_dir_all(&wall_dir).unwrap();
    let wall_dir = wall_dir.display().to_string();
    folder.set_text(&wall_dir);
    folder.emit_activate();
    assert_eq!(prefs::get_str(&prefs::read(), "wall_dir", ""), wall_dir);
    for invalid in ["relative/folder".to_string(), format!("{wall_dir}/missing"), format!("{wall_dir}/bad\nfolder"), prefs::path().display().to_string()] {
        folder.set_text(&invalid);
        folder.emit_activate();
        assert!(folder.has_css_class("error"));
        assert_eq!(prefs::get_str(&prefs::read(), "wall_dir", ""), wall_dir);
    }
    let accepted = std::fs::read(prefs::path()).unwrap();
    std::fs::write(prefs::path(), damaged).unwrap();
    folder.set_text("");
    folder.emit_activate();
    assert_eq!(folder.text(), wall_dir, "a failed save restores the last accepted folder");
    assert_eq!(std::fs::read_to_string(prefs::path()).unwrap(), damaged);
    std::fs::write(prefs::path(), accepted).unwrap();
    folder.set_text("");
    folder.emit_activate();
    assert_eq!(prefs::get_str(&prefs::read(), "wall_dir", "missing"), "");

    let notch_page = desktop::build("notch", "Notch and menu bar", "");
    let logo_row = widgets(&notch_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|l| l.text() == "Menu bar logo").unwrap().parent().unwrap().parent().unwrap();
    let logos: Vec<_> = widgets(&logo_row).into_iter().filter_map(|w| w.downcast::<gtk::ToggleButton>().ok()).collect();
    assert_eq!(logos.len(), 3);
    assert!(logos[0].is_active(), "the distribution logo is the default");
    assert_eq!(logos[0].label().as_deref(), Some("Distribution"));
    assert_eq!(logos[1].label().as_deref(), Some("Digit"));
    assert_eq!(logos[2].label().as_deref(), Some("Your own"));
    let own_row = widgets(&notch_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|l| l.text() == "Your logo").unwrap().parent().unwrap().parent().unwrap();
    assert!(!own_row.is_sensitive(), "picking a picture waits for Your own");
    logos[1].set_active(true);
    assert_eq!(prefs::get_str(&prefs::read(), "menubar_logo", ""), "digit");
    let rebuilt = desktop::build("notch", "Notch and menu bar", "");
    assert!(widgets(&rebuilt).into_iter().filter_map(|w| w.downcast::<gtk::ToggleButton>().ok()).any(|b| b.label().as_deref() == Some("Digit") && b.is_active()));
    let accepted = std::fs::read(prefs::path()).unwrap();
    std::fs::write(prefs::path(), damaged).unwrap();
    logos[0].set_active(true);
    assert!(logos[1].is_active(), "a failed save restores the logo choice");
    assert_eq!(std::fs::read_to_string(prefs::path()).unwrap(), damaged);
    std::fs::write(prefs::path(), accepted).unwrap();
    logos[0].set_active(true);
    assert_eq!(prefs::get_str(&prefs::read(), "menubar_logo", ""), "distro");
    let enabled_row = widgets(&notch_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).filter(|l| l.text() == "App menus" && l.has_css_class("name")).filter_map(|l| l.parent()?.parent()).find(|row| widgets(row).into_iter().any(|w| w.is::<ui::Switch>())).unwrap();
    let enabled = widgets(&enabled_row).into_iter().find_map(|w| w.downcast::<ui::Switch>().ok()).unwrap();
    let icon_row = widgets(&notch_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|l| l.text() == "Focused app icon").unwrap().parent().unwrap().parent().unwrap();
    let icon = widgets(&icon_row).into_iter().find_map(|w| w.downcast::<ui::Switch>().ok()).unwrap();
    assert!(icon.is_active());
    icon.set_active(false);
    assert!(!prefs::get_bool(&prefs::read(), "menubar_app_icon", true));
    // App menus controls the focused app icon, while the logo stays independent.
    enabled.set_active(false);
    assert!(!icon.is_sensitive());
    assert!(logo_row.is_sensitive());
    enabled.set_active(true);
    assert!(icon.is_sensitive());
    assert!(!icon.is_active());
    assert!(logo_row.is_sensitive());

    // Solid sides takes the backdrop's place, and the full-width bar has no sides to be solid.
    // Without a GPU effects are reduced on their own, which turns the backdrop off too.
    let effects = |chosen: Option<bool>| {
        kit::prefs::edit(|t| match chosen {
            Some(on) => t.insert("reduced_effects".into(), toml::Value::Boolean(on)).is_none(),
            None => t.remove("reduced_effects").is_some(),
        }).unwrap();
        kit::effects::invalidate();
        desktop::refresh_controlled();
    };
    effects(Some(false));
    let row_of = |title: &str| widgets(&notch_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|l| l.text() == title && l.has_css_class("name")).unwrap().parent().unwrap().parent().unwrap();
    let style = |name: &str| widgets(&notch_page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).filter(|l| l.text() == name).find_map(|l| l.ancestor(gtk::ToggleButton::static_type()).and_downcast::<gtk::ToggleButton>()).unwrap();
    let (solid_row, backdrop) = (row_of("Solid sides"), row_of("Menu bar backdrop"));
    let solid = widgets(&solid_row).into_iter().find_map(|w| w.downcast::<ui::Switch>().ok()).unwrap();
    assert!(!solid.is_active() && solid_row.is_sensitive() && backdrop.is_sensitive());
    solid.set_active(true);
    assert!(prefs::get_bool(&prefs::read(), "menubar_solid", false));
    assert!(!backdrop.is_sensitive());
    style("Bar").set_active(true);
    assert_eq!(prefs::get_str(&prefs::read(), "notch_style", ""), "bar");
    assert!(!solid_row.is_sensitive() && solid.is_active(), "it keeps its choice for when it matters again");
    style("Notch").set_active(true);
    assert!(solid_row.is_sensitive() && !backdrop.is_sensitive());
    solid.set_active(false);
    assert!(backdrop.is_sensitive());
    effects(None);

    // The hot corners are four buttons on a picture of a screen, top left first; each opens a menu.
    let desktop_page = desktop::build("desktop", "Desktop", "");
    let corners: Vec<gtk::Label> = widgets(&desktop_page).into_iter().filter_map(|w| w.downcast::<gtk::MenuButton>().ok()).filter_map(|b| b.child()?.downcast::<gtk::Label>().ok()).filter(|l| ["Nothing", "Workspaces", "Control Center"].contains(&l.text().as_str())).collect();
    assert_eq!(corners.len(), 4);
    let (top_left, top_right) = (corners[0].clone(), corners[1].clone());
    assert_eq!((top_left.text().as_str(), top_right.text().as_str()), ("Workspaces", "Nothing"));
    let menu = top_right.ancestor(gtk::MenuButton::static_type()).and_downcast::<gtk::MenuButton>().unwrap().popover().unwrap();
    let choose = widgets(&menu).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok()).find(|b| b.label().as_deref() == Some("Workspaces")).unwrap();
    choose.emit_clicked();
    assert_eq!(top_left.text(), "Nothing", "a panel lives in one corner, so its old corner clears");
    assert_eq!(prefs::get_str(&prefs::read(), "corner_top_right", ""), "workspaces");
    assert_eq!(prefs::get_str(&prefs::read(), "corner_top_left", ""), "none");

    let appearance = desktop::build("appearance", "Appearance", "");
    let color_row = widgets(&appearance).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).find(|l| l.text() == "Color scheme").unwrap().parent().unwrap().parent().unwrap();
    let color = widgets(&color_row).into_iter().find_map(|w| w.downcast::<gtk::DropDown>().ok()).unwrap();
    let previous = color.selected();
    color.set_selected((previous + 1) % kit::theme::SCHEMES.len() as u32);
    assert!(!color.is_sensitive());
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let context = glib::MainContext::default();
    while !color.is_sensitive() && std::time::Instant::now() < limit {
        context.iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(color.is_sensitive());
    assert_eq!(color.selected(), previous, "an unsuccessful theme process must restore the choice");

    let (window, layer) = host();
    let count = gtk::Window::toplevels().n_items();
    let picked = Rc::new(Cell::new(None));
    let result = picked.clone();
    ui::choose_color(Some(window.clone()), &gtk::gdk::RGBA::RED, move |v| result.set(Some(v)));
    assert_eq!(gtk::Window::toplevels().n_items(), count);
    let sheet = layer.last_child().unwrap();
    assert!(sheet.has_css_class("settings-dialog"));
    let select = widgets(&sheet).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.label().as_deref() == Some("Select")).unwrap();
    assert!(picked.get().is_none());
    select.emit_clicked();
    assert_eq!(picked.get(), Some(gtk::gdk::RGBA::RED));
    window.close();

    let (window, layer) = host();
    let top_levels = gtk::Window::toplevels().n_items();
    let answers = Rc::new(RefCell::new(Vec::new()));
    let result = answers.clone();
    let dialog = ui::prompt(Some(window.clone()), "Password", "", Some(("Password", true)), "Join", move |v| result.borrow_mut().push(v));
    assert_eq!(gtk::Window::toplevels().n_items(), top_levels);
    assert!(!window.is_visible());
    let root = layer.last_child().unwrap();
    let input = widgets(&root).into_iter().find_map(|w| w.downcast::<gtk::Entry>().ok()).unwrap();
    input.set_text("answer");
    input.emit_activate();
    dialog.close();
    assert_eq!(*answers.borrow(), vec![Some("answer".into())]);
    window.destroy();

    let (window, layer) = host();
    let answers = Rc::new(RefCell::new(Vec::new()));
    let result = answers.clone();
    let dialog = ui::prompt(Some(window.clone()), "Pair", "", None, "Pair", move |v| result.borrow_mut().push(v));
    let root = layer.last_child().unwrap();
    let keys = root.observe_controllers().iter::<glib::Object>().filter_map(Result::ok).find_map(|c| c.downcast::<gtk::EventControllerKey>().ok()).unwrap();
    let stopped = keys.emit_by_name::<bool>("key-pressed", &[&gtk::gdk::Key::Escape, &0u32, &gtk::gdk::ModifierType::empty()]);
    assert!(stopped);
    dialog.close();
    assert_eq!(*answers.borrow(), vec![None]);
    window.destroy();

    let (window, layer) = host();
    let accepted = Rc::new(Cell::new(0));
    let count = accepted.clone();
    let top_levels = gtk::Window::toplevels().n_items();
    ui::confirm(Some(window.clone()), "Remove?", "Review the affected packages", &["example 1.0".into()], "Remove", "danger", move || count.set(count.get() + 1));
    assert_eq!(gtk::Window::toplevels().n_items(), top_levels);
    let root = layer.last_child().unwrap();
    let go = widgets(&root).into_iter().filter_map(|w| w.downcast::<gtk::Button>().ok()).find(|b| b.label().as_deref() == Some("Remove")).unwrap();
    go.emit_clicked();
    go.emit_clicked();
    assert_eq!(accepted.get(), 1);
    window.destroy();
    crate::rgb::check_background_update();
    // Drain queued GTK cleanup without waiting for delayed writes.
    let context = glib::MainContext::default();
    while context.pending() { context.iteration(false); }
}

#[test]
fn recording_page_tracks_optional_recorder_and_indexes_rows() {
    use std::os::unix::fs::PermissionsExt;
    let Some(mode) = std::env::var_os("DIGIT_SETTINGS_RECORDING_TEST") else {
        let dir = std::env::temp_dir().join(format!("digit-recording-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        for mode in ["missing", "present"] {
            let root = dir.join(mode);
            let bin = root.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            if mode == "present" {
                let program = bin.join("gpu-screen-recorder");
                std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
                std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::recording_page_tracks_optional_recorder_and_indexes_rows", "--nocapture"])
                .env("DIGIT_SETTINGS_RECORDING_TEST", mode)
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("XDG_STATE_HOME", root.join("state"))
                .env("XDG_CACHE_HOME", root.join("cache"))
                .env("XDG_DATA_HOME", root.join("data"))
                .env("PATH", &bin)
                .status().unwrap();
            assert!(status.success(), "recording page with {mode} recorder");
        }
        std::fs::remove_dir_all(dir).unwrap();
        return;
    };
    let present = mode == "present";
    assert_eq!(kit::optional::present(&kit::optional::GPU_SCREEN_RECORDER), present);
    if let Err(e) = gtk::init() {
        eprintln!("Skipping recording GTK checks without a display: {e}");
        return;
    }
    let page = crate::build_page("recording");
    let all = widgets(&page);
    // The sections' own cards, without the groups inside them.
    let inside = |w: &gtk::Widget| std::iter::successors(w.parent(), |p| p.parent()).any(|p| p.has_css_class("deck"));
    let cards: Vec<_> = all.iter().filter(|w| w.has_css_class("deck") && !inside(w)).collect();
    assert_eq!(cards.len(), if present { 6 } else { 7 });
    let settings = if present { &cards[..] } else { &cards[1..] };
    assert!(settings.iter().all(|card| card.is_sensitive() == present));
    let store = all.iter().filter_map(|w| w.downcast_ref::<gtk::Button>()).find(|b| b.label().as_deref() == Some("Open Store"));
    assert_eq!(store.is_some(), !present);
    if let Some(store) = store { assert!(store.is_sensitive()); }
    let headings: Vec<_> = all.iter().filter(|w| w.has_css_class("heading")).filter_map(|w| w.downcast_ref::<gtk::Label>().map(|l| l.text().to_string())).collect();
    assert_eq!(headings, ["Capture", "Sound", "Instant Replay", "Saving", "Streaming", "Shortcuts"]);
    let rows: Vec<_> = all.iter().filter(|w| w.has_css_class("row")).collect();
    let shortcuts = widgets(*settings.last().unwrap());
    assert_eq!(shortcuts.iter().filter(|w| w.has_css_class("row")).count(), 1);
    assert!(shortcuts.iter().filter_map(|w| w.downcast_ref::<gtk::Label>()).any(|l| l.has_css_class("name") && l.text() == "Shortcuts"));
    let buttons: Vec<_> = shortcuts.iter().filter_map(|w| w.downcast_ref::<gtk::Button>()).collect();
    assert_eq!(buttons.len(), 1);
    assert_eq!(buttons[0].label().as_deref(), Some("Change…"));
    assert!(!all.iter().any(|w| w.has_css_class("keycap")));
    for bind in kit::keybinds::all().into_iter().filter(|b| b.group == "Recording") {
        assert!(!all.iter().filter_map(|w| w.downcast_ref::<gtk::Label>()).any(|l| l.text() == bind.label));
    }
    for (title, expected) in [("What to record", "The focused screen"), ("Frame rate", "60 fps"), ("Quality", "Very high"), ("Video codec", "Automatic (H.264)"), ("Keep the last", "1 minute")] {
        let row = rows.iter().find(|r| widgets(**r).iter().filter_map(|w| w.downcast_ref::<gtk::Label>()).any(|l| l.text() == title)).unwrap();
        // Low refresh rates leave few enough choices for a segmented control.
        let controls = widgets(*row);
        if let Some(pick) = controls.iter().find_map(|w| w.downcast_ref::<gtk::DropDown>()) {
            assert_eq!(pick.selected_item().unwrap().downcast::<gtk::StringObject>().unwrap().string(), expected);
        } else {
            assert_eq!(title, "Frame rate");
            let active: Vec<_> = controls.iter().filter_map(|w| w.downcast_ref::<gtk::ToggleButton>())
                .filter(|b| b.is_active()).filter_map(|b| b.label()).collect();
            assert_eq!(active, [expected]);
        }
    }
    for (title, expected) in [("Show the pointer", true), ("System sound", true), ("Microphone", false)] {
        let row = rows.iter().find(|r| widgets(**r).iter().filter_map(|w| w.downcast_ref::<gtk::Label>()).any(|l| l.text() == title)).unwrap();
        let switch = widgets(*row).into_iter().find_map(|w| w.downcast::<ui::Switch>().ok()).unwrap();
        assert_eq!(switch.is_active(), expected);
    }
    assert!(!prefs::path().exists(), "building the page must not write defaults");
    if present {
        let stream = all.iter().find_map(|w| w.downcast_ref::<gtk::PasswordEntry>()).unwrap();
        let path = glib::user_config_dir().join("digit/rec-stream");
        stream.set_text("rtmps://example.test/live/private-key");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), stream.text());
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        // Replacing a pre-existing file must repair its permissions too.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        stream.set_text("srt://example.test/private-key");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let rebuilt = crate::build_page("recording");
        assert_eq!(widgets(&rebuilt).iter().find_map(|w| w.downcast_ref::<gtk::PasswordEntry>()).unwrap().text(), stream.text());
        assert!(!prefs::path().exists(), "stream keys stay outside preferences");
        crate::search::refresh();
        let cache = std::fs::read_to_string(crate::search::cache()).unwrap();
        assert!(!cache.contains("private-key"));
        let index: Vec<serde_json::Value> = serde_json::from_str(&cache).unwrap();
        for (title, section) in [("What to record", "capture"), ("Frame rate", "capture"), ("System sound", "sound"), ("Keep the last", "instant-replay"), ("Save to", "saving"), ("Stream address", "streaming"), ("Shortcuts", "shortcuts")] {
            let link = format!("recording/{}/{section}", crate::search::slug(title));
            assert!(index.iter().any(|hit| hit["title"] == title && hit["link"] == link), "missing index row: {link}");
        }
        stream.set_text("");
        assert!(!path.exists(), "clearing the stream address removes its private file");
    }
}

#[test]
fn rgb_lighting_stays_off_until_turned_on_and_then_asks_for_openrgb() {
    let Some(_) = std::env::var_os("DIGIT_SETTINGS_ACCESSORIES_TEST") else {
        let root = std::env::temp_dir().join(format!("digit-accessories-test-{}", std::process::id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::rgb_lighting_stays_off_until_turned_on_and_then_asks_for_openrgb", "--nocapture"])
            .env("DIGIT_SETTINGS_ACCESSORIES_TEST", "1")
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("PATH", &bin)
            .status().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(status.success());
        return;
    };
    if let Err(e) = gtk::init() {
        eprintln!("Skipping accessories GTK checks without a display: {e}");
        return;
    }
    let page = crate::build_page("accessories");
    let labels = |page: &gtk::Widget| widgets(page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).map(|l| l.text().to_string()).collect::<Vec<_>>();
    let shown = labels(&page);
    assert!(shown.iter().any(|t| t == "Headset batteries"));
    assert!(!shown.iter().any(|t| t == "OpenRGB isn't installed" || t == "Scanning for lights…"), "nothing of OpenRGB shows while it's off");
    let switch = widgets(&page).into_iter().find_map(|w| w.downcast::<ui::Switch>().ok()).unwrap();
    assert!(!switch.is_active());
    switch.set_active(true);
    assert!(prefs::get_bool(&prefs::read(), kit::rgb::ENABLED, false));
    assert!(labels(&page).iter().any(|t| t == "OpenRGB isn't installed"));
    switch.set_active(false);
    assert!(!labels(&page).iter().any(|t| t == "OpenRGB isn't installed"));
    assert!(!prefs::get_bool(&prefs::read(), kit::rgb::ENABLED, true));
}

#[test]
fn pages_name_the_service_that_is_missing() {
    let Some(_) = std::env::var_os("DIGIT_SETTINGS_SERVICES_TEST") else {
        let root = std::env::temp_dir().join(format!("digit-services-test-{}", std::process::id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // A bus of its own takes the system one's place, with none of its services.
        let status = std::process::Command::new("dbus-run-session")
            .args(["--", "/bin/sh", "-c", r#"export PATH="$0" DBUS_SYSTEM_BUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS" DBUS_SESSION_BUS_ADDRESS="$1"; shift; exec "$@""#])
            .arg(&bin).arg(std::env::var_os("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default()).arg(std::env::current_exe().unwrap())
            .args(["--exact", "tests::pages_name_the_service_that_is_missing", "--nocapture"])
            .env("DIGIT_SETTINGS_SERVICES_TEST", "1")
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("XDG_DATA_HOME", root.join("data"))
            .status().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(status.success());
        return;
    };
    if let Err(e) = gtk::init() {
        eprintln!("Skipping missing service GTK checks without a display: {e}");
        return;
    }
    let context = glib::MainContext::default();
    for (id, expected) in [
        ("updates", &["PackageKit isn't installed", "Flatpak isn't installed", "fwupd isn't installed"][..]),
        ("network", &["NetworkManager isn't running", "Needs NetworkManager"]),
        ("bluetooth", &["BlueZ isn't installed"]),
    ] {
        let page = crate::build_page(id);
        let shown = || widgets(&page).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).map(|l| l.text().to_string()).collect::<Vec<_>>();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !expected.iter().all(|e| shown().iter().any(|t| t == e)) && std::time::Instant::now() < end {
            context.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let shown = shown();
        for text in expected { assert!(shown.iter().any(|t| t == text), "{id} doesn't say “{text}”: {shown:?}"); }
        assert!(!shown.iter().any(|t| t.contains("org.freedesktop") || t.contains("activatable")), "{shown:?}");
    }
}
