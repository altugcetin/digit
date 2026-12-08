//! Control Center's system history, under the System rings: the chosen ring's load (CPU,
//! memory, GPU or temperature) over the last ten minutes or hour, with its average and peak.
//! Clicking a ring opens it, clicking it again closes it, and another ring shows that instead.

use super::{Control, Hit, State};
use crate::chart::{self, Colors, Look, View};
use crate::syschart::{SPANS, view};
use crate::sysmon::Reading;
use gtk::{glib, prelude::*};
use kit::motion::{Curve, Tween};

const OPEN: Curve = Curve::new(0.16, 1.0, 0.3, 1.0);
const SHUT: Curve = Curve::new(0.4, 0.0, 0.9, 0.6);

pub(super) struct Usage {
    /// The ring whose history shows: 0 CPU, 1 memory, 2 GPU, 3 temperature.
    pub(super) open: Option<usize>,
    pub(super) reveal: Tween,
    /// The line drawing in from the left as the card opens or shows another ring or span.
    pub(super) drawn: Tween,
    /// The last hour rather than the last ten minutes.
    pub(super) hour: bool,
}

impl Default for Usage {
    fn default() -> Self {
        Self { open: None, reveal: Tween::still(0.0), drawn: Tween::still(1.0), hour: false }
    }
}

impl State {
    fn usage_view(&self) -> Option<View> {
        let kind = self.usage.open?;
        let readings: Vec<Reading> = crate::sysmon::history(|h| h.iter().copied().collect());
        Some(view(kind, &readings, self.usage.hour, crate::sysmon::now()))
    }

    pub(super) fn usage_height(&self) -> f64 {
        chart::height(self.usage_view().is_some_and(|v| v.note.is_some()))
    }

    /// Draws the card at `y` as far as it is revealed; returns the height it takes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_usage(&mut self, s: &gtk::Snapshot, now: i64, x0: f64, y: f64, inner: f64, shift: f64, hits: &mut Vec<(Hit, f64, f64, f64, f64)>) -> f64 {
        let Some(v) = self.usage_view() else { return 0.0 };
        let cfg = self.app.cfg.clone();
        let look = Look { widget: self.canvas.upcast_ref(), cfg: &cfg, colors: Colors::panel(&self.app.palette_at(now)), round: self.app.round(), feel: &self.feel, now };
        let (reveal, drawn) = (self.usage.reveal.value(now).clamp(0.0, 1.0), self.usage.drawn.value(now));
        let spans = SPANS.map(|(hour, label)| (Hit::Range(hour), label, self.usage.hour == hour));
        chart::card(s, &look, &v, &spans, x0, y, inner, reveal, drawn, shift, hits)
    }
}

impl Control {
    /// Opens the history of System ring `i`, closes it when it shows already, or shows the
    /// last ten minutes or hour.
    pub(super) fn usage_act(&self, hit: Hit) {
        let now = glib::monotonic_time();
        let resize = {
            let mut s = self.0.borrow_mut();
            match hit {
                Hit::Usage(i) => {
                    let shown = s.usage.reveal.target() > 0.0;
                    if shown && s.usage.open == Some(i) {
                        s.usage.reveal.go(0.0, now, 240, SHUT);
                        Some((240, SHUT))
                    } else {
                        s.usage.open = Some(i);
                        s.usage.drawn.set(0.0);
                        s.usage.drawn.go(1.0, now, 620, OPEN);
                        if shown {
                            Some((260, OPEN))
                        } else {
                            s.usage.reveal.go(1.0, now, 420, OPEN);
                            Some((420, OPEN))
                        }
                    }
                }
                Hit::Range(hour) if s.usage.hour != hour => {
                    s.usage.hour = hour;
                    s.usage.drawn.set(0.0);
                    s.usage.drawn.go(1.0, now, 620, OPEN);
                    None
                }
                _ => return,
            }
        };
        if let Some((ms, curve)) = resize {
            self.resize_with(ms, curve);
        }
        self.kick();
    }
}

