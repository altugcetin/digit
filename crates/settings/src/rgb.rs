use crate::{desktop, prefs, ui};
use gtk::{gio, glib, prelude::*};
use kit::rgb::{self, Device, Light, Scene};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// The RGB lighting part of Accessories: a switch, and while it's on, OpenRGB's devices,
/// its server, the lighting and its profiles.
pub fn section(body: &gtk::Box) {
    let card = desktop::section(body, "RGB lighting");
    let (row, end) = ui::row(Some("colors"), "RGB lighting", "Control device lights with OpenRGB. Effects vary by device");
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    end.append(&switch);
    card.append(&row);
    let tools = gtk::Box::new(gtk::Orientation::Vertical, 2);
    card.append(&tools);
    let more = gtk::Box::new(gtk::Orientation::Vertical, 4);
    body.append(&more);
    let fill = move |on: bool| {
        for b in [&tools, &more] {
            while let Some(child) = b.first_child() { b.remove(&child); }
        }
        if on { content(&tools, &more); }
    };
    let on = rgb::enabled();
    fill(on);
    ui::bind_switch(&switch, on, move |on| {
        if !desktop::save(rgb::ENABLED, on.into()) { return false }
        // Off means nothing of Digit's runs OpenRGB, its server included.
        if !on { glib::spawn_future_local(rgb::stop_server()); }
        fill(on);
        true
    });
}

fn content(tools: &gtk::Box, more: &gtk::Box) {
    if !desktop::needs(more, &kit::optional::OPENRGB, "RGB lighting") {
        return;
    }
    let (row, _) = ui::row(Some("devices"), "Scanning for lights…", "");
    let refresh = ui::button("Refresh", "");
    refresh.connect_clicked(|_| {
        rgb::invalidate();
        crate::reload("accessories");
    });
    let before = rgb::usb_snapshot();
    let page = more.downgrade();
    if let Some(monitor) = kit::device_support::watch(move || {
        if page.upgrade().is_some_and(|w| w.is_mapped()) && before != rgb::usb_snapshot() {
            crate::reload("accessories");
        }
    }) {
        kit::tag::set(more, "rgb-hotplug", monitor);
    }
    let open = ui::button("Launch OpenRGB", "");
    open.connect_clicked(|_| {
        if let Err(e) = gio::Subprocess::newv(&["openrgb".as_ref(), "--gui".as_ref()], gio::SubprocessFlags::NONE) {
            ui::fail(&e.to_string());
        }
    });
    tools.append(&row);
    server_row(tools);
    let serving = prefs::get_bool(&prefs::read(), rgb::SERVER, false);
    let (tools, weak) = (tools.clone(), more.downgrade());
    glib::spawn_future_local(async move {
        // The server scans once as it starts; the list below then comes from it.
        if serving && let Err(e) = rgb::start_server().await {
            eprintln!("digit-settings: OpenRGB server: {e}");
        }
        let found = rgb::scan().await;
        // Switched off, or off and on again, while it scanned: what it found belongs to no one.
        let Some(more) = weak.upgrade() else { return };
        if row.parent().as_ref() != Some(tools.upcast_ref()) { return }
        tools.remove(&row);
        let status = match &found {
            Ok((devices, _)) => match devices.len() {
                0 => "No devices found. Check USB permissions.".into(),
                1 => "1 device detected".into(),
                n => format!("{n} devices detected"),
            },
            Err(e) => e.clone(),
        };
        let (ready, slot) = ui::row(Some("devices"), "Devices", &status);
        slot.append(&refresh);
        slot.append(&open);
        tools.prepend(&ready);
        desktop::toggle(&tools, "login", "Apply on login", "Restore the last lighting settings or profile applied here", rgb::LOGIN,
            prefs::get_bool(&prefs::read(), rgb::LOGIN, false));
        let Ok((devices, profiles)) = found else { return };
        if !devices.is_empty() { editor(&more, devices); }
        profile_rows(&more, profiles);
    });
}

