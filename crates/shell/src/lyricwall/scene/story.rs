//! What a song's words tell of the song: its chorus and how often that has come by, the words
//! that stand alone in their line, who sings what, and the words it keeps coming back to. From
//! that, and once for the whole song, the style of each line.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use crate::lyricwall::config::StyleCfg;
use crate::lyricwall::fx::{self, Effect};
use crate::lyricwall::lean::Way;
use crate::lyricwall::lyrics::{Line, Lyrics};
use crate::lyricwall::text::Fonts;

use super::presets::{self, Layout, Preset};
use super::sparks::{self, Lit};
use super::{Ctx, LINE_FADE, mix64, rand01};

/// A line's place in the song.
pub(crate) struct Part {
    pub style: Preset,
    /// In the chorus: how many times that came before, and how many times it comes in all.
    pub chorus: Option<(usize, usize)>,
    /// When it starts to leave.
    pub end: f64,
    /// It turns into the next line, rather than leave.
    pub on: bool,
    /// The words of it that act out what they say.
    pub acts: Vec<(usize, Effect)>,
    /// How it moves with the music.
    pub way: Way,
    /// How long it takes to leave.
    pub fade: f64,
    /// One of the pieces of a line: how much larger than the line it is.
    pub piece: Option<f32>,
}

/// A word of the song, when it's first sung.
pub(crate) struct Star {
    pub text: String,
    pub at: f64,
}

pub struct Story {
    pub(crate) seed: u64,
    /// The song's lines as they're shown, some of them in pieces, and what goes for each.
    pub(crate) lines: Arc<Lyrics>,
    pub(crate) parts: Vec<Part>,
    /// The words that come most, the first of them the most.
    pub(crate) most: Vec<String>,
    /// Its words, for the sky some songs leave them in. None for others.
    pub(crate) sky: Vec<Star>,
    /// What goes off behind the words, in order.
    pub(crate) lit: Vec<Lit>,
}

/// How long the screen is empty before a word that stands alone.
const HUSH: f64 = 0.6;
/// Lines of a style that runs on wait this long for the next one.
const WAIT: f64 = 5.0;
/// The most words in the sky.
const STARS: usize = 90;

/// Words that say little by themselves.
const SMALL: &str = " ve ile ama bir bu şu o ben sen biz siz onu bunu bana sana beni seni için gibi kadar daha çok da de ki mi mı mu mü ne ya her hiç en var yok değil diye işte benim senin bende sende ona şey the a an and or but of to in on at for with from by is are am was were be been i im you your youre my me we us our he she it its his her they them this that these those there so no not dont do does did just if as up out all can cant will ill ive got get what when how who la el que de y en un una mi tu te no es lo se los las por con para je tu il de le les des et ";

/// Whether the words are Turkish, where a capital I isn't that of i.
fn turkish(lines: &[Line]) -> bool {
    lines.iter().flat_map(|l| &l.words).any(|w| w.text.contains(['ı', 'ğ', 'ş', 'İ']))
}

/// `word` in lowercase, without what's around it.
fn lower(word: &str, turkish: bool) -> String {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    if turkish { word.replace('I', "ı").replace('İ', "i").to_lowercase() } else { word.to_lowercase() }
}

