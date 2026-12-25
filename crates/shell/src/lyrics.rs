//! The words of the song that's playing, each with the time it's sung at, for the Lyrics desktop
//! widget (see `lyricwidget`).
//!
//! They come from the first of these that has them in time with the song: a `.lrc` file beside
//! the song's own, lrclib.net, which is asked only while the widget is out and its "Look up
//! online" is on, and what the Sonora player already fetched for it, which goes before lrclib.net's
//! when only that has a time for each word. What lrclib.net answers is kept, so a song is asked
//! for once, and again after a while for the times of its words.

use crate::app::{App, Timing};
use crate::lyricwall::lyrics::{Lyrics, Piece, RawLine, build};
use crate::lyricwall::{Song as Playing, TrackInfo, lrc, lyricsfile};
use gtk::{gio, glib, prelude::*};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

/// How long a line stays once it's sung, when nothing follows it.
const HOLD: f64 = 2.5;

/// Words, and how far ahead of what's heard the player says it is, in seconds.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    words: Lyrics,
    ahead: f64,
    /// Each word has its own time.
    worded: bool,
    /// They're Apple Music's.
    apple: bool,
}

/// Reads an LRC file, for a song `length` long (0 when that isn't known).
fn lrc(src: &str, length: f64) -> Option<Found> {
    let words = lrc::parse(src.trim_start_matches('\u{feff}'), (length > 0.0).then_some(length), HOLD)?;
    Some(Found { words, ahead: 0.0, worded: src.contains("]<"), apple: false })
}

/// Playing from Spotify, Sonora says where its decoder is, which runs this far ahead of the sound.
const DECODES_AHEAD: f64 = 0.62;

/// What a song is looked up by.
#[derive(Clone, Debug, PartialEq)]
struct Song {
    title: String,
    artist: String,
    album: String,
    /// 0 when the player doesn't say.
    length: f64,
    url: String,
    /// Sonora plays it: it may be fetching the words itself right now.
    sonora: bool,
    online: bool,
}

/// Lowercase letters and figures alone, to compare names by.
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()).collect()
}

