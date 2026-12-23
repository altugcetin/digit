//! Lyrics model: lines split into individually timed words.

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// Syllables as (start, end, chars sung once the syllable is done).
    /// Empty = the word is sung evenly between `start` and `end`.
    pub sylls: Vec<(f64, f64, usize)>,
    /// How many times this word already appeared among the few words before
    /// it ("it's me, it's me" → the second "it's" and "me" have 1).
    pub repeat: u32,
}

impl Word {
    pub fn new(text: String, start: f64, end: f64) -> Word {
        Word { text, start, end, sylls: Vec::new(), repeat: 0 }
    }

    /// How much of the word has been sung at `t`, as a fraction of its
    /// characters (follows syllable timing when the source provides it).
    pub fn progress(&self, t: f64) -> f32 {
        if t <= self.start {
            return 0.0;
        }
        if t >= self.end {
            return 1.0;
        }
        let total = self.text.chars().count().max(1) as f64;
        if self.sylls.is_empty() {
            return ((t - self.start) / (self.end - self.start).max(1e-3)) as f32;
        }
        let mut done = 0usize;
        for &(s, e, chars) in &self.sylls {
            if t < s {
                break;
            }
            if t < e {
                let k = (t - s) / (e - s).max(1e-3);
                return ((done as f64 + (chars - done) as f64 * k) / total) as f32;
            }
            done = chars;
        }
        (done as f64 / total) as f32
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start: f64,
    /// When the line leaves the screen (next line start or the hold time).
    pub end: f64,
    pub words: Vec<Word>,
    /// The song's other voice sings it.
    pub other: bool,
    /// Its words have no times of their own: they come together, and `start` and `end` of each
    /// only say how it comes in.
    pub whole: bool,
    /// When the last of it is sung.
    pub sung: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lyrics {
    /// Only lines with words; gaps are represented by `Line::end`.
    pub lines: Vec<Line>,
}

impl Lyrics {
    /// Index of the most recently started line.
    pub fn line_index_at(&self, t: f64) -> Option<usize> {
        if self.lines.is_empty() || t < self.lines[0].start {
            return None;
        }
        let idx = self.lines.partition_point(|l| l.start <= t);
        Some(idx - 1)
    }
}

/// A timed fragment of a line: a word, a syllable or a chunk of words.
#[derive(Debug, Clone)]
pub struct Piece {
    pub start: f64,
    pub end: Option<f64>,
    pub text: String,
}

/// A parsed but not yet word-timed line.
#[derive(Debug, Clone)]
pub struct RawLine {
    pub time: f64,
    pub end: Option<f64>,
    pub text: String,
    /// Word/syllable timings (enhanced LRC, Apple Music), if known.
    pub pieces: Option<Vec<Piece>>,
    /// The song's other voice sings it, where the source tells them apart.
    pub other: bool,
}

impl RawLine {
    #[cfg(test)]
    pub fn new(time: f64, text: String) -> Self {
        Self { time, end: None, text, pieces: None, other: false }
    }
}

/// Turns timestamped lines into lines of timed words.
pub fn build(mut raw: Vec<RawLine>, duration: Option<f64>, hold: f64) -> Lyrics {
    raw.sort_by(|a, b| a.time.total_cmp(&b.time));
    let mut lines = Vec::new();
    for i in 0..raw.len() {
        let r = &raw[i];
        let next_time = raw.get(i + 1).map(|n| n.time);
        let text = r.text.trim();
        if text.is_empty() && r.pieces.as_ref().is_none_or(|p| p.is_empty()) {
            continue; // instrumental gap marker
        }
        // All of the line in one piece tells no more than the line does.
        let pieces = r.pieces.as_ref().filter(|p| p.len() > 1 || p.iter().any(|p| split_words(&p.text).len() == 1));
        let mut words = match pieces {
            Some(p) => timed_words(p, r.end.or(next_time)),
            None => estimate_words(text, r.time, r.end.or(r.pieces.as_ref().and_then(|p| p.first()?.end)), next_time),
        };
        if words.is_empty() {
            continue;
        }
        let last_end = words.last().map(|w| w.end).unwrap_or(r.time);
        // A word alone in its line has the line's time.
        let whole = pieces.is_none() && words.len() > 1;
        if whole {
            together(&mut words, last_end);
        }
        let mut end = last_end + hold;
        if let Some(n) = next_time {
            end = end.min(n.max(last_end.min(n)));
        }
        if let Some(d) = duration {
            end = end.min(d.max(last_end));
        }
        lines.push(Line { start: words[0].start, end, words, other: r.other, whole, sung: last_end });
    }
    mark_repeats(&mut lines);
    Lyrics { lines }
}

/// Has `words`, sung until `end`, come in all at once, but for a ripple from the first to the last.
fn together(words: &mut [Word], end: f64) {
    let (start, most) = (words[0].start, (words.len() - 1).max(1) as f64);
    let long = (end - start).max(0.1);
    let (ripple, each) = ((0.05 * most).min(0.3).min(long * 0.3), (long * 0.5).min(0.45));
    for (i, w) in words.iter_mut().enumerate() {
        w.start = start + ripple * i as f64 / most;
        w.end = w.start + each;
    }
}

/// Mark words that repeat one of the previous `WINDOW` words.
fn mark_repeats(lines: &mut [Line]) {
    const WINDOW: usize = 10;
    let norm = |s: &str| -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    let mut recent: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    for line in lines.iter_mut() {
        for w in line.words.iter_mut() {
            let n = norm(&w.text);
            if !n.is_empty() {
                w.repeat = recent.iter().filter(|r| **r == n).count() as u32;
                recent.push_back(n);
                if recent.len() > WINDOW {
                    recent.pop_front();
                }
            }
        }
    }
}

/// Merge syllable pieces into words (a piece ending in whitespace closes a word)
/// and split multi-word pieces.
fn timed_words(pieces: &[Piece], line_end: Option<f64>) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut open = false; // last word still collecting syllables
    for (i, p) in pieces.iter().enumerate() {
        let next = pieces.get(i + 1).map(|n| n.start);
        let end = p
            .end
            .or(next)
            .or(line_end.map(|e| e.min(p.start + 1.5)))
            .unwrap_or(p.start + 0.6)
            .max(p.start + 0.05);
        let leading_space = p.text.starts_with(char::is_whitespace);
        let trailing_space = p.text.ends_with(char::is_whitespace);
        let parts = split_words(&p.text);
        if parts.is_empty() {
            open = false;
            continue;
        }
        let n = parts.len() as f64;
        for (k, part) in parts.into_iter().enumerate() {
            let s = p.start + (end - p.start) * k as f64 / n;
            let e = p.start + (end - p.start) * (k + 1) as f64 / n;
            match out.last_mut() {
                Some(last) if k == 0 && open && !leading_space => {
                    if last.sylls.is_empty() {
                        last.sylls.push((last.start, last.end, last.text.chars().count()));
                    }
                    last.text.push_str(&part);
                    last.end = e;
                    last.sylls.push((s, e, last.text.chars().count()));
                }
                _ => out.push(Word::new(part, s, e)),
            }
        }
        open = !trailing_space;
    }
    out
}

/// Split a line into display words. CJK runs without spaces are split per character.
pub fn split_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let chars: Vec<char> = tok.chars().collect();
        if chars.len() > 4 && chars.iter().filter(|c| is_cjk(**c)).count() * 2 > chars.len() {
            let mut cur = String::new();
            for c in chars {
                cur.push(c);
                if is_cjk(c) {
                    out.push(std::mem::take(&mut cur));
                }
            }
            if !cur.is_empty() {
                if let Some(last) = out.last_mut() {
                    last.push_str(&cur);
                } else {
                    out.push(cur);
                }
            }
        } else {
            out.push(tok.to_string());
        }
    }
    out
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
}

