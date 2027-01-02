//! The menu bar, and with it the notch if so chosen, slides up out of sight: always, while windows
//! are open, or over an empty desktop (see `kit::barhide`). Resting the pointer at the screen's top
//! edge brings back the part it's at, the bar's left or right or the notch, for as long as it stays.

use super::*;
use kit::barhide::{Hide, Mode};

/// How much of the top edge the pointer comes back through.
pub(super) const EDGE_PX: i32 = 2;
/// How long nothing keeps a part there before it hides.
const CALM_MS: u64 = 450;
/// How long the pointer rests at the edge over a window before a part comes back: on its way to
/// a tab or a title bar it only passes.
const REST_MS: u64 = 150;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Part {
    Left,
    Middle,
    Right,
}

const SIDES: [Part; 2] = [Part::Left, Part::Right];

/// The part of a bar `span` wide at `x`: the middle is what the bar leaves the notch.
fn part(x: f64, span: f64) -> Part {
    let half = WIDTH.min(span * 0.36) / 2.0;
    if (x - span / 2.0).abs() <= half { Part::Middle } else if x < span / 2.0 { Part::Left } else { Part::Right }
}

/// What the screen shows, as far as is known.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shows {
    Unknown,
    Desktop,
    Windows,
}

/// What hides: the left and right of the menu bar, and the notch.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Away {
    bar: [bool; 2],
    notch: bool,
}

const SHOWN: Away = Away { bar: [false; 2], notch: false };

/// Whether `mode` hides anything over what the screen shows.
fn hides(mode: Mode, shows: Shows) -> bool {
    match mode {
        Mode::On => false,
        Mode::Autohide => true,
        Mode::Smart => shows == Shows::Windows,
        Mode::Empty => shows == Shows::Desktop,
    }
}

/// Whether what the notch shows is there for a moment, and to be seen.
fn passing(head: &Head) -> bool {
    match head {
        Head::Idle(_) | Head::Call => false,
        Head::Open | Head::Peek(_) => true,
    }
}

/// `near`: the part the pointer is on; `held`: the one something opened from is open; `busy`: the
/// notch is used, or tells of something for a moment; `one`: the notch and the bar are one piece.
fn away(hide: Hide, shows: Shows, near: Option<Part>, held: Option<Part>, busy: bool, one: bool) -> Away {
    if !hides(hide.mode, shows) {
        return SHOWN;
    }
    if one {
        let gone = near.is_none() && held.is_none() && !busy;
        return Away { bar: [gone; 2], notch: gone };
    }
    let kept = |p: Part| near == Some(p) || held == Some(p);
    Away { bar: SIDES.map(|p| !kept(p)), notch: hide.notch && !busy && !kept(Part::Middle) }
}

/// Whether the screen `output` shows a workspace, and no window on it.
fn empty(spaces: &[crate::compositor::Space], output: &str) -> bool {
    let mut shown = spaces.iter().filter(|s| s.output == output && s.active).peekable();
    shown.peek().is_some() && shown.all(|s| !s.filled && !s.covered)
}

impl View {
    /// Whether the desktop itself is what this screen shows, so the menu bar has its menus.
    pub(super) fn bare(&self) -> bool {
        empty(&self.app.spaces.borrow(), &self.output)
    }

    fn shows(&self) -> Shows {
        let spaces = self.app.spaces.borrow();
        if !spaces.iter().any(|s| s.output == self.output && s.active) {
            Shows::Unknown
        } else if empty(&spaces, &self.output) {
            Shows::Desktop
        } else {
            Shows::Windows
        }
    }

    /// Whether the bar hides over what the screen shows now, but for what keeps it there.
    fn hides(&self) -> bool {
        self.app.dock() == Dock::Screen && !crate::intro::playing() && hides(self.app.prefs.borrow().bar_hide.mode, self.shows())
    }

