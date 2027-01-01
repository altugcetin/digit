//! The words of the song that's playing, each with the time it's sung at, for the Lyrics desktop
//! widget (see `lyricwidget`).
//!
//! They come from a `.ttml` or `.lrc` file beside the song's own, or else from what the Sonora player already
//! fetched, when that's what plays the song, or else from lrc.red. That is asked only while the
//! widget is out and its "Look up online" is on, and also when Sonora has no time for each word.
//! What it answers is kept, so a song is asked for once, and again after a while for the times of
//! its words.

use crate::app::{App, Timing};
use crate::lyricwall::lyrics::{Lyrics, Piece, RawLine, build};
use crate::lyricwall::{Song as Playing, TrackInfo, lrc, ttml};
use gtk::{gio, glib, prelude::*};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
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
}

/// Reads an LRC file, for a song `length` long (0 when that isn't known).
fn lrc(src: &str, length: f64) -> Option<Found> {
    let words = lrc::parse(src.trim_start_matches('\u{feff}'), (length > 0.0).then_some(length), HOLD)?;
    Some(Found { words, ahead: 0.0, worded: has_words(src) })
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
    const NOISE: [&str; 31] = ["official", "video", "audio", "lyric", "visuali", "remaster", "feat", "ft.", "with ", "explicit", "hd", "hq", "4k", "klip", "clip", "prod", "slowed", "sped up", "sped", "speed up", "nightcore", "daycore", "reverb", "8d", "bass boost", "remix", "mix", "edit", "extended", "loop", "version"];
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
/// both; what's on an album has them right. Without an artist a title alone would find some other
/// song.
fn names(song: &Song) -> Vec<(String, String)> {
    let (title, artist) = (clean_title(&song.title), clean_artist(&song.artist));
    let mut out = Vec::new();
    if song.album.is_empty() && let Some((left, right)) = title.split_once(" - ").or_else(|| title.split_once(" – ")) {
        out.push((right.trim().to_string(), clean_artist(left)));
    }
    out.push((title, artist));
    out.retain(|(t, a)| !plain(t).is_empty() && !plain(a).is_empty());
    out.dedup();
    out
}

/// The slowest and fastest a slowed or sped-up cut of a song may be: its length over the original's.
const SLOWEST: f64 = 0.5;
const FASTEST: f64 = 1.6;

/// The factor to stretch the times of lyrics `own` long for a song `length` long: 1 within SAME,
/// the length ratio when it's the same song slowed or sped up, None for another cut.
fn tempo(length: f64, own: f64) -> Option<f64> {
    if length <= 0.0 || own <= 0.0 || (length - own).abs() <= SAME {
        return Some(1.0);
    }
    let r = length / own;
    (SLOWEST..=FASTEST).contains(&r).then_some(r)
}

/// The factor to stretch the times of `found`, `length` long, to fit the song `title` by `artist`
/// that lasts `wanted`: 1 for the same cut, the ratio for a slowed or sped-up one, None for
/// another song.
fn alike((title, artist, wanted): (&str, &str, f64), found: (&str, &str), length: f64) -> Option<f64> {
    let (t, ft) = (plain(title), plain(&clean_title(found.0)));
    let (a, fa) = (plain(artist), plain(found.1));
    let titles = t == ft || (t.chars().count().min(ft.chars().count()) >= 4 && (t.contains(&ft) || ft.contains(&t)));
    (titles && !fa.is_empty() && (fa.contains(&a) || a.contains(&fa))).then(|| tempo(wanted, length)).flatten()
}

/// Whether `found`, `length` long, is the same cut of the song `title` by `artist` that lasts `wanted`.
fn same(song: (&str, &str, f64), found: (&str, &str), length: f64) -> bool {
    alike(song, found, length) == Some(1.0)
}

/// Stretches every time in `words` by `r`: the song plays `r` times as fast as the lyrics' own.
fn stretch(words: &mut Lyrics, r: f64) {
    if r == 1.0 {
        return;
    }
    for line in &mut words.lines {
        line.start *= r;
        line.end *= r;
        line.sung *= r;
        for w in &mut line.words {
            w.start *= r;
            w.end *= r;
            for s in &mut w.sylls {
                s.0 *= r;
                s.1 *= r;
            }
        }
    }
}

/// How far off a song's length may be, in seconds, for it to be the same one: clips are a little longer.
const SAME: f64 = 5.0;

/// How far off a song's length may be, in seconds, for its times to be this one's.
const CLOSE: f64 = 2.0;

/// How well what's `found`, `long` seconds long, fits the song `title` by `artist` that lasts `length`,
/// the least the best: it has the very title and artist ("Killer Queen" isn't "Queen"), then the
/// right length, then a time for each word.
fn rank((title, artist, length): (&str, &str, f64), found: (&str, &str), long: f64, worded: bool) -> (bool, bool, bool, i64) {
    let off = if long > 0.0 && length > 0.0 { (long - length).abs() } else { 5.0 };
    let named = plain(&clean_title(found.0)) == plain(title) && found.1.split([',', '&', ';']).any(|a| plain(a) == plain(artist));
    (!named, off > CLOSE, !worded, (off * 10.0) as i64)
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Sonora's times: `{"secs": 7, "nanos": 670000000}`.
fn secs(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    Some(v.get("secs")?.as_f64()? + v.get("nanos").and_then(Value::as_f64).unwrap_or(0.0) / 1e9)
}

/// Sonora's databases, the one it wrote to last first.
fn sonora_dbs() -> Vec<PathBuf> {
    let mut dbs: Vec<PathBuf> = [glib::user_cache_dir().join("sonora/cache.sqlite"), glib::home_dir().join(".var/app/io.github.nolight132.sonora/cache/sonora/cache.sqlite")].into_iter().filter(|p| p.is_file()).collect();
    dbs.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
    dbs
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
        let ratio = alike((title, artist, length), (text(hit, "title"), text(hit, "artist")), long)?;
        // The times lrclib.net has for words are mostly a machine's, half a second off here and there.
        let sound = text(hit, "source") != "LrcLib";
        let lines = hit.pointer("/lyrics/Synced/lines")?.as_array()?;
        let mut worded = false;
        let raw = lines
            .iter()
            .filter_map(|l| {
                let words = l.get("words").and_then(Value::as_array).filter(|_| sound).map(Vec::as_slice).unwrap_or_default();
                // An end at its own start is how some sources say they don't know it.
                let end = |v: &Value, start: f64| secs(v.get("end")).filter(|e| *e > start);
                let mut pieces: Vec<Piece> = words.iter().filter_map(|w| secs(w.get("start")).map(|start| Piece { text: text(w, "text").to_string(), start, end: end(w, start) })).collect();
                // Some leave the spaces out of the pieces: each is then a word of its own.
                if text(l, "text").trim().contains(' ') && !pieces.iter().any(|p| p.text.contains(' ')) {
                    pieces.iter_mut().for_each(|p| p.text.push(' '));
                }
                worded |= !pieces.is_empty();
                let start = secs(l.get("start"))?;
                Some(RawLine { time: start, end: end(l, start), text: text(l, "text").to_string(), pieces: (!pieces.is_empty()).then_some(pieces), other: text(l, "voice") == "Counter" })
            })
            .collect();
        let mut words = build(raw, (long > 0.0).then_some(long), HOLD);
        stretch(&mut words, ratio);
        let ahead = if text(&v, "from").starts_with("spotify") { DECODES_AHEAD } else { 0.0 };
        let found = Found { words, ahead, worded };
        (!found.words.lines.is_empty() && !overruns(&found, length)).then(|| (rank((title, artist, length), (text(hit, "title"), text(hit, "artist")), long, worded), found))
    });
    hits.min_by_key(|h| h.0).map(|h| h.1)
}

