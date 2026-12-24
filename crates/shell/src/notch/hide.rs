//! "Hide on an empty desktop": while no window shows on the notch's screen, the menu bar, and
//! with it the notch if so chosen, slides up out of sight. The pointer at the screen's top edge
//! brings it back for as long as it stays there.

use super::*;

/// How much of the top edge the pointer comes back through.
pub(super) const EDGE_PX: i32 = 2;
/// How long the desktop is empty, or the pointer gone, before anything hides.
const CALM_MS: u64 = 450;

/// What hides, of the menu bar and the notch.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Away {
    bar: bool,
    notch: bool,
}

/// `held`: the pointer is there, or something opened from the menu bar is open; `busy`: the notch
/// shows more than the clock and what's playing; `one`: the notch and the bar are one piece.
fn away(mode: &str, empty: bool, held: bool, busy: bool, one: bool) -> Away {
    let hides = empty && !held && matches!(mode, "bar" | "all");
    let notch = hides && !busy && (mode == "all" || one);
    Away { bar: if one { notch } else { hides }, notch }
}

/// Whether the screen `output` shows a workspace, and no window on it.
fn empty(spaces: &[crate::compositor::Space], output: &str) -> bool {
    let mut shown = spaces.iter().filter(|s| s.output == output && s.active).peekable();
    shown.peek().is_some() && shown.all(|s| !s.filled && !s.covered)
}

impl View {
    fn away(&self) -> Away {
        if self.app.dock() != Dock::Screen {
            return Away { bar: false, notch: false };
        }
        let held = self.near || self.strip.as_ref().is_some_and(|s| s.held().is_some());
        let lights = self.app.lights.borrow();
        let busy = self.open || self.dropping || self.pill.showing() || lights.sharing() || lights.capture() || !matches!(self.want, Head::Idle(_));
        let empty = !crate::intro::playing() && empty(&self.app.spaces.borrow(), &self.output);
        away(&self.app.prefs.borrow().menubar_hide, empty, held, busy, self.app.wide())
    }

    pub(super) fn bar_hidden(&self) -> bool {
        self.bar_away.target() > 0.5
    }

    pub(super) fn notch_hidden(&self) -> bool {
        self.notch_away.target() > 0.5
    }

    /// How far up the menu bar is drawn, out of its place.
    pub(super) fn bar_shift(&self, now: i64) -> f64 {
        // On a clear bar the pills sit a little lower.
        self.bar_away.value(now) * (self.band(now) + 16.0)
    }

    /// How the menu bar looks right now.
    pub(super) fn look(&self, now: i64) -> crate::strip::Look {
        crate::strip::Look {
            widen: self.widen.value(now).clamp(0.0, 1.0),
            slab: self.w.value(now),
            radius: self.r.value(now),
            lift: self.lift(now),
            menu: self.menu.value(now).clamp(0.0, 1.0),
            glass: self.glass.value(now).clamp(0.0, 1.0),
            shadow: self.shadow.value(now).clamp(0.0, 1.0),
            luma: self.app.wallpapers.top_luma(&self.output, 0.04).unwrap_or(0.0),
            blur: self.effect.is_some(),
            up: self.bar_shift(now),
            hidden: self.bar_hidden() && self.bar_away.settled(now),
            shaded: crate::shade::on(&self.output),
        }
    }

    /// How far up the notch is drawn, out of its place.
    pub(super) fn notch_shift(&self, now: i64) -> f64 {
        let up = self.notch_away.value(now);
        if up <= 0.0 { 0.0 } else { up * (self.header() + self.body_lift(now) + self.depth.value(now).max(0.0) + 6.0).ceil() }
    }

    fn hide(&mut self, bar: Option<bool>, notch: Option<bool>) -> bool {
        let now = App::now();
        let mut turned = false;
        for (away, tween) in [(bar, &mut self.bar_away), (notch, &mut self.notch_away)] {
            let Some(away) = away else { continue };
            let to = if away { 1.0 } else { 0.0 };
            if tween.target() != to {
                tween.go(to, now, if away { 320 } else { motion::PANEL_OPEN_MS }, if away { motion::STANDARD } else { motion::SETTLE });
                turned = true;
            }
        }
        if turned {
            self.region = (0, 0, 0, 0);
            if let Some(st) = &self.strip {
                st.queue_draw();
            }
        }
        turned
    }
}

impl Notch {
    /// Draws the menu bar's shade on the wallpaper of `output`, `w` wide.
    pub fn draw_shade(&self, s: &gtk::Snapshot, output: &str, w: f64, now: i64) {
        let Ok(v) = self.0.try_borrow() else { return };
        if v.output == output && v.strip.is_some() {
            crate::strip::shade(s, &v.look(now), w, v.header());
        }
    }

