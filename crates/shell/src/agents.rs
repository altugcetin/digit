//! How much of their limits coding agents have used, for Control Center's Agent usage and the
//! desktop widget. T3 Code tells of every agent it runs while it's open (`t3 usage limits`), and
//! Codex writes its own into the files of its sessions with every answer; what was said last
//! counts. Only those numbers are read, and nothing but this computer is asked. What was known
//! last is kept, for while T3 Code is closed.

use crate::app::App;
use crate::chart::Colors;
use crate::draw::{self, Face};
use gtk::{gio, glib, graphene, gsk, pango, prelude::*};
use kit::palette::RED;
use std::cell::{Cell, RefCell};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// One limit: how much of it is used, 0 to 1, how long it lasts and when it starts over
/// (Unix seconds).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Limit {
    used: f64,
    minutes: i64,
    resets: i64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Agent {
    name: String,
    /// When it last said (Unix seconds).
    at: i64,
    limits: Vec<Limit>,
}

/// An agent as it's shown: its limits, the shortest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub glyph: &'static str,
    pub name: String,
    /// How long ago it said so: "now", "12 min ago".
    pub ago: String,
    pub limits: Vec<Part>,
}

/// One of its limits: "5h" or in full "5 hours", how much is used, and how long until it starts over, "" once it has.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub title: String,
    pub used: f64,
    pub left: String,
}

impl Meter {
    /// The limit that is nearly used up, if one is: then it matters when it starts over.
    pub fn tight(&self) -> Option<&Part> {
        self.limits.iter().filter(|l| l.used >= TIGHT).max_by(|a, b| a.used.total_cmp(&b.used))
    }
}

const TIGHT: f64 = 0.8;

/// How many agents the desktop widget has room for.
pub const SHOWN: usize = 4;
/// Seconds between readings for the widget, and how old what T3 Code said may get meanwhile: it
/// costs more to ask.
const EVERY: u32 = 60;
const ASK: i64 = 300;
/// How much of a session's end is read first, and at most.
const TAIL: u64 = 256 << 10;
const MOST: u64 = 16 << 20;

thread_local! {
    static AGENTS: RefCell<Vec<Agent>> = const { RefCell::new(Vec::new()) };
    static READING: Cell<bool> = const { Cell::new(false) };
    /// When T3 Code was asked last.
    static ASKED: Cell<i64> = const { Cell::new(0) };
    static DESK: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
}

fn now() -> i64 {
    glib::real_time() / 1_000_000
}

/// Whether any agent on this computer has said how much is used.
pub fn any() -> bool {
    AGENTS.with_borrow(|a| !a.is_empty())
}

/// The agents there are, by name.
pub fn cells() -> Vec<Meter> {
    AGENTS.with_borrow(|a| cells_of(a, now()))
}

fn cells_of(agents: &[Agent], now: i64) -> Vec<Meter> {
    let part = |l: &Limit| {
        // It has started over since, and nothing was used of it that this computer knows of.
        let over = l.resets <= now;
        Part { name: lasts(l.minutes), title: title(l.minutes), used: if over { 0.0 } else { l.used }, left: if over { String::new() } else { format!("{} left", span(l.resets - now)) } }
    };
    agents.iter().map(|a| Meter { glyph: glyph(&a.name), name: a.name.clone(), ago: ago(now - a.at), limits: a.limits.iter().map(part).collect() }).collect()
}

