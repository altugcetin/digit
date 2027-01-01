//! The system's load: CPU, memory, GPU and temperature, read from the kernel (and NVIDIA's
//! library). Besides the readings the panels take while they show them, the shell keeps the
//! last hour of readings for the system history and the panels that show the load: every five
//! seconds, every fifteen on battery, every two while Control Center or the Game Bar shows them,
//! and none in Power Saver or while nobody is at the computer (but for the desktop's System
//! widget, every fifteen in Power Saver). A GPU that has powered down is never woken to be read.
//! The history is written to a file every five minutes it changed (on a worker thread) and as
//! the shell quits, so a restart doesn't empty it.

use crate::app::App;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub cpu: f64,
    pub mem: f64,
    pub used: f64,
    pub total: f64,
    pub swap_used: f64,
    pub swap_total: f64,
    pub temp: Option<f64>,
    pub gpu: Option<f64>,
    /// What came in and went out over the network, in bytes a second.
    pub down: Option<f64>,
    pub up: Option<f64>,
}

#[derive(Default)]
pub struct Sampler {
    last: Option<(u64, u64)>,
    hwmon: Option<Option<PathBuf>>,
    amd: Option<Option<PathBuf>>,
    net: Option<(std::time::Instant, u64, u64)>,
}

fn cpu_times() -> Option<(u64, u64)> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let line = stat.lines().next()?;
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((idle, v.iter().take(8).sum()))
}

/// Used and total RAM, then used and total swap, in GiB.
fn memory() -> Option<(f64, f64, f64, f64)> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let get = |k: &str| info.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok());
    let total = get("MemTotal:")?;
    let avail = get("MemAvailable:")?;
    let swap = get("SwapTotal:").unwrap_or(0.0);
    let free = get("SwapFree:").unwrap_or(0.0);
    Some(((total - avail) / 1048576.0, total / 1048576.0, (swap - free) / 1048576.0, swap / 1048576.0))
}

/// The bytes that came in and went out since the start, over the network's own devices: what
/// goes through a VPN or a container passes one of them too.
fn traffic() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/net/dev").ok()?;
    Some(traffic_in(&text, |name| Path::new("/sys/class/net").join(name).join("device").exists()))
}

fn traffic_in(text: &str, real: impl Fn(&str) -> bool) -> (u64, u64) {
    text.lines().filter_map(|l| l.split_once(':')).filter(|(name, _)| real(name.trim())).fold((0, 0), |(down, up), (_, counts)| {
        let n: Vec<u64> = counts.split_whitespace().map(|v| v.parse().unwrap_or(0)).collect();
        (down + n.first().unwrap_or(&0), up + n.get(8).unwrap_or(&0))
    })
}