async fn from_sonora(song: &Song) -> Option<Found> {
    let dbs = gio::spawn_blocking(sonora_dbs).await.ok()?;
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

/// A `.ttml` or `.lrc` file beside the song's own.
fn beside(url: &str, length: f64) -> Option<Found> {
    let song = gio::File::for_uri(url).path()?;
    ["ttml", "lrc"].iter().find_map(|kind| {
        let path = song.with_extension(kind);
        std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() < 1024 * 1024)?;
        let text = String::from_utf8_lossy(&std::fs::read(&path).ok()?).into_owned();
        lrc(&if *kind == "ttml" { ttml::to_lrc(&text)? } else { text }, length)
    })
}

/// Whether `found` goes on after a song `length` long is over: it's for another cut.
fn overruns(found: &Found, length: f64) -> bool {
    length > 0.0 && found.words.lines.last().is_some_and(|l| l.start > length + 3.0)
}

/// How many songs lrc.red may still be asked for: `MOST` at once, and then one every `EVERY` seconds.
struct Allowance {
    left: f64,
    at: f64,
}

const MOST: f64 = 10.0;
const EVERY: f64 = 2.0;

impl Allowance {
    /// Takes one at `now`, in seconds, or tells how long to wait for it.
    fn take(&mut self, now: f64) -> Result<(), f64> {
        self.left = (self.left + (now - self.at) / EVERY).min(MOST);
        self.at = now;
        // A little less than one is one: it was waited for.
        if self.left < 0.999 {
            return Err((1.0 - self.left) * EVERY);
        }
        self.left -= 1.0;
        Ok(())
    }
}

