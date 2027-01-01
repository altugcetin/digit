//! The system history as a chart (see `chart`): a System ring's load (CPU, memory, GPU or
//! temperature) over the last ten minutes or hour, with its average and peak. Control Center
//! and the desktop's System widget show it alike.

use crate::chart::{self, Mark, View};
use crate::sysmon::{Reading, Stats};
use std::cell::RefCell;
use std::rc::Rc;

/// A longer silence between readings than this breaks the line (the computer slept).
const BREAK: f64 = 60.0;

/// Each ring's glyph and name, in their order.
pub(crate) const RINGS: [(&str, &str); 4] = [("memory", "CPU"), ("memory_alt", "Memory"), ("developer_board", "GPU"), ("device_thermostat", "Temp")];

/// The network's place after the rings, and its glyph and name. Only the desktop widget has it.
pub(crate) const NET: usize = 4;
const NET_LOOK: (&str, &str) = ("swap_vert", "Network");
/// The least the network's ring and chart count as full, in bytes a second.
const NET_LEAST: f64 = 1e6;

pub(crate) fn look(kind: usize) -> (&'static str, &'static str) {
    RINGS.get(kind).copied().unwrap_or(NET_LOOK)
}

/// "940 KB/s", "4.2 MB/s".
pub(crate) fn speed(bytes: f64) -> String {
    if bytes >= 99.5e6 {
        format!("{:.0} MB/s", bytes / 1e6)
    } else if bytes >= 999.5e3 {
        format!("{:.1} MB/s", bytes / 1e6)
    } else {
        format!("{:.0} KB/s", bytes / 1e3)
    }
}

/// A round speed that `peak` fits under: the network has no most of its own.
fn full(peak: f64) -> f64 {
    let peak = peak.max(NET_LEAST);
    let ten = 10f64.powf(peak.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * ten).find(|f| *f >= peak).unwrap_or(peak)
}

/// How full the network's ring is with `down` coming in: against the last ten minutes' most.
pub(crate) fn net_share(down: f64) -> f64 {
    let peak = crate::sysmon::since(crate::sysmon::now() - span(false)).iter().filter_map(|r| r.stats.down).fold(down, f64::max);
    (down / full(peak)).clamp(0.0, 1.0)
}

/// The spans to choose from, the longer one last: whether it's the hour, and its label.
pub(crate) const SPANS: [(bool, &str); 2] = [(false, "10 min"), (true, "1 hour")];

/// A chart as last made: for which ring and span, from which change of the history, and in
/// which few seconds of the clock.
type Made = ((usize, bool, u64, i64), Rc<View>);

/// Seconds a chart stands for at most: while the readings pause, it still moves on with the
/// clock, its gap growing at the right.
const FRESH: f64 = 5.0;

thread_local! {
    /// The last few charts made, so each frame doesn't make them again; Control Center and the
    /// desktop widget may show different ones at once.
    static MADE: RefCell<Vec<Made>> = const { RefCell::new(Vec::new()) };
}

/// The chart of ring `kind` over the last hour or ten minutes, made again only once the history
/// changed or a few seconds went by.
pub(crate) fn shown(kind: usize, hour: bool) -> Rc<View> {
    let key = (kind, hour, crate::sysmon::version(), (crate::sysmon::now() / FRESH) as i64);
    if let Some(v) = MADE.with(|m| m.borrow().iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())) {
        return v;
    }
    let to = crate::sysmon::now();
    let v = Rc::new(view(kind, &crate::sysmon::since(to - span(hour)), hour, to));
    MADE.with(|m| {
        let mut m = m.borrow_mut();
        m.retain(|((k, h, ver, at), _)| (*ver, *at) == (key.2, key.3) && (*k, *h) != (kind, hour));
        m.push((key, v.clone()));
    });
    v
}

/// The span shown, in seconds.
fn span(hour: bool) -> f64 {
    if hour { 3600.0 } else { 600.0 }
}

/// What ring `kind` shows of a reading, 0 to 1 of its chart; the network in bytes a second.
pub(crate) fn value(kind: usize, s: &Stats) -> Option<f64> {
    match kind {
        0 => Some(s.cpu),
        1 => (s.total > 0.0).then_some(s.mem),
        2 => s.gpu,
        NET => s.down,
        _ => s.temp.map(|t| (t / 100.0).clamp(0.0, 1.0)),
    }
}

/// A value of ring `kind` in its own words: "42%", "9.1 GB", "64°".
pub(crate) fn words(kind: usize, s: &Stats) -> String {
    match kind {
        1 => format!("{:.1} GB", s.used),
        3 => format!("{:.0}°", s.temp.unwrap_or(0.0)),
        NET => speed(s.down.unwrap_or(0.0)),
        _ => format!("{:.0}%", value(kind, s).unwrap_or(0.0) * 100.0),
    }
}

