//! Control Center's battery history, under the battery rings: the chosen device's charge over
//! the last day or week, and when it was last charged. Clicking a ring opens it, clicking that
//! ring again closes it, and another ring shows that device instead.

use super::{Control, Hit, State};
use crate::chart::{self, Colors, Look};
use gtk::{glib, prelude::*};
use kit::motion::{self, Tween};

pub(super) struct Charge {
    /// The device whose history shows, by its id.
    pub(super) open: Option<String>,
    pub(super) reveal: Tween,
    /// The line drawing in from the left as the card opens or shows another device or span.
    pub(super) drawn: Tween,
    /// The last week rather than the last day.
    pub(super) week: bool,
}

impl Default for Charge {
    fn default() -> Self {
        Self { open: None, reveal: Tween::still(0.0), drawn: Tween::still(1.0), week: false }
    }
}

impl State {
    pub(super) fn charge_height(&self) -> f64 {
        chart::height(self.charge.open.as_deref().and_then(|id| crate::battchart::fact(&self.app, id)).is_some())
    }

    /// Draws the card at `y` as far as it is revealed; returns the height it takes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_charge(&mut self, s: &gtk::Snapshot, now: i64, x0: f64, y: f64, inner: f64, shift: f64, hits: &mut Vec<(Hit, f64, f64, f64, f64)>) -> f64 {
        let Some(id) = self.charge.open.clone() else { return 0.0 };
        let v = crate::battchart::shown(&self.app, &id, self.charge.week);
        let cfg = self.app.cfg.clone();
        let look = Look { widget: self.canvas.upcast_ref(), cfg: &cfg, colors: Colors::panel(&self.app.palette_at(now)), round: self.app.round(), feel: &self.feel, now };
        let (reveal, drawn) = (self.charge.reveal.value(now).clamp(0.0, 1.0), self.charge.drawn.value(now));
        let spans = [(Hit::Span(false), "Day", !self.charge.week), (Hit::Span(true), "Week", self.charge.week)];
        chart::card(s, &look, &v, &spans, x0, y, inner, reveal, drawn, shift, hits)
    }
}

impl Control {
    /// Opens the history of the device behind ring `i`, closes it when it shows already, or
    /// shows the last day or week.
    pub(super) fn charge_act(&self, hit: Hit) {
        let now = glib::monotonic_time();
        let resize = match hit {
            Hit::Battery(i) => {
                let app = self.0.borrow().app.clone();
                let Some(g) = crate::batteries::list(&app).into_iter().nth(i) else { return };
                let mut s = self.0.borrow_mut();
                let shown = s.charge.reveal.target() > 0.0;
                if shown && s.charge.open.as_deref() == Some(g.id.as_str()) {
                    s.charge.reveal.go(0.0, now, motion::PANEL_CLOSE_MS, motion::LEAVE);
                    Some((motion::PANEL_CLOSE_MS, motion::LEAVE))
                } else {
                    s.charge.open = Some(g.id.clone());
                    // This computer and the phone charge every day or so; the rest last longer.
                    s.charge.week = crate::battchart::weekly(&g);
                    s.charge.drawn.set(0.0);
                    s.charge.drawn.go(1.0, now, 620, motion::SETTLE);
                    if !shown {
                        s.charge.reveal.go(1.0, now, motion::PANEL_OPEN_MS, motion::SETTLE);
                        Some((motion::PANEL_OPEN_MS, motion::SETTLE))
                    } else {
                        // Another device may or may not have a line under its chart.
                        Some((260, motion::SETTLE))
                    }
                }
            }
            Hit::Span(week) => {
                let mut s = self.0.borrow_mut();
                if s.charge.week == week {
                    return;
                }
                s.charge.week = week;
                s.charge.drawn.set(0.0);
                s.charge.drawn.go(1.0, now, 620, motion::SETTLE);
                None
            }
            _ => return,
        };
        if let Some((ms, curve)) = resize {
            self.resize_with(ms, curve);
        }
        self.kick();
    }
}
