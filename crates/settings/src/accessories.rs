//! Accessories: optional support for hardware, each part off until it's turned on. RGB lighting
//! through OpenRGB, and battery readings from USB headset receivers.
use crate::ui;
use gtk::{glib, prelude::*};

pub fn build() -> gtk::Widget {
    let (scroll, body) = ui::page("Accessories", "Optional support for lights and devices. Each part stays off until you turn it on.");
    crate::rgb::section(&body);
    let section = gtk::Box::new(gtk::Orientation::Vertical, 4);
    body.append(&section);
    support(&section);
    let weak = section.downgrade();
    if let Some(monitor) = kit::device_support::watch(move || {
        if let Some(section) = weak.upgrade() { support(&section); }
    }) {
        kit::tag::set(&section, "digit-receivers", monitor);
    }
    scroll.upcast()
}

fn support(section: &gtk::Box) {
    use kit::device_support;
    while let Some(child) = section.first_child() { section.remove(&child); }
    let devices = device_support::connected();
    section.append(&ui::heading("Headset batteries"));
    let card = ui::card();
    section.append(&card);
    if devices.is_empty() {
        let models: Vec<_> = kit::receivers::MODELS.iter().map(|m| m.name()).fold(Vec::new(), |mut v, n| { if !v.contains(&n) { v.push(n); } v });
        card.append(&ui::row(Some("headset_mic"), "No supported receiver connected", &models.join(", ")).0);
        return;
    }
    let mut seen = Vec::new();
    for device in devices {
        if seen.contains(&device.model) { continue }
        seen.push(device.model);
        let enable = !device.enabled();
        let sub = if enable {
            "Show battery and charging status"
        } else if device.accessible {
            "Battery and charging status enabled"
        } else {
            "Reconnect the USB receiver to finish"
        };
        let (row, end) = ui::row(Some("headset_mic"), device.model.name(), sub);
        card.append(&row);
        let action = if enable { "Enable" } else { "Disable" };
        let button = ui::button(action, if enable { "accent" } else { "" });
        end.append(&button);
        let weak = section.downgrade();
        button.connect_clicked(move |b| {
            let rule = device.changes_rule(enable);
            let detail = match (enable, rule) {
                (true, true) => device_support::NOTICE,
                (false, true) => "Stop battery checks and remove Digit’s rule for this model. Reconnect the receiver to drop USB access.",
                (true, false) => "Show battery and charging status using existing USB access.",
                (false, false) => "Stop battery checks and support prompts for this model. System USB permissions will stay the same.",
            };
            let files = if rule { vec![device.model.path().to_string()] } else { Vec::new() };
            let device = device.clone();
            let weak = weak.clone();
            ui::confirm(ui::root(b), &format!("{action} support for {}?", device.model.name()), detail, &files, action, "accent", move || {
                if !ui::begin() { return }
                ui::busy("Updating device support", None);
                glib::spawn_future_local(async move {
                    let result = device.change(enable).await;
                    ui::end();
                    match result {
                        Ok(message) => ui::done(message),
                        Err(message) => ui::fail(&message),
                    }
                    if let Some(section) = weak.upgrade() { support(&section); }
                });
            });
        });
    }
}
