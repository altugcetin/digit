//! Animation profiles for popular songs and albums: when one of them plays,
//! `auto` mixes the styles that suit it (and its signature animations)
//! instead of the general pool. Only the lyrics change; the desktop keeps
//! its own wallpaper.

use crate::lyricwall::player::TrackInfo;

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// What matched, for logs ("song: Kanye West – Flashing Lights").
    pub name: String,
    pub styles: Vec<String>,
}

struct Entry {
    artist: &'static str,
    /// Album (empty = any).
    album: &'static str,
    /// Song title (empty = the whole album).
    title: &'static str,
    styles: &'static [&'static str],
}

macro_rules! song {
    ($artist:expr, $title:expr, [$($s:expr),*]) => {
        Entry { artist: $artist, album: "", title: $title, styles: &[$($s),*] }
    };
}
macro_rules! album {
    ($artist:expr, $album:expr, [$($s:expr),*]) => {
        Entry { artist: $artist, album: $album, title: "", styles: &[$($s),*] }
    };
}

/// Songs first: they are more specific than their albums.
const SONGS: &[Entry] = &[
    // Kanye West
    song!("kanye west", "flashing lights", ["flash", "neon", "echo", "glitch", "punch"]),
    song!("kanye west", "stronger", ["punch", "glitch", "flash", "stamp", "zoom"]),
    song!("kanye west", "good life", ["rings", "bounce", "jelly", "bubbles"]),
    song!("kanye west", "homecoming", ["rings", "cards", "bounce", "sticker"]),
    song!("kanye west", "can't tell me nothing", ["rock", "sway", "stack", "cinema"]),
    song!("kanye west", "power", ["punch", "cinema", "stamp", "explode"]),
    song!("kanye west", "runaway", ["calm", "thin", "cinema", "mirror"]),
    song!("kanye west", "heartless", ["heartbeat", "thin", "neon", "rock"]),
    song!("kanye west", "gold digger", ["typewriter", "stamp", "highlight", "punch"]),
    song!("kanye west", "black skinhead", ["glitch", "punch", "stamp", "explode"]),
    // Eminem
    song!("eminem", "rap god", ["typewriter", "decode", "punch", "glitch", "flush"]),
    song!("eminem", "lose yourself", ["punch", "stamp", "cinema", "explode"]),
    song!("eminem", "without me", ["bounce", "jelly", "glitch", "zoom"]),
    song!("eminem", "the real slim shady", ["bounce", "stamp", "glitch", "jelly"]),
    song!("eminem", "mockingbird", ["calm", "thin", "letters", "mirror"]),
    // The Weeknd
    song!("the weeknd", "blinding lights", ["neon", "flash", "echo", "glitch"]),
    song!("the weeknd", "starboy", ["neon", "glitch", "punch", "outline"]),
    song!("the weeknd", "save your tears", ["calm", "neon", "mirror", "thin"]),
    song!("the weeknd", "the hills", ["cinema", "glitch", "echo", "thin"]),
    // Drake
    song!("drake", "hotline bling", ["neon", "bubbles", "wave", "calm"]),
    song!("drake", "god's plan", ["cinema", "calm", "rock", "stack"]),
    song!("drake", "one dance", ["wave", "jelly", "bounce", "calm"]),
    song!("drake", "passionfruit", ["calm", "wave", "thin", "mirror"]),
    // Travis Scott
    song!("travis scott", "sicko mode", ["glitch", "punch", "decode", "spiral", "explode"]),
    song!("travis scott", "goosebumps", ["thin", "glitch", "echo", "neon"]),
    song!("travis scott", "highest in the room", ["spiral", "neon", "echo", "cinema"]),
    // Kendrick Lamar
    song!("kendrick lamar", "humble", ["stamp", "punch", "poster", "explode"]),
    song!("kendrick lamar", "alright", ["bounce", "poster", "stack", "highlight"]),
    song!("kendrick lamar", "money trees", ["calm", "rock", "typewriter", "stack"]),
    // Others
    song!("frank ocean", "nights", ["calm", "thin", "neon", "mirror"]),
    song!("frank ocean", "pink + white", ["wave", "calm", "letters", "heartbeat"]),
    song!("tyler, the creator", "earfquake", ["jelly", "bounce", "heartbeat", "wave"]),
    song!("tyler, the creator", "see you again", ["wave", "bubbles", "jelly", "rings"]),
    song!("daft punk", "get lucky", ["neon", "wave", "bounce", "rings"]),
    song!("daft punk", "one more time", ["neon", "flash", "spin-letters", "rings"]),
    song!("michael jackson", "billie jean", ["neon", "flash", "punch", "stamp"]),
    song!("michael jackson", "thriller", ["glitch", "neon", "cinema", "echo"]),
    song!("queen", "bohemian rhapsody", ["cinema", "curtain", "thin", "mirror", "punch"]),
    song!("billie eilish", "bad guy", ["glitch", "punch", "outline", "bounce"]),
    song!("dua lipa", "levitating", ["neon", "bounce", "spiral", "rings"]),
    song!("harry styles", "as it was", ["calm", "wave", "rings", "bounce"]),
    song!("arctic monkeys", "do i wanna know", ["neon", "thin", "cinema", "echo"]),
    song!("imagine dragons", "believer", ["punch", "stamp", "explode", "glitch"]),
    song!("post malone", "circles", ["spiral", "calm", "wave", "rings"]),
    // Turkish
    song!("tarkan", "şımarık", ["bounce", "jelly", "heartbeat", "rings"]),
    song!("duman", "bu akşam", ["cinema", "thin", "rock", "calm"]),
    song!("mor ve ötesi", "bir derdim var", ["punch", "stack", "cinema", "stamp"]),
    song!("ezhel", "geceler", ["neon", "calm", "thin", "rock"]),
    song!("gripin", "böyle kahpedir dünya", ["cinema", "thin", "calm", "letters"]),
    song!("manifest", "toz pembe", ["bubbles", "jelly", "heartbeat", "wave"]),
];

