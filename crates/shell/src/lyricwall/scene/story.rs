//! What a song's words tell of the song: its chorus and how often that has come by, the words
//! that stand alone in their line, who sings what, and the words it keeps coming back to. From
//! that, and once for the whole song, the style of each line.

use std::collections::{HashMap, HashSet};

use crate::lyricwall::config::StyleCfg;
use crate::lyricwall::fx::{self, Effect};
use crate::lyricwall::lean::Way;
use crate::lyricwall::lyrics::{Line, Lyrics};
use crate::lyricwall::text::Fonts;

use super::presets::{self, Layout, Preset};
use super::{Ctx, mix64, rand01};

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
}

/// A word of the song, when it's first sung.
pub(crate) struct Star {
    pub text: String,
    pub at: f64,
}

pub struct Story {
    pub(crate) seed: u64,
    pub(crate) parts: Vec<Part>,
    /// The words that come most, the first of them the most.
    pub(crate) most: Vec<String>,
    /// Its words, for the sky some songs leave them in. None for others.
    pub(crate) sky: Vec<Star>,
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
            let mut acts: Vec<(usize, Effect)> = line.words.iter().enumerate().filter(|_| !line.whole).map(|(i, w)| (i, fx::analyze(&w.text).effect)).filter(|(_, e)| e.acts()).collect();
            // A script's cues go first.
            if let Some(script) = cfg.script {
                let own = script.acts(line);
                acts.retain(|(i, _)| !own.iter().any(|o| o.0 == *i));
                acts.extend(own);
            }
            parts.push(Part { style: *style, chorus: chorus[i], end, on, acts, way: ways[i] });
        }
        let turkish = turkish(lines);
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
        Self { seed, parts, most, sky }
    }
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
            Layout::Marquee => &[Way::Wave, Way::Nod],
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
    let kept: Vec<&&Preset> = loud.iter().filter(fits).collect();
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
    let free = |i: usize, p: &Preset| chorus[i].is_none() && !solo[i] && !duet[i] && p.suits(&lines[i]);
    let its = |b: usize, p: &Preset| -> Vec<usize> {
        let its: Vec<usize> = (b * 5..((b + 1) * 5).min(lines.len())).filter(|i| free(*i, p)).collect();
        if its.windows(2).any(|w| w[1] == w[0] + 1) { its } else { Vec::new() }
    };
    let mut turn = (mix64(seed ^ 0x52) % runs.len() as u64) as usize;
    // One such stretch at least, where there's room for it.
    let blocks: Vec<usize> = (0..lines.len().div_ceil(5)).filter(|b| runs.iter().any(|p| !its(*b, p).is_empty())).collect();
    let sure = blocks.get((mix64(seed ^ 0x51) % blocks.len().max(1) as u64) as usize).copied();
    for b in blocks {
        if Some(b) != sure && rand01(seed, b as u64 + 9000) > 0.34 {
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
    let Some((n, of)) = part.chorus.filter(|_| ctx.moves) else { return 1.0 };
    // In a corner, the words are large for their space already.
    let most = (ctx.h * 0.21 / ctx.base).clamp(1.0, 1.7);
    // A column has to have room for what's above and below the word being sung.
    let col = part.style.col;
    let most = if part.style.flows() { most.min(ctx.h * 0.9 / (ctx.base * col.size * part.style.size * (3.15 + col.drop))).max(1.0) } else { most };
    let mut k = 1.0 + (most - 1.0) * n as f32 / (of - 1).max(1) as f32;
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
