//! TTML as Apple Music and lrc.red have lyrics in it, a `span` with its times for each word or
//! syllable, told as enhanced LRC.

use roxmltree::{Document, Node};

const META: &str = "http://www.w3.org/ns/ttml#metadata";

/// `9.5`, `1:09.5` or `1:01:09.5`, in milliseconds.
fn ms(v: &str) -> Option<u64> {
    let s = v.trim().trim_end_matches('s').split(':').try_fold(0.0, |all, part| Some(all * 60.0 + part.parse::<f64>().ok().filter(|n| *n >= 0.0)?))?;
    (s < 86_400.0).then_some((s * 1000.0).round() as u64)
}

fn tag(ms: u64) -> String {
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// `src` as LRC, with a time for each word where it has them, and without what's sung behind the
/// singer. Nothing when no line has a time.
pub fn to_lrc(src: &str) -> Option<String> {
    let doc = Document::parse(src.trim_start_matches('\u{feff}')).ok()?;
    let at = |n: &Node, key: &str| n.attribute(key).and_then(ms);
    // The first person sings the song; a group, or everyone, sings along with them.
    let people = doc.descendants().filter(|n| n.has_tag_name((META, "agent")) && n.attribute("type") == Some("person"));
    let others: Vec<&str> = people.filter_map(|n| n.attribute(("http://www.w3.org/XML/1998/namespace", "id"))).skip(1).collect();
    let body = doc.descendants().find(|n| n.tag_name().name() == "body")?;
    let mut out = String::new();
    let mut lines = body.descendants().filter(|n| n.tag_name().name() == "p").peekable();
    while let Some(p) = lines.next() {
        let Some(start) = at(&p, "begin") else { continue };
        let mut words: Vec<(String, u64, Option<u64>)> = Vec::new();
        let mut text = String::new();
        for n in p.children().filter(|n| n.attribute((META, "role")).is_none()) {
            let part: String = n.descendants().filter(Node::is_text).filter_map(|t| t.text()).collect();
            text.push_str(&part);
            match (at(&n, "begin"), words.last_mut()) {
                (Some(start), _) => words.push((part, start, at(&n, "end"))),
                // Pieces with nothing between them are one word's syllables.
                (None, Some(last)) => last.0.push_str(&part),
                _ => {}
            }
        }
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        out.push_str(&format!("[{}]{}", tag(start), if p.attribute((META, "agent")).is_some_and(|a| others.contains(&a)) { "v2:" } else { "" }));
        if words.is_empty() || !words.is_sorted_by_key(|w| w.1) {
            out.push_str(&format!("{text}\n"));
            // An empty line is how LRC says that one is over.
            let next = lines.peek().and_then(|n| at(n, "begin"));
            if let Some(end) = at(&p, "end").filter(|e| *e > start && next.is_none_or(|n| *e < n)) {
                out.push_str(&format!("[{}]\n", tag(end)));
            }
            continue;
        }
        for (k, (word, start, end)) in words.iter().enumerate() {
            let word = word.replace(char::is_whitespace, " ");
            out.push_str(&format!("<{}>{word}", tag(*start)));
            // A time with nothing after it ends the word, where the next doesn't.
            let next = words.get(k + 1).map(|w| w.1);
            if let Some(end) = end.filter(|e| e > start && next.is_none_or(|n| *e < n && word.ends_with(' '))) {
                out.push_str(&format!("<{}>", tag(end)));
            }
        }
        out.push('\n');
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyricwall::lrc;

    fn song(lines: &str) -> String {
        format!(r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head><metadata><ttm:agent type="person" xml:id="v1"/><ttm:agent type="person" xml:id="v2"/><ttm:agent type="group" xml:id="v3"/><songwriter>Not sung</songwriter></metadata></head><body><div>{lines}</div></body></tt>"#)
    }

    #[test]
    fn words_and_their_syllables_are_told_apart() {
        let src = song(r#"<p begin="9.5" end="12.000" ttm:agent="v1"><span begin="9.5" end="9.9">Rock</span> <span begin="10.0" end="10.4">&amp;</span> <span begin="10.5" end="11.0">roll</span><span begin="11.0" end="11.8">ing</span> <span ttm:role="x-bg"><span begin="11.8" end="12.0">(ooh)</span></span></p>"#);
        let ly = lrc::parse(&to_lrc(&src).unwrap(), None, 2.5).unwrap();
        let w: Vec<_> = ly.lines[0].words.iter().map(|w| (w.text.as_str(), w.start, w.end)).collect();
        assert_eq!(w, [("Rock", 9.5, 9.9), ("&", 10.0, 10.4), ("rolling", 10.5, 11.8)]);
        assert_eq!(ly.lines[0].words[2].sylls.len(), 2);
    }

    #[test]
    fn the_second_person_is_the_other_voice() {
        let line = |at: &str, who: &str| format!(r#"<p begin="{at}" ttm:agent="{who}"><span begin="{at}">one</span> <span begin="{at}9">two</span></p>"#);
        let src = song(&[line("1:01.0", "v1"), line("1:05.0", "v2"), line("1:09.0", "v3")].concat());
        let ly = lrc::parse(&to_lrc(&src).unwrap(), None, 2.5).unwrap();
        assert_eq!(ly.lines.iter().map(|l| (l.start, l.other)).collect::<Vec<_>>(), [(61.0, false), (65.0, true), (69.0, false)]);
    }

    #[test]
    fn lines_without_words_keep_their_times() {
        let src = song(r#"<p begin="00:01:23.080" end="00:01:25.280">Look at
 the stars</p><p begin="00:01:27.000" end="00:01:30.000"><span>Look</span> how</p>"#);
        assert_eq!(to_lrc(&src).unwrap(), "[01:23.080]Look at the stars\n[01:25.280]\n[01:27.000]Look how\n[01:30.000]\n");
    }

    #[test]
    fn what_isnt_lyrics_is_no_use() {
        assert!(to_lrc(&song(r#"<p>no time</p><p begin="soon">at all</p><p begin="1.0"> </p>"#)).is_none());
        assert!(to_lrc("<html><body>Not found</body></html>").is_none() && to_lrc("{}").is_none() && to_lrc("").is_none());
        assert!(to_lrc(&format!("<!DOCTYPE tt [<!ENTITY a \"b\">]>{}", song(r#"<p begin="1"><span begin="1">&a;</span></p>"#))).is_none());
    }
}