    fn away(&self) -> Away {
        if !self.hides() {
            return SHOWN;
        }
        let held = self.strip.as_ref().and_then(|s| s.held()).map(|z| SIDES[z.side()]);
        // Only what passes by itself or is being used: a call, the microphone or a recording can
        // go on for hours, and is told of as it starts.
        let busy = self.open || self.dropping || self.pill.showing() || passing(&self.want);
        away(self.app.prefs.borrow().bar_hide, self.shows(), self.near, held, busy, self.app.wide())
    }

    /// Whether the bar's sides have a piece of their own under them: when chosen, and for what
    /// comes back over windows, or beside glass that isn't there.
    fn carded(&self) -> bool {
        let prefs = self.app.prefs.borrow();
        let over = prefs.bar_hide.frees(false) && self.shows() != Shows::Desktop;
        prefs.bar_solid || !self.app.wide() && self.hides() && (over || self.glassy())
    }

    pub(super) fn bar_hidden(&self, side: usize) -> bool {
        self.bar_away[side].target() > 0.5
    }

    pub(super) fn notch_hidden(&self) -> bool {
        self.notch_away.target() > 0.5
    }

    /// Whether `part` is out of sight, and can come back.
    fn hidden(&self, part: Part) -> bool {
        match part {
            _ if self.app.wide() => self.notch_hidden(),
            Part::Left => self.bar_hidden(0),
            Part::Middle => self.notch_hidden(),
            Part::Right => self.bar_hidden(1),
        }
    }

    /// How far up a side of the menu bar is drawn, out of its place.
    fn bar_shift(&self, side: usize, now: i64) -> f64 {
        // On a clear bar the pills sit a little lower, and a piece of its own has coves below it.
        self.bar_away[side].value(now) * (self.band(now) + 16.0)
    }

    /// How far the bar's left and right take the pointer in from the screen's sides, or -1 for all
    /// of the bar, while it has no reason to hide.
    pub(super) fn bar_ends(&self) -> [i32; 2] {
        if !self.hides() {
            return [-1; 2];
        }
        if self.app.wide() {
            return if self.bar_hidden(0) { [0; 2] } else { [-1; 2] };
        }
        let Some([left, right]) = self.strip.as_ref().and_then(|s| s.cards()) else { return [0; 2] };
        let reach = [left.0 + left.2, self.span as f64 - right.0];
        [0, 1].map(|i| if self.bar_hidden(i) { 0 } else { reach[i].ceil().clamp(0.0, self.span as f64 / 2.0) as i32 })
    }

    /// Where the glass under the bar is, for the blur.
    pub(super) fn glass_panes(&self, now: i64) -> Vec<(i32, i32, i32, i32)> {
        let h = [0, 1].map(|i| if self.card[i].value(now) > 0.5 { 0 } else { (self.band(now) - self.bar_shift(i, now)).round() as i32 });
        let half = self.span / 2;
        let panes = if h[0] == h[1] { vec![(0, 0, self.span, h[0])] } else { vec![(0, 0, half, h[0]), (half, 0, self.span - half, h[1])] };
        panes.into_iter().filter(|p| p.3 > 0).collect()
    }