fn find_hwmon() -> Option<PathBuf> {
    let dir = std::fs::read_dir("/sys/class/hwmon").ok()?;
    let mut found: Vec<(usize, PathBuf)> = dir
        .flatten()
        .filter_map(|e| {
            let name = std::fs::read_to_string(e.path().join("name")).ok()?;
            let rank = ["k10temp", "zenpower", "coretemp", "cpu_thermal", "acpitz"].iter().position(|n| *n == name.trim())?;
            e.path().join("temp1_input").exists().then(|| (rank, e.path()))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().next().map(|f| f.1)
}

fn find_amd() -> Option<PathBuf> {
    let dir = std::fs::read_dir("/sys/class/drm").ok()?;
    dir.flatten().map(|e| e.path().join("device/gpu_busy_percent")).find(|p| p.exists())
}

impl Sampler {
    pub fn sample(&mut self) -> Stats {
        let mut s = Stats::default();
        if let Some(now) = cpu_times() {
            if let Some((idle, total)) = self.last {
                let dt = now.1.saturating_sub(total) as f64;
                if dt > 0.0 {
                    s.cpu = (1.0 - now.0.saturating_sub(idle) as f64 / dt).clamp(0.0, 1.0);
                }
            }
            self.last = Some(now);
        }
        if let Some((used, total, swap_used, swap_total)) = memory() {
            s.used = used;
            s.total = total;
            s.swap_used = swap_used;
            s.swap_total = swap_total;
            s.mem = (used / total.max(0.001)).clamp(0.0, 1.0);
        }
        if let Some((down, up)) = traffic() {
            let now = std::time::Instant::now();
            if let Some((at, was_down, was_up)) = self.net.replace((now, down, up)) {
                let secs = now.duration_since(at).as_secs_f64();
                // A device that went away took its count with it.
                if secs > 0.1 && down >= was_down && up >= was_up {
                    (s.down, s.up) = (Some((down - was_down) as f64 / secs), Some((up - was_up) as f64 / secs));
                }
            }
        }
        let hw = self.hwmon.get_or_insert_with(find_hwmon).clone();
        s.temp = hw.and_then(|p| std::fs::read_to_string(p.join("temp1_input")).ok()).and_then(|t| t.trim().parse::<f64>().ok()).map(|t| t / 1000.0);
        let amd = self.amd.get_or_insert_with(find_amd).clone().filter(|p| p.parent().is_none_or(awake));
        s.gpu = amd.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| t.trim().parse::<f64>().ok()).map(|g| (g / 100.0).clamp(0.0, 1.0));
        s
    }

    pub fn wants_nvidia(&mut self) -> bool {
        self.amd.get_or_insert_with(find_amd).is_none() && nvidia_device().is_some() && (crate::nvml::available() || glib::find_program_in_path("nvidia-smi").is_some())
    }
}

/// Whether the GPU at `device` (its folder under /sys) is powered up. Reading one that has
/// powered down would wake it; a GPU that doesn't say is taken as up.
fn awake(device: &Path) -> bool {
    std::fs::read_to_string(device.join("power/runtime_status")).map_or(true, |s| s.trim() == "active")
}

/// The NVIDIA GPU's folder under /sys, when there is one.
fn nvidia_device() -> Option<&'static Path> {
    static DEVICE: OnceLock<Option<PathBuf>> = OnceLock::new();
    DEVICE
        .get_or_init(|| {
            let dir = std::fs::read_dir("/sys/class/drm").ok()?;
            dir.flatten().map(|e| e.path().join("device")).find(|d| std::fs::read_link(d.join("driver")).is_ok_and(|l| l.file_name().is_some_and(|n| n == "nvidia")))
        })
        .as_deref()
}

/// Whether the computer runs on a battery of its own (a laptop), not counting devices'.
fn laptop() -> bool {
    static LAPTOP: OnceLock<bool> = OnceLock::new();
    *LAPTOP.get_or_init(|| {
        std::fs::read_dir("/sys/class/power_supply").is_ok_and(|d| {
            d.flatten().any(|e| {
                let read = |f: &str| std::fs::read_to_string(e.path().join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
                read("type") == "Battery" && read("scope") != "Device"
            })
        })
    })
}

static NVIDIA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn gpu_usage(out: &str) -> Option<f64> {
    out.lines().next()?.trim().parse::<f64>().ok().map(|g| (g / 100.0).clamp(0.0, 1.0))
}

/// The NVIDIA GPU's load, unless it has powered down: from NVIDIA's library, or from nvidia-smi
/// when the library isn't there.
pub async fn nvidia() -> Option<f64> {
    use std::sync::atomic::Ordering;
    if NVIDIA.swap(true, Ordering::AcqRel) {
        return None;
    }
    gio::spawn_blocking(|| {
        struct Busy;
        impl Drop for Busy {
            fn drop(&mut self) { NVIDIA.store(false, Ordering::Release); }
        }
        let _busy = Busy;
        if !nvidia_device().is_some_and(awake) {
            return None;
        }
        if crate::nvml::available() {
            return crate::nvml::load(!laptop());
        }
        let mut child = std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=utilization.gpu", "--format=csv,noheader,nounits"])
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
        let start = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() { return None; }
                    use std::io::Read;
                    let mut out = String::new();
                    child.stdout.take()?.take(4096).read_to_string(&mut out).ok()?;
                    return gpu_usage(&out);
                }
                Ok(None) if start.elapsed() < std::time::Duration::from_secs(3) => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }).await.ok().flatten()
}

/// A reading kept for the system history: when (Unix seconds), what it read, and whether the
/// readings paused after it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub at: f64,
    pub stats: Stats,
    pub end: bool,
}

/// How far back the history goes, in seconds.
pub const KEEP: f64 = 3600.0;
/// How often a paused history looks again whether to go on.
const RECHECK: Duration = Duration::from_secs(30);

