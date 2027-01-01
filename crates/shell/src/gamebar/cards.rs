use super::{Aim, Kind, State, HEAD, PAD, RED};
use crate::audio::{self, Mix};
use crate::draw::{self, Face};
use crate::feel::{self, faint};
use crate::gsr::{self, Mode};
use gtk::{gdk, pango, prelude::*};
use kit::bluez;
use kit::palette::{Palette, Rgb};
use std::cell::RefCell;
use std::collections::HashMap;

const TAB_H: f64 = 30.0;
const PILL_H: f64 = 32.0;
const ROW: f64 = 54.0;
const BT_ROW: f64 = 50.0;
const AIM_ROW: f64 = 42.0;
/// Width of the label column in the crosshair card; the choices start after it.
const AIM_LABEL: f64 = 62.0;
const AIM_SWATCH: f64 = 44.0;
/// Media card: cover size, and the column the title, artist and controls share.
const ART: f64 = 84.0;
const MEDIA_TEXT: f64 = PAD + ART + 16.0;
const MAX_ROWS: usize = 6;
const GRAPH_H: f64 = 96.0;
const INNER_RADIUS: f64 = 12.0;
/// The big value over the graph, and the average and peak beside it.
const VALUE_H: f64 = 44.0;
/// Seconds of the system's history the graph shows.
const SPAN: f64 = 120.0;
const AIM_COLORS: [Rgb; 3] = [Rgb::new(0.25, 1.0, 0.45), Rgb::new(1.0, 0.25, 0.3), Rgb::new(1.0, 1.0, 1.0)];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Rec {
    Region,
    Screen,
    Record,
    Save,
    Replay,
    Pause,
    Sound(gsr::Sound),
    Folder,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Bar(Kind),
    /// A part of the toolbar that does nothing, so a click there doesn't close the overlay.
    Bare,
    Head(Kind),
    Body(Kind),
    /// A card's edge or corner: bits 1 left, 2 right, 4 top, 8 bottom.
    Resize(Kind, u8),
    Pin(Kind),
    Close(Kind),
    Rec(Rec),
    ResTab(usize),
    MixTab(usize),
    Level(usize),
    Mute(usize),
    Media(u8),
    BtPower,
    BtDevice(usize),
    AimOn,
    AimStyle(u8),
    AimSize(u8),
    AimColor(u8),
}

pub struct Item {
    pub hit: Hit,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

fn item(hit: Hit, x: f64, y: f64, w: f64, h: f64) -> Item {
    Item { hit, x, y, w, h }
}

/// What an app's row shows: its name and its icon.
type AppFace = (String, Option<gdk::Paintable>);

#[derive(Default)]
pub struct Data {
    pub beat: u64,
    /// The System ring Resources shows (see `syschart::RINGS`).
    pub res_tab: usize,
    pub mix_tab: usize,
    pub mix: Option<Mix>,
    pub mixing: bool,
    /// Each app's name and icon by its stream, looked up once rather than every frame.
    pub faces: RefCell<HashMap<(String, String), AppFace>>,
    /// The row under the pointer's slider and the level it shows until the server agrees.
    pub sliding: Option<(usize, f64)>,
    pub sent: Option<f64>,
    pub held: bool,
    pub pushing: bool,
    pub bt: bluez::Snapshot,
    pub bt_reading: bool,
    pub bt_busy: Vec<String>,
}

impl Data {
    /// Row 0 is the device, the rest are app streams.
    pub fn channel(&self, row: usize) -> Option<audio::Channel> {
        let mix = self.mix.as_ref()?;
        if row == 0 { mix.device.clone() } else { mix.apps.get(row - 1).cloned() }
    }

    /// Notes the level row `row` was left at.
    pub fn set_level(&mut self, row: usize, level: f64) {
        let Some(mix) = self.mix.as_mut() else { return };
        let channel = if row == 0 { mix.device.as_mut() } else { mix.apps.get_mut(row - 1) };
        if let Some(c) = channel {
            c.level = level;
        }
    }

