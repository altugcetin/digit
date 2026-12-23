//! What the words feel of the music, from the few bars `cava` hears it as.

/// The music right now. All of it is 0 when nothing is heard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Beat {
    /// There's music to follow.
    pub on: bool,
    /// How far to one side it has the words lean, -1 to 1: to the other with each beat.
    pub sway: f32,
    /// How fast it goes there, -1 to 1: the most halfway, when `sway` is about 0.
    pub go: f32,
    /// How loud this part of the song is against the rest of it, -1 to 1.
    pub heft: f32,
    /// How much of the bass, the voices and what's above them comes through, 0 to 1 each, against
    /// the most there has been of it.
    pub parts: [f32; 4],
}

/// Follows the bars, which come 30 times a second, for screens that draw more often.
#[derive(Default)]
pub struct Ear {
    /// When the last bars came, in microseconds, and when the first ones did.
    at: i64,
    since: i64,
    /// The bass, as it is and over the last second.
    bass: f32,
    usual_bass: f32,
    /// How loud it is, over the last seconds and over the last half minute.
    loud: f32,
    usual: f32,
    heft: f32,
    /// Where the words are, how fast they go, and the side they're on the way to.
    sway: (f32, f32),
    to: f32,
    turned: i64,
    /// The four parts of the sound, and the most there has been of each.
    parts: [(f32, f32); 4],
}

/// Bars that are later than this, in microseconds, are no longer waited for.
const LATE: i64 = 400_000;
/// The words stay on their way to a side for at least this long, however fast the drums are.
const SWING: i64 = 520_000;
/// Without a beat for this long, they come to rest.
const REST: i64 = 2_500_000;
/// How soon they get to where they're going.
const PULL: f32 = 4.6;
/// About the fastest they get, from one side to the other.
const FAST: f32 = 3.0;

/// Where something at `x` that goes at `v` is `secs` later, and how fast it goes then, drawn to
/// `to` by a spring that doesn't overshoot.
fn swing((x, v): (f32, f32), to: f32, secs: f32) -> (f32, f32) {
    let (a, b) = (x - to, v + PULL * (x - to));
    let left = (-PULL * secs).exp();
    (to + (a + b * secs) * left, (b - PULL * (a + b * secs)) * left)
}

impl Ear {
    /// Takes the bars, from the lowest to the highest, that came at `now`.
    pub fn hear(&mut self, bars: &[f64], now: i64) {
        let at = |i: usize| bars.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let (bass, level) = (at(0) * 0.65 + at(1) * 0.35, (0..5).map(at).sum::<f32>() / 5.0);
        if self.at == 0 || now - self.at > LATE * 4 {
            *self = Self { since: now, at: now, bass, usual_bass: bass, ..Self::default() };
        }
        let dt = ((now - self.at) as f32 / 1e6).clamp(0.0, 2.0);
        let toward = |v: &mut f32, to: f32, secs: f32| *v += (to - *v) * (1.0 - (-dt / secs).exp());
        self.sway = swing(self.sway, self.to, dt);
        let rise = bass - std::mem::replace(&mut self.bass, bass);
        toward(&mut self.usual_bass, bass, 0.9);
        // At first, the usual is what has been heard until now.
        let known = ((now - self.since) as f32 / 1e6).clamp(0.5, 25.0);
        toward(&mut self.loud, level, 1.8);
        toward(&mut self.usual, level, known);
        let heft = ((self.loud / self.usual.max(0.03) - 1.0) * 2.4).clamp(-1.0, 1.0) * (known / 6.0).min(1.0);
        toward(&mut self.heft, heft, 0.8);
        if rise > 0.09 && bass > self.usual_bass + 0.06 && now - self.turned > SWING {
            // A stronger beat takes them further.
            let far = (0.45 + rise * 1.2).min(1.0);
            (self.to, self.turned) = (if self.to > 0.0 { -far } else { far }, now);
        } else if now - self.turned > REST {
            self.to = 0.0;
        }
        for (i, (part, most)) in self.parts.iter_mut().enumerate() {
            let v = if i < 3 { at(i) } else { at(3).max(at(4)) };
            *most = (*most * (-dt / 14.0).exp()).max(v).max(0.12);
            // Up at once, and down slowly.
            let to = v / *most;
            toward(part, to, if to > *part { 0.06 } else { 0.38 });
        }
        self.at = now;
    }

