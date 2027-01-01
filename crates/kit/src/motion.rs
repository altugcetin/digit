use std::cell::Cell;

/// What Settings can turn off on its own. The rest of the motion has settings from before, which
/// their readers ask for themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Buttons,
    DockClicks,
    DockLaunch,
    DockGlide,
    Notifications,
    AppGrid,
    Folders,
    Screenshot,
}

impl Part {
    pub const ALL: [Part; 8] = [Part::Buttons, Part::DockClicks, Part::DockLaunch, Part::DockGlide, Part::Notifications, Part::AppGrid, Part::Folders, Part::Screenshot];

    /// Its setting, which is on unless it's turned off.
    pub fn key(self) -> &'static str {
        match self {
            Part::Buttons => "button_motion",
            Part::DockClicks => "dock_click_motion",
            Part::DockLaunch => "dock_launch_motion",
            Part::DockGlide => "dock_glide_motion",
            Part::Notifications => "notification_motion",
            Part::AppGrid => "appgrid_motion",
            Part::Folders => "folder_motion",
            Part::Screenshot => "snap_motion",
        }
    }

    pub fn chosen(self, prefs: &toml::Table) -> bool {
        crate::prefs::flag(prefs, self.key(), true)
    }

    fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// Whether `part` moves: its own setting, and Reduce motion over it.
pub fn on(part: Part) -> bool {
    !reduced() && OFF.get() & part.bit() == 0
}

fn off(prefs: &toml::Table) -> u32 {
    Part::ALL.into_iter().filter(|p| !p.chosen(prefs)).map(Part::bit).sum()
}

thread_local! {
    /// The parts that are turned off.
    static OFF: Cell<u32> = const { Cell::new(0) };
    static LOADED: Cell<bool> = const { Cell::new(false) };
    static SPEED: Cell<Speed> = const { Cell::new(Speed::Normal) };
    static POLICY: Cell<(bool, u64)> = const { Cell::new((false, 0)) };
}

/// The process motion policy. Worker threads resolve the same preference without GTK access.
pub fn reduced() -> bool {
    if !LOADED.get() { refresh(); }
    POLICY.get().0
}

/// Read the effective master and apply it live. Returns whether the policy changed.
pub fn refresh() -> bool {
    let prefs = crate::prefs::read();
    OFF.set(off(&prefs));
    SPEED.set(Speed::read(&prefs));
    let on = crate::effects::effective(&prefs, "reduce_motion", crate::effects::software());
    let changed = POLICY.get().0 != on;
    apply(on);
    changed
}

/// How fast everything moves: Settings > Appearance > Animation speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speed {
    Relaxed,
    Normal,
    Fast,
}

impl Speed {
    pub const KEY: &str = "animation_speed";
    /// The setting's values and their names, in order.
    pub const ALL: [(&str, &str); 3] = [("relaxed", "Relaxed"), ("normal", "Normal"), ("fast", "Fast")];

    pub fn read(prefs: &toml::Table) -> Self {
        match crate::prefs::text(prefs, Self::KEY, "normal").as_str() {
            "relaxed" => Self::Relaxed,
            "fast" => Self::Fast,
            _ => Self::Normal,
        }
    }

    /// The setting's value.
    pub fn value(self) -> &'static str {
        Self::ALL[self as usize].0
    }

    /// How long motion takes that usually takes `ms`. What answers the hand, like a button that
    /// lights up, keeps its time: slower it would only feel late, and it's hardly seen faster.
    /// From there on up to what opens and moves it's more and more relaxed or fast, and what is
    /// long already doesn't get much longer.
    pub fn takes(self, ms: f64) -> f64 {
        let on_the_way = |from: f64, to: f64| ((ms - from) / (to - from)).clamp(0.0, 1.0);
        match self {
            Self::Relaxed => ms + (ms * 0.25 * on_the_way(160.0, 320.0)).min(170.0),
            Self::Normal => ms,
            Self::Fast => ms * (1.0 - 0.3 * on_the_way(90.0, 200.0)),
        }
    }
}

fn speed() -> Speed {
    if !LOADED.get() { refresh(); }
    SPEED.get()
}

/// How many ms something takes at the chosen speed that usually takes `ms`. Tweens see to it
/// themselves; this is for other motion, and for what waits until motion is over.
pub fn paced(ms: i64) -> i64 {
    speed().takes(ms as f64).round() as i64
}

/// The same in µs.
pub fn paced_us(us: i64) -> i64 {
    (speed().takes(us as f64 / 1000.0) * 1000.0).round() as i64
}

/// How far motion that usually takes `span` µs and began at `start` is by `now`, in its usual
/// time.
pub fn since(start: i64, now: i64, span: i64) -> i64 {
    ((now - start) as f64 * span as f64 / paced_us(span) as f64).round() as i64
}

