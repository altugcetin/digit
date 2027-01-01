use crate::app::{App, Peek};
use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::{device_support::{self, Receiver}, ui};
use std::rc::Rc;

pub(super) fn start(app: &Rc<App>, refresh: async_channel::Sender<()>) {
    let weak = Rc::downgrade(app);
    let (tx, rx) = async_channel::unbounded();
    let mut previous = device_support::connected();
    if previous.iter().any(|r| r.offer(true)) {
        let startup = tx.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || {
            let _ = startup.try_send(true);
        });
    }
    let monitor = device_support::watch(move || { let _ = tx.try_send(false); });
    glib::spawn_future_local(async move {
        let _monitor = monitor;
        let mut visible: Option<(Receiver, gtk::Window)> = None;
        while let Ok(startup) = rx.recv().await {
            let Some(app) = weak.upgrade() else { break };
            let current = device_support::connected();
            if let Some((r, window)) = &visible
                && (!window.is_visible() || !current.contains(r))
                && let Some((_, window)) = visible.take()
            {
                window.close();
            }
            if visible.is_none() && !crate::lock::active() && !crate::polkit::active()
                && let Some(r) = current.iter().find(|r| {
                    let added = !previous.iter().any(|p| p.id == r.id);
                    (added || startup) && r.offer(!added)
                })
                && let Some(window) = show(&app, r)
            {
                if let Err(e) = r.shown() {
                    eprintln!("digit: could not save device prompt history: {e}");
                    app.request(Peek::Note { text: "Could not save device prompt history".into() });
                }
                visible = Some((r.clone(), window));
            }
            previous = current;
            let _ = refresh.try_send(());
        }
    });
}

fn show(app: &Rc<App>, receiver: &Receiver) -> Option<gtk::Window> {
    let display = gdk::Display::default()?;
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("digit-device-support"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_exclusive_zone(-1);
    window.set_monitor(crate::screens::for_output(crate::compositor::focused_output().as_deref()).as_ref());
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.add_css_class("device-support");
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.set_size_request(420, -1);
    let title = ui::text("Enable battery support?", "title");
    card.append(&title);
    let description = format!("Show battery and charging status for {}. {}", receiver.model.name(), device_support::NOTICE);
    for (message, class) in [(description.as_str(), "detail"), (device_support::LATER, "hint")] {
        let label = ui::text(message, class);
        label.set_wrap(true);
        label.set_max_width_chars(46);
        card.append(&label);
    }
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_margin_top(10);
    let never = ui::button("Never ask again for this device", "");
    let no = ui::button("No", "");
    let yes = ui::button("Yes", "accent");
    let space = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    space.set_hexpand(true);
    buttons.append(&never);
    buttons.append(&space);
    buttons.append(&no);
    buttons.append(&yes);
    card.append(&buttons);
    let (layer, backdrop) = ui::overlay_card(&card);
    backdrop.set_opacity(0.0);
    window.set_child(Some(&layer));
    let provider = gtk::CssProvider::new();
    let pal = app.palette.get();
    let c = crate::draw::css;
    provider.load_from_string(&kit::motion::css(format!(r#"
        window.device-support {{ background: rgba(0,0,0,0.48); }}
        .device-support .overlay-card {{ background: {}; color: {}; padding: 24px; border-radius: {}px; font: 14px "{}"; }}
        .device-support .title {{ font-size: 20px; font-weight: 650; }}
        .device-support .detail {{ color: {}; }}
        .device-support .hint {{ color: {}; font-size: 13px; }}
        .device-support button.pill {{ padding: 8px 14px; background: {}; color: {}; border-radius: 999px; min-height: 24px; font-size: 13px; font-weight: 520; transition: filter 160ms; }}
        .device-support button.pill:focus-visible {{ outline: 2px solid {}; outline-offset: 2px; }}
        .device-support button.pill.accent {{ background: {}; color: {}; }}
        .device-support button.pill:hover {{ filter: brightness(1.15); }}
    "#, c(pal.body), c(pal.ink_main), 26.0 * app.round(), app.cfg.font, c(pal.ink_sec), c(pal.ink_meta),
        c(pal.tile(0.09)), c(pal.ink_main), c(pal.accent.alpha(0.7)), c(pal.accent), c(pal.on_accent))));
    gtk::style_context_add_provider_for_display(&display, &provider, crate::style::SHEET);
    window.connect_hide(move |_| gtk::style_context_remove_provider_for_display(&display, &provider));
    for (button, choice) in [(yes, Some(true)), (never, Some(false)), (no.clone(), None)] {
        let weak = Rc::downgrade(app);
        let dialog = window.downgrade();
        let device = receiver.clone();
        button.connect_clicked(move |_| {
            if let Some(window) = dialog.upgrade() { window.close(); }
            let weak = weak.clone();
            let device = device.clone();
            glib::spawn_future_local(async move {
                let message = match choice {
                    Some(true) => device.change(true).await.map(String::from).unwrap_or_else(|e| e),
                    Some(false) if device.decline().is_err() => "Could not save this choice".to_string(),
                    _ => device_support::LATER.to_string(),
                };
                if let Some(app) = weak.upgrade() { app.request(Peek::Note { text: message }); }
            });
        });
    }
    let keys = gtk::EventControllerKey::new();
    let dialog = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape && let Some(window) = dialog.upgrade() {
            window.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.present();
    ui::settle(&backdrop, &card, 12, true, || {});
    no.grab_focus();
    Some(window)
}
