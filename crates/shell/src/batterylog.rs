//! Keeps the battery history (`kit::batterylog`) for Control Center: each time a battery reading
//! comes in (UPower's devices, this computer's own battery, the phone), the devices whose level or
//! charging changed get a reading, and those gone get their last one. Every five minutes the
//! devices here are noted as seen, so a line stops where the computer went off or to sleep
//! (see `kit::batterylog::STALE`). The file is written a little after the readings settle, on a
//! worker thread, and as the shell quits.

use crate::app::App;
use gtk::glib;
use kit::batterylog as log;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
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

/// Notes the devices here as seen every [`log::HEARTBEAT`], so their lines run on while their
/// levels hold.
pub fn start(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    glib::timeout_add_seconds_local(log::HEARTBEAT as u32, move || {
        let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
        note(&app);
        if HERE.with(|h| !h.borrow().is_empty()) {
            save_soon();
        }
        glib::ControlFlow::Continue
    });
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
                let r = log::Reading { id: &g.id, name: &g.name, glyph: g.glyph, level: g.level, charging: g.charging, coarse: g.coarse.is_some() };
                changed |= log::note(&mut l, &r, now);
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
        if SAVING.get() {
            write(false);
        }
    });
}

/// Writes the log, on a worker thread unless `now`.
fn write(now: bool) {
    SAVING.set(false);
    let bytes = LOG.with(|l| log::encode(&l.borrow()));
    let done = |r: std::io::Result<()>| match r {
        Ok(()) => WROTE.set(true),
        Err(e) => eprintln!("digit: battery history: {e}"),
    };
    if now {
        done(kit::atomic::write_now(&log::file(), &bytes));
    } else {
        kit::atomic::write_behind(log::file(), bytes, done);
    }
}

/// As the shell quits: the devices here are seen now, and what waited to be written is.
pub fn flush(app: &App) {
    note(app);
    if SAVING.get() || HERE.with(|h| !h.borrow().is_empty()) {
        write(true);
    }
}

/// Runs `f` with device `id`'s history, if there is any.
pub fn with<R>(id: &str, f: impl FnOnce(Option<&log::Device>) -> R) -> R {
    LOG.with(|l| f(l.borrow().get(id)))
}
