//! The last picture of windows past the edge of the screen. Hyprland pictures none that isn't on a
//! screen, and in its scrolling layout most may not be. One is taken soon after a window gets the
//! focus, which brings it in, so there is one of nearly all. niri pictures them wherever they are.

use crate::compositor::{self, Running};
use crate::winshot::{self, Kind, Live, Want};
use gtk::{gdk, gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Neither side is larger: about 1 MB each.
const EDGE: usize = 640;
/// The oldest go when there are more.
const MOST: usize = 48;
/// The window has slid in by then, and one only passed by on the way isn't pictured.
const SETTLE: Duration = Duration::from_millis(600);
const WAIT: Duration = Duration::from_millis(800);
const ONCE: Duration = Duration::from_secs(3600);

struct Kept {
    stable: String,
    app_id: String,
    picture: gdk::Texture,
    at: i64,
}

thread_local! {
    static KEPT: RefCell<HashMap<u64, Kept>> = RefCell::default();
    /// The windows that may be pictured: those there are, but for private ones.
    static OPEN: RefCell<HashSet<u64>> = RefCell::default();
    static FRONT: Cell<Option<u64>> = const { Cell::new(None) };
}

/// The last picture of a window, if there is one.
pub fn of(id: u64, stable: &str, app_id: &str) -> Option<gdk::Texture> {
    KEPT.with_borrow(|k| k.get(&id).filter(|k| k.stable == stable && k.app_id == app_id).map(|k| k.picture.clone()))
}

/// Windows came, went, were hidden from sharing or got the focus.
pub fn changed(list: &[Running]) {
    if compositor::niri_running() {
        return;
    }
    let open: HashSet<u64> = list.iter().filter(|r| !r.private).map(|r| r.id).collect();
    KEPT.with_borrow_mut(|k| k.retain(|id, _| open.contains(id)));
    OPEN.set(open);
    let front = list.iter().find(|r| r.focused && !r.private).map(|r| r.id);
    if FRONT.replace(front) == front {
        return;
    }
    if let Some(id) = front {
        glib::timeout_add_local_once(SETTLE, move || {
            if FRONT.get() == Some(id) {
                glib::spawn_future_local(take(id));
            }
        });
    }
}

/// Pictures the window `id`, and those beside it that aren't kept yet.
async fn take(id: u64) {
    let Ok((windows, true)) = gio::spawn_blocking(|| (kit::wm::placed(), winshot::able())).await else { return };
    let Some(front) = windows.iter().find(|w| w.id == id) else { return };
    let Some(geo) = crate::screens::for_output(Some(&front.output)).map(|m| m.geometry()) else { return };
    let screen = (geo.x().into(), geo.y().into(), geo.width().into(), geo.height().into());
    let missing = |id: u64| KEPT.with_borrow(|k| !k.contains_key(&id));
    let wants = wanted(&windows, id, screen, missing);
    let mut left = wants.len();
    if left == 0 {
        return;
    }
    let names: HashMap<u64, (String, String)> = wants.iter().map(|w| (w.id, (w.stable.clone(), w.app_id.clone()))).collect();
    let live = Live::new(wants);
    while left > 0 {
        let Ok(Ok(p)) = glib::future_with_timeout(WAIT, live.pictures.recv()).await else { return };
        left -= 1;
        let (id, Some((stable, app_id))) = (p.id, names.get(&p.id).cloned()) else { continue };
        // It may have gone or become private meanwhile.
        if !OPEN.with_borrow(|o| o.contains(&id)) {
            continue;
        }
        if let Some(picture) = p.texture() {
            KEPT.with_borrow_mut(|k| {
                k.insert(id, Kept { stable, app_id, picture, at: glib::monotonic_time() });
                while k.len() > MOST && let Some(old) = k.iter().min_by_key(|k| k.1.at).map(|k| *k.0) {
                    k.remove(&old);
                }
            });
        }
    }
}

/// The windows to picture around `id`, which has the focus: on a workspace that scrolls, and not
/// while an app is fullscreen there.
fn wanted(windows: &[kit::wm::Win], id: u64, screen: (f64, f64, f64, f64), missing: impl Fn(u64) -> bool) -> Vec<Want> {
    let Some(front) = windows.iter().find(|w| w.id == id && w.scrolls) else { return Vec::new() };
    let mine = || windows.iter().filter(|w| w.space == front.space && !w.minimized);
    if mine().any(|w| w.fullscreen) {
        return Vec::new();
    }
    let on = |w: &kit::wm::Win| w.rect.is_some_and(|(x, y, ww, h)| x + ww > screen.0 && x < screen.0 + screen.2 && y + h > screen.1 && y < screen.1 + screen.3);
    mine()
        .filter(|w| !w.private && !w.floating && on(w) && (w.id == id || missing(w.id)))
        .map(|w| Want { id: w.id, app_id: w.app_id.clone(), title: w.title.clone(), stable: w.stable.clone(), gap: ONCE, busy: ONCE, kind: Kind::Mini(EDGE) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_on_the_screen_of_a_scrolling_workspace_is_pictured() {
        let win = |id: u64, x: f64| kit::wm::Win { id, space: 1, scrolls: true, rect: Some((x, 40.0, 948.0, 1034.0)), ..Default::default() };
        let mut all = vec![win(1, -1904.0), win(2, -948.0), win(3, 8.0), win(4, 964.0)];
        let ids = |all: &[kit::wm::Win], id, kept: &[u64]| wanted(all, id, (0.0, 0.0, 1920.0, 1080.0), |id| !kept.contains(&id)).iter().map(|w| w.id).collect::<Vec<_>>();
        // The one in front anew, and beside it what isn't kept yet.
        assert_eq!(ids(&all, 4, &[]), [3, 4]);
        assert_eq!(ids(&all, 4, &[3, 4]), [4]);
        all[2].private = true;
        assert_eq!(ids(&all, 4, &[]), [4]);
        all[2].private = false;
        // A game isn't bothered, and other layouts keep all in sight.
        all[3].fullscreen = true;
        assert!(ids(&all, 4, &[]).is_empty());
        all.iter_mut().for_each(|w| (w.fullscreen, w.scrolls) = (false, false));
        assert!(ids(&all, 4, &[]).is_empty());
    }
}