thread_local! {
    static HISTORY: RefCell<VecDeque<Reading>> = const { RefCell::new(VecDeque::new()) };
    static SAMPLER: RefCell<Sampler> = RefCell::new(Sampler::default());
    /// Who shows the readings as they come (see [`Watcher`]): read often, whatever else holds.
    static WATCHING: Cell<u8> = const { Cell::new(0) };
    /// The desktop's System widget is out: it shouldn't stand still for long.
    static DESK: Cell<bool> = const { Cell::new(false) };
    static NEXT: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    /// A reading is under way, and whether another was asked for meanwhile.
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static AGAIN: Cell<bool> = const { Cell::new(false) };
    /// Goes up with every change to the history, so what's drawn from it can be kept until then.
    static VERSION: Cell<u64> = const { Cell::new(0) };
    /// The history changed since it was last written.
    static UNSAVED: Cell<bool> = const { Cell::new(false) };
    /// The readings are paused, looking again only every [`RECHECK`].
    static PAUSED: Cell<bool> = const { Cell::new(false) };
}

/// Seconds between writes of the history, while it changes.
const WRITE: u32 = 300;
/// What the history's file starts with.
const MAGIC: &[u8] = b"digit-system-history 2\n";
/// A reading in the file: when (f64), then CPU, memory, memory used, memory there is,
/// temperature, GPU, network down and up (f32 each, from the temperature on NaN when not known),
/// then whether the readings
/// paused after it.
const RECORD: usize = 8 + 8 * 4 + 1;

/// The history's file, in the state folder, on this computer only.
fn file() -> PathBuf {
    kit::theme::state_dir().join("system-history.bin")
}

fn encode<'a>(readings: impl Iterator<Item = &'a Reading>) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for r in readings {
        let s = &r.stats;
        out.extend_from_slice(&r.at.to_le_bytes());
        for v in [s.cpu, s.mem, s.used, s.total, s.temp.unwrap_or(f64::NAN), s.gpu.unwrap_or(f64::NAN), s.down.unwrap_or(f64::NAN), s.up.unwrap_or(f64::NAN)] {
            out.extend_from_slice(&(v as f32).to_le_bytes());
        }
        out.push(r.end as u8);
    }
    out
}

/// The readings in `bytes` from `from` (Unix seconds) on; none when it isn't the history's file.
fn decode(bytes: &[u8], from: f64) -> Vec<Reading> {
    let Some(body) = bytes.strip_prefix(MAGIC) else { return Vec::new() };
    body.as_chunks::<RECORD>()
        .0
        .iter()
        .filter_map(|c| {
            let at = f64::from_le_bytes(c[..8].try_into().ok()?);
            let v: Vec<f64> = c[8..40].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b) as f64).collect();
            let known = |x: f64| (!x.is_nan()).then_some(x);
            let stats = Stats { cpu: v[0], mem: v[1], used: v[2], total: v[3], temp: known(v[4]), gpu: known(v[5]), down: known(v[6]), up: known(v[7]), ..Default::default() };
            (at.is_finite() && at >= from).then_some(Reading { at, stats, end: c[40] != 0 })
        })
        .collect()
}

/// Writes the history if it changed since it last was (and is kept at all), on a worker thread
/// unless `now`.
pub fn save(app: &App, now: bool) {
    if !UNSAVED.replace(false) || !app.prefs.borrow().system_history {
        return;
    }
    let bytes = HISTORY.with(|h| encode(h.borrow().iter()));
    let done = |r: std::io::Result<()>| {
        if let Err(e) = r {
            eprintln!("digit: system history: {e}");
        }
    };
    if now {
        done(kit::atomic::write_now(&file(), &bytes));
    } else {
        kit::atomic::write_behind(file(), bytes, done);
    }
}

/// Takes back the last hour the file kept, the readings stopping where the shell went away.
fn restore() {
    let mut readings = std::fs::read(file()).map(|b| decode(&b, now() - KEEP)).unwrap_or_default();
    if let Some(r) = readings.last_mut() {
        r.end = true;
    }
    if !readings.is_empty() {
        HISTORY.with(|h| *h.borrow_mut() = readings.into());
        changed();
    }
}

/// What shows the readings as they come.
#[derive(Clone, Copy)]
pub enum Watcher {
    Control = 1,
    GameBar = 2,
}

/// Seconds between readings: often while they show, none while nobody is at the computer, in
/// Power Saver or while the history is off (but slowly for the desktop widget `desk`), fewer
/// on battery.
fn pace(watching: bool, desk: bool, keeping: bool, away: bool, saving: bool, on_battery: bool) -> Option<u64> {
    if watching {
        Some(2)
    } else if away || ((saving || !keeping) && !desk) {
        None
    } else if on_battery || saving {
        Some(15)
    } else {
        Some(5)
    }
}