    /// The rings Resources can show, by their place in `syschart::RINGS`, with their labels:
    /// the GPU and the temperature when they can be read.
    fn tabs(&self) -> Vec<(usize, &'static str)> {
        let st = crate::sysmon::latest().unwrap_or_default();
        let has = [true, true, st.gpu.is_some(), st.temp.is_some()];
        crate::syschart::RINGS.iter().enumerate().filter(|(i, _)| has[*i]).map(|(i, (_, name))| (i, if i == 1 { "Memory" } else { *name })).collect()
    }
}

/// Paired devices on the chosen adapter, connected ones first.
pub fn devices(snap: &bluez::Snapshot) -> Vec<bluez::Device> {
    let Some(a) = snap.chosen() else { return Vec::new() };
    let mut list: Vec<bluez::Device> = snap.on(&a.path).filter(|d| d.paired).cloned().collect();
    list.sort_by_key(|d| (!d.connected, d.name.to_lowercase()));
    list.truncate(MAX_ROWS);
    list
}

pub fn head_items(kind: Kind, w: f64) -> Vec<Item> {
    let mid = HEAD / 2.0 + 2.0;
    vec![item(Hit::Pin(kind), w - PAD - 66.0, mid - 15.0, 30.0, 30.0), item(Hit::Close(kind), w - PAD - 30.0, mid - 15.0, 30.0, 30.0)]
}

/// The mixer slider's left edge and width inside the card.
pub fn slider(w: f64) -> (f64, f64) {
    (PAD + 44.0, w - 2.0 * PAD - 44.0 - 44.0)
}

/// The field the notes are typed into, inside the card.
pub fn notes_field(w: f64, h: f64) -> (f64, f64, f64, f64) {
    (PAD, HEAD + 2.0, w - 2.0 * PAD, h - HEAD - 2.0 - PAD)
}

fn mix_rows(d: &Data) -> usize {
    d.mix.as_ref().map_or(0, |m| m.device.is_some() as usize + m.apps.len().min(MAX_ROWS))
}

pub fn height(st: &State, kind: Kind) -> f64 {
    let d = &st.data;
    match kind {
        Kind::Recorder => HEAD + 242.0,
        Kind::Resources => HEAD + 2.0 + TAB_H + 14.0 + VALUE_H + GRAPH_H + PAD,
        Kind::Mixer => {
            let apps = d.mix.as_ref().map_or(0, |m| m.apps.len());
            let rows = mix_rows(d) as f64 * ROW + if apps == 0 { 40.0 } else { 0.0 };
            HEAD + 2.0 + TAB_H + 10.0 + rows.max(ROW) + 8.0
        }
        Kind::Media => {
            if st.app.media.borrow().bus.is_some() {
                // Cover, then the progress bar and its times, then the card's own padding.
                HEAD + 2.0 + ART + 18.0 + 4.0 + 22.0 + PAD - 4.0
            } else {
                HEAD + 110.0
            }
        }
        Kind::Bluetooth => {
            let n = devices(&d.bt).len().max(1) as f64;
            HEAD + 2.0 + 44.0 + 6.0 + n * BT_ROW + 10.0
        }
        Kind::Notes => 280.0,
        Kind::Crosshair => HEAD + 2.0 + 44.0 + 3.0 * AIM_ROW + 12.0,
    }
}

fn pill_w(st: &State, text: &str) -> f64 {
    draw::width(&st.paint, &st.app.cfg, text, 13.0, Face::Text(560)).ceil() + 30.0
}

fn tab_items(st: &State, labels: &[&str], make: fn(usize) -> Hit) -> Vec<Item> {
    let mut x = PAD;
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let w = pill_w(st, l) - 4.0;
            let it = item(make(i), x, HEAD + 2.0, w, TAB_H);
            x += w + 6.0;
            it
        })
        .collect()
}

fn replay_label(st: Option<gsr::Status>) -> &'static str {
    if st.is_some_and(|s| s.mode == Mode::Replay) { "Instant replay on" } else { "Instant replay off" }
}

fn pause_label(st: Option<gsr::Status>) -> Option<&'static str> {
    st.filter(|s| s.mode == Mode::Record || s.taping).map(|s| if s.paused { "Resume" } else { "Pause" })
}