/// Keeps OpenRGB's server running, so a change reaches the lights without a hardware scan.
fn server_row(card: &gtk::Box) {
    let on = prefs::get_bool(&prefs::read(), rgb::SERVER, false);
    let sub = if !on && rgb::server_running() {
        "Running already, started outside Digit"
    } else {
        "Lights change at once instead of after a scan. Digit starts it when you log in"
    };
    let (row, end) = ui::row(Some("bolt"), "OpenRGB server", sub);
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    ui::bind_switch(&switch, on, |on| {
        if !desktop::save(rgb::SERVER, on.into()) { return false }
        glib::spawn_future_local(async move {
            if on {
                if let Err(e) = rgb::start_server().await { ui::fail(&format!("Couldn't start the OpenRGB server. {e}")); }
            } else {
                rgb::stop_server().await;
            }
        });
        true
    });
    end.append(&switch);
    card.append(&row);
}

fn picker(card: &gtk::Box, icon: &str, title: &str, sub: &str, options: &[String], index: usize) -> gtk::DropDown {
    let (row, end) = ui::row(Some(icon), title, sub);
    let labels: Vec<_> = options.iter().map(String::as_str).collect();
    let pick = ui::dropdown(&labels, index as u32);
    end.append(&pick);
    card.append(&row);
    pick
}

fn slider(card: &gtk::Box, icon: &str, title: &str, value: u8) -> (gtk::Box, gtk::Scale) {
    let (row, end) = ui::row(Some(icon), title, "When supported by the effect");
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
    scale.set_size_request(190, -1);
    scale.set_value(value.into());
    let percent = ui::text(&format!("{value}%"), "mono");
    percent.set_width_chars(4);
    percent.set_xalign(1.0);
    end.append(&scale);
    end.append(&percent);
    scale.connect_value_changed(move |s| percent.set_text(&format!("{:.0}%", s.value())));
    card.append(&row);
    (row, scale)
}

fn editor(body: &gtk::Box, devices: Vec<Device>) {
    let card = desktop::section(body, "Lighting");
    let mut options: Vec<_> = devices.iter().map(|d| d.name.clone()).collect();
    if devices.len() > 1 { options.push("All devices".into()); }
    let pick = picker(&card, "light_mode", "Device", "Choose one device or sync all lights", &options, 0);
    let controls = gtk::Box::new(gtk::Orientation::Vertical, 2);
    card.append(&controls);
    let render = move |pick: &gtk::DropDown| {
        while let Some(child) = controls.first_child() { controls.remove(&child); }
        let index = pick.selected() as usize;
        if let Some(device) = devices.get(index) {
            effects(&controls, vec![device.clone()]);
        } else if index == devices.len() {
            effects(&controls, devices.clone());
        }
    };
    render(&pick);
    pick.connect_selected_notify(render);
}