fn lasts(minutes: i64) -> String {
    match minutes {
        10_080 => "week".into(),
        m if m >= 1440 => format!("{}d", m / 1440),
        m if m >= 60 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

fn title(minutes: i64) -> String {
    match minutes {
        10_080 => "Week".into(),
        m if m >= 1440 => format!("{} days", m / 1440),
        60 => "1 hour".into(),
        m if m >= 60 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }
}

/// The card with an agent's limits: the space over it, its head, and each limit.
const OVER: f64 = 6.0;
const HEAD: f64 = 42.0;
const LIMIT: f64 = 40.0;
const UNDER: f64 = 8.0;

/// How tall the card is with `limits` of them, the space over it included.
pub fn card_height(limits: usize) -> f64 {
    OVER + HEAD + LIMIT * limits as f64 + UNDER
}

/// Draws the card of `c` at `y` as far as `reveal` shows it: every limit with how much of it is
/// used and how long until it starts over. Returns the height it takes.
#[allow(clippy::too_many_arguments)]
pub fn card(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &crate::config::Config, colors: Colors, round: f64, c: &Meter, x0: f64, y: f64, inner: f64, reveal: f64) -> f64 {
    let full = card_height(c.limits.len());
    let seen = full * reveal;
    if seen < 0.5 {
        return 0.0;
    }
    s.push_clip(&graphene::Rect::new((x0 - 8.0) as f32, y as f32, (inner + 16.0) as f32, seen as f32));
    s.push_opacity(reveal.powf(0.6));
    let top = y + OVER;
    // On a card of its own its content keeps in from the card's edges.
    let inset = colors.fill.map_or(0.0, |f| {
        draw::fill(s, &draw::round(x0, top, inner, full - OVER, 20.0 * round), f);
        16.0
    });
    let (x, w) = (x0 + inset, inner - 2.0 * inset);
    let (left, right) = (pango::Alignment::Left, pango::Alignment::Right);
    let mid = top + HEAD / 2.0;
    draw::icon(s, widget, cfg, c.glyph, 18.0, true, colors.meta, x + 9.0, mid);
    draw::text(s, widget, cfg, &c.name, 14.0, Face::Text(560), colors.ink, x + 26.0, mid, w - 130.0, left);
    draw::text(s, widget, cfg, &c.ago, 12.0, Face::Text(450), colors.meta, x + w - 100.0, mid, 100.0, right);
    for (i, l) in c.limits.iter().enumerate() {
        let mid = top + HEAD + LIMIT * i as f64 + 8.0;
        let used = format!("{}%", (l.used * 100.0).round());
        let uw = draw::width(widget, cfg, &used, 13.0, Face::Number(560)).ceil() + 2.0;
        draw::text(s, widget, cfg, &l.title, 13.0, Face::Text(500), colors.ink, x, mid, 90.0, left);
        draw::text(s, widget, cfg, &used, 13.0, Face::Number(560), colors.ink, x + w - uw, mid, uw, right);
        draw::text(s, widget, cfg, &l.left, 12.0, Face::Number(430), colors.meta, x + 92.0, mid, w - 92.0 - uw - 10.0, right);
        let bar = |w: f64| -> gsk::RoundedRect { draw::round(x, mid + 12.0, w, 5.0, 2.5) };
        draw::fill(s, &bar(w), colors.ink.alpha(0.14));
        if l.used > 0.0 {
            draw::fill(s, &bar((w * l.used).max(5.0)), if l.used >= 0.9 { RED } else { colors.line });
        }
    }
    s.pop();
    s.pop();
    seen
}

/// "6d 4h", "2h 14m", "9m".
fn span(secs: i64) -> String {
    let m = (secs + 59) / 60;
    match m {
        m if m >= 1440 => format!("{}d {}h", m / 1440, m % 1440 / 60),
        m if m >= 60 => format!("{}h {}m", m / 60, m % 60),
        m => format!("{m}m"),
    }
}

fn ago(secs: i64) -> String {
    match secs / 60 {
        ..=0 => "now".into(),
        m if m < 60 => format!("{m} min ago"),
        m if m < 1440 => format!("{} h ago", m / 60),
        m => format!("{} d ago", m / 1440),
    }
}

fn glyph(name: &str) -> &'static str {
    match name {
        "Codex" => "terminal",
        "Claude" => "emergency",
        _ => "smart_toy",
    }
}

fn file() -> PathBuf {
    kit::theme::state_dir().join("agent-usage.json")
}

/// Takes back what was known last, and reads what there is.
pub fn start(app: &Rc<App>) {
    let kept = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    AGENTS.set(kept);
    refresh(app, Some(0));
}

/// Control Center opened, where it's `shown` or not.
pub fn opened(app: &Rc<App>, shown: bool) {
    refresh(app, shown.then_some(i64::from(EVERY)));
}

/// What was said last of each agent, in `known` or `found`, by name.
fn newest(known: Vec<Agent>, found: Vec<Agent>) -> Vec<Agent> {
    let mut all: Vec<Agent> = Vec::new();
    for agent in known.into_iter().chain(found) {
        match all.iter_mut().find(|a| a.name == agent.name) {
            Some(a) if agent.at >= a.at => *a = agent,
            Some(_) => {}
            None => all.push(agent),
        }
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// Reads what there is anew and shows it. `ask`: asks T3 Code too, if it wasn't for so many
/// seconds.
fn refresh(app: &Rc<App>, ask: Option<i64>) {
    if READING.replace(true) {
        return;
    }
    let weak = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let mut found: Vec<Agent> = gio::spawn_blocking(|| codex(&home()).into_iter().collect()).await.unwrap_or_default();
        if ask.is_some_and(|secs| now() - ASKED.get() >= secs) {
            ASKED.set(now());
            found.extend(t3().await);
        }
        READING.set(false);
        let Some(app) = weak.upgrade() else { return };
        let known = AGENTS.take();
        let all = newest(known.clone(), found);
        let (changed, resized) = (all != known, all.len() != known.len());
        if changed && let Ok(bytes) = serde_json::to_vec(&all) {
            kit::atomic::write_behind(file(), bytes, |r| if let Err(e) = r { eprintln!("digit: agent usage: {e}") });
        }
        AGENTS.set(all);
        if resized {
            // The desktop's icons make way for the wider widget.
            crate::deskicons::apply(&app);
        }
        if let Some(c) = app.control.borrow().as_ref() {
            c.agents();
        }
        // Also when nothing changed: the time left has.
        crate::deskcards::agents_changed();
    });
}

/// The desktop widget came out or went away: while it's out, it's kept up to date.
pub fn desk(app: &Rc<App>, on: bool) {
    let running = DESK.with_borrow(Option::is_some);
    if on && !running {
        refresh(app, Some(ASK));
        let weak = Rc::downgrade(app);
        let id = glib::timeout_add_seconds_local(EVERY, move || {
            let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
            if !crate::idle::away() { refresh(&app, Some(ASK)); }
            glib::ControlFlow::Continue
        });
        DESK.set(Some(id));
    } else if !on && let Some(id) = DESK.take() {
        id.remove();
    }
}

/// What T3 Code says of its agents, nothing while it isn't open or there.
async fn t3() -> Vec<Agent> {
    let Some(program) = glib::find_program_in_path("t3").or_else(|| Some(glib::home_dir().join(".local/bin/t3")).filter(|p| p.is_file())) else { return Vec::new() };
    let Ok(p) = gio::Subprocess::newv(&[program.as_os_str(), "usage".as_ref(), "limits".as_ref()], gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE) else { return Vec::new() };
    match glib::future_with_timeout(std::time::Duration::from_secs(10), p.communicate_utf8_future(None)).await {
        Ok(Ok((Some(out), _))) => t3_said(&out),
        Ok(_) => Vec::new(),
        Err(_) => {
            p.force_exit();
            Vec::new()
        }
    }
}

fn t3_said(out: &str) -> Vec<Agent> {
    let Ok(out) = serde_json::from_str::<serde_json::Value>(out) else { return Vec::new() };
    let time = |v: &serde_json::Value| Some(glib::DateTime::from_iso8601(v.as_str()?, None).ok()?.to_unix());
    let accounts = out["accounts"].as_array().into_iter().flatten().filter_map(|a| {
        let mut limits: Vec<Limit> = Vec::new();
        for w in a["limits"]["windows"].as_array()? {
            let minutes = w["windowDurationMins"].as_i64().or(match w["kind"].as_str() { Some("session") => Some(300), Some("weekly") => Some(10_080), _ => None });
            let (Some(used), Some(minutes), Some(resets)) = (w["usedPercent"].as_f64(), minutes, time(&w["resetsAt"])) else { continue };
            // A second one as long is a single model's.
            if !limits.iter().any(|l| l.minutes == minutes) {
                limits.push(Limit { used: (used / 100.0).clamp(0.0, 1.0), minutes, resets });
            }
        }
        limits.sort_by_key(|l| l.minutes);
        Some(Agent { name: a["displayName"].as_str()?.to_string(), at: time(&a["limits"]["checkedAt"])?, limits }).filter(|a| !a.limits.is_empty())
    }).collect();
    newest(Vec::new(), accounts)
}

/// Where Codex keeps its files.
fn home() -> PathBuf {
    std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()).map_or_else(|| glib::home_dir().join(".codex"), PathBuf::from)
}

