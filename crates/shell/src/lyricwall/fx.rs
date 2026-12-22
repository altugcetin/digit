//! Word meaning → visual treatment: color names paint the word in that
//! color, "colorful"/"rengarenk" becomes a flowing RGB rainbow, fire words
//! flicker in flame colors, gold shimmers, love beats, quakes shake, ...
//! Turkish and English vocabulary (with common Turkish suffixes).

use crate::lyricwall::color::Rgba;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Effect {
    #[default]
    None,
    /// Flowing RGB rainbow.
    Rainbow,
    /// Flame gradient with flicker.
    Fire,
    /// Gold with a moving shine.
    Gold,
    /// Silver/diamond shine.
    Silver,
    /// Icy gradient with a slight shiver.
    Ice,
    /// Glowing outline with flicker.
    Neon,
    /// Heartbeat pulse.
    Heart,
    /// Shaking.
    Shake,
    /// Bigger and shaking.
    Shout,
    /// Smaller, faded and slanted.
    Whisper,
    /// Swaying back and forth.
    Sway,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Fx {
    /// Paint the word in this color.
    pub color: Option<Rgba>,
    pub effect: Effect,
}

impl Fx {
    pub fn is_none(&self) -> bool {
        self.color.is_none() && self.effect == Effect::None
    }
}

const COLORS: &[(&str, u32)] = &[
    // Turkish
    ("kırmızı", 0xff2b2b),
    ("kızıl", 0xe0301e),
    ("al", 0xff2b2b),
    ("bordo", 0x9b1b30),
    ("mavi", 0x2f7bff),
    ("lacivert", 0x2340a8),
    ("turkuaz", 0x1fe0d0),
    ("yeşil", 0x2fd85a),
    ("zümrüt", 0x10b981),
    ("sarı", 0xffd400),
    ("turuncu", 0xff8a00),
    ("mor", 0x9b4dff),
    ("eflatun", 0xb07cff),
    ("lila", 0xc8a2e8),
    ("pembe", 0xff6fb5),
    ("siyah", 0x161616),
    ("kara", 0x161616),
    ("beyaz", 0xffffff),
    ("ak", 0xffffff),
    ("gri", 0x9a9a9a),
    ("kahverengi", 0x8b5a2b),
    ("bej", 0xe8d6b3),
    ("gümüş", 0xc9ccd3),
    // English
    ("red", 0xff2b2b),
    ("crimson", 0xdc143c),
    ("scarlet", 0xff2400),
    ("blue", 0x2f7bff),
    ("navy", 0x2340a8),
    ("cyan", 0x1fe0d0),
    ("turquoise", 0x1fe0d0),
    ("green", 0x2fd85a),
    ("emerald", 0x10b981),
    ("yellow", 0xffd400),
    ("orange", 0xff8a00),
    ("purple", 0x9b4dff),
    ("violet", 0x9b4dff),
    ("lilac", 0xc8a2e8),
    ("pink", 0xff6fb5),
    ("black", 0x161616),
    ("white", 0xffffff),
    ("grey", 0x9a9a9a),
    ("gray", 0x9a9a9a),
    ("brown", 0x8b5a2b),
    ("silver", 0xc9ccd3),
    // Spanish / German / French
    ("rojo", 0xff2b2b),
    ("azul", 0x2f7bff),
    ("verde", 0x2fd85a),
    ("amarillo", 0xffd400),
    ("rosa", 0xff6fb5),
    ("negro", 0x161616),
    ("blanco", 0xffffff),
    ("rot", 0xff2b2b),
    ("blau", 0x2f7bff),
    ("grün", 0x2fd85a),
    ("gelb", 0xffd400),
    ("rouge", 0xff2b2b),
    ("bleu", 0x2f7bff),
    ("vert", 0x2fd85a),
    ("jaune", 0xffd400),
];

const EFFECTS: &[(Effect, &[&str])] = &[
    (
        Effect::Rainbow,
        &["rengarenk", "renkli", "renkler", "renk", "gökkuşağı", "rainbow", "colorful", "colourful", "colors", "colours", "rgb", "arcoíris", "regenbogen"],
    ),
    (
        Effect::Fire,
        &["ateş", "alev", "yan", "yanar", "yanıyor", "yanık", "yangın", "kor", "sıcak", "cehennem", "fire", "flame", "flames", "burn", "burning", "burned", "lit", "hot", "hell", "fuego", "feuer", "feu"],
    ),
    (Effect::Gold, &["altın", "para", "zengin", "gold", "golden", "money", "cash", "rich", "oro", "dollar", "dolar", "euro"]),
    (Effect::Silver, &["elmas", "pırlanta", "gümüş", "diamond", "diamonds", "ice", "chain", "silver"]),
    (Effect::Ice, &["buz", "soğuk", "kış", "donuk", "dondur", "cold", "freeze", "frozen", "winter", "snow", "frío"]),
    (
        Effect::Neon,
        &["neon", "elektrik", "ışık", "ışıklar", "parla", "parlak", "parlıyor", "şimşek", "light", "lights", "electric", "glow", "shine", "shining", "lightning", "luz"],
    ),
    (Effect::Heart, &["aşk", "aşkım", "kalp", "kalbim", "kalbin", "sevgi", "seviyorum", "love", "lover", "heart", "amor", "liebe", "amour"]),
    (Effect::Shake, &["deprem", "titre", "titriyor", "sars", "sarsıl", "patla", "bomba", "shake", "shaking", "earthquake", "boom", "bang", "explode", "crash"]),
    (Effect::Shout, &["bağır", "bağırıyorum", "çığlık", "haykır", "scream", "shout", "yell", "loud", "grita"]),
    (Effect::Whisper, &["fısılda", "fısıltı", "sessiz", "sessizce", "sus", "whisper", "quiet", "silent", "silence", "shh", "softly"]),
    (Effect::Sway, &["rüzgar", "rüzgarda", "rüzgâr", "dans", "sallan", "uç", "uçuyor", "dalga", "wind", "dance", "dancing", "sway", "fly", "flying", "float", "wave"]),
];

/// Turkish case/possessive/plural endings that may follow a stem.
const SUFFIXES: &[&str] = &[
    "", "a", "e", "ı", "i", "u", "ü", "ya", "ye", "yı", "yi", "yu", "yü", "da", "de", "ta", "te", "dan", "den", "tan",
    "ten", "nın", "nin", "nun", "nün", "ın", "in", "un", "ün", "sı", "si", "su", "sü", "lar", "ler", "ları", "leri",
    "ım", "im", "um", "üm", "m", "n", "mız", "miz", "ken", "ca", "ce", "dır", "dir", "s", "es", "ed", "ing", "y",
];

fn normalize(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| match c {
            'I' => 'ı',
            'İ' => 'i',
            c => c.to_lowercase().next().unwrap_or(c),
        })
        .collect()
}