fn effects(card: &gtk::Box, devices: Vec<Device>) {
    let first = &devices[0];
    let all = devices.len() > 1;
    let scene = Scene::load();
    let saved = scene.lights.iter().rev().find(|l| l.id == first.id());
    let mut modes: Vec<_> = first.modes.iter().filter(|m| devices.iter().all(|d| d.modes.contains(m))).cloned().collect();
    if all && devices.iter().all(|d| d.solid().is_some()) && !modes.iter().any(|m| matches!(m.as_str(), "Direct" | "Static")) {
        modes.insert(0, "Solid color".into());
    }
    if modes.is_empty() {
        card.append(&ui::row(Some("info"), "No shared effects", "Choose an individual device").0);
        return;
    }
    let current = saved.map_or(&first.active, |l| &l.mode);
    let selected = modes.iter().position(|m| m == current).unwrap_or(0);
    let mode = picker(card, "animation", "Effect", if all { "Available on all detected devices" } else { "" }, &modes, selected);
    let zone = if !all && first.zones.len() > 1 {
        let mut options = vec!["All zones".into()];
        options.extend(first.zones.clone());
        let index = saved.and_then(|l| l.zone.as_ref()).and_then(|z| options.iter().position(|s| s == z)).unwrap_or(0);
        Some(picker(card, "view_column", "Zone", "Direct mode only", &options, index))
    } else { None };
    let (follow, end) = ui::row(Some("palette"), "Match desktop accent", "Follow accent changes after applying");
    let sync = gtk::Switch::new();
    sync.set_valign(gtk::Align::Center);
    sync.set_active(saved.is_some_and(|l| l.accent));
    end.append(&sync);
    card.append(&follow);

    let (color_row, end) = ui::row(Some("colorize"), "Color", "");
    let color = gtk::Button::new();
    color.add_css_class("rgb-swatch");
    color.set_tooltip_text(Some("Choose color"));
    let preview = gtk::DrawingArea::new();
    preview.set_size_request(40, 26);
    color.set_child(Some(&preview));
    let accent = rgb::accent();
    let initial = saved.map_or(accent.as_str(), |l| &l.color);
    let selected = Rc::new(std::cell::Cell::new(kit::palette::Rgb::hex(initial).map(|c| c.rgba()).unwrap_or(gtk::gdk::RGBA::BLACK)));
    let fill = selected.clone();
    preview.set_draw_func(move |_, cr, w, h| {
        let v = fill.get();
        cr.set_source_rgb(v.red().into(), v.green().into(), v.blue().into());
        cr.arc(w as f64 / 2.0, h as f64 / 2.0, h.min(w) as f64 / 2.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    });
    let hex = gtk::Entry::new();
    hex.add_css_class("mono");
    hex.add_css_class("search");
    hex.set_width_chars(8);
    hex.set_max_width_chars(8);
    hex.set_max_length(7);
    hex.set_text(initial);
    end.append(&color);
    end.append(&hex);
    let entry = hex.downgrade();
    let current = selected.clone();
    color.connect_clicked(move |b| {
        let entry = entry.clone();
        ui::choose_color(ui::root(b), &current.get(), move |v| {
            if let Some(entry) = entry.upgrade() {
                let byte = |f: f32| (f * 255.0).round() as u8;
                entry.set_text(&format!("#{:02X}{:02X}{:02X}", byte(v.red()), byte(v.green()), byte(v.blue())));
            }
        });
    });
    hex.connect_changed(move |e| {
        if let Some(rgb) = kit::palette::Rgb::hex(&e.text()) {
            selected.set(rgb.rgba());
            preview.queue_draw();
        }
    });
    card.append(&color_row);
    let (brightness_row, brightness) = slider(card, "brightness_6", "Brightness", saved.map_or(100, |l| l.brightness));
    let (speed_row, speed) = slider(card, "speed", "Speed", saved.map_or(50, |l| l.speed));
    let (actions, end) = ui::row(None, if all { "Apply to all devices" } else { "Apply lighting" }, "Changes take effect when you apply");
    let apply = ui::button("Apply", "accent");
    end.append(&apply);
    card.append(&actions);

    let choices = Rc::new(modes);
    let labels = choices.clone();
    let zones = zone.clone();
    let color_visibility = color_row.clone();
    let following = sync.clone();
    let update = move |m: &gtk::DropDown| {
        let Some(name) = labels.get(m.selected() as usize) else { return };
        let adjustable = !matches!(name.as_str(), "Off" | "Autonomous");
        brightness_row.set_visible(adjustable);
        speed_row.set_visible(adjustable && !matches!(name.as_str(), "Direct" | "Static" | "Solid color"));
        follow.set_visible(rgb::accepts_color(name));
        color_visibility.set_visible(rgb::accepts_color(name) && !following.is_active());
        if let Some(z) = &zones { z.set_sensitive(name == "Direct"); }
    };
    update(&mode);
    mode.connect_selected_notify(update);
    sync.connect_active_notify(move |s| color_row.set_visible(!s.is_active()));
    apply.connect_clicked(move |_| {
        let Some(name) = choices.get(mode.selected() as usize) else { return };
        let accent = sync.is_active() && rgb::accepts_color(name);
        let code = hex.text();
        let code = code.strip_prefix('#').unwrap_or(&code);
        let color = if accent || !rgb::accepts_color(name) {
            rgb::accent()
        } else if code.len() == 6 && code.bytes().all(|b| b.is_ascii_hexdigit()) {
            format!("#{}", code.to_ascii_uppercase())
        } else {
            ui::fail("Enter a six-digit hex color");
            return;
        };
        let lights = devices.iter().map(|d| Light {
            id: d.id(), mode: if name == "Solid color" { d.solid().unwrap_or(name).to_string() } else { name.clone() },
            zone: zone.as_ref().filter(|z| z.is_sensitive()).and_then(|z| z.selected().checked_sub(1)).and_then(|i| d.zones.get(i as usize).cloned()),
            color: color.clone(), accent, brightness: brightness.value() as u8, speed: speed.value() as u8,
        }).collect();
        submit(Job::Apply(devices.clone(), lights));
    });
}

enum Job {
    Apply(Vec<Device>, Vec<Light>),
    Load(String),
    Save(String),
    #[cfg(test)]
    Test(std::pin::Pin<Box<dyn Future<Output = Result<(), String>>>>),
}

impl Job {
    async fn run(self) -> Result<&'static str, String> {
        match self {
            Self::Apply(devices, lights) => rgb::apply(devices, lights).await.map(|_| "Lighting applied"),
            Self::Load(name) => rgb::profile(name, false).await.map(|_| "Profile loaded"),
            Self::Save(name) => rgb::profile(name, true).await.map(|_| "Profile saved"),
            #[cfg(test)]
            Self::Test(work) => work.await.map(|_| "Completed"),
        }
    }
}