/// The chart for ring `kind` from `readings` (oldest first), over the last hour or ten minutes
/// up to `to`.
pub(crate) fn view(kind: usize, readings: &[Reading], hour: bool, to: f64) -> View {
    let from = to - span(hour);
    let start = readings.iter().take_while(|r| r.at < from).count().saturating_sub(1);
    let shown = &readings[start..];
    let top = if kind == NET { full(shown.iter().filter_map(|r| r.stats.down).fold(0.0, f64::max)) } else { 1.0 };
    let mut marks: Vec<Mark> = Vec::new();
    for (i, r) in shown.iter().enumerate() {
        let Some(v) = value(kind, &r.stats) else {
            if let Some(m) = marks.last_mut() {
                m.end = true;
            }
            continue;
        };
        let gap = i > 0 && r.at - shown[i - 1].at > BREAK;
        if let Some(m) = marks.last_mut().filter(|_| gap) {
            m.end = true;
        }
        marks.push(Mark { at: r.at, value: v / top, alt: false, end: r.end });
    }
    // The average and the peak, over the readings in the span.
    let within: Vec<&Reading> = shown.iter().filter(|r| r.at >= from && value(kind, &r.stats).is_some()).collect();
    let note = (within.len() >= 2).then(|| {
        let raw = |r: &Reading| match kind {
            1 => r.stats.used,
            3 => r.stats.temp.unwrap_or(0.0),
            _ => value(kind, &r.stats).unwrap_or(0.0),
        };
        let mean = within.iter().map(|r| raw(r)).sum::<f64>() / within.len() as f64;
        let peak = within.iter().copied().max_by(|a, b| raw(a).total_cmp(&raw(b))).unwrap_or(within[0]);
        let mut avg = peak.stats;
        match kind {
            0 => avg.cpu = mean,
            1 => avg.used = mean,
            2 => avg.gpu = Some(mean),
            NET => avg.down = Some(mean),
            _ => avg.temp = Some(mean),
        }
        let when = kit::clock::unix(peak.at as i64);
        format!("Average {} · peak {} at {when}", words(kind, &avg), words(kind, &peak.stats))
    });
    let total = readings.last().map(|r| r.stats.total).unwrap_or(0.0);
    let (glyph, name) = look(kind);
    let name = if kind == 3 { "Temperature" } else if kind == NET { "Download" } else { name };
    let scale = match kind {
        1 => [format!("{total:.0} GB"), format!("{:.0} GB", total / 2.0), "0 GB".into()],
        3 => ["100°".into(), "50°".into(), "0°".into()],
        NET => [speed(top), speed(top / 2.0), "0".into()],
        _ => ["100%".into(), "50%".into(), "0%".into()],
    };
    View {
        glyph: glyph.into(),
        name: name.into(),
        from,
        to,
        marks,
        scale,
        ticks: chart::clock_ticks(from as i64, to as i64, if hour { 900 } else { 120 }, kit::clock::format()),
        note,
        steps: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(at: f64, cpu: f64) -> Reading {
        Reading { at, stats: Stats { cpu, used: 8.0, total: 32.0, mem: 0.25, ..Default::default() }, end: false }
    }

    #[test]
    fn the_line_breaks_where_readings_paused_or_the_computer_slept() {
        let mut paused = r(10.0, 0.2);
        paused.end = true;
        // Paused after 10; asleep between 25 and 200.
        let readings = [r(0.0, 0.1), r(5.0, 0.3), paused, r(20.0, 0.4), r(25.0, 0.5), r(200.0, 0.4), r(205.0, 0.3)];
        let v = view(0, &readings, false, 600.0);
        assert_eq!(v.marks.iter().map(|m| m.end).collect::<Vec<_>>(), [false, false, true, false, true, false, false]);
    }

    #[test]
    fn the_network_is_drawn_against_a_round_speed_over_its_peak() {
        let net = |at: f64, down: f64| { let mut r = r(at, 0.0); r.stats.down = Some(down); r };
        let v = view(NET, &[net(0.0, 1.5e6), net(5.0, 3e6)], false, 600.0);
        assert_eq!((v.scale, v.marks.iter().map(|m| m.value).collect::<Vec<_>>()), (["5.0 MB/s".into(), "2.5 MB/s".into(), "0".into()], vec![0.3, 0.6]));
        assert!(v.note.unwrap().starts_with("Average 2.2 MB/s · peak 3.0 MB/s at "));
        assert_eq!([0.0, 2e6, 2.1e6, 120e6].map(full), [1e6, 2e6, 5e6, 200e6]);
        assert_eq!([0.0, 940e3, 4.24e6, 112e6].map(speed), ["0 KB/s", "940 KB/s", "4.2 MB/s", "112 MB/s"]);
    }

    #[test]
    fn a_missing_value_breaks_the_line_and_is_left_out() {
        let mut readings = [r(0.0, 0.1), r(5.0, 0.2), r(10.0, 0.3)];
        readings[0].stats.gpu = Some(0.5);
        readings[2].stats.gpu = Some(0.7);
        let v = view(2, &readings, false, 600.0);
        assert_eq!(v.marks.iter().map(|m| (m.value, m.end)).collect::<Vec<_>>(), [(0.5, true), (0.7, false)]);
    }

    #[test]
    fn the_note_gives_the_average_and_the_peak_in_the_rings_own_words() {
        let readings = [r(100.0, 0.2), r(105.0, 0.6), r(110.0, 0.4)];
        let note = view(0, &readings, false, 600.0).note.unwrap();
        assert!(note.starts_with("Average 40% · peak 60% at "), "{note}");
        let memory = view(1, &readings, false, 600.0);
        assert!(memory.note.unwrap().starts_with("Average 8.0 GB · peak 8.0 GB"));
        assert_eq!(memory.scale, ["32 GB", "16 GB", "0 GB"]);
        assert!(view(0, &readings[..1], false, 600.0).note.is_none());
    }
}
