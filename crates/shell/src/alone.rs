//! "Hide desktop": while the Lyrics widget shows a song's words, the desktop icons and the other
//! widgets of its screen fade away, and come back once there are none for a moment. Behind a fullscreen
//! app they all stay as last drawn, and catch up once it's gone.

use crate::paint::Paint;
use gtk::{cairo, glib, prelude::*};
use kit::motion::{self, Tween};
use std::cell::RefCell;
use std::time::Duration;

const GO_MS: i64 = 480;
const COME_MS: i64 = 620;
/// How long there are no words before the others are back: the next song's take a moment to come.
const REST: Duration = Duration::from_millis(2500);

/// A screen the words have, or had, to themselves.
struct Screen {
    output: String,
    /// How much of the others is seen.
    seen: Tween,
    back: Option<glib::SourceId>,
}

impl Screen {
    fn away(&self) -> bool {
        self.seen.target() < 1.0
    }
}

/// Another widget, or the desktop icons, on its screen.
struct Widget {
    output: String,
    /// A fullscreen app is over it.
    covered: bool,
    paint: glib::WeakRef<Paint>,
}

thread_local! {
    static SCREENS: RefCell<Vec<Screen>> = const { RefCell::new(Vec::new()) };
    static WIDGETS: RefCell<Vec<Widget>> = const { RefCell::new(Vec::new()) };
}

/// Whether the icons and other widgets of the screen `output` are away: they take no clicks then.
pub fn away(output: &str) -> bool {
    SCREENS.with_borrow(|s| s.iter().any(|s| s.output == output && s.away()))
}

fn seen(output: &str, now: i64) -> (f64, bool) {
    SCREENS.with_borrow(|s| s.iter().find(|s| s.output == output).map_or((1.0, true), |s| (s.seen.value(now).clamp(0.0, 1.0), s.seen.settled(now))))
}

/// `paint` is another widget, or the icons, on the screen `output`.
pub fn join(paint: &Paint, output: &str) {
    ease(paint, output);
    WIDGETS.with_borrow_mut(|w| {
        w.retain(|w| w.paint.upgrade().is_some());
        w.push(Widget { output: output.to_string(), covered: false, paint: paint.downgrade() });
    });
}

/// Draws the widget `paint` again, unless a fullscreen app covers it: then once it's gone.
pub fn redraw(paint: &Paint) {
    if !WIDGETS.with_borrow(|w| w.iter().any(|w| w.covered && w.paint.upgrade().as_ref() == Some(paint))) {
        paint.queue_draw();
    }
}

/// `covered` tells the screens a fullscreen app covers now.
pub fn cover(covered: impl Fn(&str) -> bool) {
    let back: Vec<Paint> = WIDGETS.with_borrow_mut(|w| {
        w.iter_mut().filter_map(|w| {
            let was = std::mem::replace(&mut w.covered, covered(&w.output));
            w.paint.upgrade().filter(|_| was && !w.covered)
        }).collect()
    });
    back.iter().for_each(|p| p.queue_draw());
}

/// The Lyrics widget on the screen `output` shows words, or doesn't; `on` whether they fade.
pub fn follow(output: &str, words: bool, on: bool) {
    if words {
        let waiting = SCREENS.with_borrow_mut(|s| s.iter_mut().find(|s| s.output == output).and_then(|s| s.back.take()));
        if let Some(id) = waiting {
            id.remove();
        }
        turn(output, true, on);
        return;
    }
    SCREENS.with_borrow_mut(|s| {
        let Some(s) = s.iter_mut().find(|s| s.output == output && s.away() && s.back.is_none()) else { return };
        let output = output.to_string();
        s.back = Some(glib::timeout_add_local_once(REST, move || {
            SCREENS.with_borrow_mut(|s| s.iter_mut().filter(|s| s.output == output).for_each(|s| s.back = None));
            turn(&output, false, on);
        }));
    });
}

/// Brings the others back at once on every screen but `kept`, where the words may have it.
pub fn keep(kept: &[String], on: bool) {
    let (gone, waiting): (Vec<String>, Vec<_>) = SCREENS.with_borrow_mut(|s| s.iter_mut().filter(|s| !kept.contains(&s.output) && s.away()).map(|s| (s.output.clone(), s.back.take())).unzip());
    waiting.into_iter().flatten().for_each(|id| id.remove());
    gone.iter().for_each(|o| turn(o, false, on));
}

fn turn(output: &str, away: bool, on: bool) {
    let now = crate::app::App::now();
    let turned = SCREENS.with_borrow_mut(|list| {
        if !list.iter().any(|s| s.output == output) {
            if !away {
                return false;
            }
            list.push(Screen { output: output.to_string(), seen: Tween::still(1.0), back: None });
        }
        let Some(s) = list.iter_mut().find(|s| s.output == output && s.away() != away) else { return false };
        let to = if away { 0.0 } else { 1.0 };
        if on {
            s.seen.go(to, now, if away { GO_MS } else { COME_MS }, motion::STANDARD);
        } else {
            s.seen.set(to);
        }
        true
    });
    if !turned {
        return;
    }
    let paints: Vec<Paint> = WIDGETS.with_borrow(|w| w.iter().filter(|w| w.output == output).filter_map(|w| w.paint.upgrade()).collect());
    for p in paints {
        // They only draw while there's something to see of them, so this can't wait for that.
        if away && let Some(surface) = p.root().and_then(|r| r.surface()) {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
        ease(&p, output);
        p.queue_draw();
    }
    if away {
        crate::deskicons::hidden(output);
    }
    crate::deskicons::widget_buttons_moved();
}

/// Shows `paint` as much as the others on the screen `output` are seen, all the way there.
fn ease(paint: &Paint, output: &str) {
    let (now, settled) = seen(output, crate::app::App::now());
    paint.set_opacity(now);
    if settled {
        return;
    }
    let output = output.to_string();
    paint.add_tick_callback(move |p, _| {
        let (seen, settled) = seen(&output, crate::app::App::now());
        p.set_opacity(seen);
        if settled { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_widgets_go_for_the_words_and_come_back_when_the_widget_goes() {
        follow("A", false, false);
        assert!(!away("A"));
        follow("A", true, false);
        assert!(away("A") && !away("B"));
        assert_eq!(seen("A", glib::monotonic_time()), (0.0, true));
        // Still kept where the widget is, and back at once where it's gone or turned off.
        keep(&["A".into()], false);
        assert!(away("A"));
        keep(&[], false);
        assert!(!away("A"));
        assert_eq!(seen("A", glib::monotonic_time()), (1.0, true));
    }
}
