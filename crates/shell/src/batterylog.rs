//! Keeps the battery history (`kit::batterylog`) for Control Center: each time a battery reading
//! comes in (UPower's devices, this computer's own battery, the phone), the devices whose level or
//! charging changed get a reading, and those gone get their last one. Nothing polls; the file is
//! written a little after the readings settle.

use crate::app::App;
use gtk::glib;
use kit::batterylog as log;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::time::Duration;

/// Seconds the log waits after a change before it's written, so a burst writes once.
const SAVE: u64 = 20;

thread_local! {
    static LOG: RefCell<log::Log> = RefCell::new(log::read());
    /// The devices with a battery right now.
    static HERE: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static SAVING: Cell<bool> = const { Cell::new(false) };
    static WROTE: Cell<bool> = const { Cell::new(false) };
}

/// Notes the batteries as they read now.
pub fn note(app: &App) {
    if !app.prefs.borrow().battery_history {
        HERE.with(|h| h.borrow_mut().clear());
        return;
    }
    // Settings clears the history by removing the file; start over rather than write it back.
    if WROTE.get() && !SAVING.get() && !log::file().exists() {
        LOG.with(|l| l.borrow_mut().clear());
        WROTE.set(false);
    }
    let now = log::now();
    let list = crate::batteries::list(app);
    let mut seen = HashSet::new();
    let mut changed = false;
    LOG.with(|l| {
        let mut l = l.borrow_mut();
        for g in &list {
            if seen.insert(g.id.clone()) {
                changed |= log::note(&mut l, &g.id, &g.name, g.glyph, now, g.level, g.charging);
            }
        }
        HERE.with(|h| {
            for gone in h.borrow().difference(&seen) {
                changed |= log::leave(&mut l, gone, now);
            }
        });
    });
    HERE.with(|h| *h.borrow_mut() = seen);
    if changed {
        save_soon();
    }
}

fn save_soon() {
    if SAVING.replace(true) {
        return;
    }
    glib::timeout_add_local_once(Duration::from_secs(SAVE), || {
        SAVING.set(false);
        match LOG.with(|l| log::write(&l.borrow())) {
            Ok(()) => WROTE.set(true),
            Err(e) => eprintln!("digit: battery history: {e}"),
        }
    });
}

/// Runs `f` with device `id`'s history, if there is any.
pub fn with<R>(id: &str, f: impl FnOnce(Option<&log::Device>) -> R) -> R {
    LOG.with(|l| f(l.borrow().get(id)))
}
