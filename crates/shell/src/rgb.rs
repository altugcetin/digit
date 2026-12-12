//! Respond to palette changes without keeping OpenRGB or a polling loop running. Nothing here
//! runs until RGB lighting is turned on in Settings.
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::time::Duration;

thread_local! {
    static ACCENT: RefCell<Option<String>> = const { RefCell::new(None) };
    static PENDING: Cell<bool> = const { Cell::new(false) };
}

pub fn start() {
    ACCENT.with(|last| last.replace(Some(kit::rgb::accent())));
    let prefs = kit::prefs::read();
    if !kit::rgb::enabled() || !kit::optional::present(&kit::optional::OPENRGB) { return }
    if kit::prefs::flag(&prefs, kit::rgb::SERVER, false) {
        glib::spawn_future_local(async {
            if let Err(e) = kit::rgb::start_server().await {
                eprintln!("digit: OpenRGB server: {e}");
            }
        });
    }
    if kit::prefs::flag(&prefs, kit::rgb::LOGIN, false) {
        schedule(true);
    }
}

pub fn accent_changed() {
    let changed = ACCENT.with(|last| {
        let mut last = last.borrow_mut();
        let Some(previous) = last.as_mut() else { return false };
        let accent = kit::rgb::accent();
        if *previous == accent { return false }
        *previous = accent;
        true
    });
    if changed && kit::rgb::enabled() && kit::rgb::Scene::load().lights.iter().any(|l| l.accent) {
        schedule(false);
    }
}

fn schedule(login: bool) {
    if PENDING.replace(true) { return }
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(if login { 2200 } else { 500 })).await;
        PENDING.set(false);
        if kit::optional::present(&kit::optional::OPENRGB) && let Err(e) = kit::rgb::restore(login).await {
            eprintln!("digit: RGB lighting: {e}");
        }
    });
}