    /// Where the bar's pieces of its own are, for the blur.
    pub(super) fn card_panes(&self, now: i64) -> Vec<(i32, i32, i32, i32)> {
        let Some(cards) = self.strip.as_ref().and_then(|s| s.cards()).filter(|_| !self.app.wide()) else { return Vec::new() };
        let mut panes = Vec::new();
        for (i, (x, y, w, h)) in cards.into_iter().enumerate() {
            if self.card[i].value(now) <= 0.5 || self.bar_away[i].value(now) > 0.98 {
                continue;
            }
            // In the corner it's round on one side only: the other goes on past the screen's edge.
            let round = crate::metrics::scaled(if self.app.floating() { h / 2.0 } else { 14.0 }, self.app.notch_round(), h);
            let (x, w) = if self.app.floating() { (x, w) } else { (if i == 0 { x - round } else { x }, w + round) };
            let top = y - self.bar_shift(i, now).round();
            panes.extend(shape::rows(x + w / 2.0, top, w, h, round, 0.0, 0.0).into_iter().filter_map(|(x, y, w, h)| {
                let (l, r) = (x.max(0), (x + w).min(self.span));
                (r > l).then_some((l, y, r - l, h))
            }));
        }
        panes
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
            // On the wallpaper it stays there; drawn over the windows, it goes with the bar.
            shadow: self.shadow.value(now).clamp(0.0, 1.0) * if self.shows() == Shows::Windows && !crate::shade::on(&self.output) { 1.0 - self.bar_away.iter().chain(&self.card).map(|t| t.value(now)).fold(0.0, f64::max) } else { 1.0 },
            luma: self.app.wallpapers.top_luma(&self.output, 0.04).unwrap_or(0.0),
            blur: self.effect.is_some(),
            up: [0, 1].map(|i| self.bar_shift(i, now)),
            gone: [0, 1].map(|i| self.bar_hidden(i) && self.bar_away[i].settled(now)),
            card: [0, 1].map(|i| self.card[i].value(now).clamp(0.0, 1.0)),
            shaded: crate::shade::on(&self.output),
            bare: self.bare(),
        }
    }

    /// How far up the notch is drawn, out of its place.
    pub(super) fn notch_shift(&self, now: i64) -> f64 {
        let up = self.notch_away.value(now);
        if up <= 0.0 { 0.0 } else { up * (self.header() + self.body_lift(now) + self.depth.value(now).max(0.0) + 6.0).ceil() }
    }

    /// Slides away what of `to` is away when `gone`, else back what isn't.
    fn hide(&mut self, to: Away, gone: bool) -> bool {
        let now = App::now();
        let mut turned = false;
        let carded = self.carded();
        for (i, card) in self.card.iter_mut().enumerate() {
            // What goes keeps what it lies on; what comes back has it from the start.
            if to.bar[i] {
                continue;
            }
            let on = if carded { 1.0 } else { 0.0 };
            if self.bar_away[i].target() > 0.5 && self.bar_away[i].settled(now) {
                card.set(on);
            } else if card.target() != on {
                card.go(on, now, 200, motion::STANDARD);
                turned = true;
            }
        }
        let [left, right] = &mut self.bar_away;
        for (away, tween) in [(to.bar[0], left), (to.bar[1], right), (to.notch, &mut self.notch_away)] {
            if away != gone {
                continue;
            }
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
    /// Draws the menu bar's shade on the wallpaper of `output`, `w` wide and as strong as `k`.
    pub fn draw_shade(&self, s: &gtk::Snapshot, output: &str, w: f64, k: f64, now: i64) {
        let Ok(v) = self.0.try_borrow() else { return };
        if v.output == output && v.strip.is_some() {
            let mut look = v.look(now);
            look.shadow *= k;
            crate::strip::shade(s, &look, w, v.header());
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

    /// The pointer is at `x` on the surface, or left it. A part that's there it keeps there at
    /// once; a hidden one comes back after a moment, unless only the desktop is under it.
    fn near(&self, x: Option<f64>) {
        {
            let Ok(mut v) = self.0.try_borrow_mut() else { return };
            let at = x.map(|x| part(x, v.span.max(WIDTH as i32) as f64));
            if v.aim.as_ref().map(|(p, _)| *p) == at && at.is_some() {
                return;
            }
            if let Some((_, id)) = v.aim.take() {
                id.remove();
            }
            if v.near == at {
                return;
            }
            v.near = at;
            if let Some(p) = at && v.hidden(p) && v.shows() != Shows::Desktop {
                v.near = None;
                let weak = Rc::downgrade(&self.0);
                let id = glib::timeout_add_local_once(Duration::from_millis(REST_MS), move || {
                    let Some(v) = weak.upgrade() else { return };
                    {
                        let mut v = v.borrow_mut();
                        v.aim = None;
                        v.near = Some(p);
                    }
                    Notch(v).settle_away();
                });
                v.aim = Some((p, id));
            }
        }
        self.settle_away();
    }

    /// Brings back at once what's to be seen, and hides what isn't in a moment.
    pub(super) fn settle_away(&self) {
        let turned = {
            let Ok(mut v) = self.0.try_borrow_mut() else { return };
            let to = v.away();
            let waits = (0..2).any(|i| to.bar[i] && !v.bar_hidden(i)) || to.notch && !v.notch_hidden();
            if waits && v.calm.is_none() {
                let weak = Rc::downgrade(&self.0);
                v.calm = Some(glib::timeout_add_local_once(Duration::from_millis(CALM_MS), move || {
                    let Some(v) = weak.upgrade() else { return };
                    let turned = {
                        let mut v = v.borrow_mut();
                        v.calm = None;
                        let to = v.away();
                        v.hide(to, true)
                    };
                    if turned {
                        Notch(v).kick();
                    }
                }));
            } else if !waits && let Some(id) = v.calm.take() {
                id.remove();
            }
            v.hide(to, false)
        };
        if turned {
            self.kick();
        }
    }

    /// Opens what `f` does from `zone` of the menu bar once that is there to open it from.
    pub(super) fn with_bar(&self, zone: crate::strip::Zone, f: impl FnOnce() + 'static) {
        if !self.0.borrow().bar_hidden(zone.side()) {
            f();
            return;
        }
        self.0.borrow_mut().near = Some(SIDES[zone.side()]);
        self.settle_away();
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(motion::paced(motion::PANEL_OPEN_MS) as u64), move || {
            let Some(v) = weak.upgrade() else { return };
            f();
            // From here on it stays for what was opened, as it does for a click.
            v.borrow_mut().near = None;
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
    fn each_mode_hides_over_what_it_says_and_never_over_what_isnt_known() {
        use Shows::*;
        assert_eq!([Unknown, Desktop, Windows].map(|s| hides(Mode::On, s)), [false, false, false]);
        assert_eq!([Unknown, Desktop, Windows].map(|s| hides(Mode::Autohide, s)), [true, true, true]);
        assert_eq!([Unknown, Desktop, Windows].map(|s| hides(Mode::Smart, s)), [false, false, true]);
        assert_eq!([Unknown, Desktop, Windows].map(|s| hides(Mode::Empty, s)), [false, true, false]);
    }

    #[test]
    fn the_pointer_and_an_open_menu_each_keep_their_own_part() {
        let hide = |what| Hide::new("autohide", what);
        let to = |near, held, busy| away(hide("all"), Shows::Windows, near, held, busy, false);
        assert_eq!(to(None, None, false), Away { bar: [true; 2], notch: true });
        assert_eq!(to(Some(Part::Left), None, false), Away { bar: [false, true], notch: true });
        assert_eq!(to(Some(Part::Middle), None, false), Away { bar: [true; 2], notch: false });
        assert_eq!(to(Some(Part::Right), Some(Part::Left), false), Away { bar: [false; 2], notch: true });
        // A notification or an open notch stays while the bar beside it goes.
        assert_eq!(to(None, None, true), Away { bar: [true; 2], notch: false });
        assert_eq!(away(hide("bar"), Shows::Windows, None, None, false, false), Away { bar: [true; 2], notch: false });
    }

    #[test]
    fn a_call_or_music_goes_with_the_notch_and_a_notice_brings_it_back() {
        assert!(!passing(&Head::Call) && !passing(&Head::Idle(true)));
        assert!(passing(&Head::Open) && passing(&Head::Peek(crate::app::Peek::Note { text: "Saved".into() })));
    }

    #[test]
    fn the_full_width_bar_goes_or_stays_as_a_whole() {
        let to = |near, busy| away(Hide::new("empty", "bar"), Shows::Desktop, near, None, busy, true);
        assert_eq!(to(None, false), Away { bar: [true; 2], notch: true });
        assert_eq!(to(Some(Part::Right), false), SHOWN);
        assert_eq!(to(None, true), SHOWN);
    }

    #[test]
    fn the_top_edge_is_split_around_the_notch() {
        assert_eq!([0.0, 700.0, 960.0, 1300.0, 1919.0].map(|x| part(x, 1920.0)), [Part::Left, Part::Middle, Part::Middle, Part::Middle, Part::Right]);
        assert_eq!(part(500.0, 1920.0), Part::Left);
    }
}