/// What Codex last said, in the session written to last that has it.
fn codex(home: &Path) -> Option<Agent> {
    let mut files = Vec::new();
    sessions(&home.join("sessions"), 0, &mut files);
    files.sort_unstable_by(|a, b| b.cmp(a));
    files.iter().take(8).find_map(|(_, file)| last_said(file))
}

fn sessions(dir: &Path, deep: usize, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        // By year, month and day.
        match entry.file_type() {
            Ok(t) if t.is_dir() && deep < 3 => sessions(&path, deep + 1, out),
            Ok(t) if t.is_file() && path.extension().is_some_and(|e| e == "jsonl") => {
                if let Ok(at) = entry.metadata().and_then(|m| m.modified()) { out.push((at, path)); }
            }
            _ => {}
        }
    }
}

/// The last limits in a session's file, read from its end.
fn last_said(file: &Path) -> Option<Agent> {
    let mut f = std::fs::File::open(file).ok()?;
    let len = f.metadata().ok()?.len();
    let mut take = TAIL;
    loop {
        let from = len.saturating_sub(take);
        f.seek(SeekFrom::Start(from)).ok()?;
        let mut bytes = Vec::new();
        f.by_ref().take(take).read_to_end(&mut bytes).ok()?;
        if let Some(agent) = bytes.rsplit(|b| *b == b'\n').find_map(said) {
            return Some(agent);
        }
        if from == 0 || take >= MOST {
            return None;
        }
        take *= 8;
    }
}