pub fn items(st: &State, kind: Kind, w: f64) -> Vec<Item> {
    let d = &st.data;
    let mut out = Vec::new();
    match kind {
        Kind::Recorder => {
            let bw = (w - 2.0 * PAD - 30.0) / 4.0;
            for (i, r) in [Rec::Region, Rec::Screen, Rec::Record, Rec::Save].into_iter().enumerate() {
                out.push(item(Hit::Rec(r), PAD + i as f64 * (bw + 10.0), HEAD + 24.0, bw, 60.0));
            }
            let half = (w - 2.0 * PAD - 8.0) / 2.0;
            for (i, sound) in [gsr::Sound::System, gsr::Sound::Mic].into_iter().enumerate() {
                out.push(item(Hit::Rec(Rec::Sound(sound)), PAD + i as f64 * (half + 8.0), HEAD + 110.0, half, PILL_H));
            }
            let status = gsr::status();
            let mut x = PAD;
            for (r, label) in [(Rec::Replay, Some(replay_label(status))), (Rec::Pause, pause_label(status))] {
                let Some(label) = label else { continue };
                let pw = pill_w(st, label) + if r == Rec::Replay { 22.0 } else { 0.0 };
                out.push(item(Hit::Rec(r), x, HEAD + 152.0, pw, PILL_H));
                x += pw + 8.0;
            }
            let fw = pill_w(st, "Open recordings folder") + 22.0;
            out.push(item(Hit::Rec(Rec::Folder), PAD, HEAD + 194.0, fw, PILL_H));
            out.push(item(Hit::Rec(Rec::Settings), PAD + fw + 8.0, HEAD + 194.0, PILL_H + 8.0, PILL_H));
        }
        Kind::Resources => {
            let tabs = d.tabs();
            let labels: Vec<&str> = tabs.iter().map(|(_, l)| *l).collect();
            out = tab_items(st, &labels, Hit::ResTab);
            // A tab is known by its ring, which stays put when the GPU's comes or goes.
            for (it, (ring, _)) in out.iter_mut().zip(&tabs) {
                it.hit = Hit::ResTab(*ring);
            }
        }
        Kind::Mixer => {
            out = tab_items(st, &["Output", "Input"], Hit::MixTab);
            let (sx, sw) = slider(w);
            for row in 0..mix_rows(d) {
                let y = HEAD + 2.0 + TAB_H + 10.0 + row as f64 * ROW;
                out.push(item(Hit::Level(row), sx - 6.0, y + 26.0, sw + 12.0, 22.0));
                out.push(item(Hit::Mute(row), w - PAD - 36.0, y + 9.0, 36.0, 36.0));
            }
        }
        Kind::Media => {
            if st.app.media.borrow().bus.is_some() {
                // Bottom-aligned with the cover; the first button's glyph lines up with the text above.
                for i in 0..3u8 {
                    out.push(item(Hit::Media(i), MEDIA_TEXT - 8.0 + i as f64 * 46.0, HEAD + 2.0 + ART - 40.0, 40.0, 40.0));
                }
            }
        }
        Kind::Bluetooth => {
            if d.bt.chosen().is_some() {
                out.push(item(Hit::BtPower, w - PAD - 52.0, HEAD + 2.0 + 10.0, 52.0, 26.0));
                let top = HEAD + 2.0 + 44.0 + 6.0;
                for i in 0..devices(&d.bt).len() {
                    out.push(item(Hit::BtDevice(i), PAD - 6.0, top + i as f64 * BT_ROW, w - 2.0 * PAD + 12.0, BT_ROW - 4.0));
                }
            }
        }
        Kind::Notes => {}
        Kind::Crosshair => {
            out.push(item(Hit::AimOn, w - PAD - 52.0, HEAD + 2.0 + 10.0, 52.0, 26.0));
            let top = HEAD + 2.0 + 44.0;
            let chips = |out: &mut Vec<Item>, row: f64, labels: &[&str], make: fn(u8) -> Hit| {
                let mut x = PAD + AIM_LABEL;
                for (i, l) in labels.iter().enumerate() {
                    let cw = pill_w(st, l) - 4.0;
                    out.push(item(make(i as u8), x, top + row * AIM_ROW + 6.0, cw, AIM_ROW - 12.0));
                    x += cw + 6.0;
                }
            };
            chips(&mut out, 0.0, &["Dot", "Cross"], Hit::AimStyle);
            chips(&mut out, 1.0, &["Small", "Medium", "Large"], Hit::AimSize);
            for i in 0..AIM_COLORS.len() {
                out.push(item(Hit::AimColor(i as u8), PAD + AIM_LABEL + 4.0 + i as f64 * AIM_SWATCH, top + 2.0 * AIM_ROW + 6.0, AIM_ROW - 12.0, AIM_ROW - 12.0));
            }
        }
    }
    out
}

struct Ink<'a> {
    st: &'a State,
    s: &'a gtk::Snapshot,
    pal: &'a Palette,
    now: i64,
}

impl Ink<'_> {
    fn text(&self, text: &str, px: f64, face: Face, color: Rgb, x: f64, mid: f64, w: f64, align: pango::Alignment) {
        draw::text(self.s, &self.st.paint, &self.st.app.cfg, text, px, face, color, x, mid, w, align);
    }

    fn icon(&self, name: &str, px: f64, fill: bool, color: Rgb, cx: f64, mid: f64) {
        draw::icon(self.s, &self.st.paint, &self.st.app.cfg, name, px, fill, color, cx, mid);
    }

    fn hot(&self, hit: Hit) -> bool {
        self.st.hot == Some(hit)
    }

    fn glow(&self, hit: Hit) -> f64 {
        self.st.feel.glow(hit, self.now)
    }

    /// Draws `it` as small as it's pressed.
    fn pressed(&self, it: &Item, depth: f64, draw: impl FnOnce()) {
        feel::scaled(self.s, self.st.feel.scale(it.hit, depth, self.now), it.x + it.w / 2.0, it.y + it.h / 2.0, draw);
    }

    /// The icon of `it`, swelling as it changes.
    #[allow(clippy::too_many_arguments)]
    fn face(&self, it: &Item, name: &'static str, px: f64, fill: bool, color: Rgb, cx: f64, mid: f64) {
        feel::scaled(self.s, self.st.feel.icon(it.hit, name, self.now), cx, mid, || self.icon(name, px, fill, color, cx, mid));
    }

    /// A rounded button that fills with the accent as it's `on`, with `inside` in the ink it's
    /// given.
    fn button(&self, it: &Item, on: bool, inside: impl FnOnce(Rgb)) {
        let lit = self.st.feel.on(it.hit, on, self.now);
        self.pressed(it, feel::PILL, || {
            let shape = draw::round(it.x, it.y, it.w, it.h, it.h / 2.0);
            feel::flood(self.s, &shape, self.pal.tile(0.08 + 0.06 * self.glow(it.hit)), self.pal.accent, lit, it.x + it.w / 2.0, it.y + it.h / 2.0);
            inside(self.pal.on_accent.mix(self.pal.ink_main, lit));
        });
    }

    /// A rounded label button; `on` fills it with the accent.
    fn pill(&self, it: &Item, label: &str, on: bool) {
        self.button(it, on, |ink| self.text(label, 13.0, Face::Text(500), ink, it.x, it.y + it.h / 2.0, it.w, pango::Alignment::Center));
    }

    fn switch(&self, it: &Item, on: bool) {
        let (x, y, w, h) = (it.x + 6.0, it.y + 2.0, it.w - 12.0, it.h - 4.0);
        // The same switch as Control Center's device rows.
        let on = self.st.feel.on(it.hit, on, self.now);
        let track = self.pal.accent.mix(self.pal.ink_main.alpha(0.18 + 0.06 * self.glow(it.hit)), on);
        draw::fill(self.s, &draw::round(x, y, w, h, h / 2.0), track);
        let k = h - 6.0;
        let kx = x + 3.0 + (w - k - 6.0) * on;
        draw::fill(self.s, &draw::round(kx, y + 3.0, k, k, k / 2.0), self.pal.on_accent.mix(self.pal.ink_main, on));
    }

    fn tabs(&self, items: &[Item], labels: &[&str], chosen: usize) {
        for (i, (it, l)) in items.iter().zip(labels).enumerate() {
            let on = i == chosen;
            let lit = self.st.feel.on(it.hit, on, self.now);
            self.pressed(it, feel::PILL, || {
                let back = self.pal.accent.mix(faint(self.pal.tile(0.12), self.glow(it.hit)), lit);
                draw::fill(self.s, &draw::round(it.x, it.y, it.w, it.h, it.h / 2.0), back);
                self.text(l, 13.0, Face::Text(if on { 600 } else { 500 }), self.pal.on_accent.mix(self.pal.ink_meta, lit), it.x, it.y + it.h / 2.0, it.w, pango::Alignment::Center);
            });
        }
    }

    fn empty(&self, glyph: &str, text: &str, w: f64, top: f64, h: f64) {
        let mid = top + h / 2.0;
        self.icon(glyph, 34.0, false, self.pal.ink_faint, w / 2.0, mid - 14.0);
        self.text(text, 13.0, Face::Text(520), self.pal.ink_meta, 0.0, mid + 20.0, w, pango::Alignment::Center);
    }
}