const ALBUMS: &[Entry] = &[
    album!("kanye west", "graduation", ["rings", "bounce", "jelly", "cards", "stamp", "zoom", "bubbles", "sticker", "elastic"]),
    album!("kanye west", "my beautiful dark twisted fantasy", ["cinema", "thin", "glitch", "outline", "curtain", "mirror"]),
    album!("kanye west", "yeezus", ["glitch", "stamp", "outline", "punch", "decode"]),
    album!("kanye west", "the life of pablo", ["poster", "flush", "typewriter", "skew", "highlight"]),
    album!("kanye west", "the college dropout", ["cards", "sticker", "underline", "typewriter", "stack"]),
    album!("kanye west", "late registration", ["cinema", "cards", "flip", "stack", "underline"]),
    album!("kanye west", "808s", ["heartbeat", "thin", "calm", "cinema", "neon", "mirror"]),
    album!("kanye west", "donda", ["cinema", "calm", "thin", "outline"]),
    album!("the weeknd", "after hours", ["neon", "glitch", "cinema", "thin", "echo", "flash"]),
    album!("the weeknd", "starboy", ["neon", "glitch", "punch", "outline", "spiral"]),
    album!("the weeknd", "dawn fm", ["neon", "cinema", "decode", "wave"]),
    album!("travis scott", "astroworld", ["glitch", "spiral", "ripple", "neon", "wave", "arc"]),
    album!("travis scott", "utopia", ["cinema", "glitch", "decode", "thin", "echo"]),
    album!("drake", "views", ["cinema", "calm", "thin", "rock", "mirror"]),
    album!("drake", "nothing was the same", ["cinema", "calm", "thin", "curtain"]),
    album!("drake", "take care", ["calm", "thin", "cinema", "mirror", "heartbeat"]),
    album!("frank ocean", "blonde", ["calm", "thin", "rock", "letters", "mirror"]),
    album!("frank ocean", "channel orange", ["calm", "wave", "thin", "cinema"]),
    album!("kendrick lamar", "damn", ["stamp", "punch", "poster", "flush", "highlight"]),
    album!("kendrick lamar", "good kid", ["cinema", "typewriter", "stack", "flush"]),
    album!("kendrick lamar", "to pimp a butterfly", ["poster", "stamp", "typewriter", "highlight"]),
    album!("tyler, the creator", "igor", ["bounce", "jelly", "cards", "poster", "wave", "heartbeat"]),
    album!("tyler, the creator", "flower boy", ["wave", "calm", "jelly", "letters"]),
    album!("eminem", "the marshall mathers lp", ["punch", "stamp", "glitch", "typewriter"]),
    album!("eminem", "the eminem show", ["punch", "curtain", "cinema", "stamp"]),
    album!("eminem", "recovery", ["punch", "flush", "stack", "highlight"]),
    album!("j. cole", "2014 forest hills drive", ["calm", "thin", "typewriter", "stack"]),
    album!("lil wayne", "tha carter iii", ["punch", "glitch", "stamp", "stack"]),
    album!("pink floyd", "the dark side of the moon", ["cinema", "thin", "calm", "decode"]),
    album!("michael jackson", "thriller", ["neon", "glitch", "punch", "cinema", "flash"]),
    album!("daft punk", "random access memories", ["neon", "decode", "cinema", "spiral", "rings"]),
    album!("billie eilish", "when we all fall asleep", ["thin", "glitch", "calm", "echo"]),
    album!("arctic monkeys", "am", ["neon", "outline", "cinema", "typewriter"]),
    album!("tame impala", "currents", ["wave", "ripple", "spiral", "calm", "rings"]),
];

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// "Song (feat. X) - Remastered" → "song"
fn base_title(t: &str) -> String {
    let lower = t.to_lowercase();
    let mut end = lower.len();
    for pat in [" (", " [", " - ", " feat", " ft."] {
        if let Some(i) = lower.find(pat) {
            end = end.min(i);
        }
    }
    // Cut where it was found: some letters (İ) take more bytes in lowercase.
    norm(&lower[..end])
}