/// The limits a line of a session tells of.
fn said(line: &[u8]) -> Option<Agent> {
    // Most lines are something else, and long.
    if !line.windows(14).any(|w| w == b"\"rate_limits\":") {
        return None;
    }
    let line: serde_json::Value = serde_json::from_slice(line).ok()?;
    let limits = &line["payload"]["rate_limits"];
    // Some models have limits of their own, which say nothing of the others.
    if limits["limit_id"].as_str().is_some_and(|id| id != "codex") {
        return None;
    }
    let mut all: Vec<Limit> = ["primary", "secondary"].into_iter().filter_map(|key| {
        let l = &limits[key];
        Some(Limit { used: (l["used_percent"].as_f64()? / 100.0).clamp(0.0, 1.0), minutes: l["window_minutes"].as_i64()?, resets: l["resets_at"].as_i64()? })
    }).collect();
    all.sort_by_key(|l| l.minutes);
    let at = glib::DateTime::from_iso8601(line["timestamp"].as_str()?, None).ok()?.to_unix();
    (!all.is_empty()).then_some(Agent { name: "Codex".into(), at, limits: all })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(at: &str, id: &str, five: f64, week: f64) -> String {
        format!(r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"token_count","info":null,"rate_limits":{{"limit_id":"{id}","primary":{{"used_percent":{five},"window_minutes":300,"resets_at":1000}},"secondary":{{"used_percent":{week},"window_minutes":10080,"resets_at":90000}},"plan_type":"plus"}}}}}}"#)
    }

    #[test]
    fn the_last_limits_of_the_session_written_last_are_found() {
        let home = std::env::temp_dir().join(format!("digit-agents-{}", std::process::id()));
        let day = home.join("sessions/2027/01/01");
        std::fs::create_dir_all(&day).unwrap();
        assert_eq!(codex(&home), None);
        let long = format!("{{\"payload\":\"{}\"}}\n", "x".repeat(600 << 10));
        std::fs::write(day.join("old.jsonl"), line("1970-01-01T00:00:10Z", "codex", 99.0, 99.0)).unwrap();
        // Another model's own limits, a long answer after them, and a line that's still being written.
        std::fs::write(day.join("new.jsonl"), [line("1970-01-01T00:01:00Z", "codex", 1.0, 1.0), line("1970-01-01T00:02:00Z", "codex", 25.0, 4.0), line("1970-01-01T00:03:00Z", "codex_other", 70.0, 70.0), long, "{\"timestamp\":\"1970-01-01T00:04:00Z\",\"payload\":{\"rate_limits\":{".into()].join("\n")).unwrap();
        // One begun since that hasn't said anything.
        std::fs::write(day.join("fresh.jsonl"), "{}\n").unwrap();
        let at = |name: &str, secs: u64| std::fs::File::options().write(true).open(day.join(name)).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        at("old.jsonl", 100);
        at("new.jsonl", 200);
        at("fresh.jsonl", 300);
        let agent = codex(&home).unwrap();
        assert_eq!((agent.at, agent.limits.iter().map(|l| (l.used, l.minutes)).collect::<Vec<_>>()), (120, vec![(0.25, 300), (0.04, 10_080)]));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn t3_code_tells_of_every_agent_and_the_last_word_counts() {
        let out = r#"{"readAt":"x","accounts":[
            {"driver":"codex","displayName":"Codex","email":"a@b.c","limits":{"checkedAt":"1970-01-01T00:03:00.025Z","windows":[
                {"kind":"session","usedPercent":4,"resetsAt":"1970-01-01T01:00:00.000Z","windowDurationMins":300}]}},
            {"driver":"claudeAgent","displayName":"Claude","limits":{"checkedAt":"1970-01-01T00:05:00Z","windows":[
                {"kind":"weekly","usedPercent":36,"resetsAt":"1970-01-02T00:00:00Z","windowDurationMins":null},
                {"kind":"session","usedPercent":7,"resetsAt":"1970-01-01T01:00:00Z","windowDurationMins":300},
                {"kind":"weekly","usedPercent":90,"resetsAt":"1970-01-02T00:00:00Z","windowDurationMins":10080},
                {"kind":"credits","usedPercent":1,"resetsAt":null}]}},
            {"driver":"other","displayName":"Other","limits":null}]}"#;
        let said = t3_said(out);
        let brief = |a: &[Agent]| a.iter().map(|a| (a.name.clone(), a.at, a.limits.iter().map(|l| (l.minutes, (l.used * 100.0).round() as i64)).collect::<Vec<_>>())).collect::<Vec<_>>();
        assert_eq!(brief(&said), [("Claude".into(), 300, vec![(300, 7), (10_080, 36)]), ("Codex".into(), 180, vec![(300, 4)])]);
        assert!(t3_said("T3 Code isn't running").is_empty() && t3_said("{}").is_empty());
        // Codex's own files may know more by now, or less; Claude stays known.
        let codex = |at: i64, used: f64| vec![Agent { name: "Codex".into(), at, limits: vec![Limit { used, minutes: 300, resets: 9000 }] }];
        assert_eq!(brief(&newest(said.clone(), codex(200, 0.5)))[1], ("Codex".into(), 200, vec![(300, 50)]));
        assert_eq!(brief(&newest(said.clone(), codex(100, 0.5))), brief(&said));
    }

    #[test]
    fn a_limit_that_started_over_is_unused_and_times_read_plainly() {
        let agents = [said(line("1970-01-01T00:02:00Z", "codex", 25.0, 4.0).as_bytes()).unwrap()];
        let before = cells_of(&agents, 400);
        assert_eq!(before[0].limits.iter().map(|c| (c.name.as_str(), c.used, c.left.as_str())).collect::<Vec<_>>(), [("5h", 0.25, "10m left"), ("week", 0.04, "1d 0h left")]);
        assert_eq!((before.len(), before[0].name.as_str(), before[0].tight()), (1, "Codex", None));
        let after = &cells_of(&agents, 1000)[0].limits;
        assert_eq!((after[0].used, after[0].left.as_str(), after[1].used), (0.0, "", 0.04));
        let full = cells_of(&[said(line("1970-01-01T00:02:00Z", "codex", 85.0, 93.0).as_bytes()).unwrap()], 400);
        assert_eq!(full[0].tight().map(|l| l.name.as_str()), Some("week"), "the one that's nearest its end");
        assert_eq!([0, 90, 7200, 200_000].map(ago), ["now", "1 min ago", "2 h ago", "2 d ago"]);
        assert!(said(b"{\"payload\":{\"rate_limits\":null}}").is_none() && said(b"not json").is_none());
    }
}