/// `title` without what videos and stores add to it: "(Official Video)", "[HD]", "feat. …",
/// "- Remastered 2011".
pub fn clean_title(title: &str) -> String {
    const NOISE: [&str; 16] = ["official", "video", "audio", "lyric", "visuali", "remaster", "feat", "ft.", "with ", "explicit", "hd", "hq", "4k", "klip", "clip", "prod"];
    let noisy = |s: &str| {
        let s = s.to_lowercase();
        NOISE.iter().any(|n| if n.len() == 2 { s.split(|c: char| !c.is_alphanumeric()).any(|w| w == *n) } else { s.contains(n) })
    };
    let mut out = String::new();
    let mut rest = title;
    while let Some(i) = rest.find(['(', '[']) {
        let close = if rest[i..].starts_with('(') { ')' } else { ']' };
        let Some(j) = rest[i..].find(close).map(|j| i + j + 1) else { break };
        out.push_str(&rest[..i]);
        if !noisy(&rest[i..j]) {
            out.push_str(&rest[i..j]);
        }
        rest = &rest[j..];
    }
    out.push_str(rest);
    let lower = out.to_ascii_lowercase();
    if let Some(i) = [" feat. ", " feat ", " ft. ", " ft "].iter().filter_map(|n| lower.find(n)).min() {
        out.truncate(i);
    }
    if let Some((name, tail)) = out.rsplit_once(" - ").filter(|(_, tail)| noisy(tail)) {
        let _ = tail;
        out = name.to_string();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first of the artists named, without what video channels add.
fn clean_artist(artist: &str) -> String {
    let a = artist.split([',', '&', ';']).next().unwrap_or_default().trim();
    let a = a.strip_suffix(" - Topic").unwrap_or(a);
    a.strip_suffix("VEVO").unwrap_or(a).trim().to_string()
}

/// The titles and artists to look `song` up by, the likeliest first. A video's title often holds
/// both. Without an artist a title alone would find some other song.
fn names(song: &Song) -> Vec<(String, String)> {
    let (title, artist) = (clean_title(&song.title), clean_artist(&song.artist));
    let mut out = Vec::new();
    if let Some((left, right)) = title.split_once(" - ").or_else(|| title.split_once(" – ")) {
        out.push((right.trim().to_string(), clean_artist(left)));
        out.push((right.trim().to_string(), artist.clone()));
    }
    out.push((title, artist));
    out.retain(|(t, a)| !plain(t).is_empty() && !plain(a).is_empty());
    out.dedup();
    out
}

/// Whether `found`, `length` long, is the song `title` by `artist` that lasts `wanted`.
fn same((title, artist, wanted): (&str, &str, f64), found: (&str, &str), length: f64) -> bool {
    let (t, ft) = (plain(title), plain(&clean_title(found.0)));
    let (a, fa) = (plain(artist), plain(found.1));
    let titles = t == ft || (t.chars().count().min(ft.chars().count()) >= 4 && (t.contains(&ft) || ft.contains(&t)));
    titles && !fa.is_empty() && (fa.contains(&a) || a.contains(&fa)) && (wanted <= 0.0 || length <= 0.0 || (wanted - length).abs() <= 5.0)
}

/// How far off a song's length may be, in seconds, for its times to be this one's.
const CLOSE: f64 = 2.0;

/// How far apart, in seconds, the lines of two answers may start and still be taken as one's.
const AGREE: f64 = 0.4;

/// Lyrics that may be the song's.
struct Hit {
    found: Found,
    /// It has the very title that's looked for.
    named: bool,
    /// 0 when it isn't told.
    long: f64,
}

/// When each line of `words` starts, the first time for one that comes back.
fn starts(words: &Lyrics) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    for l in &words.lines {
        out.entry(l.words.iter().map(|w| plain(&w.text)).collect()).or_insert(l.start);
    }
    out
}

/// How much later the lines of `a` start than those of `b`, and whether one is a copy of the
/// other. Nothing when they have too few in common to tell.
fn apart(a: &HashMap<String, f64>, b: &HashMap<String, f64>) -> Option<(f64, bool)> {
    let mut by: Vec<f64> = a.iter().filter_map(|(line, at)| Some(at - b.get(line)?)).collect();
    by.sort_by(f64::total_cmp);
    (by.len() >= 4).then(|| (by[by.len() / 2], by[by.len() - 1] - by[0] < 0.03 && by[0].abs() < 0.03))
}

/// Which of `hits` is the best for a song `length` long: the times in it that others have too, for a song
/// as long, come before a time for each word. Many answers are copies of one, which count once.
/// Those after the first `of` only have a say in it.
fn best(hits: &[Hit], of: usize, length: f64) -> Option<usize> {
    let all: Vec<_> = hits.iter().map(|h| starts(&h.found.words)).collect();
    let mut own: Vec<usize> = Vec::new();
    // Apple Music's go first, so that a copy of them is taken for theirs.
    for apple in [true, false] {
        for i in (0..hits.len()).filter(|i| hits[*i].found.apple == apple) {
            if !own.iter().any(|o| apart(&all[i], &all[*o]).is_some_and(|(_, copy)| copy)) {
                own.push(i);
            }
        }
    }
    let alone = |i: usize| {
        let mut by = vec![0.0; if hits[i].found.apple { 2 } else { 1 }];
        for &o in own.iter().filter(|o| **o != i) {
            if let Some((off, copy)) = apart(&all[i], &all[o]) && (!copy || hits[o].found.apple) {
                // They're timed by hand, by people whose work it is.
                by.extend(std::iter::repeat_n(off, if hits[o].found.apple { 2 } else { 1 }));
            }
        }
        by.sort_by(f64::total_cmp);
        // Two in the middle speak for lines and against words, whose times are often a machine's.
        let (a, b) = (by[by.len() / 2].abs(), by[(by.len() - 1) / 2].abs());
        (if hits[i].found.worded { a.max(b) } else { a.min(b) }) > AGREE
    };
    let rank = |(i, h): (usize, &Hit)| {
        let off = if h.long > 0.0 && length > 0.0 { (h.long - length).abs() } else { 5.0 };
        (!h.named, alone(i), off > CLOSE, !h.found.worded, !h.found.apple, (off * 10.0) as i64)
    };
    hits.iter().enumerate().take(of).min_by_key(|h| rank(*h)).map(|h| h.0)
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Sonora's times: `{"secs": 7, "nanos": 670000000}`.
fn secs(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    Some(v.get("secs")?.as_f64()? + v.get("nanos").and_then(Value::as_f64).unwrap_or(0.0) / 1e9)
}

fn sonora_dbs() -> Vec<PathBuf> {
    [glib::user_cache_dir().join("sonora/cache.sqlite"), glib::home_dir().join(".var/app/io.github.nolight132.sonora/cache/sonora/cache.sqlite")].into_iter().filter(|p| p.is_file()).collect()
}

/// A LIKE pattern for the longest words of `name`. It holds nothing but ASCII letters, figures
/// and wildcards, so it can go into a query as it is: SQLite folds the case of ASCII alone, and
/// any other letter matches as a wildcard.
fn pattern(name: &str, most: usize) -> Vec<String> {
    let mut words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    words.iter().take(most).map(|w| format!("%{}%", w.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>())).collect()
}

/// The query for what Sonora has for the song: one answer to a line, those in time with the song.
fn sonora_query(title: &str, artist: &str) -> String {
    let mut only = String::new();
    for (key, likes) in [("title", pattern(title, 3)), ("artist", pattern(artist, 1))] {
        for like in likes {
            // The whole row first: that's far quicker than reading every row's JSON.
            only.push_str(&format!(" and l.value like '{like}' and json_extract(h.value,'$.{key}') like '{like}'"));
        }
    }
    format!("select json_object('from',substr(l.key,1,16),'hit',json(h.value)) from lyrics l, json_each(l.value,'$.hits') h where json_type(h.value,'$.lyrics.Synced') is not null{only} limit 60;")
}

/// The best of Sonora's answers `out` for the song.
fn sonora_pick(out: &str, title: &str, artist: &str, length: f64) -> Option<Found> {
    let hits = out.lines().filter_map(|l| {
        let v = serde_json::from_str::<Value>(l).ok()?;
        let hit = v.get("hit")?;
        let long = secs(hit.get("duration")).unwrap_or(0.0);
        same((title, artist, length), (text(hit, "title"), text(hit, "artist")), long).then_some(())?;
        let lines = hit.pointer("/lyrics/Synced/lines")?.as_array()?;
        let worded = lines.iter().any(|l| l.get("words").and_then(Value::as_array).is_some_and(|w| !w.is_empty()));
        let raw = lines
            .iter()
            .filter_map(|l| {
                let words = l.get("words").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                // An end at its own start is how some sources say they don't know it.
                let end = |v: &Value, start: f64| secs(v.get("end")).filter(|e| *e > start);
                let mut pieces: Vec<Piece> = words.iter().filter_map(|w| secs(w.get("start")).map(|start| Piece { text: text(w, "text").to_string(), start, end: end(w, start) })).collect();
                // Some leave the spaces out of the pieces: each is then a word of its own.
                if text(l, "text").trim().contains(' ') && !pieces.iter().any(|p| p.text.contains(' ')) {
                    pieces.iter_mut().for_each(|p| p.text.push(' '));
                }
                let start = secs(l.get("start"))?;
                Some(RawLine { time: start, end: end(l, start), text: text(l, "text").to_string(), pieces: (!pieces.is_empty()).then_some(pieces), other: text(l, "voice") == "Counter" })
            })
            .collect();
        let words = build(raw, (length > 0.0).then_some(length), HOLD);
        let ahead = if text(&v, "from").starts_with("spotify") { DECODES_AHEAD } else { 0.0 };
        (!words.lines.is_empty()).then(|| Hit { found: Found { words, ahead, worded, apple: text(hit, "source") == "Apple Music" }, named: plain(text(hit, "title")) == plain(title), long })
    });
    let mut hits: Vec<Hit> = hits.collect();
    best(&hits, hits.len(), length).map(|at| hits.swap_remove(at).found)
}

async fn from_sonora(song: &Song) -> Option<Found> {
    let mut dbs = sonora_dbs();
    dbs.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
    for (title, artist) in names(song) {
        for db in &dbs {
            let query = sonora_query(&title, &artist);
            let argv = ["sqlite3".as_ref(), "-batch".as_ref(), "-init".as_ref(), "/dev/null".as_ref(), "-readonly".as_ref(), "-cmd".as_ref(), ".timeout 500".as_ref(), db.as_os_str(), query.as_ref()];
            // Without the sqlite3 tool, the words come from elsewhere.
            let p = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE).ok()?;
            let Ok((Some(out), _)) = p.communicate_utf8_future(None).await else { continue };
            let (title, artist, length) = (title.clone(), artist.clone(), song.length);
            if let Ok(Some(found)) = gio::spawn_blocking(move || sonora_pick(&out, &title, &artist, length)).await {
                return Some(found);
            }
        }
    }
    None
}

/// A `.lrc` file beside the song's own.
fn beside(url: &str, length: f64) -> Option<Found> {
    let path = gio::File::for_uri(url).path()?.with_extension("lrc");
    let small = std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() < 1024 * 1024);
    small.and_then(|_| lrc(&String::from_utf8_lossy(&std::fs::read(&path).ok()?), length))
}

