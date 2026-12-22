use super::{Mode, Wm, run};
use crate::ui;
use gtk::prelude::*;

/// Fractional scales are communicated in 120ths on Wayland.
const STEPS: f64 = 120.0;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Policy {
    Hypr,
    Unchecked,
    Niri,
}

impl Policy {
    pub(super) fn read(wm: Wm) -> Self {
        if wm != Wm::Hypr {
            return Self::Niri;
        }
        let unchecked = run(&["hyprctl", "-j", "getoption", "debug:disable_scale_checks"])
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .is_some_and(|v| v["bool"] == true || v["int"] == 1);
        if unchecked { Self::Unchecked } else { Self::Hypr }
    }

    fn choices(self, mode: Mode, current: f64) -> Vec<f64> {
        // Keep the existing 75–300% preset range. Hyprland checks both axes
        // of the selected mode, independent of refresh rate and rotation.
        let mut values: Vec<_> = if self == Self::Niri {
            vec![0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0]
        } else {
            (90..=360).map(|tick| tick as f64 / STEPS).filter(|&scale| fits(mode, scale)).collect()
        };
        // Keep a custom or externally configured value selectable.
        if !values.iter().any(|&v| same(v, current)) {
            values.push(current);
            values.sort_by(f64::total_cmp);
        }
        values
    }

    pub(super) fn resolve(self, mode: Mode, requested: f64) -> Option<f64> {
        if self == Self::Unchecked {
            return Some(requested);
        }
        if self == Self::Niri {
            return Some((requested * STEPS).round() / STEPS);
        }
        // Hyprland's CMonitor::applyMonitorRule first checks the configured
        // float, then probes double-precision steps, higher first on a tie.
        let scale = requested as f32 as f64;
        if fits(mode, scale) {
            return Some(scale);
        }
        let tick = (scale * STEPS).round();
        (0..90).flat_map(|d| [tick + d as f64, tick - d as f64]).map(|t| t / STEPS).find(|&v| v >= 0.25 && fits(mode, v))
    }
}

fn fits(mode: Mode, scale: f64) -> bool {
    [mode.w, mode.h].into_iter().all(|n| n > 0 && (n as f64 / scale).fract() == 0.0)
}

pub(super) fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.000001
}

fn label(scale: f64) -> String {
    let s = format!("{:.2}", scale * 100.0);
    format!("{}%", s.trim_end_matches('0').trim_end_matches('.'))
}

pub(super) fn picker(policy: Policy, mode: Mode, current: f64, changed: impl Fn(f64) + 'static) -> gtk::DropDown {
    let scales = policy.choices(mode, current);
    let labels: Vec<_> = scales.iter().copied().map(label).collect();
    let refs: Vec<_> = labels.iter().map(String::as_str).collect();
    let at = scales.iter().position(|&v| same(v, current)).unwrap_or(0) as u32;
    let picker = ui::dropdown(&refs, at);
    picker.connect_selected_notify(move |p| {
        if let Some(&v) = scales.get(p.selected() as usize) {
            changed(v);
        }
    });
    picker
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(w: i32, h: i32) -> Mode {
        Mode { w, h, mhz: 60000 }
    }

    #[test]
    fn hyprland_suggests_the_nearest_clean_scale_preferring_higher_on_a_tie() {
        let hd = mode(1920, 1080);
        let choices = Policy::Hypr.choices(hd, 1.0);
        assert!(choices.contains(&1.25));
        assert!(!choices.contains(&1.75));
        let suggested = Policy::Hypr.resolve(hd, 1.75).unwrap();
        assert_eq!(suggested, 5.0 / 3.0);
        assert!(choices.contains(&suggested));
        assert_eq!(label(suggested), "166.67%");
        assert_eq!(Policy::Hypr.resolve(hd, 1.67), Some(suggested));
        assert_eq!(Policy::Hypr.resolve(mode(1366, 768), 1.5), Some(2.0));
        assert_eq!(Policy::Hypr.resolve(mode(2256, 1504), 1.25), Some(1.175));
        assert_eq!(Policy::Hypr.resolve(mode(1366, 768), 4.0), None);
    }

    #[test]
    fn every_preset_fits_both_axes_and_survives_hyprlands_float_input() {
        for (w, h) in [(1920, 1080), (2560, 1600), (3440, 1440), (5120, 1440), (2160, 3840), (1366, 768), (2256, 1504), (1024, 768)] {
            let m = mode(w, h);
            let values = Policy::Hypr.choices(m, 1.0);
            assert_eq!(values, Policy::Hypr.choices(mode(h, w), 1.0));
            assert!(values.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(values.contains(&1.0));
            for v in values {
                assert!(fits(m, v));
                assert_eq!(Policy::Hypr.resolve(m, v), Some(v), "{w}×{h} at {v}");
            }
        }
    }
}