/// Rough syllable count used to weight word durations.
fn syllables(word: &str) -> f64 {
    const VOWELS: &str = "aeiouyıöüâêîôûàèìòùáéíóúäëïAEIOUYIÖÜ";
    let mut count = 0;
    let mut prev = false;
    for c in word.chars() {
        let v = VOWELS.contains(c) || is_cjk(c);
        if v && !prev {
            count += 1;
        }
        prev = v && !is_cjk(c);
    }
    count.max(1) as f64
}

fn estimate_words(text: &str, start: f64, end: Option<f64>, next: Option<f64>) -> Vec<Word> {
    let pieces = split_words(text);
    if pieces.is_empty() {
        return Vec::new();
    }
    let weights: Vec<f64> = pieces.iter().map(|w| 0.35 + syllables(w)).collect();
    let total_w: f64 = weights.iter().sum();
    let speak = match end.filter(|e| *e > start + 0.1) {
        // A known line end (Apple Music, Spotify) is the sung span.
        Some(e) => e - start,
        None => {
            let est: f64 = pieces.iter().map(|w| 0.12 + 0.17 * syllables(w)).sum();
            let line_dur = next.map(|n| (n - start).max(0.2)).unwrap_or(est * 1.3 + 1.0);
            est.max(line_dur * 0.6).min(line_dur * 0.92)
        }
    };
    let mut t = start;
    pieces
        .into_iter()
        .zip(weights)
        .map(|(p, w)| {
            let d = speak * w / total_w;
            let word = Word::new(p, t, t + d);
            t += d;
            word
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_lookup() {
        let raw = vec![
            RawLine::new(1.0, "one two".into()),
            RawLine::new(4.0, "".into()),
            RawLine::new(6.0, "three".into()),
        ];
        let ly = build(raw, Some(10.0), 2.5);
        assert_eq!(ly.lines.len(), 2);
        assert_eq!(ly.line_index_at(0.5), None);
        assert_eq!(ly.line_index_at(1.5), Some(0));
        assert_eq!(ly.line_index_at(7.0), Some(1));
        // The gap marker at 4.0 ends the first line.
        assert!(ly.lines[0].end <= 4.0 + 1e-9);
    }

    #[test]
    fn a_line_without_times_for_its_words_comes_all_at_once() {
        let p = |s: f64, e: f64, t: &str| Piece { start: s, end: Some(e), text: t.into() };
        let timed = RawLine { pieces: Some(vec![p(20.0, 21.0, "one "), p(23.0, 24.0, "two")]), ..RawLine::new(20.0, "one two".into()) };
        // All of the line as its only piece, as some sources have it.
        let piece = RawLine { pieces: Some(vec![p(30.0, 34.0, "one two three")]), ..RawLine::new(30.0, "one two three".into()) };
        let ly = build(vec![RawLine::new(1.0, "one two three four".into()), RawLine::new(9.0, "alone".into()), timed, piece], None, 2.5);
        assert_eq!(ly.lines.iter().map(|l| l.whole).collect::<Vec<_>>(), [true, false, false, true]);
        let line = &ly.lines[0];
        assert!(line.words.windows(2).all(|w| w[0].start < w[1].start) && line.words[3].start - line.start <= 0.3);
        assert!(line.words[3].end < 2.0 && line.sung > 3.0 && line.end > line.sung, "it still stays for as long as it's sung");
        assert!(ly.lines[2].words[1].start == 23.0 && (ly.lines[3].sung - 34.0).abs() < 1e-6);
    }

    #[test]
    fn syllables_merge_into_words() {
        let p = |s: f64, e: f64, t: &str| Piece { start: s, end: Some(e), text: t.into() };
        let raw = vec![RawLine {
            time: 1.0,
            end: Some(3.0),
            text: "beautiful day".into(),
            pieces: Some(vec![p(1.0, 1.2, "beau"), p(1.2, 1.4, "ti"), p(1.4, 1.8, "ful "), p(2.0, 3.0, "day")]),
            other: false,
        }];
        let ly = build(raw, None, 2.5);
        let w = &ly.lines[0].words;
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].text, "beautiful");
        assert!((w[0].end - 1.8).abs() < 1e-9);
        assert!((w[1].start - 2.0).abs() < 1e-9);
    }

    #[test]
    fn known_line_end_spreads_words() {
        let mut r = RawLine::new(0.0, "a b c d".into());
        r.end = Some(8.0);
        let ly = build(vec![r], None, 2.5);
        assert!((ly.lines[0].sung - 8.0).abs() < 1e-6);
    }

    #[test]
    fn repeats_are_marked() {
        let ly = build(vec![RawLine::new(0.0, "it's me, it's me".into())], None, 2.5);
        let r: Vec<u32> = ly.lines[0].words.iter().map(|w| w.repeat).collect();
        assert_eq!(r, vec![0, 0, 1, 1]);
    }

    #[test]
    fn cjk_split() {
        assert_eq!(split_words("こんにちは世界").len(), 7);
        assert_eq!(split_words("hello world"), vec!["hello", "world"]);
    }
}
