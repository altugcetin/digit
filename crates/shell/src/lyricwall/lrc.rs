//! LRC parser with support for multiple timestamps per line, `[offset:]`
//! and enhanced (A2) word timestamps `<mm:ss.xx>`. In a duet, `v1:` and `v2:` tell the voices.

use super::lyrics::{Lyrics, Piece, RawLine, build};

pub fn parse(src: &str, duration: Option<f64>, hold: f64) -> Option<Lyrics> {
    let mut offset = 0.0;
    let mut raw = Vec::new();
    for line in src.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(close) = stripped.find(']') else { break };
            let tag = &stripped[..close];
            if let Some(t) = parse_time(tag) {
                times.push(t);
            } else if let Some(v) = tag.strip_prefix("offset:") {
                // Positive offset makes lyrics appear sooner.
                offset = v.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            }
            rest = stripped[close + 1..].trim_start();
        }
        if times.is_empty() {
            continue;
        }
        let mut other = false;
        if let Some((voice, line)) = rest.split_once(':').filter(|(v, _)| matches!(*v, "v1" | "v2")) {
            (other, rest) = (voice == "v2", line.trim_start());
        }
        let pieces = parse_word_tags(rest);
        let text = strip_word_tags(rest);
        for t in times {
            raw.push(RawLine { time: t, end: None, text: text.clone(), pieces: pieces.clone(), other });
        }
    }
    if raw.is_empty() {
        return None;
    }
    for r in &mut raw {
        r.time = (r.time - offset).max(0.0);
        if let Some(pieces) = &mut r.pieces {
            for p in pieces.iter_mut() {
                p.start = (p.start - offset).max(0.0);
            }
        }
    }
    let ly = build(raw, duration, hold);
    (!ly.lines.is_empty()).then_some(ly)
}

/// `mm:ss`, `mm:ss.xx`, `mm:ss:xx`, `hh:mm:ss.xx`
pub fn parse_time(tag: &str) -> Option<f64> {
    let tag = tag.trim();
    if tag.is_empty() || !tag.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let parts: Vec<&str> = tag.split(':').collect();
    match parts.as_slice() {
        [m, s] => Some(m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?),
        // LRC files almost never carry hours; `mm:ss:xx` is a centisecond variant.
        [m, s, cs] if cs.len() <= 2 && !s.contains('.') => Some(
            m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()? + cs.parse::<f64>().ok()? / 100.0,
        ),
        [h, m, s] => Some(
            h.parse::<f64>().ok()? * 3600.0 + m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?,
        ),
        _ => None,
    }
}

fn parse_word_tags(text: &str) -> Option<Vec<Piece>> {
    if !text.contains('<') {
        return None;
    }
    let mut out: Vec<Piece> = Vec::new();
    let mut rest = text;
    let mut found = false;
    while let Some(open) = rest.find('<') {
        let before = &rest[..open];
        if let Some(last) = out.last_mut() {
            last.text.push_str(before);
        }
        let Some(close) = rest[open..].find('>') else { break };
        let tag = &rest[open + 1..open + close];
        if let Some(t) = parse_time(tag) {
            found = true;
            out.push(Piece { start: t, end: None, text: String::new() });
        } else if let Some(last) = out.last_mut() {
            last.text.push_str(&rest[open..open + close + 1]);
        }
        rest = &rest[open + close + 1..];
    }
    if let Some(last) = out.last_mut() {
        last.text.push_str(rest);
    }
    // Pieces without trailing whitespace are syllables and get merged later.
    found.then_some(out)
}

fn strip_word_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        match rest[open..].find('>') {
            Some(close) if parse_time(&rest[open + 1..open + close]).is_some() => {
                rest = &rest[open + close + 1..];
            }
            _ => {
                out.push('<');
                rest = &rest[open + 1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(parse_time("01:02.50"), Some(62.5));
        assert_eq!(parse_time("00:10"), Some(10.0));
        assert_eq!(parse_time("ar:Someone"), None);
    }

    #[test]
    fn basic() {
        let src = "[ar:x]\n[00:01.00]hello world\n[00:03.00][00:09.00]again\n[00:05.00]\n";
        let ly = parse(src, Some(20.0), 2.5).unwrap();
        assert_eq!(ly.lines.len(), 3);
        assert_eq!(ly.lines[0].words.len(), 2);
        assert!((ly.lines[2].start - 9.0).abs() < 1e-9);
    }

    #[test]
    fn a_duets_voices_are_told_apart() {
        let ly = parse("[00:01]v1: you say\n[00:03]v2:I say\n[00:05]v3: stays", None, 2.5).unwrap();
        assert_eq!(ly.lines.iter().map(|l| l.other).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!((ly.lines[0].words[0].text.as_str(), ly.lines[1].words[0].text.as_str()), ("you", "I"));
        assert_eq!(ly.lines[2].words[0].text, "v3:");
    }

    #[test]
    fn enhanced() {
        let src = "[00:01.00]<00:01.00>one <00:01.50>two <00:02.20>three<00:03.00>";
        let ly = parse(src, None, 2.5).unwrap();
        let w = &ly.lines[0].words;
        assert_eq!(w.len(), 3);
        assert!((w[1].start - 1.5).abs() < 1e-9);
        assert!((w[2].end - 3.0).abs() < 1e-9);
    }

    #[test]
    fn offset() {
        let src = "[offset:+500]\n[00:02.00]hi";
        let ly = parse(src, None, 2.5).unwrap();
        assert!((ly.lines[0].start - 1.5).abs() < 1e-9);
    }
}