/// How long an answer that there are no lyrics, or none with a time for each word, is kept.
const NONE_FOR: u64 = 3 * 24 * 3600;
/// How many answers are kept.
const KEPT: usize = 400;

fn kept_dir() -> PathBuf {
    glib::user_cache_dir().join("digit/lyrics")
}

fn kept_path(dir: &Path, title: &str, artist: &str) -> Option<PathBuf> {
    let name = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, format!("{}\u{1}{}", plain(artist), plain(title)))?;
    Some(dir.join(format!("{name}.lrc")))
}

/// lrclib.net's answer as kept: the lyrics, empty when it had none, and whether it's to be asked
/// again. Only a time for each word is as good as it gets.
fn kept(path: &Path) -> Option<(String, bool)> {
    let text = std::fs::read_to_string(path).ok()?;
    let old = || std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|d| d.as_secs() > NONE_FOR);
    let again = !text.contains("]<") && old();
    Some((text, again))
}

fn keep(dir: &Path, path: &Path, text: &str) {
    if let Err(e) = kit::atomic::write(path, text) {
        eprintln!("digit: lyrics: {e}");
        return;
    }
    let mut all: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    if all.len() > KEPT {
        all.sort();
        for (_, old) in all.iter().take(all.len() - KEPT) {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// The best of lrclib.net's answers `found` for the song, "" when none is it. `known` are its
/// lyrics from elsewhere.
fn lrclib_pick(found: &Value, title: &str, artist: &str, length: f64, known: Option<Found>) -> Option<String> {
    let (mut hits, mut texts): (Vec<Hit>, Vec<String>) = found
        .as_array()?
        .iter()
        .flat_map(|v| {
            let long = v.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
            let it = same((title, artist, length), (text(v, "trackName"), text(v, "artistName")), long);
            let named = plain(text(v, "trackName")) == plain(title);
            // One answer's words don't always go by the times of its own lines.
            let both = if it { [lyricsfile::to_lrc(text(v, "lyricsfile")), Some(text(v, "syncedLyrics").to_string())] } else { [None, None] };
            both.into_iter().flatten().filter_map(move |words| Some((Hit { found: lrc(&words, length)?, named, long }, words)))
        })
        .unzip();
    hits.extend(known.map(|found| Hit { found, named: false, long: length }));
    Some(best(&hits, texts.len(), length).map(|at| texts.swap_remove(at)).unwrap_or_default())
}

async fn from_lrclib(song: &Song, known: Option<&Found>) -> Option<Found> {
    for (title, artist) in names(song) {
        let dir = kept_dir();
        let path = kept_path(&dir, &title, &artist)?;
        let words = match kept(&path) {
            Some((words, again)) if !again || !song.online => words,
            None if !song.online => continue,
            had => {
                let had = had.map(|(words, _)| words).unwrap_or_default();
                use crate::weather::encode;
                let url = format!("https://lrclib.net/api/search?track_name={}&artist_name={}", encode(&title), encode(&artist));
                let argv = ["curl", "-fsS", "--max-time", "15", "--proto", "=https", "--max-filesize", "4000000", "-A", "digit", &url].map(std::ffi::OsStr::new);
                let p = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE).ok()?;
                let out = p.communicate_utf8_future(None).await.ok().and_then(|(out, _)| out).unwrap_or_default();
                let (t, a, length, known) = (title.clone(), artist.clone(), song.length, known.cloned());
                gio::spawn_blocking(move || {
                    // No answer isn't one that there are none: it isn't kept.
                    let Some(words) = serde_json::from_str(&out).ok().and_then(|v| lrclib_pick(&v, &t, &a, length, known)) else { return had };
                    let words = if words.is_empty() { had } else { words };
                    keep(&dir, &path, &words);
                    words
                }).await.unwrap_or_default()
            }
        };
        if let Some(found) = lrc(&words, song.length) {
            return Some(found);
        }
    }
    None
}

/// How often the player is asked where it is, in milliseconds, while the lyrics show.
const ASK_MS: u64 = 200;

/// Where the song is, from what its player says. Many players move their position on only once a
/// second, or a little unevenly, so the words follow the middle of the last few readings rather
/// than any one of them.
#[derive(Default)]
struct Clock {
    playing: bool,
    /// Where it was at `at`.
    base: f64,
    at: i64,
    last: Option<f64>,
    /// The player's position stays where it is between its steps.
    steps: bool,
    /// How far the last readings were from this clock's own time.
    off: VecDeque<f64>,
    /// Readings in a row that were nowhere near.
    away: u8,
    /// How much of the last corrections is still to be made up for, and since when.
    owed: (f64, i64),
    /// The player has said where it is.
    known: bool,
}

/// How long a correction of the clock is spread over, in microseconds: the words speed up or slow
/// down a little, rather than jump.
const CATCH_UP: i64 = 1_000_000;

impl Clock {
    /// Where the words are to be: what's thought of the song, with corrections made little by little.
    fn now(&self, now: i64) -> f64 {
        self.thought(now) - self.left(now)
    }

    /// What's left of the last corrections at `now`.
    fn left(&self, now: i64) -> f64 {
        self.owed.0 * (1.0 - (now - self.owed.1) as f64 / CATCH_UP as f64).clamp(0.0, 1.0)
    }

    fn thought(&self, now: i64) -> f64 {
        self.base + if self.playing { (now - self.at) as f64 / 1e6 } else { 0.0 }
    }

    /// The song is at `pos` now, whatever was thought before.
    fn set(&mut self, pos: f64, now: i64) {
        (self.base, self.at, self.away, self.owed) = (pos.max(0.0), now, 0, (0.0, now));
        self.off.clear();
    }

    fn play(&mut self, on: bool, now: i64) {
        if self.playing != on {
            let at = self.now(now);
            self.set(at, now);
            self.playing = on;
            self.last = None;
        }
    }

    fn read(&mut self, pos: f64, now: i64) {
        // Browsers that don't know where they are say 0.
        if pos <= 0.0 {
            return;
        }
        if !self.playing {
            if (pos - self.base).abs() > 1.0 {
                self.set(pos, now);
            }
            self.known = true;
            return;
        }
        let before = self.last.replace(pos);
        if before == Some(pos) {
            self.steps = true;
            return;
        }
        // It moved on at some point since it was last asked.
        let off = pos + if self.steps { ASK_MS as f64 / 2000.0 } else { 0.0 } - self.thought(now);
        if off.abs() > 1.5 {
            // One such reading can still be about the song before.
            self.away += 1;
            if self.away >= 2 || !self.known {
                self.set(pos, now);
                self.known = true;
            }
            return;
        }
        self.away = 0;
        // How old the first one is can't be told.
        if before.is_none() {
            return;
        }
        self.known = true;
        self.off.push_back(off);
        if self.off.len() > 7 {
            self.off.pop_front();
        }
        let mut sorted: Vec<f64> = self.off.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let middle = sorted[sorted.len() / 2];
        // Small steps, too small to see; the first readings are taken as they are.
        let step = if self.off.len() <= 2 { middle } else { middle.clamp(-0.06, 0.06) };
        self.base += step;
        if self.off.len() > 2 {
            self.owed = (self.left(now) + step, now);
        }
        self.off.iter_mut().for_each(|o| *o -= step);
    }
}

#[derive(Default)]
struct State {
    app: Weak<App>,
    /// The widget is out.
    wanted: bool,
    song: Option<Song>,
    found: Option<Arc<Playing>>,
    clock: Clock,
    search: Option<glib::JoinHandle<()>>,
    asking: Option<glib::SourceId>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// What the widget shows now: the song's words, where it is in them, and whether it plays.
pub fn now(now: i64) -> Option<(Arc<Playing>, f64, bool)> {
    STATE.with_borrow(|s| {
        let found = s.found.clone()?;
        s.clock.known.then(|| {
            let at = s.clock.now(now) - found.ahead;
            (found, at, s.clock.playing)
        })
    })
}

/// The widget came out, or was put away.
pub fn want(app: &Rc<App>, on: bool) {
    STATE.with_borrow_mut(|s| {
        s.app = Rc::downgrade(app);
        s.wanted = on;
    });
    changed(app);
}

/// The song to look up, when what's playing is one.
fn playing(app: &App) -> Option<Song> {
    let m = app.media.borrow();
    let bus = m.bus.as_ref()?;
    // A clip or a live stream isn't a song.
    let song = !m.title.is_empty() && m.timing != Timing::Live && !(m.length > 0.0 && m.length < 30.0);
    song.then(|| Song {
        title: m.title.clone(),
        artist: m.artist.clone(),
        album: m.album.clone(),
        length: m.length.round(),
        url: m.url.clone(),
        sonora: bus.to_lowercase().contains("sonora"),
        online: app.prefs.borrow().desktop_lyrics_online && crate::media::may_look_up(&m),
    })
}

/// What's playing changed, or whether it plays: looks a new song up, and keeps time.
pub fn changed(app: &Rc<App>) {
    let now = glib::monotonic_time();
    let song = if STATE.with_borrow(|s| s.wanted) { playing(app) } else { None };
    let (on, at, known) = {
        let m = app.media.borrow();
        (m.playing, m.elapsed(now), m.counted)
    };
    STATE.with_borrow_mut(|s| {
        if s.song != song {
            let another = match (&s.song, &song) {
                (Some(a), Some(b)) => (&a.title, &a.artist) != (&b.title, &b.artist),
                _ => true,
            };
            if another {
                s.found = None;
                s.clock = Clock { known, playing: on, base: at, at: now, ..Clock::default() };
            }
            if let Some(old) = s.search.take() {
                old.abort();
            }
            s.search = song.clone().map(|song| glib::spawn_future_local(search(song)));
            s.song = song;
        }
        s.clock.play(on, now);
    });
    ask();
    crate::lyricwidget::changed();
}

/// The player said where it is, after a seek or when asked: `pos` seconds, at `now`.
pub fn moved(pos: f64, now: i64) {
    let far = STATE.with_borrow_mut(|s| {
        let far = s.song.is_some() && (s.clock.now(now) - pos).abs() > 1.0;
        if far {
            s.clock.set(pos, now);
        }
        s.clock.known |= s.song.is_some();
        far
    });
    if far {
        crate::lyricwidget::changed();
    }
}

fn show(song: &Song, found: Option<Found>) {
    let shown = STATE.with_borrow_mut(|s| {
        let Some(found) = found.filter(|_| s.song.as_ref() == Some(song)) else { return false };
        // The same words found again don't start the song over.
        if s.found.as_ref().is_some_and(|f| *f.words == found.words) {
            return false;
        }
        let track = TrackInfo { title: song.title.clone(), artist: song.artist.clone(), album: song.album.clone() };
        s.found = Some(Arc::new(Playing { track, words: Arc::new(found.words), ahead: found.ahead }));
        true
    });
    if shown {
        ask();
        crate::lyricwidget::changed();
    }
}

async fn search(song: Song) {
    // Players tell of a new song piece by piece, and skipping through songs asks for none.
    glib::timeout_future(Duration::from_millis(500)).await;
    let (url, length) = (song.url.clone(), song.length);
    if url.starts_with("file://") && let Ok(Some(found)) = gio::spawn_blocking(move || beside(&url, length)).await {
        return show(&song, Some(found));
    }
    let mut sonora = from_sonora(&song).await;
    // It's waited for, as other words in the middle of a song start it over; if it takes too long
    // they're kept for the next time.
    let lrclib = glib::spawn_future_local({
        let (song, known) = (song.clone(), sonora.clone());
        async move { from_lrclib(&song, known.as_ref()).await }
    });
    let lrclib = glib::future_with_timeout(if sonora.is_some() { WAIT } else { WAIT * 4 }, lrclib).await.ok().and_then(Result::ok).flatten();
    let lrclib = lrclib.map(|f| Found { ahead: if song.sonora && song.url.contains("spotify") { DECODES_AHEAD } else { 0.0 }, ..f });
    show(&song, either(sonora.clone(), lrclib.clone()));
    if !song.sonora || lrclib.as_ref().is_some_and(|f| f.worded) {
        return;
    }
    // Sonora may only now be fetching them, often with a time for each word.
    for _ in 0..5 {
        if sonora.is_some() {
            return;
        }
        glib::timeout_future(Duration::from_secs(8)).await;
        sonora = from_sonora(&song).await;
        show(&song, either(sonora.clone(), lrclib.clone()));
    }
}

/// How long lrclib.net is waited for when Sonora has lyrics too.
const WAIT: Duration = Duration::from_secs(4);

/// lrclib.net's lyrics, or Sonora's when only those have a time for each word.
fn either(sonora: Option<Found>, lrclib: Option<Found>) -> Option<Found> {
    match (sonora, lrclib) {
        (Some(s), Some(l)) if l.worded || !s.worded => Some(Found { ahead: s.ahead, ..l }),
        (Some(s), _) => Some(s),
        (None, l) => l,
    }
}

/// Asks the player where it is over and over while there are lyrics to keep in time, and stops
/// when there are none.
fn ask() {
    STATE.with_borrow_mut(|s| {
        let on = s.wanted && s.found.is_some() && s.clock.playing;
        if on && s.asking.is_none() {
            let busy = Rc::new(std::cell::Cell::new(false));
            s.asking = Some(glib::timeout_add_local(Duration::from_millis(ASK_MS), move || {
                let players = STATE.with_borrow(|s| s.app.upgrade()).and_then(|a| a.players.borrow().clone());
                let Some(players) = players.filter(|_| !busy.replace(true)) else { return glib::ControlFlow::Continue };
                let busy = busy.clone();
                glib::spawn_future_local(async move {
                    let song = STATE.with_borrow(|s| s.song.clone());
                    let pos = players.position().await;
                    busy.set(false);
                    STATE.with_borrow_mut(|s| {
                        if let Some(pos) = pos.filter(|_| s.song == song) {
                            s.clock.read(pos, glib::monotonic_time());
                        }
                    });
                });
                glib::ControlFlow::Continue
            }));
        } else if !on && let Some(id) = s.asking.take() {
            id.remove();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str) -> Song {
        Song { title: title.into(), artist: artist.into(), album: String::new(), length: 200.0, url: String::new(), sonora: false, online: false }
    }

    fn texts(f: &Found) -> Vec<&str> {
        f.words.lines[0].words.iter().map(|w| w.text.as_str()).collect()
    }

    #[test]
    fn a_song_is_looked_up_by_its_own_name() {
        assert_eq!(clean_title("Song (Official Video) [HD]"), "Song");
        assert_eq!(clean_title("Song (Acoustic)"), "Song (Acoustic)");
        assert_eq!(clean_title("Song - Remastered 2011"), "Song");
        assert_eq!(clean_title("Şarkı (feat. İkinci)"), "Şarkı");
        assert_eq!(clean_title("Broken (bracket"), "Broken (bracket");
        assert_eq!(names(&song("Band - Song [Official Music Video]", "BandVEVO"))[0], ("Song".into(), "Band".into()));
        assert!(names(&song("Instagram", "")).is_empty(), "a title alone finds some other song");
        assert_eq!(names(&song("Band - Song", "")), [("Song".into(), "Band".into())]);
        assert!(same(("Song", "Band", 200.0), ("SONG (feat. X)", "Band & X"), 203.0));
        assert!(!same(("Song", "Band", 200.0), ("Song", "Band"), 260.0));
        assert!(!same(("Song", "Band", 200.0), ("Song", "Other"), 200.0));
        assert!(!same(("Song", "Band", 200.0), ("Song", ""), 200.0));
    }

    #[test]
    fn nothing_of_a_title_can_leave_the_query_it_is_put_in() {
        let q = sonora_query("x'); drop table lyrics; -- %", "O'Şarkıcı\"");
        assert!(q.contains("'%lyrics%'") && q.contains("'%_ark_c_%'"), "{q}");
        let quoted: Vec<&str> = q.split('\'').skip(1).step_by(2).collect();
        assert!(quoted.iter().all(|s| !s.contains(';')) && q.matches(';').count() == 1);
    }

    #[test]
    fn sonora_answers_prefer_words_with_times_and_the_right_length() {
        let hit = |source: &str, title: &str, secs: u64, words: &str| {
            format!(r#"{{"from":"youtube:x","hit":{{"source":"{source}","title":"{title}","artist":"Band","duration":{{"secs":{secs},"nanos":0}},"lyrics":{{"Synced":{{"lines":[{{"start":{{"secs":1,"nanos":500000000}},"end":{{"secs":3,"nanos":0}},"text":"{source} here","words":{words}}}]}}}}}}}}"#)
        };
        let timed = r#"[{"start":{"secs":1,"nanos":500000000},"end":{"secs":1,"nanos":500000000},"text":"by "},{"start":{"secs":2,"nanos":0},"end":{"secs":2,"nanos":0},"text":"word"}]"#;
        let out = [hit("Apple Music", "Song", 200, "null"), hit("LrcLib", "Song", 200, timed), hit("Apple Music", "Song", 90, timed), "not json".into()].join("\n");
        let ly = sonora_pick(&out, "Song", "Band", 200.0).unwrap();
        assert_eq!(texts(&ly), ["by", "word"]);
        assert_eq!(ly.words.lines[0].words[0].end, 2.0, "a word that ends as it starts lasts to the next");
        assert_eq!(ly.words.lines[0].words[1].end, 3.0);
        assert!(sonora_pick(&out, "Other tune", "Band", 200.0).is_none());
    }

    #[test]
    fn lrclib_answers_are_checked_and_kept() {
        let found: Value = serde_json::from_str(r#"[{"trackName":"Song","artistName":"Cover","duration":200,"syncedLyrics":"[00:01]no"},{"trackName":"Song","artistName":"Band","duration":201,"syncedLyrics":"[00:01]yes"},{"trackName":"Song","artistName":"Band","duration":200,"syncedLyrics":null}]"#).unwrap();
        assert_eq!(lrclib_pick(&found, "Song", "Band", 200.0, None).as_deref(), Some("[00:01]yes"));
        assert_eq!(lrclib_pick(&Value::Array(vec![]), "Song", "Band", 200.0, None).as_deref(), Some(""));
        assert_eq!(lrclib_pick(&Value::Null, "Song", "Band", 200.0, None), None, "not an answer");
        let dir = std::env::temp_dir().join(format!("digit-lyrics-{}", std::process::id()));
        // A name longer than a file's may be, in letters of more than a byte.
        let path = kept_path(&dir, &"ş".repeat(400), "Band").unwrap();
        assert_eq!(kept(&path), None);
        keep(&dir, &path, "");
        assert_eq!(kept(&path), Some((String::new(), false)), "none is an answer too, for a while");
        keep(&dir, &path, "[00:01]yes");
        assert_eq!(kept(&path), Some(("[00:01]yes".into(), false)));
        let age = |path: &Path| std::fs::File::options().write(true).open(path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(NONE_FOR + 60)).unwrap();
        age(&path);
        assert_eq!(kept(&path), Some(("[00:01]yes".into(), true)), "there may be a time for each word by now");
        keep(&dir, &path, "[00:01]<00:01>yes");
        age(&path);
        assert!(!kept(&path).unwrap().1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lrclib_answers_with_a_time_for_each_word_go_first() {
        let hit = |long: f64, name: &str, worded: bool| {
            let file = if worded { format!("version: '1.0'\nlines:\n- text: {name}\n  start_ms: 1000\n  words:\n  - text: {name}\n    start_ms: 1000\n") } else { String::new() };
            serde_json::json!({ "trackName": "Song", "artistName": "Band", "duration": long, "syncedLyrics": format!("[00:01]{name}"), "lyricsfile": file })
        };
        let pick = |hits: Vec<Value>| lrclib_pick(&Value::Array(hits), "Song", "Band", 200.0, None).unwrap();
        assert!(pick(vec![hit(200.0, "line", false), hit(201.0, "word", true)]).contains(">word"));
        assert!(pick(vec![hit(200.0, "line", false), hit(204.0, "word", true)]).contains("]line"), "another cut's times are off");
    }

    /// Lyrics whose lines all start `late`.
    fn hit(late: f64, long: f64, worded: bool, apple: bool) -> Hit {
        let src: String = ["one", "two", "three", "four", "five"].iter().enumerate().map(|(i, w)| format!("[00:{:05.2}]{w}\n", 10.0 + late + 4.0 * i as f64)).collect();
        Hit { found: Found { worded, apple, ..lrc(&src, 200.0).unwrap() }, named: true, long }
    }

    #[test]
    fn times_that_others_have_too_come_before_a_time_for_each_word() {
        let pick = |hits: &[Hit]| best(hits, hits.len(), 200.0).unwrap();
        // Three copies of one are one, and Apple Music's word is worth more.
        assert_eq!(pick(&[hit(1.3, 200.0, true, false), hit(1.3, 200.0, true, false), hit(1.3, 199.0, true, false), hit(0.0, 200.0, false, true)]), 3);
        assert_eq!(pick(&[hit(9.0, 200.0, true, false), hit(0.0, 200.0, false, false), hit(0.1, 200.0, false, false)]), 1);
        assert_eq!(pick(&[hit(0.0, 200.0, false, true), hit(0.2, 200.0, true, false)]), 1, "as good as the same, with words");
        assert_eq!(pick(&[hit(-0.3, 196.0, true, true), hit(0.0, 200.0, true, false)]), 1, "another cut");
        let two = [hit(1.3, 200.0, true, false), hit(0.0, 199.0, true, false), hit(0.0, 200.0, false, true)];
        assert_eq!(best(&two, 2, 200.0), Some(1), "what's known of the song tells two apart");
        assert_eq!(pick(&[hit(1.3, 200.0, true, false), hit(0.0, 200.0, false, false)]), 1, "lines are safer when there's no telling");
        assert_eq!(best(&[], 0, 200.0), None);
    }

    #[test]
    fn lrclib_goes_before_sonora_unless_only_that_has_words() {
        let found = |late, worded, ahead| Some(Found { ahead, ..hit(late, 200.0, worded, false).found });
        let first = |f: Option<Found>| f.unwrap().words.lines[0].start;
        assert_eq!(first(either(found(0.0, true, 0.0), found(1.0, true, 0.0))), 11.0);
        assert_eq!(first(either(found(0.0, false, 0.0), found(1.0, false, 0.0))), 11.0);
        assert_eq!(first(either(found(0.0, true, 0.0), found(1.0, false, 0.0))), 10.0);
        assert_eq!(either(found(0.0, false, 0.62), found(1.0, true, 0.0)).unwrap().ahead, 0.62, "what the player says is as far ahead as before");
        assert!(either(None, found(1.0, false, 0.0)).is_some() && either(found(0.0, false, 0.0), None).is_some() && either(None, None).is_none());
    }

    #[test]
    fn the_clock_follows_a_player_that_moves_on_once_a_second() {
        let mut c = Clock { playing: true, base: 9.4, known: true, ..Clock::default() };
        // The song is really at 10 s when the clock says 9.4.
        for i in 1..150i64 {
            let t = i as f64 * 0.2;
            c.read((10.0 + t).floor(), (t * 1e6) as i64);
        }
        assert!((c.now(30_000_000) - 40.0).abs() < 0.15, "{}", c.now(30_000_000));
        // Paused it stays, and goes on from there.
        c.play(false, 30_000_000);
        let held = c.now(90_000_000);
        assert!((held - 40.0).abs() < 0.15);
        c.play(true, 90_000_000);
        assert!((c.now(91_000_000) - held - 1.0).abs() < 1e-9);
        // One reading far off is let pass; two are a seek.
        c.read(120.0, 91_000_000);
        assert!(c.now(91_000_000) < 50.0);
        c.read(120.2, 91_200_000);
        assert!((c.now(91_200_000) - 120.2).abs() < 1e-9);
        // A browser that doesn't know says 0.
        c.read(0.0, 91_400_000);
        c.read(0.0, 91_600_000);
        assert!(c.now(91_600_000) > 120.0);
    }

    #[test]
    fn the_words_dont_jump_when_the_clock_is_put_right() {
        let mut c = Clock { playing: true, base: 10.0, known: true, ..Clock::default() };
        let (mut last, mut most) = (c.now(0), 0.0f64);
        for i in 1..2000i64 {
            let now = i * 6_000;
            // It's 0.3 s behind the player, whose answers are a little uneven.
            if i % 33 == 0 {
                c.read(10.3 + now as f64 / 1e6 + (i as f64).sin() * 0.03, now);
            }
            let at = c.now(now);
            assert!(at > last, "it never goes back");
            if i > 100 {
                most = most.max((at - last - 0.006).abs());
            }
            last = at;
        }
        assert!(most < 0.003, "{most}");
        assert!((last - 10.3 - 1999.0 * 0.006).abs() < 0.05, "{last}");
    }
}