thread_local! {
    static ALLOWANCE: RefCell<Allowance> = const { RefCell::new(Allowance { left: MOST, at: 0.0 }) };
}

/// Waits until lrc.red may be asked again. Another song starts the search over, so what's skipped
/// in the meantime is never asked for.
async fn allowed() {
    while let Err(wait) = ALLOWANCE.with_borrow_mut(|a| a.take(glib::monotonic_time() as f64 / 1e6)) {
        glib::timeout_future(Duration::from_secs_f64(wait)).await;
    }
}

/// How long an answer that there are no lyrics, or none with a time for each word, is kept.
const NONE_FOR: u64 = 14 * 24 * 3600;
/// How many answers are kept.
const KEPT: usize = 400;

fn kept_dir() -> PathBuf {
    glib::user_cache_dir().join("digit/lyrics")
}

fn kept_path(dir: &Path, title: &str, artist: &str) -> Option<PathBuf> {
    let name = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, format!("{}\u{1}{}", plain(artist), plain(title)))?;
    Some(dir.join(format!("{name}.lrc")))
}

/// What's kept starts with who was asked, and for a song how long.
fn asked(length: f64) -> String {
    format!("[re:lrc.red]\n[length:{length}]\n")
}

fn has_words(text: &str) -> bool {
    text.contains("]<")
}

/// lrc.red's answer as kept for a song `length` long: the lyrics, empty when it had none, and
/// whether it's to be asked again. Only a time for each word is as good as it gets. Another cut
/// goes by the same name, and what's kept isn't for that.
fn kept(path: &Path, length: f64) -> Option<(String, bool, f64)> {
    let all = std::fs::read_to_string(path).ok()?;
    let (long, text) = all.strip_prefix("[re:lrc.red]\n[length:")?.split_once("]\n")?;
    let long: f64 = long.parse().ok()?;
    if length > 0.0 && (long <= 0.0 || tempo(length, long).is_none()) {
        return None;
    }
    let old = || std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|d| d.as_secs() > NONE_FOR);
    Some((text.to_string(), !has_words(text) && old(), long))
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

/// Where lrc.red has the song's lyrics, from its answer `found`, "" when it has none in time with
/// it. Nothing when that's no answer.
fn red_pick(found: &Value, title: &str, artist: &str, length: f64) -> Option<(String, f64)> {
    let hits = found.get("results")?.as_array()?.iter().filter_map(|v| {
        let (name, long, kind, url) = (text(v, "track_name"), v.get("duration").and_then(Value::as_f64).unwrap_or(0.0), text(v, "timing_type"), text(v, "lyricsUrl"));
        // It goes into a request as it is.
        let sound = url.strip_prefix("https://lrc.red/").is_some_and(|p| p.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)));
        let (song, found) = ((title, artist, length), (name, text(v, "artist_name")));
        let it = sound && matches!(kind, "word" | "line") && alike(song, found, long).is_some();
        it.then(|| (rank(song, found, long, kind == "word"), url, long))
    });
    Some(hits.min_by_key(|h| h.0).map(|h| (h.1.to_string(), h.2)).unwrap_or_default())
}