fn matches(word: &str, stem: &str) -> bool {
    if word == stem {
        return true;
    }
    // Very short stems ("al", "ak", "mor", "yan") only match exactly.
    if stem.chars().count() <= 3 {
        return false;
    }
    word.strip_prefix(stem).is_some_and(|rest| SUFFIXES.contains(&rest))
}

pub fn analyze(word: &str) -> Fx {
    let w = normalize(word);
    if w.is_empty() {
        return Fx::default();
    }
    let mut fx = Fx::default();
    if let Some((_, rgb)) = COLORS.iter().find(|(stem, _)| matches(&w, stem)) {
        fx.color = Some(Rgba::from_u8((rgb >> 16) as u8, (rgb >> 8) as u8, *rgb as u8));
    }
    if let Some((e, _)) = EFFECTS.iter().find(|(_, words)| words.iter().any(|stem| matches(&w, stem))) {
        fx.effect = *e;
    }
    // "gümüş"/"silver" are both a color and a shine.
    if fx.effect == Effect::Silver {
        fx.color = None;
    }
    fx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_and_suffixes() {
        assert!(analyze("Pembe").color.is_some());
        assert!(analyze("kırmızıya,").color.is_some());
        assert!(analyze("maviler").color.is_some());
        assert!(analyze("moral").color.is_none());
        assert!(analyze("alarm").color.is_none());
        assert_eq!(analyze("rengarenk").effect, Effect::Rainbow);
        assert_eq!(analyze("ateş").effect, Effect::Fire);
        assert_eq!(analyze("yanar").effect, Effect::Fire);
        assert_eq!(analyze("rüzgarda").effect, Effect::Sway);
        assert_eq!(analyze("money").effect, Effect::Gold);
        assert!(analyze("table").is_none());
    }
}