fn matches(track_artist: &str, track_album: &str, track_title: &str, artist: &str, album: &str, title: &str) -> bool {
    let a = norm(artist);
    if !a.is_empty() && !track_artist.contains(&a) {
        return false;
    }
    if !title.is_empty() {
        let t = norm(title);
        return !t.is_empty() && track_title == t;
    }
    let al = norm(album);
    !al.is_empty() && track_album.contains(&al)
}

/// The profile for the playing track, if it is one of the known songs/albums.
pub fn profile_for(track: &TrackInfo) -> Option<Profile> {
    let (artist, album) = (norm(&track.artist), norm(&track.album));
    let title = base_title(&track.title);
    let hit = |e_artist: &str, e_album: &str, e_title: &str| matches(&artist, &album, &title, e_artist, e_album, e_title);

    SONGS
        .iter()
        .find(|e| hit(e.artist, e.album, e.title))
        .map(|e| (format!("song: {} – {}", track.artist, track.title), e))
        .or_else(|| ALBUMS.iter().find(|e| hit(e.artist, e.album, e.title)).map(|e| (format!("album: {} – {}", track.artist, track.album), e)))
        .map(|(name, e)| Profile { name, styles: e.styles.iter().map(|s| s.to_string()).collect() })
}

/// Every style name used by the built-in profiles (for validation in tests).
#[cfg(test)]
fn all_style_names() -> Vec<&'static str> {
    SONGS.iter().chain(ALBUMS).flat_map(|e| e.styles.iter().copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(artist: &str, album: &str, title: &str) -> TrackInfo {
        TrackInfo { artist: artist.into(), album: album.into(), title: title.into() }
    }

    #[test]
    fn songs_beat_albums() {
        let p = profile_for(&t("Kanye West, Dwele", "Graduation", "Flashing Lights")).unwrap();
        assert_eq!(p.styles[0], "flash");
        let p = profile_for(&t("Kanye West", "Graduation (Deluxe)", "Champion")).unwrap();
        assert_eq!(p.styles[0], "rings");
        assert!(profile_for(&t("Someone", "Unknown", "Song")).is_none());
        let p = profile_for(&t("Eminem", "The Marshall Mathers LP2", "Rap God (Explicit)")).unwrap();
        assert_eq!(p.styles[0], "typewriter");
        // Letters that grow in lowercase, before and in what is cut off.
        assert!(profile_for(&t("Biri", "", "İİİİ (İş)")).is_none());
    }

    #[test]
    fn builtin_profiles_use_real_styles() {
        let names = crate::lyricwall::scene::preset_names();
        for s in all_style_names() {
            assert!(names.contains(&s), "unknown style {s} in a profile");
        }
    }
}
