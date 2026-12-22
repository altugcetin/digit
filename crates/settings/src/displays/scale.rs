use super::{Mode, Wm, run};
use crate::ui;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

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

fn parse(text: &str, policy: Policy) -> Option<f64> {
    let text = text.trim();
    let percent = text.ends_with('%');
    let multiplier = text.ends_with(['x', 'X', '×']);
    let number = text.strip_suffix(['%', 'x', 'X', '×']).unwrap_or(text);
    let number = number.trim().replace(',', ".");
    if !number.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let value = number.parse::<f64>().ok()?;
    let scale = if percent || (!multiplier && value > 10.0) { value / 100.0 } else { value };
    let min = if policy == Policy::Niri { 0.1 } else { 0.25 };
    (min..=10.0).contains(&scale).then_some(scale)
}

pub(super) fn picker(
    policy: Policy,
    mode: Mode,
    current: f64,
    turn: impl Fn() -> u8 + 'static,
    changed: impl Fn(f64, bool) + 'static,
) -> gtk::DropDown {
    let scales = policy.choices(mode, current);
    let mut labels: Vec<String> = scales.iter().copied().map(label).collect();
    labels.push("Custom…".into());
    let refs: Vec<_> = labels.iter().map(String::as_str).collect();
    let at = scales.iter().position(|&v| same(v, current)).unwrap_or(0) as u32;
    let picker = ui::dropdown(&refs, at);
    let previous = Cell::new(at);
    let changed = Rc::new(changed);
    picker.connect_selected_notify(move |p| {
        let index = p.selected();
        if index == previous.get() {
            return;
        }
        if let Some(&v) = scales.get(index as usize) {
            previous.set(index);
            changed(v, false);
        } else if index as usize == scales.len() {
            // Custom is an action. Restore the selection before asking so Escape is a no-op.
            p.set_selected(previous.get());
            let changed = changed.clone();
            let current = scales[previous.get() as usize];
            custom(ui::root(p), policy, mode, turn() % 2 == 1, current, move |v| changed(v, true));
        }
    });
    picker
}

fn custom(parent: Option<gtk::Window>, policy: Policy, mode: Mode, rotated: bool, current: f64, done: impl Fn(f64) + 'static) {
    let content = ui::dialog_content("Custom scale", "Enter a percentage or multiplier, like 125% or 1.25×.");
    let entry = gtk::Entry::new();
    entry.add_css_class("search");
    entry.set_input_purpose(gtk::InputPurpose::Number);
    entry.set_max_length(24);
    content.append(&entry);
    let preview = ui::text("", "sub");
    content.append(&preview);
    let (cancel, set) = ui::dialog_buttons(&content, "Cancel", "Set Scale", "accent");
    let button = set.downgrade();
    let selected = Rc::new(Cell::new(None));
    let value = selected.clone();
    entry.connect_changed(move |e| {
        let Some(button) = button.upgrade() else { return };
        let requested = parse(&e.text(), policy);
        let scale = requested.and_then(|v| policy.resolve(mode, v));
        value.set(scale);
        button.set_sensitive(scale.is_some());
        match (requested, scale) {
            (Some(input), Some(scale)) => {
                let (w, h) = if rotated { (mode.h, mode.w) } else { (mode.w, mode.h) };
                let size = format!("{:.0} × {:.0}", w as f64 / scale, h as f64 / scale);
                let note = if !same(input, scale) && policy == Policy::Hypr {
                    format!("Hyprland suggests {} · {size}", label(scale))
                } else {
                    format!("{} · {size}", label(scale))
                };
                preview.set_text(&note);
            }
            (Some(_), None) => preview.set_text("No nearby scale fits this resolution"),
            _ if policy == Policy::Niri => preview.set_text("Enter 10% to 1000%"),
            _ => preview.set_text("Enter 25% to 1000%"),
        }
    });
    entry.set_text(&label(current));
    let pending = selected.clone();
    let dialog = ui::present_dialog(parent, &content, entry.upcast_ref(), move || pending.set(None));
    entry.select_region(0, -1);
    let close = dialog.clone();
    cancel.connect_clicked(move |_| close.close());
    set.connect_clicked(move |_| {
        if let Some(v) = selected.take() {
            dialog.close();
            done(v);
        }
    });
    entry.connect_activate(move |_| {
        if set.is_sensitive() {
            set.emit_clicked();
        }
    });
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
                assert_eq!(Policy::Hypr.resolve(m, parse(&label(v), Policy::Hypr).unwrap()), Some(v));
            }
        }
    }

    #[test]
    fn custom_accepts_percentages_and_multipliers_without_invalid_numbers() {
        for text in ["125", "125 %", "125,0%", "1.25", "1,25x", "1.25×"] {
            assert_eq!(parse(text, Policy::Hypr), Some(1.25), "{text}");
        }
        for text in ["", "NaN", "0", "-1", "inf", "24%", "1001%", "1xx", "1.2.3", "25x"] {
            assert_eq!(parse(text, Policy::Hypr), None, "{text}");
        }
    }

    #[test]
    fn other_policies_preserve_custom_scales_and_avoid_duplicate_labels() {
        let m = mode(1920, 1080);
        assert_eq!(Policy::Niri.resolve(m, 1.75), Some(1.75));
        assert_eq!(Policy::Niri.resolve(m, 1.333), Some(4.0 / 3.0));
        assert_eq!(Policy::Unchecked.resolve(m, 1.75), Some(1.75));
        assert!(Policy::Unchecked.choices(m, 1.75).contains(&1.75));
        assert_eq!(Policy::Hypr.choices(m, 1.6666666), Policy::Hypr.choices(m, 1.0));
    }
}