// None means idle. The running job is owned by the worker, never replaced.
thread_local! {
    static PENDING: RefCell<Option<VecDeque<Job>>> = const { RefCell::new(None) };
}

fn enqueue(queue: &mut VecDeque<Job>, job: Job) {
    if let Job::Apply(_, next) = &job {
        // A profile must see the exact sequence of changes preceding it.
        for pending in queue.iter_mut().rev() {
            let Job::Apply(_, lights) = pending else { break };
            lights.retain(|old| !next.iter().any(|new| new.id == old.id
                && (new.zone.is_none() || old.zone == new.zone)));
        }
        queue.retain(|j| !matches!(j, Job::Apply(_, lights) if lights.is_empty()));
    }
    queue.push_back(job);
}

fn progress() {
    let waiting = PENDING.with_borrow(|q| q.as_ref().map_or(0, VecDeque::len));
    if waiting == 0 {
        ui::busy("Updating lighting", None);
    } else {
        ui::busy(&format!("Updating lighting · {waiting} pending"), None);
    }
}

fn submit(job: Job) {
    if PENDING.with_borrow(Option::is_some) {
        PENDING.with_borrow_mut(|q| enqueue(q.as_mut().unwrap(), job));
        progress();
        return;
    }
    if !ui::begin() { return }
    PENDING.set(Some(VecDeque::new()));
    let hold = gio::Application::default().map(|app| app.hold());
    progress();
    glib::spawn_future_local(async move {
        let _hold = hold;
        let mut current = job;
        let mut failure = None;
        let mut refresh = false;
        let mut message = "Lighting updated";
        loop {
            let profile = matches!(current, Job::Load(_) | Job::Save(_));
            match current.run().await {
                Ok(done) => {
                    message = done;
                    refresh |= profile;
                }
                Err(e) => {
                    eprintln!("digit-settings: RGB lighting: {e}");
                    failure.get_or_insert(e);
                }
            }
            let Some(next) = PENDING.with_borrow_mut(|q| q.as_mut()?.pop_front()) else { break };
            current = next;
            progress();
        }
        PENDING.set(None);
        ui::end();
        if crate::main_window().is_some() {
            if let Some(e) = failure { ui::fail(&e); } else { ui::done(message); }
            if refresh { crate::reload("accessories"); }
        }
    });
}

