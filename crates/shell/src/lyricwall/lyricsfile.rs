//! Lyricsfile, the YAML that lrclib.net has the times of words in, told as enhanced LRC. It's read
//! only as its writers put it, a value to a line: whatever else is found, the song's plain LRC does.
//! <https://github.com/tranxuanthang/lyricsfile>

/// Many lines are said to end as good as with the start of their last word: it's sung for at least
/// this long, in milliseconds, or the line's end isn't its own.
const SUNG: u64 = 250;

/// A line or a word of one, its times in milliseconds.
#[derive(Default)]
struct Bit {
    text: Option<String>,
    start: Option<u64>,
    end: Option<u64>,
}

impl Bit {
    fn set(&mut self, key: &str, value: &str) -> Option<()> {
        match key {
            "text" => self.text = Some(scalar(value)?),
            "start_ms" => self.start = Some(value.parse().ok()?),
            "end_ms" if matches!(value, "null" | "~" | "") => {}
            "end_ms" => self.end = Some(value.parse().ok()?),
            _ => return None,
        }
        Some(())
    }
}

/// A string on a line of its own, bare or in quotes.
fn scalar(v: &str) -> Option<String> {
    if let Some(v) = v.strip_prefix('\'') {
        let v = v.strip_suffix('\'')?;
        return (!v.replace("''", "").contains('\'')).then(|| v.replace("''", "'"));
    }
    if v.starts_with('"') {
        // JSON's strings are YAML's too, but for a few escapes that are left alone here.
        return serde_json::from_str(v).ok();
    }
    (!v.starts_with(['|', '>', '&', '*', '!', '[', '{'])).then(|| v.to_string())
}

/// The lines of `src`, each with its words. Nothing when it's not all understood.
fn read(src: &str) -> Option<Vec<(Bit, Vec<Bit>)>> {
    let version = src.lines().find_map(|l| l.strip_prefix("version:"))?;
    if scalar(version.trim())? != "1.0" {
        return None;
    }
    let mut out: Vec<(Bit, Vec<Bit>)> = Vec::new();
    let (mut dash, mut in_words) = (None, false);
    for l in src.lines().skip_while(|l| l.trim_end() != "lines:").skip(1) {
        let body = l.trim_start_matches(' ');
        let indent = l.len() - body.len();
        if body.trim().is_empty() {
            continue;
        }
        let (item, body) = match body.strip_prefix("- ") {
            Some(rest) => (true, rest.trim_start()),
            None if indent == 0 => break,
            None => (false, body),
        };
        if item {
            let at = *dash.get_or_insert(indent);
            if indent < at || (indent > at && !in_words) {
                return None;
            }
            if indent == at {
                in_words = false;
                out.push(Default::default());
            } else {
                out.last_mut()?.1.push(Bit::default());
            }
        }
        let (key, value) = body.split_once(':')?;
        let value = value.trim();
        let (line, words) = out.last_mut()?;
        if key == "words" {
            // Its line's own values all come before it.
            in_words = value.is_empty();
            if !in_words && value != "[]" {
                return None;
            }
        } else if in_words {
            words.last_mut()?.set(key, value)?;
        } else {
            line.set(key, value)?;
        }
    }
    Some(out)
}