/// lrc.red asks programs to say which they are, and where to find them.
const AGENT: &str = "digit (+https://github.com/altugcetin/digit)";

/// What the web answers, when it does.
async fn fetch(url: &str) -> Option<String> {
    let argv = ["curl", "-fsS", "--max-time", "15", "--proto", "=https", "--max-filesize", "4000000", "-A", AGENT, url].map(std::ffi::OsStr::new);
    let p = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE).ok()?;
    p.communicate_utf8_future(None).await.ok()?.0.map(|s| s.to_string()).filter(|s| !s.is_empty())
}

/// lrc.red's lyrics as LRC and their own length, "" when it has none for the song. Nothing when it
/// didn't answer.
async fn ask_red(title: &str, artist: &str, length: f64) -> Option<(String, f64)> {
    use crate::weather::encode;
    let out = fetch(&format!("https://lrc.red/api/v1?track={}&artist={}", encode(title), encode(artist))).await?;
    let (url, long) = red_pick(&serde_json::from_str(&out).ok()?, title, artist, length)?;
    if url.is_empty() {
        return Some((String::new(), 0.0));
    }
    let page = fetch(&url).await?;
    gio::spawn_blocking(move || {
        let words = ttml::to_lrc(&page)
            .filter(|words| {
                let Some(mut f) = lrc(words, long) else { return false };
                stretch(&mut f.words, tempo(length, long).unwrap_or(1.0));
                !overruns(&f, length)
            })
            .unwrap_or_default();
        if words.is_empty() { (String::new(), 0.0) } else { (words, long) }
    })
    .await
    .ok()
}