fn profile_rows(body: &gtk::Box, profiles: Vec<String>) {
    let card = desktop::section(body, "OpenRGB profiles");
    for name in profiles {
        let (row, end) = ui::row(Some("style"), &name, "");
        let button = ui::button("Load", "");
        button.connect_clicked(move |_| submit(Job::Load(name.clone())));
        end.append(&button);
        card.append(&row);
    }
    let (row, end) = ui::row(Some("save"), "Save current lighting", "Create an OpenRGB profile");
    let button = ui::button("Save as", "");
    button.connect_clicked(|b| {
        ui::prompt(ui::root(b), "Save profile", "Give the current lighting a new name.", Some(("Profile name", false)), "Save", |name| {
            if let Some(name) = name { submit(Job::Save(name.trim().into())); }
        });
    });
    end.append(&button);
    card.append(&row);
}

#[cfg(test)]
pub(super) fn check_background_update() {
    let app = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
    app.connect_activate(|app| {
        let window = gtk::ApplicationWindow::new(app);
        submit(Job::Test(Box::pin(async {
            let child = gio::Subprocess::newv(&["/bin/sleep".as_ref(), "0.05".as_ref()], gio::SubprocessFlags::NONE)
                .map_err(|e| e.to_string())?;
            child.wait_check_future().await.map_err(|e| e.to_string())?;
            kit::prefs::set("rgb_test_started", true.into())?;
            Err("Simulated failure".into())
        })));
        submit(Job::Test(Box::pin(async {
            assert!(prefs::get_bool(&prefs::read(), "rgb_test_started", false));
            kit::prefs::set("rgb_test_completed", true.into())
        })));
        window.destroy();
    });
    assert_eq!(app.run_with_args(&["digit-settings"]), glib::ExitCode::SUCCESS);
    assert!(prefs::get_bool(&prefs::read(), "rgb_test_completed", false));
}

#[test]
fn pending_lights_keep_other_devices_zones_and_profile_order() {
    let light = |id: &str, zone: Option<&str>, value| Light {
        id: id.into(), zone: zone.map(String::from), mode: "Direct".into(), color: "#ffffff".into(),
        accent: false, brightness: value, speed: 50,
    };
    let mut q = VecDeque::new();
    let apply = |lights| Job::Apply(Vec::new(), lights);
    enqueue(&mut q, apply(vec![light("a", None, 1)]));
    enqueue(&mut q, Job::Save("Work".into()));
    enqueue(&mut q, apply(vec![light("a", None, 2), light("b", None, 3)]));
    enqueue(&mut q, apply(vec![light("a", None, 4)]));
    enqueue(&mut q, apply(vec![light("a", Some("Logo"), 5)]));
    enqueue(&mut q, apply(vec![light("a", Some("Wheel"), 6)]));
    enqueue(&mut q, apply(vec![light("a", Some("Logo"), 7)]));
    let values = |queue: &VecDeque<Job>| queue.iter().map(|job| match job {
        Job::Apply(_, lights) => { assert_eq!(lights.len(), 1); lights[0].brightness }
        Job::Save(_) => 0,
        _ => unreachable!(),
    }).collect::<Vec<_>>();
    assert_eq!(values(&q), [1, 0, 3, 4, 6, 7]);
    enqueue(&mut q, apply(vec![light("a", None, 8)]));
    assert_eq!(values(&q), [1, 0, 3, 8]);
}