    pub fn beat(&self, now: i64) -> Beat {
        let age = now - self.at;
        if self.at == 0 || age > LATE {
            return Beat::default();
        }
        // It dies away when the bars stop coming, rather than all at once.
        let there = 1.0 - ((age - LATE / 4) as f32 / (LATE as f32 * 0.75)).clamp(0.0, 1.0);
        let (sway, go) = swing(self.sway, self.to, age.max(0) as f32 / 1e6);
        Beat { on: true, sway: sway * there, go: (go / FAST).clamp(-1.0, 1.0) * there, heft: self.heft * there, parts: self.parts.map(|p| p.0 * there) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: i64 = 33_333;

    /// Hears `bars` for `secs` seconds from `at` on, 30 times a second. When it ends.
    fn play(ear: &mut Ear, at: i64, secs: f64, bars: impl Fn(usize) -> [f64; 5]) -> i64 {
        let n = (secs * 30.0) as usize;
        (0..n).for_each(|i| ear.hear(&bars(i), at + i as i64 * READ));
        at + n as i64 * READ
    }

    /// A drum every `every` readings.
    fn drum(every: usize) -> impl Fn(usize) -> [f64; 5] {
        move |i| if i % every < 3 { [0.9, 0.7, 0.3, 0.3, 0.3] } else { [0.2, 0.2, 0.3, 0.3, 0.3] }
    }

    #[test]
    fn the_words_sway_from_side_to_side_with_the_drums() {
        let mut ear = Ear::default();
        let mut at = play(&mut ear, 1_000_000, 4.0, |_| [0.3; 5]);
        assert_eq!(ear.beat(at).sway, 0.0);
        // Twice as fast as they'd follow, the drums turn them no more often than that.
        let mut last = 0.0f32;
        for every in [20, 9] {
            let (mut sides, mut most) = (0, 0.0f32);
            for i in 0..300 {
                ear.hear(&drum(every)(i), at);
                for part in 0..4 {
                    let x = ear.beat(at + part * READ / 4).sway;
                    // Smooth, also between two readings.
                    assert!((x - last).abs() < 0.04, "{last} {x}");
                    sides += (x * last < 0.0) as usize;
                    (last, most) = (x, most.max(x.abs()));
                }
                at += READ;
            }
            assert!((10..=19).contains(&sides) && most > 0.4 && most <= 1.0, "{sides} {most}");
        }
        let at = play(&mut ear, at, 5.0, |_| [0.3; 5]);
        assert!(ear.beat(at).sway.abs() < 0.01, "at rest without them");
    }

    #[test]
    fn a_loud_part_is_heavier_than_a_calm_one() {
        let mut ear = Ear::default();
        let at = play(&mut ear, 1_000_000, 30.0, |_| [0.4; 5]);
        assert!(ear.beat(at).heft.abs() < 0.1);
        let at = play(&mut ear, at, 5.0, |_| [0.8; 5]);
        assert!(ear.beat(at).heft > 0.6, "{:?}", ear.beat(at));
        let at = play(&mut ear, at, 8.0, |_| [0.1; 5]);
        assert!(ear.beat(at).heft < -0.6, "{:?}", ear.beat(at));
    }

    #[test]
    fn each_part_of_the_sound_is_heard_by_itself() {
        let mut ear = Ear::default();
        let at = play(&mut ear, 1_000_000, 4.0, |i| [if i % 15 < 3 { 0.8 } else { 0.1 }, 0.0, 0.3, 0.0, 0.02]);
        let [bass, low, voice, high] = ear.beat(at).parts;
        assert!(low < 0.01 && voice > 0.95 && high < 0.2 && (0.1..1.0).contains(&bass), "{:?}", ear.beat(at));
        // A drum is louder than what's between two of them.
        let hit = play(&mut ear, at, 0.1, |_| [0.8, 0.0, 0.3, 0.0, 0.02]);
        assert!(ear.beat(hit).parts[0] > bass + 0.2);
    }

    #[test]
    fn nothing_moves_when_nothing_is_heard() {
        let mut ear = Ear::default();
        assert_eq!(ear.beat(5_000_000), Beat::default());
        let at = play(&mut ear, 1_000_000, 2.0, |_| [0.5; 5]);
        assert!(ear.beat(at).on);
        assert_eq!(ear.beat(at + LATE + 1), Beat::default());
    }
}