/// The letters and figures of `word` alone.
fn bare(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Lines in a row: the first and the last.
type Run = (usize, usize);

/// The chorus: the lines that come back together, and most. For each line how many times it came
/// before and how many times it comes in all.
fn chorus(lines: &[Line]) -> Vec<Option<(usize, usize)>> {
    let mut out = vec![None; lines.len()];
    let turkish = turkish(lines);
    let said: Vec<String> = lines.iter().map(|l| l.words.iter().map(|w| bare(&lower(&w.text, turkish))).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")).collect();
    let mut at: HashMap<&str, Vec<usize>> = HashMap::new();
    said.iter().enumerate().filter(|(_, s)| s.chars().count() >= 6).for_each(|(i, s)| at.entry(s).or_default().push(i));
    // Said again at once is only a line said twice.
    let again: Vec<bool> = (0..lines.len()).map(|i| at.get(said[i].as_str()).is_some_and(|all| all.iter().any(|j| j.abs_diff(i) > 3))).collect();
    let mut runs: Vec<Run> = Vec::new();
    for i in (0..lines.len()).filter(|i| again[*i]) {
        match runs.last_mut() {
            Some(r) if i - r.1 <= 2 && lines[i].start - lines[r.1].end < 6.0 => r.1 = i,
            _ => runs.push((i, i)),
        }
    }
    // The runs that are for the most part the same lines.
    let mut kinds: Vec<(HashSet<&str>, Vec<Run>)> = Vec::new();
    for r in runs {
        let own: HashSet<&str> = said[r.0..=r.1].iter().map(String::as_str).collect();
        let like = |k: &HashSet<&str>| own.intersection(k).count() * 2 >= own.len().min(k.len());
        match kinds.iter_mut().find(|k| like(&k.0)) {
            Some(k) => k.1.push(r),
            None => kinds.push((own, vec![r])),
        }
    }
    let lines_of = |k: &[Run]| k.iter().map(|r| r.1 - r.0 + 1).sum::<usize>();
    let best = kinds.iter().filter(|k| k.1.len() > 1 && lines_of(&k.1) >= 4).max_by_key(|k| k.1.len() * (lines_of(&k.1) / k.1.len()).min(8));
    // When it's nearly all of the song, nothing stands out.
    if let Some((_, all)) = best.filter(|k| lines_of(&k.1) * 10 <= lines.len() * 7) {
        for (n, r) in all.iter().enumerate() {
            out[r.0..=r.1].fill(Some((n, all.len())));
        }
    }
    out
}

impl Story {
    pub fn new(ly: &Lyrics, cfg: &StyleCfg, seed: u64) -> Self {
        let lines = &ly.lines;
        let chorus = chorus(lines);
        let single = |i: usize| lines.get(i).is_some_and(|l| l.words.len() == 1 && fx::normalize(&l.words[0].text).chars().count() > 1);
        let solo: Vec<bool> = (0..lines.len()).map(|i| i > 0 && single(i) && !single(i - 1) && !single(i + 1)).collect();
        // Where the voices take turns.
        let duet: Vec<bool> = (0..lines.len()).map(|i| (i.saturating_sub(2)..(i + 3).min(lines.len())).any(|j| lines[j].other != lines[i].other)).collect();
        let mut styles = styles(ly, cfg, seed, &chorus, &solo, &duet);
        if cfg.style.eq_ignore_ascii_case("auto") {
            styles.iter_mut().zip(lines).filter(|(_, l)| super::chat::tells(l)).for_each(|(s, _)| *s = presets::named("message"));
        }
        if let Some(script) = cfg.script.filter(|_| cfg.style.eq_ignore_ascii_case("auto")) {
            for (i, line) in lines.iter().enumerate() {
                if let Some(own) = script.style(line, i).map(presets::named).filter(|p| !line.whole || p.whole()) {
                    styles[i] = own;
                }
            }
        }
        let ways = ways(&styles, &chorus, seed);
        let tr = turkish(lines);
        let mut parts: Vec<Part> = Vec::new();
        for (i, style) in styles.iter().enumerate() {
            let (line, next) = (&lines[i], lines.get(i + 1));
            let on = style.runs() && next.is_some_and(|n| styles[i + 1].name == style.name && n.start - line.end < WAIT);
            let mut end = line.end;
            if let Some(next) = next {
                if on {
                    end = next.start;
                } else if styles[i + 1].layout == Layout::Solo {
                    end = end.min((next.start - HUSH).max(line.sung));
                }
            }
            // Nor can a word act when it's sung if that isn't known.
            let mut acts: Vec<(usize, Effect)> = line.words.iter().enumerate().filter(|(_, w)| !line.whole && (tr || !spanish(&w.text))).map(|(i, w)| (i, fx::analyze(&w.text).effect)).filter(|(_, e)| e.acts()).collect();
            // A script's cues go first.
            if let Some(script) = cfg.script {
                let own = script.acts(line);
                acts.retain(|(i, _)| !own.iter().any(|o| o.0 == *i));
                acts.extend(own);
            }
            parts.push(Part { style: *style, chorus: chorus[i], end, on, acts, way: ways[i], fade: LINE_FADE, piece: None });
        }
        let turkish = tr;
        let mut count: HashMap<String, usize> = HashMap::new();
        let mut firsts: Vec<(String, Star)> = Vec::new();
        for w in lines.iter().flat_map(|l| &l.words) {
            let text = lower(&w.text, turkish);
            let key = bare(&text);
            if key.chars().count() < 3 || SMALL.contains(&format!(" {key} ")) {
                continue;
            }
            let n = count.entry(key.clone()).or_default();
            *n += 1;
            if *n == 1 {
                firsts.push((key, Star { text, at: w.start }));
            }
        }
        // Those that come as often stay in the order they came in.
        let mut most: Vec<&(String, Star)> = firsts.iter().filter(|w| count[&w.0] > 1).collect();
        most.sort_by_key(|w| std::cmp::Reverse(count[&w.0]));
        let most = most.iter().take(11).map(|w| w.1.text.clone()).collect();
        let starry = styles.iter().any(|s| s.layout == Layout::Stars);
        let every = firsts.len().div_ceil(STARS).max(1);
        let sky = firsts.into_iter().filter(|_| starry).step_by(every).map(|w| w.1).collect();
        let auto = cfg.style.eq_ignore_ascii_case("auto");
        let (lines, parts) = if auto { in_pieces(lines, parts) } else { (lines.clone(), parts) };
        let lines = Arc::new(Lyrics { lines });
        let lit = if auto { sparks::lit(&lines, &parts, seed) } else { Vec::new() };
        Self { seed, lines, parts, most, sky, lit }
    }
}

/// Whether `word` says one thing in Turkish, and another in Spanish or English.
fn spanish(word: &str) -> bool {
    matches!(fx::normalize(word).as_str(), "para" | "kar")
}

/// The words of `line` in pieces to be shown one after the other: a single one if there's the
/// time for it, or a few when they come fast. Each stays for about `least` seconds, and has no
/// more than `most` words.
fn pieces(line: &Line, least: f64, most: usize) -> Vec<Range<usize>> {
    let words = &line.words;
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut from = 0;
    for i in 1..words.len() {
        let lasted = words[i].start - words[from].start;
        let long = words[from..=i].iter().map(|w| w.text.chars().count()).sum::<usize>() > 18;
        let pause = words[i - 1].text.ends_with([',', '.', '?', '!', ';', ':']);
        if lasted >= least || i - from >= most || (lasted >= least * 0.5 && (long || pause)) {
            out.push(from..i);
            from = i;
        }
    }
    // The last of it goes along with those before when it would be gone at once.
    match out.last_mut() {
        Some(last) if line.end - words[from].start < least * 0.7 && words.len() - last.start <= most + 1 => last.end = words.len(),
        _ => out.push(from..words.len()),
    }
    out
}

/// The song with the lines that would stand on the screen as a whole a few words at a time.
fn in_pieces(lines: &[Line], parts: Vec<Part>) -> (Vec<Line>, Vec<Part>) {
    let (mut out, mut its) = (Vec::new(), Vec::new());
    for (line, part) in lines.iter().zip(parts) {
        if line.whole || !part.style.stands() {
            out.push(line.clone());
            its.push(part);
            continue;
        }
        let all = match part.style.layout {
            Layout::Wide => pieces(line, 0.6, 2),
            _ => pieces(line, if part.style.runs() { 0.8 } else { 0.42 }, 4),
        };
        let big = match part.style.layout {
            Layout::Rows => 1.75,
            Layout::Morph => 1.5,
            Layout::Stars => 1.35,
            Layout::Duet => 1.3,
            _ => 1.0,
        };
        for (n, r) in all.iter().enumerate() {
            let next = all.get(n + 1).map(|r| line.words[r.start].start);
            out.push(Line {
                start: if n == 0 { line.start } else { line.words[r.start].start },
                end: next.unwrap_or(line.end),
                words: line.words[r.clone()].to_vec(),
                sung: next.map_or(line.sung, |n| line.words[r.end - 1].end.min(n)),
                ..*line
            });
            its.push(Part {
                end: next.unwrap_or(part.end),
                on: if next.is_some() { part.style.runs() } else { part.on },
                acts: part.acts.iter().filter(|a| r.contains(&a.0)).map(|a| (a.0 - r.start, a.1)).collect(),
                fade: if next.is_some() { 0.25 } else { part.fade },
                piece: Some(big),
                ..part
            });
        }
    }
    (out, its)
}

/// How each line moves with the music: a chorus always the same way, what's between them another
/// way every few lines, as far as it goes with their style.
fn ways(styles: &[Preset], chorus: &[Option<(usize, usize)>], seed: u64) -> Vec<Way> {
    /// Lines that go one way.
    const LINES: usize = 4;
    let mut out: Vec<Way> = Vec::new();
    let mut from = 0;
    for (i, style) in styles.iter().enumerate() {
        let fit: &[Way] = match style.layout {
            Layout::Vinyl => &[Way::Turn, Way::Nod],
            Layout::Stars => &[Way::Deep, Way::Orbit],
            Layout::Duet => &[Way::Slide, Way::Deep],
            Layout::Marquee | Layout::Ribbon => &[Way::Wave, Way::Nod],
            Layout::Camera | Layout::Tunnel | Layout::Torque | Layout::Orbit | Layout::Wide | Layout::Dive | Layout::Warp => &[Way::Orbit, Way::Deep, Way::Turn],
            Layout::Focus | Layout::Sticker | Layout::Solo => &[Way::Rock, Way::Orbit, Way::Nod, Way::Turn, Way::Slide],
            Layout::Arc | Layout::Spiral => &[Way::Orbit, Way::Rock, Way::Turn, Way::Slide],
            _ => &[Way::Turn, Way::Orbit, Way::Rock, Way::Nod, Way::Wave, Way::Bend, Way::Deep, Way::Slide],
        };
        if i > 0 && chorus[i].is_some() != chorus[i - 1].is_some() {
            from = i;
        }
        let same = i > from && (chorus[i].is_some() || (i - from) % LINES != 0);
        let way = match out.last() {
            Some(way) if same && fit.contains(way) => *way,
            last => {
                // Not one that would only be seen for being like the one before.
                let new: Vec<&Way> = fit.iter().filter(|w| chorus[i].is_some() || fit.len() == 1 || Some(*w) != last).collect();
                let salt = if chorus[i].is_some() { 0x77 } else { 0x7700 + i as u64 };
                *new[(mix64(seed ^ salt) % new.len() as u64) as usize]
            }
        };
        out.push(way);
    }
    out
}

/// The style of each line.
fn styles(ly: &Lyrics, cfg: &StyleCfg, seed: u64, chorus: &[Option<(usize, usize)>], solo: &[bool], duet: &[bool]) -> Vec<Preset> {
    let lines = &ly.lines;
    if !cfg.style.eq_ignore_ascii_case("auto") {
        return vec![presets::named(&cfg.style); lines.len()];
    }
    let pool = presets::pool(cfg);
    let (loud, calm): (Vec<&Preset>, Vec<&Preset>) = pool.iter().partition(|p| p.loud());
    // A song without a chorus has nothing to keep the loud ones for.
    let has = chorus.iter().any(Option::is_some);
    let verse = if has && !calm.is_empty() { &calm } else { &pool };
    let refrain: Vec<&Line> = lines.iter().zip(chorus).filter(|(_, c)| c.is_some()).map(|(l, _)| l).collect();
    let fits = |p: &&&Preset| refrain.iter().filter(|l| p.suits(l)).count() * 10 >= refrain.len() * 8;
    let mut kept: Vec<&&Preset> = loud.iter().filter(fits).collect();
    // Where it's known when each word is sung, it's one that's on the move.
    if refrain.iter().any(|l| !l.whole) && kept.iter().any(|p| p.travels()) {
        kept.retain(|p| p.travels());
    }
    let own = if kept.is_empty() { None } else { Some(*kept[(mix64(seed ^ 0xC0) % kept.len() as u64) as usize]) };
    let mut out: Vec<Preset> = (0..lines.len())
        .map(|i| match (chorus[i], own) {
            _ if solo[i] => presets::named("solo"),
            _ if duet[i] => presets::named("duet"),
            (Some(_), Some(p)) if p.suits(&lines[i]) => *p,
            (Some(_), _) => presets::pick(if loud.is_empty() { &pool } else { &loud }, &lines[i], i, seed),
            _ => presets::pick(verse, &lines[i], i, seed),
        })
        .collect();
    // Styles in which the lines turn into each other take a few of them in a row.
    let runs: Vec<&Preset> = presets::runs(cfg).collect();
    if runs.is_empty() {
        return out;
    }
    // On a record all of a line is there to read before long: only for those shown whole anyway.
    let free = |i: usize, p: &Preset| chorus[i].is_none() && !solo[i] && !duet[i] && p.suits(&lines[i]) && (lines[i].whole || p.layout != Layout::Vinyl);
    let its = |b: usize, p: &Preset| -> Vec<usize> {
        let its: Vec<usize> = (b * 5..((b + 1) * 5).min(lines.len())).filter(|i| free(*i, p)).collect();
        if its.windows(2).any(|w| w[1] == w[0] + 1) { its } else { Vec::new() }
    };
    let mut turn = (mix64(seed ^ 0x52) % runs.len() as u64) as usize;
    // One such stretch at least, where there's room for it, in songs whose lines are shown whole.
    let blocks: Vec<usize> = (0..lines.len().div_ceil(5)).filter(|b| runs.iter().any(|p| !its(*b, p).is_empty())).collect();
    let sure = blocks.get((mix64(seed ^ 0x51) % blocks.len().max(1) as u64) as usize).copied().filter(|b| lines[b * 5].whole);
    for b in blocks {
        if Some(b) != sure && rand01(seed, b as u64 + 9000) > if lines[b * 5].whole { 0.34 } else { 0.16 } {
            continue;
        }
        let Some((own, p)) = (0..runs.len()).map(|k| runs[(turn + k) % runs.len()]).map(|p| (its(b, p), p)).find(|(own, _)| !own.is_empty()) else { continue };
        own.iter().for_each(|i| out[*i] = *p);
        turn += 1;
    }
    out
}

/// How much larger than usual a line's words are: a chorus grows each time it comes, and the last
/// time it's as large as the screen lets it.
pub(crate) fn grown(ctx: &Ctx, fonts: &mut Fonts, line: &Line, part: &Part) -> f32 {
    // Word by word, a column is larger, next to styles with a single large one.
    let big = part.piece.unwrap_or(if part.style.flows() && !line.whole { 1.35 } else { 1.0 });
    let (n, of) = part.chorus.filter(|_| ctx.moves).unwrap_or((0, 1));
    // In a corner, the words are large for their space already.
    let most = (ctx.h * 0.21 / ctx.base).clamp(1.0, 1.7);
    // A column has to have room for what's above and below the word being sung.
    let col = part.style.col;
    let room = if part.style.flows() { (ctx.h * 0.9 / (ctx.base * col.size * part.style.size * (3.15 + col.drop))).clamp(1.0, 2.5) } else { 2.5 };
    let mut k = (big * (1.0 + (most.min(room) - 1.0) * n as f32 / of.saturating_sub(1).max(1) as f32)).min(room);
    if k <= 1.0 {
        return 1.0;
    }
    if matches!(part.style.layout, Layout::Rows | Layout::Poster) || (line.whole && part.style.layout == Layout::Focus) {
        let em = line.words.iter().map(|w| fonts.letters(&w.text, part.style.weight).advance + 0.32).sum::<f32>();
        let high = |k: f32| {
            let size = ctx.base * 1.1 * part.style.size * k;
            (em * size / (ctx.w * 0.78) * 1.2).ceil().max(1.0) * size * 1.28
        };
        while k > 1.0 && high(k) > ctx.h * 0.88 {
            k = (k - 0.05).max(1.0);
        }
    }
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(lines: &[&str]) -> Lyrics {
        let src: Vec<String> = lines.iter().enumerate().map(|(i, l)| format!("[00:{:02}]{l}", 3 * i % 60).replace("[00", &format!("[{:02}", 3 * i / 60))).collect();
        crate::lyricwall::lrc::parse(&src.join("\n"), None, 2.5).unwrap()
    }

    const SONG: [&str; 20] = [
        "gece çöker sokaklara yine", "adını sayıklar rüyalar", "bir rüzgar geçer içimden", "kimse duymaz sesimi",
        "Kal benimle bu gece!", "yıldızlar düşer ellerime", "kal benimle",
        "şehir uyur ben uyumam", "saatler akar ağır ağır", "yalnızca resmin kalır",
        "kal benimle bu gece", "yıldızlar düşer ellerime", "Kal benimle",
        "sokak lambaları söner", "Yeter", "sabah olur bir gün elbet",
        "kal benimle bu gece", "yıldızlar düşer ellerime", "kal benimle", "elveda sevgilim elveda",
    ];

    fn story(ly: &Lyrics, seed: u64) -> Story {
        Story::new(ly, &StyleCfg::default(), seed)
    }

    #[test]
    fn a_chorus_is_what_comes_back() {
        let ly = song(&SONG);
        let found = chorus(&ly.lines);
        assert_eq!(found.iter().enumerate().filter_map(|(i, c)| c.map(|c| (i, c))).collect::<Vec<_>>(), [(4, (0, 3)), (5, (0, 3)), (6, (0, 3)), (10, (1, 3)), (11, (1, 3)), (12, (1, 3)), (16, (2, 3)), (17, (2, 3)), (18, (2, 3))]);
        // A line said twice in a row isn't one, nor is what all of the song is.
        assert!(chorus(&song(&["bir iki üç", "bir iki üç", "dört beş altı", "yedi sekiz dokuz"]).lines).iter().all(Option::is_none));
        assert!(chorus(&song(&["around the world"; 30]).lines).iter().all(Option::is_none));
    }

    #[test]
    fn the_chorus_has_a_style_of_its_own() {
        let ly = song(&SONG);
        for seed in 0..60 {
            let s = story(&ly, seed);
            let style = s.parts[4].style;
            assert!(style.loud());
            for (i, p) in s.parts.iter().enumerate() {
                match p.chorus {
                    Some(_) if style.suits(&ly.lines[i]) => assert_eq!(p.style.name, style.name),
                    None => assert!(!p.style.loud(), "{} in a verse", p.style.name),
                    _ => {}
                }
            }
            assert!(s.parts.iter().any(|p| p.style.runs()), "one stretch of lines that turn into each other");
        }
    }

    #[test]
    fn the_screen_is_empty_before_a_word_that_stands_alone() {
        let ly = song(&SONG);
        let s = story(&ly, 7);
        assert_eq!(s.parts[14].style.name, "solo");
        assert!(s.parts[13].end <= ly.lines[14].start - 0.2 && s.parts[13].end >= ly.lines[13].words.last().unwrap().end - 1e-9);
    }

    #[test]
    fn lines_without_times_for_their_words_are_shown_whole() {
        let ly = song(&SONG);
        let mut seen = HashSet::new();
        for seed in 0..60 {
            let s = story(&ly, seed);
            for (p, l) in s.parts.iter().zip(&ly.lines).filter(|(_, l)| l.whole) {
                assert!(p.style.whole() && p.acts.is_empty(), "{} for {:?}", p.style.name, l.words[0].text);
                seen.insert(p.style.name);
            }
            // Nor in a song some styles were picked for that all go word by word.
            let own = StyleCfg { mix: vec!["rock".into(), "stack".into()], ..StyleCfg::default() };
            assert!(Story::new(&ly, &own, seed).parts.iter().zip(&ly.lines).all(|(p, l)| !l.whole || p.style.whole()));
        }
        assert!(seen.len() > 15, "{seen:?}");
    }

    #[test]
    fn lines_with_times_for_their_words_never_stand_there_whole() {
        // Slow and fast lines, one with a word that acts.
        let src: String = (0..40)
            .map(|i| {
                let (n, each) = if i % 2 == 0 { (6, 0.5) } else { (12, 0.14) };
                let at = |s: f64| format!("{:02}:{:05.2}", (s / 60.0) as u32, s % 60.0);
                let words: String = (0..n).map(|k| format!("<{}>{} ", at(4.0 * i as f64 + each * k as f64), if k == 4 { "falling".into() } else { format!("w{i}x{k}") })).collect();
                format!("[{}]{words}\n", at(4.0 * i as f64))
            })
            .collect();
        let ly = crate::lyricwall::lrc::parse(&src, None, 2.5).unwrap();
        let (mut cut, mut moving, mut names) = (0, 0, HashSet::new());
        for seed in 0..40 {
            let s = story(&ly, seed);
            assert_eq!(s.lines.lines.len(), s.parts.len());
            let all = |l: &[Line]| l.iter().flat_map(|l| &l.words).cloned().collect::<Vec<_>>();
            assert!(all(&s.lines.lines) == all(&ly.lines), "each word once, in order");
            for (l, p) in s.lines.lines.iter().zip(&s.parts) {
                assert!((!p.style.stands() || l.words.len() <= 5) && p.style.layout != Layout::Vinyl);
                assert!(l.end > l.start && p.end > l.start && p.acts.iter().all(|a| l.words[a.0].text == "falling"));
                cut += p.piece.is_some() as u32;
                names.insert(p.style.name);
            }
            assert_eq!(s.parts.iter().map(|p| p.acts.len()).sum::<usize>(), 40);
            assert!(s.lines.lines.windows(2).all(|w| w[0].start < w[1].start));
            assert!(s.lit.windows(2).all(|w| w[1].at - w[0].at >= 1.5) && !s.lit.is_empty());
            moving += s.parts.iter().filter(|p| p.style.travels()).count();
        }
        assert!(cut > 100 && moving * 10 > 40 * 40 * 6, "{cut} {moving}");
        assert!(["marquee", "camera", "ribbon", "drum", "lens", "trio"].iter().all(|n| names.contains(n)), "{names:?}");
    }

    #[test]
    fn two_voices_get_their_sides() {
        let ly = crate::lyricwall::lrc::parse("[00:01]v1:one two\n[00:04]v2:three four\n[00:07]v1:five six\n[00:10]a b\n[00:13]c d\n[00:16]e f\n[00:19]g h", None, 2.5).unwrap();
        let s = story(&ly, 3);
        assert!(s.parts[..3].iter().all(|p| p.style.name == "duet"));
        assert_ne!(s.parts[6].style.name, "duet", "one voice alone for a while");
    }

    #[test]
    fn a_song_keeps_coming_back_to_its_words() {
        let s = story(&song(&SONG), 1);
        assert_eq!(&s.most[..2], ["kal", "benimle"]);
        assert!(!s.most.iter().any(|w| w == "bir" || w == "bu"));
        // As it's written, in lowercase by the rules of its language.
        let s = story(&song(&["It's You'll, I", "IT'S you'll", "In here", "\"you'll\" here"]), 1);
        assert_eq!(s.most, ["you'll", "here"]);
        assert_eq!((lower("Işık!", true), lower("It", false)), ("ışık".into(), "it".into()));
    }

    #[test]
    fn the_chorus_has_its_own_way_to_move_and_the_verses_change_theirs() {
        let ly = song(&SONG);
        let mut seen = HashSet::new();
        for seed in 0..40 {
            let s = story(&ly, seed);
            let own: HashSet<Way> = [4, 5, 10, 11, 16, 17].iter().filter(|i| s.parts[**i].style.name == s.parts[4].style.name).map(|i| s.parts[*i].way).collect();
            assert_eq!(own.len(), 1);
            seen.extend(s.parts.iter().map(|p| p.way));
            assert!(s.parts.iter().filter(|p| p.style.layout == Layout::Vinyl).all(|p| matches!(p.way, Way::Turn | Way::Nod)), "a record stays round");
        }
        assert_eq!(seen.len(), 8);
    }

    #[test]
    fn a_style_that_was_asked_for_is_that_of_every_line() {
        let ly = song(&SONG);
        let s = Story::new(&ly, &StyleCfg { style: "highlight".into(), ..StyleCfg::default() }, 1);
        assert!(s.parts.iter().all(|p| p.style.name == "highlight") && s.sky.is_empty());
    }
}