async fn from_red(song: &Song) -> Option<Found> {
    for (title, artist) in names(song) {
        let dir = kept_dir();
        let path = kept_path(&dir, &title, &artist)?;
        let (at, length) = (path.clone(), song.length);
        let had = gio::spawn_blocking(move || kept(&at, length)).await.ok().flatten();
        let asks = song.online && had.as_ref().is_none_or(|h| h.1);
        let (mut words, mut own) = had.map(|h| (h.0, h.2)).unwrap_or_default();
        // Browsers often tell the length a moment later, which starts this over.
        if asks && song.length <= 0.0 {
            glib::timeout_future(Duration::from_secs(2)).await;
        }
        if asks {
            allowed().await;
        }
        // No answer isn't one that there are none: it isn't kept.
        if asks && let Some((new, new_own)) = ask_red(&title, &artist, song.length).await {
            if !new.is_empty() {
                words = new;
                own = new_own;
            }
            // On its own from here: the words don't wait for the disk, and another song doesn't
            // stop it, so this one isn't asked for again.
            let text = asked(if own > 0.0 { own } else { song.length }) + &words;
            drop(gio::spawn_blocking(move || keep(&dir, &path, &text)));
        }
        let ratio = tempo(song.length, own).unwrap_or(1.0);
        if let Some(mut found) = lrc(&words, own) {
            stretch(&mut found.words, ratio);
            if !overruns(&found, song.length) {
                return Some(found);
            }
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
    if !song.sonora {
        return show(&song, from_red(&song).await);
    }
    // It's still fetching them as a song starts, often with a time for each word.
    let mut sonora = from_sonora(&song).await;
    let mut red = None;
    if sonora.is_none() {
        red = from_red(&Song { online: false, ..song.clone() }).await.filter(|f| f.worded);
        for _ in 0..4 {
            if sonora.is_some() || red.is_some() {
                break;
            }
            glib::timeout_future(Duration::from_secs(1)).await;
            sonora = from_sonora(&song).await;
        }
    }
    if red.is_none() && !sonora.as_ref().is_some_and(|f| f.worded) {
        red = from_red(&song).await;
    }
    let red = red.map(|f| Found { ahead: if song.url.contains("spotify") { DECODES_AHEAD } else { 0.0 }, ..f });
    show(&song, either(sonora.clone(), red.clone()));
    for _ in 0..4 {
        if sonora.is_some() || red.as_ref().is_some_and(|f| f.worded) {
            return;
        }
        glib::timeout_future(Duration::from_secs(8)).await;
        sonora = from_sonora(&song).await;
        // Other lines in the middle of the song are no better, unless each word has its time.
        if red.is_none() || sonora.as_ref().is_some_and(|f| f.worded) {
            show(&song, either(sonora.clone(), red.clone()));
        }
    }
}

/// Sonora's lyrics, or lrc.red's when only those have a time for each word.
fn either(sonora: Option<Found>, red: Option<Found>) -> Option<Found> {
    match (sonora, red) {
        (Some(s), Some(r)) if r.worded && !s.worded => Some(Found { ahead: s.ahead, ..r }),
        (s, r) => s.or(r),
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
        assert_eq!(names(&song("Band - Song", "Some Channel")), [("Song".into(), "Band".into()), ("Band - Song".into(), "Some Channel".into())]);
        assert_eq!(names(&Song { album: "Album".into(), ..song("Song - Live", "Band") }), [("Song - Live".into(), "Band".into())]);
        assert!(same(("Song", "Band", 200.0), ("SONG (feat. X)", "Band & X"), 203.0));
        assert!(!same(("Song", "Band", 200.0), ("Song", "Band"), 260.0));
        assert!(!same(("Song", "Band", 200.0), ("Song", "Other"), 200.0));
        assert!(!same(("Song", "Band", 200.0), ("Song", ""), 200.0));
    }

    #[test]
    fn titles_that_say_how_the_song_was_played_are_the_plain_title() {
        assert_eq!(clean_title("Song (Slowed + Reverb)"), "Song");
        assert_eq!(clean_title("Song (Nightcore)"), "Song");
        assert_eq!(clean_title("Song (Remix)"), "Song");
        assert_eq!(clean_title("Song (8D Audio)"), "Song");
        assert_eq!(clean_title("Song (Sped Up)"), "Song");
        assert_eq!(clean_title("Song - Slowed"), "Song");
        assert_eq!(clean_title("Song (Bass Boosted)"), "Song");
        assert_eq!(clean_title("Song (Acoustic)"), "Song (Acoustic)");
        assert_eq!(clean_title("Song - Live"), "Song - Live");
    }

    #[test]
    fn a_slowed_or_sped_song_is_the_same_song_at_another_tempo() {
        assert_eq!(tempo(250.0, 200.0), Some(1.25));
        assert_eq!(tempo(160.0, 200.0), Some(0.8));
        assert_eq!(tempo(480.0, 200.0), None);
        assert_eq!(tempo(80.0, 200.0), None);
        assert_eq!(alike(("Song", "Band", 250.0), ("Song", "Band"), 200.0), Some(1.25));
        assert!(!same(("Song", "Band", 250.0), ("Song", "Band"), 200.0), "same stays strict");
        assert_eq!(tempo(200.0, 0.0), Some(1.0));
    }

    #[test]
    fn a_slowed_song_gets_the_original_words_stretched() {
        let mut found = lrc("[00:10]<00:10>one <00:11>two", 200.0).unwrap();
        found.words.lines[0].words[0].sylls = vec![(10.0, 10.5, 2), (10.5, 11.0, 3)];
        let before = found.words.clone();
        stretch(&mut found.words, 1.25);
        let (was, now) = (&before.lines[0], &found.words.lines[0]);
        assert_eq!((now.start, now.end, now.sung), (was.start * 1.25, was.end * 1.25, was.sung * 1.25));
        for (w, w0) in now.words.iter().zip(&was.words) {
            assert_eq!((w.start, w.end), (w0.start * 1.25, w0.end * 1.25));
            for (s, s0) in w.sylls.iter().zip(&w0.sylls) {
                assert_eq!((s.0, s.1, s.2), (s0.0 * 1.25, s0.1 * 1.25, s0.2));
            }
        }
    }

    #[test]
    fn sonora_and_lrc_red_find_the_song_slowed_and_sped() {
        let hit = |secs: u64| format!(r#"{{"from":"youtube:x","hit":{{"source":"Apple Music","title":"Song","artist":"Band","duration":{{"secs":{secs},"nanos":0}},"lyrics":{{"Synced":{{"lines":[{{"start":{{"secs":2,"nanos":0}},"end":{{"secs":4,"nanos":0}},"text":"one line","words":null}}]}}}}}}}}"#);
        let slowed = sonora_pick(&hit(200), "Song", "Band", 250.0).unwrap();
        assert_eq!(slowed.words.lines[0].start, 2.0 * 1.25);
        let sped = sonora_pick(&hit(200), "Song", "Band", 160.0).unwrap();
        assert_eq!(sped.words.lines[0].start, 2.0 * 0.8);
        assert!(sonora_pick(&hit(200), "Song", "Band", 90.0).is_none(), "another cut");
        let at = |n: &str| format!("https://lrc.red/s/{n}.ttml");
        let red = serde_json::json!({ "results": [{ "track_name": "Song", "artist_name": "Band", "duration": 200.0, "timing_type": "word", "lyricsUrl": at("word") }] });
        assert_eq!(red_pick(&red, "Song", "Band", 250.0), Some((at("word"), 200.0)));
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
        let out = [hit("Apple Music", "Song", 200, "null"), hit("Musixmatch", "Song", 200, timed), hit("Apple Music", "Song", 90, timed), "not json".into()].join("\n");
        let ly = sonora_pick(&out, "Song", "Band", 200.0).unwrap();
        assert_eq!(texts(&ly), ["by", "word"]);
        assert_eq!(ly.words.lines[0].words[0].end, 2.0, "a word that ends as it starts lasts to the next");
        assert_eq!(ly.words.lines[0].words[1].end, 3.0);
        let lib = sonora_pick(&hit("LrcLib", "Song", 200, timed), "Song", "Band", 200.0).unwrap();
        assert!(!lib.worded && lib.words.lines[0].whole, "times that are mostly a machine's");
        assert!(sonora_pick(&out, "Other tune", "Band", 200.0).is_none());
    }

    #[test]
    fn lrc_red_is_asked_for_the_right_song_and_no_other_site() {
        let hit = |name: &str, long: f64, kind: &str, url: &str| serde_json::json!({ "track_name": name, "artist_name": "Band", "duration": long, "timing_type": kind, "lyricsUrl": url });
        let pick = |hits: Vec<Value>| red_pick(&serde_json::json!({ "results": hits }), "Song", "Band", 200.0).unwrap().0;
        let at = |n: &str| format!("https://lrc.red/s/{n}.ttml");
        let line = || hit("Song", 200.0, "line", &at("line"));
        assert_eq!(pick(vec![line(), hit("Song (Live)", 200.0, "word", &at("live")), hit("Song (feat. X)", 201.0, "word", &at("word"))]), at("word"));
        assert_eq!(pick(vec![hit("Song", 196.0, "word", &at("cut")), line()]), at("line"), "another cut's times are off");
        assert_eq!(pick(vec![hit("Song", 196.0, "word", &at("cut")), hit("Song", 200.0, "none", &at("none"))]), at("cut"), "a clip is a little longer than its song");
        let mut cover = hit("Song", 200.0, "word", &at("cover"));
        cover["artist_name"] = "Someone, Big Band".into();
        assert_eq!(pick(vec![cover, hit("Song", 197.0, "line", &at("own"))]), at("own"), "a name within another's");
        assert_eq!(pick(vec![hit("Song", 480.0, "word", &at("a")), hit("Other tune", 200.0, "word", &at("b"))]), "");
        for url in ["http://lrc.red/s/A", "https://lrc.red.example/s/A", "https://lrc.red/s/{a,b}", "file:///etc/passwd", ""] {
            assert_eq!(pick(vec![hit("Song", 200.0, "word", url)]), "", "{url}");
        }
        assert_eq!(red_pick(&Value::Null, "Song", "Band", 200.0), None, "not an answer");
    }

    #[test]
    fn words_that_go_on_after_the_song_are_another_cuts() {
        let to = |at: &str| lrc(&format!("[00:10]one\n[{at}]last"), 200.0).unwrap();
        assert!(!overruns(&to("03:22"), 200.0) && overruns(&to("03:25"), 200.0) && !overruns(&to("03:25"), 0.0));
    }

    #[test]
    fn skipping_through_songs_asks_for_a_few_at_most() {
        let mut a = Allowance { left: MOST, at: 0.0 };
        assert_eq!((0..30).filter(|_| a.take(100.0).is_ok()).count(), 10);
        let wait = a.take(100.0).unwrap_err();
        assert!((wait - 2.0).abs() < 1e-9);
        assert!(a.take(100.0 + wait).is_ok() && a.take(100.0 + wait).is_err());
        assert_eq!((0..30).filter(|_| a.take(10_000.0).is_ok()).count(), 10, "a long rest doesn't save up more");
    }

    #[test]
    fn a_file_beside_the_song_has_its_words() {
        let dir = std::env::temp_dir().join(format!("digit-beside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = gio::File::for_path(dir.join("My song.flac")).uri();
        assert!(beside(&url, 200.0).is_none());
        std::fs::write(dir.join("My song.lrc"), "[00:01]line").unwrap();
        assert_eq!(texts(&beside(&url, 200.0).unwrap()), ["line"]);
        std::fs::write(dir.join("My song.ttml"), "not one").unwrap();
        assert_eq!(texts(&beside(&url, 200.0).unwrap()), ["line"]);
        std::fs::write(dir.join("My song.ttml"), r#"<tt><body><p begin="1"><span begin="1">word</span></p></body></tt>"#).unwrap();
        assert!(beside(&url, 200.0).is_some_and(|f| f.worded && texts(&f) == ["word"]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn answers_are_kept() {
        let kept = |path: &Path| super::kept(path, 200.0);
        let dir = std::env::temp_dir().join(format!("digit-lyrics-{}", std::process::id()));
        // A name longer than a file's may be, in letters of more than a byte.
        let path = kept_path(&dir, &"ş".repeat(400), "Band").unwrap();
        let age = |path: &Path| std::fs::File::options().write(true).open(path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(NONE_FOR + 60)).unwrap();
        assert_eq!(kept(&path), None);
        keep(&dir, &path, &asked(200.0));
        assert_eq!(kept(&path), Some((String::new(), false, 200.0)), "none is an answer too, for a while");
        keep(&dir, &path, &(asked(200.0) + "[00:01]yes"));
        assert_eq!(kept(&path), Some(("[00:01]yes".into(), false, 200.0)));
        age(&path);
        assert_eq!(kept(&path), Some(("[00:01]yes".into(), true, 200.0)), "there may be a time for each word by now");
        keep(&dir, &path, &(asked(200.0) + "[00:01]<00:01>yes"));
        age(&path);
        assert_eq!(kept(&path), Some(("[00:01]<00:01>yes".into(), false, 200.0)));
        assert!(super::kept(&path, 204.0).is_some() && super::kept(&path, 0.0).is_some());
        assert_eq!(super::kept(&path, 480.0), None, "the same song, live");
        keep(&dir, &path, &asked(0.0));
        assert_eq!(kept(&path), None, "its length wasn't known");
        keep(&dir, &path, "[00:01]<00:01>yes");
        assert_eq!(kept(&path), None, "from another site, before lrc.red was asked");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sonora_goes_before_lrc_red_unless_only_that_has_words() {
        let found = |at: &str, worded, ahead| Some(Found { worded, ahead, ..lrc(&format!("[00:{at}]word"), 200.0).unwrap() });
        let first = |f: Option<Found>| f.unwrap().words.lines[0].start;
        assert_eq!(first(either(found("10", true, 0.0), found("11", true, 0.0))), 10.0);
        assert_eq!(first(either(found("10", false, 0.0), found("11", false, 0.0))), 10.0);
        assert_eq!(first(either(found("10", true, 0.0), found("11", false, 0.0))), 10.0);
        assert_eq!(either(found("10", false, 0.62), found("11", true, 0.0)).unwrap().ahead, 0.62, "what the player says is as far ahead as before");
        assert!(either(None, found("11", false, 0.0)).is_some() && either(found("10", false, 0.0), None).is_some() && either(None, None).is_none());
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