/// A style sheet with its transitions at the chosen speed.
pub fn css(sheet: String) -> String {
    if speed() == Speed::Normal { return sheet; }
    let mut out = String::with_capacity(sheet.len());
    let mut rest = sheet.as_str();
    while let Some(at) = rest.find("ms") {
        let digits = rest[..at].bytes().rev().take_while(u8::is_ascii_digit).count();
        let (before, number) = rest[..at].split_at(at - digits);
        out.push_str(before);
        match number.parse() {
            Ok(ms) => out.push_str(&paced(ms).to_string()),
            Err(_) => out.push_str(number),
        }
        out.push_str("ms");
        rest = &rest[at + 2..];
    }
    out + rest
}

pub fn automatic() -> bool {
    crate::prefs::read().get("reduce_motion").and_then(toml::Value::as_bool).is_none() && crate::effects::software()
}

pub fn enabled(stored: bool) -> bool {
    child_enabled(stored, reduced())
}

fn child_enabled(stored: bool, master: bool) -> bool {
    stored && !master
}

pub fn apply(reduce: bool) {
    LOADED.set(true);
    let (before, generation) = POLICY.get();
    if before == reduce {
        return;
    }
    // An in-flight tween stays settled if motion is turned back on.
    POLICY.set((reduce, generation + u64::from(reduce)));
    if !gtk::is_initialized_main_thread() { return; }
    if let Some(settings) = gtk::Settings::default() {
        if reduce {
            settings.set_gtk_enable_animations(false);
            settings.set_gtk_cursor_blink(false);
        } else {
            settings.reset_property("gtk-enable-animations");
            settings.reset_property("gtk-cursor-blink");
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Curve {
    Cubic(f64, f64, f64, f64),
    /// Decay and damped angular frequency over one transition. Zero frequency is critical damping.
    Spring { decay: f64, frequency: f64 },
}

pub const SETTLE: Curve = Curve::new(0.16, 1.0, 0.3, 1.0);
pub const LEAVE: Curve = Curve::new(0.4, 0.0, 0.9, 0.6);
pub const PANEL_OPEN_MS: i64 = 420;
pub const PANEL_CLOSE_MS: i64 = 240;
pub const DIALOG_OPEN_MS: i64 = 260;
pub const DIALOG_CLOSE_MS: i64 = 150;
pub const HOVER_IN_MS: i64 = 160;
pub const HOVER_OUT_MS: i64 = 280;

pub const EMPHASIZED_DECEL: Curve = Curve::new(0.05, 0.7, 0.1, 1.0);
// From rest these overshoot by 4% and 1.4% respectively. Returns need no bounce.
pub const FAST_SPATIAL: Curve = Curve::Spring { decay: 7.5, frequency: 7.3 };
pub const DEFAULT_SPATIAL: Curve = Curve::Spring { decay: 7.6, frequency: 5.6 };
pub const RETURN_SPATIAL: Curve = Curve::Spring { decay: 9.0, frequency: 0.0 };
pub const FAST_EFFECTS: Curve = Curve::new(0.31, 0.94, 0.34, 1.0);
pub const STANDARD: Curve = Curve::new(0.2, 0.0, 0.0, 1.0);
pub const IN_OUT_CUBIC: Curve = Curve::new(0.65, 0.0, 0.35, 1.0);
/// Sets off gently and settles gently, for what crosses much of the screen.
pub const GENTLE: Curve = Curve::new(0.33, 0.0, 0.15, 1.0);
pub const REVEAL: Curve = Curve::new(0.45, 0.0, 0.15, 1.0);

impl Curve {
    pub const fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self::Cubic(x1, y1, x2, y2)
    }

    fn axis(a: f64, b: f64, t: f64) -> f64 {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    }

    fn slope(a: f64, b: f64, t: f64) -> f64 {
        let u = 1.0 - t;
        3.0 * u * u * a + 6.0 * u * t * (b - a) + 3.0 * t * t * (1.0 - b)
    }

    pub fn at(&self, x: f64) -> f64 {
        self.sample(x, 0.0, 1.0, 0.0)
    }

    fn sample(&self, x: f64, from: f64, to: f64, velocity: f64) -> f64 {
        if x <= 0.0 { return from; }
        if x >= 1.0 { return to; }
        let (x1, y1, x2, y2) = match *self {
            Self::Cubic(x1, y1, x2, y2) => (x1, y1, x2, y2),
            Self::Spring { decay, frequency } => {
                // Closed form, independent of refresh rate. Velocity is in units per span.
                let offset = from - to;
                let slope = velocity + decay * offset;
                let displacement = if frequency == 0.0 {
                    offset + slope * x
                } else {
                    let (sin, cos) = (frequency * x).sin_cos();
                    offset * cos + slope * sin / frequency
                };
                // Remove the last subpixel tail smoothly by the scheduled end.
                let tail = ((1.0 - x) * 4.0).min(1.0);
                return to + displacement * (-decay * x).exp() * tail * tail * (3.0 - 2.0 * tail);
            }
        };
        let mut t = x;
        for _ in 0..8 {
            let d = Self::slope(x1, x2, t);
            if d.abs() < 1e-6 {
                break;
            }
            t -= (Self::axis(x1, x2, t) - x) / d;
        }
        if !(0.0..=1.0).contains(&t) || (Self::axis(x1, x2, t) - x).abs() > 1e-4 {
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..30 {
                t = (lo + hi) / 2.0;
                if Self::axis(x1, x2, t) < x { lo = t } else { hi = t }
            }
        }
        from + (to - from) * Self::axis(y1, y2, t)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f64,
    to: f64,
    start: i64,
    span: i64,
    curve: Curve,
    velocity: f64,
    generation: u64,
}

impl Tween {
    pub fn still(v: f64) -> Self {
        Self { from: v, to: v, start: 0, span: 0, curve: STANDARD, velocity: 0.0, generation: 0 }
    }

    pub fn value(&self, now: i64) -> f64 {
        if self.settled(now) {
            return self.to;
        }
        let x = (now - self.start).max(0) as f64 / self.span as f64;
        self.curve.sample(x, self.from, self.to, self.velocity)
    }

    pub fn target(&self) -> f64 {
        self.to
    }

    pub fn left_ms(&self, now: i64) -> i64 {
        if self.settled(now) { 0 } else { (self.start + self.span - now) / 1000 }
    }

    pub fn settled(&self, now: i64) -> bool {
        self.span <= 0 || now >= self.start + self.span || self.generation != POLICY.get().1
    }

    pub fn go(&mut self, to: f64, now: i64, ms: i64, curve: Curve) {
        if reduced() {
            self.set(to);
            return;
        }
        if (to - self.to).abs() < 1e-6 {
            return;
        }
        let from = self.value(now);
        let span = paced_us(ms * 1000);
        // Sample only when retargeting, never per frame. Keep this short enough
        // to carry momentum across very different outgoing and incoming durations.
        self.velocity = if matches!(curve, Curve::Spring { .. }) && !self.settled(now) && now > self.start {
            let dt = (now - self.start).min(100);
            (from - self.value(now - dt)) * span as f64 / dt as f64
        } else { 0.0 };
        self.from = from;
        self.to = to;
        self.start = now;
        self.span = span;
        self.curve = curve;
        self.generation = POLICY.get().1;
    }

    pub fn after(&mut self, to: f64, now: i64, delay_ms: i64, ms: i64, curve: Curve) {
        self.at(to, now, now + paced_us(delay_ms * 1000), ms, curve);
    }

    /// Sets off at `start`, which is the time itself, not a usual one.
    pub fn at(&mut self, to: f64, now: i64, start: i64, ms: i64, curve: Curve) {
        if reduced() {
            self.set(to);
            return;
        }
        self.from = self.value(now);
        self.to = to;
        self.velocity = 0.0;
        self.start = start;
        self.span = paced_us(ms * 1000);
        self.curve = curve;
        self.generation = POLICY.get().1;
    }

    pub fn set(&mut self, v: f64) {
        *self = Self::still(v);
    }

    /// Goes on as it was, `by` further along: what it counts from moved.
    pub fn shift(&mut self, by: f64) {
        self.from += by;
        self.to += by;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn springs_settle_on_time_and_keep_velocity_on_reversal() {
        apply(false);
        for (curve, expected) in [(FAST_SPATIAL, 1.040), (DEFAULT_SPATIAL, 1.014), (RETURN_SPATIAL, 1.0)] {
            let peak = (0..=1000).map(|i| curve.at(i as f64 / 1000.0)).fold(0.0, f64::max);
            assert!((peak - expected).abs() < 0.001);
            let mut t = Tween::still(0.0);
            t.go(200.0, 0, 350, curve);
            let at = t.value(60_000);
            let before = at - t.value(59_900);
            t.go(0.0, 60_000, 450, RETURN_SPATIAL);
            assert_eq!(t.value(60_000), at);
            assert!((t.value(60_100) - at - before).abs() < 0.002);
            assert!(t.value(509_999).abs() < 1e-6);
            assert_eq!(t.value(510_000), 0.0);
        }
    }

    #[test]
    fn the_speed_leaves_answers_alone_and_long_motion_bearable() {
        let of = |value: &str| Speed::read(&format!("animation_speed = '{value}'").parse().unwrap());
        for (value, _) in Speed::ALL { assert_eq!(of(value).value(), value); }
        assert_eq!((of("sideways"), Speed::read(&toml::Table::new())), (Speed::Normal, Speed::Normal));
        assert_eq!([90.0, HOVER_IN_MS as f64, 420.0, 1400.0].map(|ms| Speed::Relaxed.takes(ms)), [90.0, 160.0, 525.0, 1570.0]);
        assert_eq!([90.0, 200.0, 420.0, 1400.0].map(|ms| Speed::Fast.takes(ms).round()), [90.0, 140.0, 294.0, 980.0]);
        for speed in [Speed::Relaxed, Speed::Normal, Speed::Fast] {
            for ms in 1..3000 {
                assert!(speed.takes(ms as f64) < speed.takes(ms as f64 + 1.0), "what takes longer still does: {speed:?} {ms}");
            }
        }
    }

    #[test]
    fn everything_takes_its_time_at_the_chosen_speed() {
        apply(false);
        let sheet = || "a { transition: color 400ms ease, margin 90ms; } .items { margin: 4px; } b { opacity: 1; }".to_string();
        assert_eq!(css(sheet()), sheet());
        for (speed, ms) in [(Speed::Relaxed, 500), (Speed::Fast, 280)] {
            SPEED.set(speed);
            let (mut t, mut later, mut at) = (Tween::still(0.0), Tween::still(0.0), Tween::still(0.0));
            t.go(1.0, 0, 400, STANDARD);
            later.after(1.0, 0, 400, 400, STANDARD);
            at.at(1.0, 0, 400_000, 400, STANDARD);
            assert!(!t.settled(ms * 1000 - 1) && t.settled(ms * 1000) && later.value(ms * 1000) == 0.0 && later.settled(2 * ms * 1000));
            assert!(at.value(400_000) == 0.0 && at.settled(400_000 + ms * 1000), "a time that is given is kept");
            assert!((t.value(ms * 500) - STANDARD.at(0.5)).abs() < 0.01, "the same way, only slower or faster");
            assert_eq!((paced(400), paced_us(400_000), since(1_000, 1_000 + ms * 500, 400_000)), (ms, ms * 1000, 200_000));
            assert!(css(sheet()).contains(&format!("color {ms}ms ease, margin 90ms")) && css(sheet()).ends_with("} .items { margin: 4px; } b { opacity: 1; }"));
        }
        SPEED.set(Speed::Normal);
    }

    #[test]
    fn parts_move_unless_they_are_turned_off_one_by_one() {
        assert_eq!(off(&toml::Table::new()), 0);
        let mut keys = std::collections::HashSet::new();
        for part in Part::ALL {
            assert!(keys.insert(part.key()));
            let prefs: toml::Table = format!("{} = false", part.key()).parse().unwrap();
            assert_eq!(off(&prefs), part.bit());
            assert!(Part::ALL.into_iter().all(|p| p.chosen(&prefs) == (p != part)));
        }
    }


    #[test]
    fn masters_honor_explicit_values_and_software_defaults_independently() {
        for software in [false, true] {
            for key in ["reduce_motion", "reduced_effects"] {
                let mut t = toml::Table::new();
                assert_eq!(crate::effects::effective(&t, key, software), software);
                for stored in [false, true] {
                    t.insert(key.into(), stored.into());
                    assert_eq!(crate::effects::effective(&t, key, software), stored);
                }
            }
            for motion in [false, true] {
                let mut t = toml::Table::new();
                t.insert("reduce_motion".into(), motion.into());
                for effects in [false, true] {
                    t.insert("reduced_effects".into(), effects.into());
                    assert_eq!(crate::effects::effective(&t, "reduce_motion", software), motion);
                    assert_eq!(crate::effects::effective(&t, "reduced_effects", software), effects);
                }
            }
        }
    }

    #[test]
    fn turning_motion_back_on_allows_new_tweens_without_resuming_old_ones() {
        apply(false);
        let mut tween = Tween::still(0.0);
        tween.go(1.0, 1_000, 100, STANDARD);
        assert!(!tween.settled(2_000));
        apply(true);
        assert_eq!(tween.value(2_000), 1.0);
        apply(false);
        assert_eq!(tween.value(2_000), 1.0);
        tween.go(2.0, 2_000, 100, STANDARD);
        assert!(!tween.settled(3_000));
        assert!(tween.value(3_000) < 2.0);
    }

    #[test]
    fn children_resume_their_stored_value_after_the_master_is_off() {
        for stored in [false, true] {
            assert!(!child_enabled(stored, true));
            assert_eq!(child_enabled(stored, false), stored);
        }
    }
}