pub fn start(app: &Rc<App>) {
    if app.prefs.borrow().system_history {
        restore();
    } else {
        // Turned off: what was kept goes.
        let _ = std::fs::remove_file(file());
    }
    let weak = Rc::downgrade(app);
    glib::timeout_add_seconds_local(WRITE, move || {
        let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
        save(&app, false);
        glib::ControlFlow::Continue
    });
    schedule(&Rc::downgrade(app), Duration::ZERO);
}

/// Control Center or the Game Bar opened or closed: while one is open, a reading comes every
/// two seconds, the first one now.
pub fn watch(app: &Rc<App>, who: Watcher, on: bool) {
    let was = WATCHING.get();
    let now = if on { was | who as u8 } else { was & !(who as u8) };
    WATCHING.set(now);
    if on && was & who as u8 == 0 {
        schedule(&Rc::downgrade(app), Duration::ZERO);
    }
}

/// The desktop's System widget came out or went away.
pub fn desk(app: &Rc<App>, on: bool) {
    if DESK.replace(on) != on && on {
        schedule(&Rc::downgrade(app), Duration::ZERO);
    }
}

/// The last reading, however long ago: while the readings pause, what was last read shows on
/// rather than nothing.
pub fn latest() -> Option<Stats> {
    HISTORY.with(|h| h.borrow().back().map(|r| r.stats))
}

/// Something that paused the readings may have ended (someone is back, the screen unlocked,
/// Power Saver went off): look again now rather than at the next [`RECHECK`].
pub fn wake(app: &Rc<App>) {
    if PAUSED.get() {
        schedule(&Rc::downgrade(app), Duration::ZERO);
    }
}

/// The readings from `from` (Unix seconds) on, and the one just before, which a line starts
/// from; oldest first.
pub fn since(from: f64) -> Vec<Reading> {
    HISTORY.with(|h| {
        let h = h.borrow();
        let first = h.iter().take_while(|r| r.at < from).count().saturating_sub(1);
        h.iter().skip(first).copied().collect()
    })
}

/// Which change of the history this is (see `VERSION`).
pub fn version() -> u64 {
    VERSION.get()
}

fn changed() {
    VERSION.set(VERSION.get().wrapping_add(1));
    UNSAVED.set(true);
}

pub fn now() -> f64 {
    glib::real_time() as f64 / 1e6
}

fn schedule(app: &Weak<App>, after: Duration) {
    if let Some(id) = NEXT.with(|n| n.borrow_mut().take()) {
        id.remove();
    }
    let weak = app.clone();
    let id = glib::timeout_add_local_once(after, move || {
        // Fired: forget it without removing it.
        NEXT.with(|n| n.borrow_mut().take());
        glib::spawn_future_local(tick(weak));
    });
    NEXT.with(|n| *n.borrow_mut() = Some(id));
}

async fn tick(weak: Weak<App>) {
    if BUSY.replace(true) {
        AGAIN.set(true);
        return;
    }
    let Some(app) = weak.upgrade() else { return };
    let watching = WATCHING.get() != 0;
    let pace = {
        let power = app.power.borrow();
        pace(watching, DESK.get(), app.prefs.borrow().system_history, crate::idle::away(), power.saving(), power.on_battery())
    };
    drop(app);
    PAUSED.set(pace.is_none());
    let next = match pace {
        None => {
            HISTORY.with(|h| {
                if let Some(r) = h.borrow_mut().back_mut().filter(|r| !r.end) {
                    r.end = true;
                    changed();
                }
            });
            RECHECK
        }
        Some(secs) => {
            // The CPU's load is what it did since the last reading: after a pause, or at the
            // start, that would be the whole pause. Read once to start from now.
            if !HISTORY.with(|h| primed(h.borrow().back(), now())) {
                SAMPLER.with(|s| s.borrow_mut().sample());
                glib::timeout_future(Duration::from_millis(500)).await;
            }
            let (mut stats, wants) = SAMPLER.with(|s| {
                let mut s = s.borrow_mut();
                (s.sample(), s.wants_nvidia())
            });
            // nvidia-smi costs too much to run in the background; NVIDIA's library doesn't.
            if stats.gpu.is_none() && wants && (watching || crate::nvml::available()) {
                stats.gpu = nvidia().await;
            }
            let Some(app) = weak.upgrade() else { return };
            record(&app, stats);
            Duration::from_secs(secs)
        }
    };
    BUSY.set(false);
    schedule(&weak, if AGAIN.replace(false) { Duration::ZERO } else { next });
}