fn time(ms: u64) -> String {
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

fn bare(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// `src` as LRC with a time for each word. Nothing when no line has them.
pub fn to_lrc(src: &str) -> Option<String> {
    let lines = read(src)?;
    let mut out = String::new();
    let mut timed = false;
    for (i, (line, words)) in lines.iter().enumerate() {
        let (Some(text), Some(start)) = (&line.text, line.start) else { return None };
        let words: Vec<(&str, u64, Option<u64>)> = words.iter().map(|w| Some((w.text.as_deref()?, w.start?, w.end))).collect::<Option<_>>()?;
        // Words that aren't the line's, or go back in time, are no use.
        let sound = !words.is_empty() && bare(&words.iter().map(|w| w.0).collect::<String>()) == bare(text) && words.is_sorted_by_key(|w| w.1);
        out.push_str(&format!("[{}]", time(start)));
        if !sound {
            out.push_str(&format!("{}\n", text.trim()));
            // An empty line is how LRC says that one is over.
            let next = lines.get(i + 1).and_then(|l| l.0.start);
            if let Some(end) = line.end.filter(|e| *e > start && next.is_none_or(|n| *e < n)) {
                out.push_str(&format!("[{}]\n", time(end)));
            }
            continue;
        }
        timed = true;
        // Some leave the spaces out of the words: each is then one of its own.
        let spaced = !text.trim().contains(' ') || words.iter().any(|w| w.0.contains(' '));
        for (k, &(word, at, end)) in words.iter().enumerate() {
            out.push_str(&format!("<{}>{word}{}", time(at), if spaced { "" } else { " " }));
            let next = words.get(k + 1).map(|w| w.1);
            let end = end.or(line.end.filter(|e| next.is_none() && *e >= at + SUNG)).filter(|e| *e > at);
            // A time with nothing after it ends the word, where the next doesn't.
            if let Some(end) = end.filter(|e| next.is_none_or(|n| *e < n && (!spaced || word.ends_with(' ')))) {
                out.push_str(&format!("<{}>", time(end)));
            }
        }
        out.push('\n');
    }
    timed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyricwall::lrc;

    const HEAD: &str = "version: '1.0'\nmetadata:\n  title: 'Lines: a song'\n";

    #[test]
    fn each_word_gets_its_own_time() {
        let src = format!("{HEAD}lines:\n- text: I've been hel-lo\n  start_ms: 61000\n  end_ms: 63000\n  words:\n  - text: 'I''ve '\n    start_ms: 61010\n    end_ms: 61200\n  - text: \"been \"\n    start_ms: 61500\n  - text: hel-\n    start_ms: 62000\n  - text: lo\n    start_ms: 62400\n- text: no times\n  start_ms: 70000\n  end_ms: 71000\n  words: []\n- text: ''\n  start_ms: 72000\nplain: |\n  - text: not this\n");
        let ly = lrc::parse(&to_lrc(&src).unwrap(), None, 2.5).unwrap();
        assert_eq!(ly.lines.len(), 2);
        let w: Vec<_> = ly.lines[0].words.iter().map(|w| (w.text.as_str(), w.start, w.end)).collect();
        assert_eq!(w, [("I've", 61.01, 61.2), ("been", 61.5, 62.0), ("hel-lo", 62.0, 63.0)]);
        assert_eq!(ly.lines[0].words[2].sylls.len(), 2);
        assert!(!ly.lines[0].whole && ly.lines[1].whole);
    }

    #[test]
    fn deeper_lists_and_words_without_spaces_read_the_same() {
        let src = format!("{HEAD}lines:\n  - text: 'one two'\n    start_ms: 1000\n    words:\n      - text: 'one'\n        start_ms: 1000\n      - text: 'two'\n        start_ms: 1500\n        end_ms: 1900\n");
        let ly = lrc::parse(&to_lrc(&src).unwrap(), None, 2.5).unwrap();
        assert_eq!(ly.lines[0].words.iter().map(|w| (w.text.as_str(), w.end)).collect::<Vec<_>>(), [("one", 1.5), ("two", 1.9)]);
    }

    #[test]
    fn a_last_word_isnt_over_as_it_starts() {
        let src = format!("{HEAD}lines:\n- text: one two\n  start_ms: 1000\n  end_ms: 1550\n  words:\n  - text: 'one '\n    start_ms: 1000\n  - text: two\n    start_ms: 1500\n");
        let ly = lrc::parse(&to_lrc(&src).unwrap(), None, 2.5).unwrap();
        assert!(ly.lines[0].words[1].end > 2.0);
    }

    #[test]
    fn what_isnt_understood_is_left_to_the_plain_lrc() {
        let one = |words: &str| format!("{HEAD}lines:\n- text: one two\n  start_ms: 1000\n  words:\n{words}");
        assert!(to_lrc(&one("  - text: one two\n    start_ms: 1000\n")).is_some());
        assert!(to_lrc(&one("  - text: one\n      two\n    start_ms: 1000\n")).is_none(), "a value over two lines");
        assert!(to_lrc(&one("  - text: |\n      one two\n    start_ms: 1000\n")).is_none());
        assert!(to_lrc(&one("  - text: one two\n    start_ms: soon\n")).is_none());
        assert!(to_lrc(&one("  - text: other words\n    start_ms: 1000\n")).is_none());
        assert!(to_lrc(&one("  - text: one two\n    start_ms: 1000\n").replace("1.0", "2.0")).is_none());
        assert!(to_lrc("").is_none() && to_lrc(&format!("{HEAD}lines: []\n")).is_none());
    }
}
