//! Songs with a script: what some of their words do (`scene/stunts`), told by the word and by
//! another one of its line, and the styles of some lines. It goes before what the words would do
//! by themselves (`fx`) and the styles picked for the song (`profiles`).

use super::fx::Effect;
use super::lyrics::Line;
use super::player::TrackInfo;
use super::scene::Stunt;

/// The words that do something: any of these, in a line that also has `near`, if that's not "".
struct Cue {
    near: &'static str,
    words: &'static [&'static str],
    does: Effect,
}

pub struct Script {
    artist: &'static str,
    title: &'static str,
    cues: &'static [Cue],
    /// The styles of the lines that have all of these words.
    lines: &'static [(&'static [&'static str], &'static str)],
    /// The styles for lines faster than [`QUICK`]: those where the words stay to be read.
    quick: &'static [&'static str],
}

/// Words a second.
const QUICK: f64 = 5.6;

const fn all(does: Stunt, words: &'static [&'static str]) -> Cue {
    Cue { near: "", words, does: Effect::Stunt(does) }
}
const fn with(near: &'static str, does: Stunt, words: &'static [&'static str]) -> Cue {
    Cue { near, words, does: Effect::Stunt(does) }
}
const fn plain(near: &'static str, does: Effect, words: &'static [&'static str]) -> Cue {
    Cue { near, words, does }
}

use Stunt as S;

static SCRIPTS: &[Script] = &[Script {
    artist: "eminem",
    title: "rapgod",
    cues: &[
        // The hook.
        with("god", S::Divine, &["rap", "god"]),
        all(S::King, &["king"]),
        with("god", S::Blaze, &["trash"]),
        all(S::Nod, &["nod"]),
        all(S::Slap, &["slap", "box"]),
        // Machines.
        all(S::Robot, &["robot", "rapbot", "computer", "laptop"]),
        all(S::Race, &["racing", "track", "vehicle", "trailer"]),
        all(S::Flag, &["nascar", "dale", "earnhardt"]),
        all(S::Doors, &["elevator"]),
        all(S::Bass, &["radio", "station", "bumping", "cable", "channel"]),
        // Tricks with the tongue.
        all(S::Hop, &["flippity", "dippityhippity", "dippity", "hippity", "hiphop", "bananas", "exuberance", "syllables", "skillaholic"]),
        all(S::Chatter, &["yapyap", "yap", "yacketyyak", "yackety", "yak", "talking", "tongues", "tongueincheek"]),
        all(S::Somersault, &["acrobat", "stunts", "lyrical"]),
        all(S::Scribble, &["signed", "scribble", "doodle", "scratch", "pen", "unsigned", "write", "blueprints"]),
        // Things that go off.
        with("not", S::Blast, &["blow"]),
        with("grow", S::Grow, &["grow"]),
        with("grow", S::Blast, &["blow"]),
        all(S::Blast, &["fbombs", "bombs", "devastating", "pop"]),
        all(S::Reload, &["reloading"]),
        all(S::Laser, &["raygun"]),
        plain("table", Effect::Crack, &["break", "table"]),
        plain("", Effect::Crack, &["half", "ripping", "crunch"]),
        plain("trouble", Effect::Shake, &["trouble"]),
        plain("", Effect::Shake, &["wrath", "rage", "disastrously", "happen"]),
        // The one who made it, and those before him.
        all(S::Frame, &["masterpiece", "masterfully", "constructing"]),
        all(S::Fame, &["fame", "accolades", "rakim", "lakim", "shabazz", "2pac", "nwa", "cube", "ren", "yella", "eazy", "pharoahe", "monch"]),
        with("ren", S::Fame, &["doc"]),
        with("heavy", S::Fame, &["heavy", "d", "boyz"]),
        all(S::Bars, &["rundmc"]),
        all(S::Grow, &["chunky", "million", "capable", "big"]),
        all(S::Melt, &["funky", "noodle", "morphing", "flunky"]),
        all(S::Buried, &["underground"]),
        // Heaven and hell.
        all(S::Demon, &["satan", "devils"]),
        all(S::Angel, &["angels", "church"]),
        all(S::Blaze, &["flames", "hell"]),
        all(S::Divine, &["immortality", "immortal", "omnipotent", "odin", "superhuman"]),
        // Space, and other worlds.
        all(S::Meteor, &["asteroid"]),
        with("moon", S::Launch, &["shoot", "moon"]),
        all(S::Kneel, &["kneel", "homage"]),
        all(S::Crystal, &["krypton", "zod"]),
        plain("", Effect::Rainbow, &["asgard"]),
        all(S::Bolt, &["thor", "shock"]),
        all(S::Portal, &["portal", "warp", "future"]),
        all(S::Braid, &["rapunzel"]),
        all(S::Zombie, &["zombie", "dead", "walking"]),
        with("zombie", S::Levitate, &["floating"]),
        all(S::Levitate, &["levitating", "elevating", "leagues"]),
        // The fast part.
        all(S::Sonic, &["supersonic", "speed"]),
        with("dooma", S::Hop, &["summalumma", "summa", "lumma", "doomalumma", "dooma"]),
        with("doomalumma", S::Hop, &["summalumma", "summa", "lumma", "doomalumma", "dooma"]),
        all(S::Rubber, &["rubber"]),
        all(S::Ricochet, &["ricocheting"]),
        all(S::Glue, &["glue"]),
        plain("fell", Effect::Spill, &["fell", "off"]),
        // It says never.
        plain("never", Effect::None, &["fading"]),
        plain("", Effect::Gold, &["profit", "knot", "living"]),
        // And the rest.
        all(S::Curtain, &["curtains"]),
        all(S::Censor, &["censor", "secret"]),
        all(S::Piano, &["piano"]),
        all(S::Drunk, &["drunk"]),
        plain("satan", Effect::Turn, &["wheel"]),
        all(S::Sleep, &["sleep"]),
        all(S::Tug, &["tugging", "struggling"]),
        plain("", Effect::Whisper, &["patient"]),
        plain("lemons", Effect::Drip, &["lemons", "lemonade"]),
        plain("lemonade", Effect::Drip, &["lemons", "lemonade"]),
    ],
    lines: &[
        (&["rap", "god"], "poster"),
        (&["nod"], "drum"),
        (&["slap", "box"], "wide"),
        (&["robot"], "decode"),
        (&["computer"], "decode"),
        (&["laptop"], "typewriter"),
        (&["flippity"], "drum"),
        (&["acrobat"], "orbit"),
        (&["masterpiece"], "torque"),
        (&["asteroid"], "camera"),
        (&["rakim"], "poster"),
        (&["eazy"], "poster"),
        (&["nascar"], "marquee"),
        (&["krypton"], "torque"),
        (&["thor"], "poster"),
        (&["zombie"], "trio"),
        (&["dead"], "trio"),
        (&["portal"], "tunnel"),
        (&["warp"], "tunnel"),
        (&["raygun"], "ribbon"),
        (&["piano"], "ribbon"),
        (&["supersonic"], "skew"),
        (&["doomalumma"], "drum"),
        (&["dooma"], "drum"),
        (&["elevator"], "lens"),
        (&["curtains"], "wide"),
        (&["angels"], "poster"),
        (&["drunk"], "ribbon"),
        (&["king", "god"], "wide"),
        (&["king"], "wide"),
    ],
    quick: &["marquee", "typewriter", "ribbon", "flush", "marquee", "letters", "skew"],
}];

/// `word` in lowercase, its letters and figures alone: "Rap-bot," is "rapbot".
fn bare(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The script for `track`, if it has one. Videos have the artist in the title.
pub fn script_for(track: &TrackInfo) -> Option<&'static Script> {
    let (title, artist) = (bare(&track.title), bare(&track.artist));
    SCRIPTS.iter().find(|s| title.strip_prefix(s.artist).unwrap_or(&title).starts_with(s.title) && (artist.contains(s.artist) || title.contains(s.artist)))
}

impl Script {
    /// What the words of `line` do: which one, and what.
    pub fn acts(&self, line: &Line) -> Vec<(usize, Effect)> {
        let words: Vec<String> = line.words.iter().map(|w| bare(&w.text)).collect();
        let here = |c: &Cue| c.near.is_empty() || words.iter().any(|w| w == c.near);
        let cues: Vec<&Cue> = self.cues.iter().filter(|c| here(c)).collect();
        words.iter().enumerate().filter_map(|(i, w)| cues.iter().find(|c| c.words.contains(&w.as_str())).map(|c| (i, c.does))).collect()
    }

    /// The style of `line`, the song's `idx`th, when it's to have a certain one.
    pub fn style(&self, line: &Line, idx: usize) -> Option<&'static str> {
        let words: Vec<String> = line.words.iter().map(|w| bare(&w.text)).collect();
        let own = self.lines.iter().find(|(all, _)| all.iter().all(|w| words.iter().any(|own| own == w))).map(|l| l.1);
        let quick = || line.words.len() as f64 / (line.sung - line.start).max(0.3) > QUICK && line.words.len() > 3;
        own.or_else(|| quick().then(|| self.quick[idx % self.quick.len()]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        super::super::lrc::parse(&format!("[00:01]{text}"), None, 2.5).unwrap().lines.remove(0)
    }

    #[test]
    fn a_song_is_known_by_its_name_however_it_is_written() {
        let of = |artist: &str, title: &str| script_for(&TrackInfo { artist: artist.into(), title: title.into(), album: String::new() }).is_some();
        assert!(of("Eminem", "Rap God") && of("EminemVEVO", "Eminem - Rap God (Explicit) [Official Video]") && of("Eminem", "Rap God (Explicit)"));
        assert!(!of("Someone", "Rap God") && !of("Eminem", "Without Me") && !of("Eminem", "Not a Rap God"));
    }

    #[test]
    fn a_word_does_what_its_line_makes_of_it() {
        let s = &SCRIPTS[0];
        let of = |text: &str| s.acts(&line(text));
        assert_eq!(of("a Rap God!"), [(1, Effect::Stunt(Stunt::Divine)), (2, Effect::Stunt(Stunt::Divine))]);
        assert!(of("they rap well").is_empty(), "only with the other word");
        assert_eq!(of("my Rap-bot,"), [(1, Effect::Stunt(Stunt::Robot))]);
        assert_eq!(of("never fading"), [(1, Effect::None)], "nor what it would do by itself");
        assert_eq!(s.style(&line("a rap god"), 0), Some("poster"));
    }

    #[test]
    fn scripts_use_real_styles_and_words_as_they_are_compared() {
        let names = crate::lyricwall::scene::preset_names();
        for s in SCRIPTS {
            assert!(s.lines.iter().map(|l| l.1).chain(s.quick.iter().copied()).all(|n| names.contains(&n)));
            let words = s.cues.iter().flat_map(|c| c.words.iter().chain([&c.near])).chain(s.lines.iter().flat_map(|l| l.0));
            words.for_each(|w| assert_eq!(bare(w), *w));
        }
    }
}