/// Whether the last reading was taken just before, so the next one's CPU load holds: none taken
/// yet, one before a pause, or one from long ago (the computer slept) don't.
fn primed(last: Option<&Reading>, now: f64) -> bool {
    last.is_some_and(|r| !r.end && now - r.at <= 60.0)
}

fn record(app: &App, stats: Stats) {
    let at = now();
    HISTORY.with(|h| {
        let mut h = h.borrow_mut();
        h.push_back(Reading { at, stats, end: false });
        while h.front().is_some_and(|r| r.at < at - KEEP) {
            h.pop_front();
        }
    });
    changed();
    if let Some(c) = app.control.borrow().as_ref() {
        c.usage(stats);
    }
    crate::deskcards::system_changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_usage_reads_first_device_and_rejects_missing_data() {
        assert_eq!(gpu_usage(" 42\n80\n"), Some(0.42));
        assert_eq!(gpu_usage("120"), Some(1.0));
        assert_eq!(gpu_usage("N/A"), None);
        assert_eq!(gpu_usage(""), None);
    }

    #[test]
    fn traffic_counts_only_real_devices() {
        let text = "Inter-|   Receive |  Transmit\n face |bytes packets\n    lo: 900 1 0 0 0 0 0 0 900 1 0 0 0 0 0 0\n  eth0: 100 1 0 0 0 0 0 0 20 1 0 0 0 0 0 0\n wlan0:50 1 0 0 0 0 0 0 7 1 0 0 0 0 0 0\n   wg0: 80 1 0 0 0 0 0 0 9 1 0 0 0 0 0 0\n";
        assert_eq!(traffic_in(text, |n| matches!(n, "eth0" | "wlan0")), (150, 27));
        assert_eq!(traffic_in("", |_| true), (0, 0));
    }

    #[test]
    fn the_history_comes_back_from_its_file_as_it_was() {
        let r = |at: f64, gpu: Option<f64>, end: bool| Reading { at, stats: Stats { cpu: 0.25, mem: 0.5, used: 8.0, total: 32.0, temp: Some(48.0), gpu, down: gpu.map(|g| g * 4096.0), up: gpu, ..Default::default() }, end };
        let kept = [r(100.0, Some(0.75), false), r(105.0, None, true), r(200.0, Some(0.5), false)];
        let bytes = encode(kept.iter());
        assert_eq!(bytes.len(), MAGIC.len() + 3 * RECORD);
        assert_eq!(decode(&bytes, 0.0), kept);
        // Older than wanted, it stays behind.
        assert_eq!(decode(&bytes, 150.0), kept[2..]);
        // Not the history's file, or cut short.
        assert!(decode(b"something else", 0.0).is_empty());
        assert_eq!(decode(&bytes[..bytes.len() - 1], 0.0), kept[..2]);
    }

    #[test]
    fn the_cpu_starts_over_after_a_pause_or_a_sleep() {
        let r = |at: f64, end: bool| Reading { at, stats: Stats::default(), end };
        assert!(!primed(None, 100.0));
        assert!(primed(Some(&r(95.0, false)), 100.0));
        assert!(!primed(Some(&r(95.0, true)), 100.0));
        assert!(!primed(Some(&r(10.0, false)), 100.0));
    }

    #[test]
    fn reads_often_while_shown_and_rest_when_nobody_needs_them() {
        // watching, desk, keeping, away, saving, on battery
        assert_eq!(pace(true, false, false, true, true, true), Some(2));
        assert_eq!(pace(false, false, true, false, false, false), Some(5));
        assert_eq!(pace(false, false, true, false, false, true), Some(15));
        assert_eq!(pace(false, false, true, false, true, false), None);
        assert_eq!(pace(false, false, true, true, false, false), None);
        assert_eq!(pace(false, false, false, false, false, false), None);
        // The desktop widget keeps going, slowly in Power Saver, but not while nobody's there.
        assert_eq!(pace(false, true, false, false, false, false), Some(5));
        assert_eq!(pace(false, true, true, false, true, false), Some(15));
        assert_eq!(pace(false, true, true, true, false, false), None);
    }
}