pub fn draw(st: &State, s: &gtk::Snapshot, kind: Kind, pal: &Palette, w: f64, h: f64, now: i64) {
    let ink = Ink { st, s, pal, now };
    let left = pango::Alignment::Left;
    let items = items(st, kind, w);
    let d = &st.data;
    match kind {
        Kind::Recorder => {
            let status = gsr::status();
            let (line, color) = match status {
                None if gsr::busy() => ("Starting…".to_string(), pal.ink_meta),
                None if !gsr::installed() => ("gpu-screen-recorder is not installed".to_string(), RED),
                None => ("Ready".to_string(), pal.ink_meta),
                Some(s) => match (s.mode, s.taping, s.paused) {
                    (Mode::Record, _, true) => (format!("Paused · {}", gsr::clock(s.secs)), RED),
                    (Mode::Record, _, false) | (Mode::Replay, true, _) => (format!("Recording · {}", gsr::clock(s.secs)), RED),
                    (Mode::Replay, false, _) => (format!("Keeping the last {}", gsr::span(s.replay)), pal.accent),
                    (Mode::Stream, _, _) => (format!("Live · {}", gsr::clock(s.secs)), RED),
                },
            };
            ink.text(&line, 13.0, Face::Number(540), color, PAD + 2.0, HEAD + 6.0, w - 2.0 * PAD, left);
            let replay = status.is_some_and(|s| s.mode == Mode::Replay);
            let taping = status.is_some_and(|s| s.mode == Mode::Record || s.taping);
            let running = status.is_some();
            for it in &items {
                let Hit::Rec(r) = it.hit else { continue };
                match r {
                    Rec::Region | Rec::Screen | Rec::Record | Rec::Save => {
                        // Region and Screen start a recording, so they rest while one runs.
                        let live = match r { Rec::Save => replay, Rec::Region | Rec::Screen => !running, _ => true };
                        let on = r == Rec::Record && taping;
                        let glow = if live { 0.07 * ink.glow(it.hit) } else { 0.0 };
                        let lit = st.feel.on(it.hit, on, now);
                        let (cx, cy) = (it.x + it.w / 2.0, it.y + it.h / 2.0);
                        let (glyph, label) = match r {
                            Rec::Region => ("crop_free", "Region"),
                            Rec::Screen => ("desktop_windows", "Screen"),
                            Rec::Record if on => ("stop", "Stop"),
                            Rec::Record => ("radio_button_checked", "Record"),
                            _ => ("fast_rewind", "Save clip"),
                        };
                        let tint = if r == Rec::Record { RED } else { pal.ink_main };
                        ink.pressed(it, if live { feel::PILL } else { 0.0 }, || {
                            let shape = draw::round(it.x, it.y, it.w, it.h, 14.0 * st.app.round());
                            feel::flood(s, &shape, pal.tile(0.07 + glow), RED.alpha(0.2 + glow), lit, cx, cy);
                            s.push_opacity(if live { 1.0 } else { 0.38 });
                            ink.face(it, glyph, 26.0, on, tint, cx, cy);
                            s.pop();
                        });
                        s.push_opacity(if live { 1.0 } else { 0.38 });
                        ink.text(label, 12.0, Face::Text(520), pal.ink_meta, it.x - 6.0, it.y + it.h + 13.0, it.w + 12.0, pango::Alignment::Center);
                        s.pop();
                    }
                    Rec::Replay => {
                        let mid = it.y + it.h / 2.0;
                        ink.button(it, replay, |tint| {
                            ink.face(it, "replay", 16.0, false, tint, it.x + 18.0, mid);
                            ink.text(replay_label(status), 13.0, Face::Text(560), tint, it.x + 30.0, mid, it.w - 34.0, left);
                        });
                    }
                    Rec::Sound(sound) => {
                        let (on, mid) = (sound.on(), it.y + it.h / 2.0);
                        let (glyph, label) = match (sound, on) {
                            (gsr::Sound::System, true) => ("volume_up", "System sound"),
                            (gsr::Sound::System, false) => ("volume_off", "System sound"),
                            (gsr::Sound::Mic, true) => ("mic", "Microphone"),
                            (gsr::Sound::Mic, false) => ("mic_off", "Microphone"),
                        };
                        ink.button(it, on, |tint| {
                            ink.face(it, glyph, 17.0, on, tint, it.x + 19.0, mid);
                            ink.text(label, 13.0, Face::Text(560), tint, it.x + 32.0, mid, it.w - 38.0, left);
                        });
                    }
                    Rec::Pause => ink.pill(it, pause_label(status).unwrap_or(""), false),
                    Rec::Folder => {
                        let mid = it.y + it.h / 2.0;
                        ink.button(it, false, |tint| {
                            ink.icon("folder_open", 17.0, false, tint, it.x + 19.0, mid);
                            ink.text("Open recordings folder", 13.0, Face::Text(560), tint, it.x + 32.0, mid, it.w - 36.0, left);
                        });
                    }
                    Rec::Settings => {
                        ink.button(it, false, |tint| ink.icon("settings", 18.0, false, tint, it.x + it.w / 2.0, it.y + it.h / 2.0));
                    }
                }
            }
        }
        Kind::Resources => {
            let tabs = d.tabs();
            let chosen = tabs.iter().position(|(ring, _)| *ring == d.res_tab).unwrap_or(0);
            let ring = tabs[chosen].0;
            let labels: Vec<&str> = tabs.iter().map(|(_, l)| *l).collect();
            ink.tabs(&items, &labels, chosen);
            let to = crate::sysmon::now();
            let readings = crate::sysmon::since(to - SPAN);
            let latest = crate::sysmon::latest().unwrap_or_default();
            let words = |s: &crate::sysmon::Stats| crate::syschart::words(ring, s);
            let value = if crate::syschart::value(ring, &latest).is_some() { words(&latest) } else { "–".into() };
            let top = HEAD + 2.0 + TAB_H + 14.0;
            let mid = top + VALUE_H / 2.0 - 4.0;
            let vw = draw::width(&st.paint, &st.app.cfg, &value, 30.0, Face::Number(620)).ceil() + 4.0;
            ink.text(&value, 30.0, Face::Number(620), pal.ink_main, PAD + 2.0, mid, vw, left);
            // Beside it: the average and the peak over the graph's span (memory: of how much).
            let shown: Vec<&crate::sysmon::Reading> = readings.iter().filter(|r| r.at >= to - SPAN && crate::syschart::value(ring, &r.stats).is_some()).collect();
            let raw = |r: &crate::sysmon::Reading| match ring {
                1 => r.stats.used,
                3 => r.stats.temp.unwrap_or(0.0),
                _ => crate::syschart::value(ring, &r.stats).unwrap_or(0.0),
            };
            if shown.len() >= 2 {
                let mean = shown.iter().map(|r| raw(r)).sum::<f64>() / shown.len() as f64;
                let peak = shown.iter().copied().max_by(|a, b| raw(a).total_cmp(&raw(b))).map(|r| r.stats).unwrap_or(latest);
                let mut avg = latest;
                match ring {
                    0 => avg.cpu = mean,
                    1 => avg.used = mean,
                    2 => avg.gpu = Some(mean),
                    _ => avg.temp = Some(mean),
                }
                let first = if ring == 1 { format!("of {:.0} GB", latest.total) } else { format!("Average {}", words(&avg)) };
                let (rx, rw) = (PAD + vw + 12.0, w - 2.0 * PAD - vw - 12.0);
                let right = pango::Alignment::Right;
                ink.text(&first, 12.0, Face::Number(500), pal.ink_meta, rx, mid - 8.0, rw, right);
                ink.text(&format!("Peak {}", words(&peak)), 12.0, Face::Number(500), pal.ink_meta, rx, mid + 9.0, rw, right);
            }
            // The graph, the whole width, taking whatever height the card was given.
            let (gx, gw, gy) = (PAD, w - 2.0 * PAD, top + VALUE_H);
            let gh = (h - gy - PAD).max(GRAPH_H);
            let frame = draw::round(gx, gy, gw, gh, INNER_RADIUS * st.app.round());
            draw::fill(s, &frame, pal.ink_main.alpha(0.05));
            s.push_rounded_clip(&frame);
            // Room over the line at the top; the area under it runs down to the frame's edge.
            let (py, ph) = (gy + 10.0, gh - 10.0);
            s.append_color(&pal.ink_main.alpha(0.06).rgba(), &gtk::graphene::Rect::new(gx as f32, (py + ph / 2.0).round() as f32 - 0.5, gw as f32, 1.0));
            let mut marks: Vec<crate::chart::Mark> = Vec::new();
            for (i, r) in readings.iter().enumerate() {
                let Some(v) = crate::syschart::value(ring, &r.stats) else {
                    if let Some(m) = marks.last_mut() {
                        m.end = true;
                    }
                    continue;
                };
                if let Some(m) = marks.last_mut().filter(|_| i > 0 && r.at - readings[i - 1].at > 60.0) {
                    m.end = true;
                }
                marks.push(crate::chart::Mark { at: r.at, value: v, alt: false, end: r.end });
            }
            let x_at = |at: f64| gx + gw - (to - at) / SPAN * gw;
            let y_at = |v: f64| py + ph * (1.0 - v.clamp(0.0, 1.0));
            for run in marks.split_inclusive(|m| m.end) {
                crate::chart::line(s, run, &x_at, &y_at, pal.accent, 0.22);
            }
            s.pop();
        }
        Kind::Mixer => {
            ink.tabs(&items, &["Output", "Input"], d.mix_tab);
            let top = HEAD + 2.0 + TAB_H + 10.0;
            let Some(mix) = d.mix.as_ref() else {
                ink.text(if crate::audio::live() { "Loading…" } else { "Sound isn't available" }, 13.0, Face::Text(500), pal.ink_meta, 0.0, top + ROW / 2.0, w, pango::Alignment::Center);
                return;
            };
            let input = d.mix_tab == 1;
            let (sx, sw) = slider(w);
            let scale = st.paint.scale_factor();
            for row in 0..mix_rows(d) {
                let Some(ch) = d.channel(row) else { continue };
                let y = top + row as f64 * ROW;
                let (name, icon) = if row == 0 { (ch.name.clone(), None) } else {
                    d.faces.borrow_mut().entry((ch.name.clone(), ch.binary.clone())).or_insert_with(|| {
                        let icon = [ch.name.to_lowercase(), ch.binary.clone()].into_iter().filter(|id| !id.is_empty()).find_map(|id| draw::app_icon(&st.app.apps, &id, 32, scale));
                        (audio::who(&st.app, &ch), icon)
                    }).clone()
                };
                if row == 0 {
                    draw::fill(s, &draw::round(PAD, y + 9.0, 34.0, 34.0, 17.0), pal.accent.alpha(0.18));
                    ink.icon(if input { "mic" } else { "speaker" }, 19.0, true, pal.accent, PAD + 17.0, y + 26.0);
                } else {
                    match icon {
                        Some(p) => draw::paintable(s, &p, PAD + 1.0, y + 10.0, 32.0),
                        None => draw::monogram(s, &st.paint, &st.app.cfg, &name, PAD + 1.0, y + 10.0, 32.0, pal.ink_main.alpha(0.1), pal.ink_main),
                    }
                }
                let level = match d.sliding {
                    Some((r, v)) if r == row => v,
                    _ => ch.level,
                };
                ink.text(&name, 13.0, Face::Text(if row == 0 { 600 } else { 540 }), pal.ink_main, sx, y + 16.0, sw - 44.0, left);
                ink.text(&format!("{:.0}%", level * 100.0), 12.0, Face::Number(520), pal.ink_meta, sx + sw - 44.0, y + 16.0, 44.0, pango::Alignment::Right);
                let ty = y + 36.0;
                let frac = level.clamp(0.0, 1.0);
                draw::fill(s, &draw::round(sx, ty - 3.0, sw, 6.0, 3.0), pal.ink_main.alpha(0.12));
                let mute = Hit::Mute(row);
                let quiet = st.feel.on(mute, ch.muted, now);
                let tint = pal.ink_faint.mix(pal.accent, quiet);
                let full = sw * frac * (1.0 - quiet);
                if full >= 1.0 {
                    draw::fill(s, &draw::round(sx, ty - 3.0, full.max(6.0), 6.0, 3.0), tint);
                }
                let held = ink.hot(Hit::Level(row)) || matches!(d.sliding, Some((r, _)) if r == row);
                let knob = 14.0 + 2.0 * st.feel.on(Hit::Level(row), held, now);
                draw::fill(s, &draw::round(sx + sw * frac - knob / 2.0, ty - knob / 2.0, knob, knob, knob / 2.0), tint);
                let glyph = match (input, ch.muted) {
                    (false, false) => "volume_up",
                    (false, true) => "volume_off",
                    (true, false) => "mic",
                    (true, true) => "mic_off",
                };
                let (cx, cy) = (w - PAD - 18.0, y + 27.0);
                feel::scaled(s, st.feel.scale(mute, feel::SMALL, now), cx, cy, || {
                    draw::fill(s, &draw::round(cx - 18.0, cy - 18.0, 36.0, 36.0, 18.0), pal.ink_main.alpha(0.09 * ink.glow(mute)));
                    feel::scaled(s, st.feel.icon(mute, glyph, now), cx, cy, || ink.icon(glyph, 20.0, false, RED.mix(pal.ink_meta, quiet), cx, cy));
                });
            }
            if mix.apps.is_empty() {
                let y = top + mix_rows(d) as f64 * ROW;
                ink.text(if input { "No apps are listening" } else { "No apps are playing" }, 13.0, Face::Text(500), pal.ink_meta, 0.0, y + 18.0, w, pango::Alignment::Center);
            }
        }
        Kind::Media => {
            let m = st.app.media.borrow();
            if m.bus.is_none() {
                ink.empty("music_off", "Nothing playing", w, HEAD, h - HEAD - PAD);
                return;
            }
            let art = draw::round(PAD, HEAD + 2.0, ART, ART, INNER_RADIUS * st.app.round());
            match &m.art {
                Some(tex) => {
                    s.push_rounded_clip(&art);
                    s.append_texture(tex, art.bounds());
                    s.pop();
                }
                None => {
                    draw::fill(s, &art, m.tint.unwrap_or(pal.accent).alpha(0.2));
                    ink.icon("music_note", 34.0, true, m.tint.unwrap_or(pal.accent), PAD + ART / 2.0, HEAD + 2.0 + ART / 2.0);
                }
            }
            let tx = MEDIA_TEXT;
            let title = if m.title.is_empty() { m.player.as_str() } else { m.title.as_str() };
            ink.text(title, 15.0, Face::Text(600), pal.ink_main, tx, HEAD + 14.0, w - tx - PAD, left);
            ink.text(&m.artist, 13.0, Face::Text(450), pal.ink_meta, tx, HEAD + 34.0, w - tx - PAD, left);
            for it in &items {
                let Hit::Media(i) = it.hit else { continue };
                let live = match i {
                    0 => m.can_prev,
                    2 => m.can_next,
                    _ => true,
                };
                let main = i == 1;
                let glow = ink.glow(it.hit);
                let back = if main { pal.accent.alpha(1.0 - 0.1 * glow) } else { pal.ink_main.alpha(if live { 0.1 * glow } else { 0.0 }) };
                let glyph = match i {
                    0 => "skip_previous",
                    1 if m.playing => "pause",
                    1 => "play_arrow",
                    _ => "skip_next",
                };
                let tint = if main { pal.on_accent } else if live { pal.ink_main } else { pal.ink_faint };
                ink.pressed(it, if live { feel::SMALL } else { 0.0 }, || {
                    draw::fill(s, &draw::round(it.x, it.y, it.w, it.h, it.h / 2.0), back);
                    ink.face(it, glyph, 24.0, true, tint, it.x + it.w / 2.0, it.y + it.h / 2.0);
                });
            }
            if m.length > 0.0 {
                let pos = if m.playing { m.position + (crate::app::App::now() - m.position_at) as f64 / 1e6 } else { m.position };
                let frac = (pos / m.length).clamp(0.0, 1.0);
                let y = HEAD + 2.0 + ART + 18.0;
                draw::fill(s, &draw::round(PAD, y, w - 2.0 * PAD, 4.0, 2.0), pal.ink_main.alpha(0.12));
                draw::fill(s, &draw::round(PAD, y, ((w - 2.0 * PAD) * frac).max(4.0), 4.0, 2.0), pal.accent);
                let t = |secs: f64| gsr::clock(secs.max(0.0) as u64);
                ink.text(&t(pos), 11.5, Face::Number(500), pal.ink_meta, PAD, y + 17.0, 80.0, left);
                ink.text(&t(m.length), 11.5, Face::Number(500), pal.ink_meta, w - PAD - 80.0, y + 17.0, 80.0, pango::Alignment::Right);
            }
        }
        Kind::Bluetooth => {
            let Some(adapter) = d.bt.chosen() else {
                ink.empty("bluetooth_disabled", if d.bt_reading { "Loading…" } else { "No Bluetooth adapter" }, w, HEAD, h - HEAD - PAD);
                return;
            };
            let mid = HEAD + 2.0 + 22.0;
            ink.text(if adapter.powered { "On" } else { "Off" }, 14.0, Face::Text(600), pal.ink_main, PAD + 2.0, mid - 8.0, 160.0, left);
            let connected = d.bt.on(&adapter.path).filter(|x| x.connected).count();
            let sub = if !adapter.powered { "Turn on to use devices".to_string() } else if connected == 0 { "Not connected".to_string() } else { format!("{connected} connected") };
            ink.text(&sub, 12.0, Face::Text(480), pal.ink_meta, PAD + 2.0, mid + 10.0, w - 2.0 * PAD - 60.0, left);
            if let Some(it) = items.iter().find(|i| i.hit == Hit::BtPower) {
                ink.switch(it, adapter.powered);
            }
            draw::fill(s, &draw::round(PAD, HEAD + 2.0 + 44.0, w - 2.0 * PAD, 1.0, 0.0), pal.hairline);
            let list = devices(&d.bt);
            let top = HEAD + 2.0 + 44.0 + 6.0;
            if list.is_empty() {
                ink.text("No paired devices", 13.0, Face::Text(500), pal.ink_meta, 0.0, top + BT_ROW / 2.0, w, pango::Alignment::Center);
            }
            s.push_opacity(if adapter.powered { 1.0 } else { 0.45 });
            for (i, dev) in list.iter().enumerate() {
                let it = &items.iter().find(|x| x.hit == Hit::BtDevice(i));
                let y = top + i as f64 * BT_ROW;
                if let Some(it) = it.filter(|_| adapter.powered) {
                    ink.pressed(it, feel::ROW, || draw::fill(s, &draw::round(it.x, it.y, it.w, it.h, 14.0 * st.app.round()), pal.ink_main.alpha(0.07 * ink.glow(it.hit))));
                }
                let busy = d.bt_busy.contains(&dev.path);
                let lit = st.feel.on(Hit::BtDevice(i), dev.connected, now);
                feel::flood(s, &draw::round(PAD, y + 6.0, 34.0, 34.0, 17.0), pal.ink_main.alpha(0.1), pal.accent, lit, PAD + 17.0, y + 23.0);
                ink.icon(bluez::symbol(&dev.icon), 18.0, true, pal.on_accent.mix(pal.ink_main, lit), PAD + 17.0, y + 23.0);
                ink.text(&dev.name, 13.5, Face::Text(560), pal.ink_main, PAD + 46.0, y + 15.0, w - 2.0 * PAD - 50.0, left);
                let state = match (busy, dev.connected, dev.battery) {
                    (true, true, _) => "Disconnecting…".to_string(),
                    (true, false, _) => "Connecting…".to_string(),
                    (false, true, Some(b)) => format!("Connected · {b}%"),
                    (false, true, None) => "Connected".to_string(),
                    (false, false, _) => "Paired".to_string(),
                };
                ink.text(&state, 12.0, Face::Text(480), if dev.connected { pal.accent } else { pal.ink_meta }, PAD + 46.0, y + 33.0, w - 2.0 * PAD - 50.0, left);
            }
            s.pop();
        }
        Kind::Notes => {
            let (fx, fy, fw, fh) = notes_field(w, h);
            draw::fill(s, &draw::round(fx, fy, fw, fh, INNER_RADIUS * st.app.round()), pal.ink_main.alpha(0.05));
            let b = st.notes.buffer();
            if b.char_count() == 0 {
                ink.text("Write something here…", 14.0, Face::Text(450), pal.ink_faint, fx + 12.0, fy + 18.0, fw - 24.0, left);
            }
        }
        Kind::Crosshair => {
            let aim = &st.aim;
            let mid = HEAD + 2.0 + 22.0;
            ink.text("Show crosshair", 14.0, Face::Text(600), pal.ink_main, PAD + 2.0, mid, 180.0, left);
            if let Some(it) = items.iter().find(|i| i.hit == Hit::AimOn) {
                ink.switch(it, aim.on);
            }
            let top = HEAD + 2.0 + 44.0;
            for (row, label) in ["Style", "Size", "Color"].iter().enumerate() {
                ink.text(label, 13.0, Face::Text(500), pal.ink_meta, PAD + 2.0, top + row as f64 * AIM_ROW + AIM_ROW / 2.0, AIM_LABEL - 4.0, left);
            }
            let labels = ["Dot", "Cross", "Small", "Medium", "Large"];
            for it in &items {
                match it.hit {
                    Hit::AimStyle(v) => ink.pill(it, labels[v as usize], aim.style == v),
                    Hit::AimSize(v) => ink.pill(it, labels[2 + v as usize], aim.size == v),
                    Hit::AimColor(v) => {
                        let on = aim.color == v;
                        // The chosen colour sits on an accent disc, like a selected pill.
                        let disc = pal.accent.mix(faint(pal.tile(0.14), ink.glow(it.hit)), st.feel.on(it.hit, on, now));
                        ink.pressed(it, feel::SMALL, || {
                            draw::fill(s, &draw::round(it.x - 4.0, it.y - 4.0, it.w + 8.0, it.h + 8.0, it.h / 2.0 + 4.0), disc);
                            draw::fill(s, &draw::round(it.x, it.y, it.w, it.h, it.h / 2.0), AIM_COLORS[v as usize]);
                        });
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The crosshair at the screen's centre, outlined so it reads on light and dark scenes.
pub fn crosshair(s: &gtk::Snapshot, aim: &Aim, cx: f64, cy: f64) {
    let color = AIM_COLORS[(aim.color as usize).min(AIM_COLORS.len() - 1)];
    let edge = Rgb::new(0.0, 0.0, 0.0).alpha(0.7);
    let size = aim.size.min(2) as f64;
    let rect = |x: f64, y: f64, w: f64, h: f64, r: f64, c: Rgb| draw::fill(s, &draw::round(x, y, w, h, r), c);
    if aim.style == 0 {
        let d = 4.0 + size * 2.0;
        rect(cx - d / 2.0 - 1.0, cy - d / 2.0 - 1.0, d + 2.0, d + 2.0, d / 2.0 + 1.0, edge);
        rect(cx - d / 2.0, cy - d / 2.0, d, d, d / 2.0, color);
        return;
    }
    let (arm, gap, t) = (6.0 + size * 4.0, 3.0 + size, 2.0);
    let arms = [(cx - t / 2.0, cy - gap - arm, t, arm), (cx - t / 2.0, cy + gap, t, arm), (cx - gap - arm, cy - t / 2.0, arm, t), (cx + gap, cy - t / 2.0, arm, t)];
    for (x, y, w, h) in arms {
        rect(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 1.5, edge);
    }
    for (x, y, w, h) in arms {
        rect(x, y, w, h, 1.0, color);
    }
}