    /// Follows the pointer over all of the surface, which reaches the screen's top edge even
    /// while everything is hidden.
    pub(super) fn wire_hiding(&self, host: &gtk::Widget) {
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&self.0);
        let near = move |x: f64| {
            if let Some(v) = weak.upgrade() {
                Notch(v).near(Some(x));
            }
        };
        let enter = near.clone();
        motion.connect_enter(move |_, x, _| enter(x));
        motion.connect_motion(move |_, x, _| near(x));
        let weak = Rc::downgrade(&self.0);
        motion.connect_leave(move |_| {
            if let Some(v) = weak.upgrade() {
                Notch(v).near(None);
            }
        });
        host.add_controller(motion);
        if let Some(st) = self.0.borrow().strip.as_ref() {
            let weak = Rc::downgrade(&self.0);
            st.on_hold(move || {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(v) = weak.upgrade() {
                        Notch(v).settle_away();
                    }
                });
            });
        }
    }

    /// The pointer is at `x` on the surface, or left it. While only the menu bar hides, the notch
    /// is still there to be used, and doesn't bring the bar with it.
    fn near(&self, x: Option<f64>) {
        {
            let Ok(mut v) = self.0.try_borrow_mut() else { return };
            let near = x.is_some_and(|x| {
                let half = v.w.target() / 2.0 + 8.0;
                v.near || v.app.wide() || v.app.prefs.borrow().menubar_hide == "all" || (x - CX - v.off() as f64).abs() > half
            });
            if v.near == near {
                return;
            }
            v.near = near;
        }
        self.settle_away();
    }

    /// Brings back at once what's to be seen, and hides what isn't in a moment.
    pub(super) fn settle_away(&self) {
        let turned = {
            let Ok(mut v) = self.0.try_borrow_mut() else { return };
            let to = v.away();
            let waits = to.bar && !v.bar_hidden() || to.notch && !v.notch_hidden();
            if waits && v.calm.is_none() {
                let weak = Rc::downgrade(&self.0);
                v.calm = Some(glib::timeout_add_local_once(Duration::from_millis(CALM_MS), move || {
                    let Some(v) = weak.upgrade() else { return };
                    let turned = {
                        let mut v = v.borrow_mut();
                        v.calm = None;
                        let to = v.away();
                        v.hide(Some(to.bar), Some(to.notch))
                    };
                    if turned {
                        Notch(v).kick();
                    }
                }));
            } else if !waits && let Some(id) = v.calm.take() {
                id.remove();
            }
            v.hide((!to.bar).then_some(false), (!to.notch).then_some(false))
        };
        if turned {
            self.kick();
        }
    }

    /// Opens what `f` does from the menu bar once that is there to open it from.
    pub(super) fn with_bar(&self, f: impl FnOnce() + 'static) {
        if !self.0.borrow().bar_hidden() {
            f();
            return;
        }
        self.0.borrow_mut().near = true;
        self.settle_away();
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(motion::PANEL_OPEN_MS as u64), move || {
            let Some(v) = weak.upgrade() else { return };
            f();
            // From here on it stays for what was opened, as it does for a click.
            v.borrow_mut().near = false;
            Notch(v).settle_away();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::Space;

    fn space(output: &str, active: bool, filled: bool, covered: bool) -> Space {
        Space { id: 1, idx: 1, output: output.into(), active, focused: active, filled, covered, tiled: false, full: false }
    }

    #[test]
    fn a_screen_is_empty_only_when_its_own_shown_workspace_has_no_windows() {
        let spaces = [space("A", true, false, false), space("A", false, true, false), space("B", true, true, false), space("C", true, false, true)];
        assert!(empty(&spaces, "A"));
        assert!(!empty(&spaces, "B"));
        // A scratchpad over an empty workspace is a window to be seen.
        assert!(!empty(&spaces, "C"));
        // Nothing known of the screen: nothing hides.
        assert!(!empty(&spaces, "D") && !empty(&[], "A"));
    }

    #[test]
    fn the_notch_hides_only_when_chosen_and_with_nothing_to_tell() {
        let (shown, bar, all) = (Away { bar: false, notch: false }, Away { bar: true, notch: false }, Away { bar: true, notch: true });
        assert_eq!(away("off", true, false, false, false), shown);
        assert_eq!(away("bar", true, false, false, false), bar);
        assert_eq!(away("all", true, false, false, false), all);
        // A notification, a call or an open notch stays while the bar beside it goes.
        assert_eq!(away("all", true, false, true, false), bar);
        assert_eq!(away("all", false, false, false, false), shown);
        assert_eq!(away("all", true, true, false, false), shown);
        // The full-width bar is one piece: it goes, or stays, as a whole.
        assert_eq!(away("bar", true, false, false, true), all);
        assert_eq!(away("bar", true, false, true, true), shown);
    }
}
