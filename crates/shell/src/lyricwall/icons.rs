//! Tiny vector icons placed after certain words (eye after "eyes", a moon
//! after "nights", waves after "sea", ...), like in the reference videos.
//! Paths are in em units centered on (0, 0), roughly 0.5 em in radius.

use std::f32::consts::PI;

use crate::lyricwall::geom::{LineCap, LineJoin, Path, PathBuilder, Stroke};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Eye,
    Moon,
    Waves,
    Heart,
    Star,
    Sun,
    Flame,
    Note,
    Map,
    Sparkle,
    // Digit's own.
    Rain,
    City,
    Home,
    Clock,
    Film,
    Butterfly,
    Phone,
    Key,
}

const WORDS: &[(Icon, &[&str])] = &[
    (Icon::Eye, &["eye", "eyes", "göz", "gözler", "gözlerin", "gözlerim", "gözüm", "gözün", "ojos", "yeux", "augen"]),
    (Icon::Moon, &["night", "nights", "tonight", "midnight", "moon", "gece", "geceler", "geceyi", "gecede", "ay", "noche", "nuit", "nacht", "luna"]),
    (Icon::Waves, &["sea", "ocean", "wave", "waves", "water", "river", "deniz", "denize", "okyanus", "dalga", "dalgalar", "mar", "mer"]),
    (Icon::Heart, &["love", "heart", "hearts", "aşk", "aşkım", "kalp", "kalbim", "kalbin", "sevgi", "amor", "corazón", "coeur", "liebe"]),
    (Icon::Star, &["star", "stars", "yıldız", "yıldızlar", "estrella", "étoile"]),
    (Icon::Sun, &["sun", "sunshine", "sunrise", "güneş", "sol", "soleil", "sonne"]),
    (Icon::Flame, &["fire", "flame", "flames", "burn", "burning", "ateş", "alev", "yanıyor", "fuego", "feu"]),
    (Icon::Note, &["song", "songs", "music", "melody", "sing", "singing", "şarkı", "şarkılar", "müzik", "canción", "musique"]),
    (Icon::Map, &["map", "maps", "harita"]),
    (Icon::Sparkle, &["dream", "dreams", "magic", "rüya", "rüyalar", "sueño", "rêve"]),
    (Icon::Rain, &["rain", "rains", "raining", "cloud", "clouds", "yağmur", "yağmurlar", "yağmurda", "bulut", "bulutlar", "lluvia", "pluie", "regen"]),
    (Icon::City, &["city", "cities", "town", "downtown", "şehir", "şehri", "şehirde", "şehirler", "ciudad", "ville", "stadt"]),
    (Icon::Home, &["home", "house", "ev", "eve", "evim", "evde", "evimde", "casa", "maison"]),
    (Icon::Clock, &["time", "clock", "hour", "hours", "minute", "minutes", "zaman", "saat", "saatler", "dakika", "tiempo", "zeit"]),
    (Icon::Film, &["movie", "movies", "film", "films", "cinema", "scene", "filmi", "filmler", "sinema", "sahne", "película", "cine"]),
    (Icon::Butterfly, &["butterfly", "butterflies", "kelebek", "kelebekler", "mariposa", "papillon"]),
    (Icon::Phone, &["phone", "telephone", "phones", "telefon", "telefonu", "telefonum", "teléfono", "téléphone"]),
    (Icon::Key, &["key", "keys", "anahtar", "anahtarı", "llave"]),
];

pub fn icon_for(word: &str) -> Option<Icon> {
    let w: String = word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    if w.is_empty() {
        return None;
    }
    WORDS.iter().find(|(_, list)| list.contains(&w.as_str())).map(|(i, _)| *i)
}

/// The icon's outline, made once so that GSK knows it again.
pub fn path(icon: Icon) -> Option<Path> {
    thread_local! {
        static MADE: std::cell::RefCell<std::collections::HashMap<Icon, Option<Path>>> = std::cell::RefCell::default();
    }
    MADE.with_borrow_mut(|m| m.entry(icon).or_insert_with(|| make(icon)).clone())
}

fn make(icon: Icon) -> Option<Path> {
    match icon {
        Icon::Eye => eye(),
        Icon::Moon => moon(),
        Icon::Waves => waves(),
        Icon::Heart => heart(),
        Icon::Star => star(5, 0.5, 0.21),
        Icon::Sun => sun(),
        Icon::Flame => flame(),
        Icon::Note => note(),
        Icon::Map => map(),
        Icon::Sparkle => sparkle(),
        Icon::Rain => rain(),
        Icon::City => city(),
        Icon::Home => home(),
        Icon::Clock => clock(),
        Icon::Film => film(),
        Icon::Butterfly => butterfly(),
        Icon::Phone => phone(),
        Icon::Key => key(),
    }
}

fn stroke_to_fill(p: Path, width: f32) -> Option<Path> {
    let stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
    p.stroke(&stroke, 8.0)
}

fn eye() -> Option<Path> {
    // Outline of an almond plus a pupil; the outline is stroked into a fill.
    let mut pb = PathBuilder::new();
    pb.move_to(-0.5, 0.0);
    pb.quad_to(0.0, -0.52, 0.5, 0.0);
    pb.quad_to(0.0, 0.52, -0.5, 0.0);
    pb.close();
    let outline = stroke_to_fill(pb.finish()?, 0.09)?;
    let mut all = PathBuilder::new();
    all.push_path(&outline);
    all.push_circle(0.0, 0.0, 0.14);
    all.finish()
}

fn moon() -> Option<Path> {
    // Crescent: the part of circle A outside circle B.
    let (ar, bx, by, br) = (0.46f32, 0.2f32, -0.16f32, 0.38f32);
    let inside_b = |x: f32, y: f32| (x - bx).powi(2) + (y - by).powi(2) < br * br;
    let inside_a = |x: f32, y: f32| x * x + y * y < ar * ar;
    let n = 96;
    let mut outer = Vec::new();
    // Start opposite B so the kept arc is contiguous.
    let base = (-by).atan2(-bx);
    for i in 0..=n {
        let a = base - PI + 2.0 * PI * i as f32 / n as f32;
        let (x, y) = (ar * a.cos(), ar * a.sin());
        if !inside_b(x, y) {
            outer.push((x, y));
        }
    }
    let mut inner = Vec::new();
    let base_b = (0.0 - by).atan2(0.0 - bx);
    for i in 0..=n {
        let a = base_b - PI + 2.0 * PI * i as f32 / n as f32;
        let (x, y) = (bx + br * a.cos(), by + br * a.sin());
        if inside_a(x, y) {
            inner.push((x, y));
        }
    }
    let mut pb = PathBuilder::new();
    let (&first, rest) = outer.split_first()?;
    pb.move_to(first.0, first.1);
    for p in rest {
        pb.line_to(p.0, p.1);
    }
    // Walk B's inner arc in the direction that closes the shape.
    let last = *outer.last()?;
    let d_start = inner.first().map(|p| (p.0 - last.0).hypot(p.1 - last.1)).unwrap_or(0.0);
    let d_end = inner.last().map(|p| (p.0 - last.0).hypot(p.1 - last.1)).unwrap_or(0.0);
    if d_end < d_start {
        inner.reverse();
    }
    for p in inner {
        pb.line_to(p.0, p.1);
    }
    pb.close();
    pb.finish()
}

fn waves() -> Option<Path> {
    let mut pb = PathBuilder::new();
    for row in 0..3 {
        let y = -0.28 + row as f32 * 0.28;
        pb.move_to(-0.45, y);
        pb.cubic_to(-0.3, y - 0.14, -0.15, y + 0.14, 0.0, y);
        pb.cubic_to(0.15, y - 0.14, 0.3, y + 0.14, 0.45, y);
    }
    stroke_to_fill(pb.finish()?, 0.09)
}

fn heart() -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, 0.42);
    pb.cubic_to(-0.62, 0.0, -0.42, -0.58, 0.0, -0.22);
    pb.cubic_to(0.42, -0.58, 0.62, 0.0, 0.0, 0.42);
    pb.close();
    pb.finish()
}

fn star(points: usize, outer: f32, inner: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for i in 0..points * 2 {
        let r = if i % 2 == 0 { outer } else { inner };
        let a = -PI / 2.0 + PI * i as f32 / points as f32;
        let (x, y) = (r * a.cos(), r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    pb.finish()
}

fn sun() -> Option<Path> {
    let mut rays = PathBuilder::new();
    for i in 0..8 {
        let a = PI * i as f32 / 4.0;
        rays.move_to(0.33 * a.cos(), 0.33 * a.sin());
        rays.line_to(0.5 * a.cos(), 0.5 * a.sin());
    }
    let rays = stroke_to_fill(rays.finish()?, 0.08)?;
    let mut pb = PathBuilder::new();
    pb.push_path(&rays);
    pb.push_circle(0.0, 0.0, 0.22);
    pb.finish()
}

fn flame() -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, -0.5);
    pb.cubic_to(0.18, -0.25, 0.38, -0.08, 0.34, 0.16);
    pb.cubic_to(0.3, 0.4, 0.12, 0.5, 0.0, 0.5);
    pb.cubic_to(-0.2, 0.5, -0.36, 0.36, -0.36, 0.14);
    pb.cubic_to(-0.36, -0.06, -0.2, -0.12, -0.14, -0.3);
    pb.cubic_to(-0.06, -0.18, 0.02, -0.3, 0.0, -0.5);
    pb.close();
    pb.finish()
}

fn note() -> Option<Path> {
    let mut stem = PathBuilder::new();
    stem.move_to(0.08, 0.3);
    stem.line_to(0.08, -0.45);
    stem.cubic_to(0.2, -0.3, 0.38, -0.32, 0.36, -0.08);
    let stem = stroke_to_fill(stem.finish()?, 0.09)?;
    let mut pb = PathBuilder::new();
    pb.push_path(&stem);
    pb.push_oval(crate::lyricwall::geom::Rect::from_ltrb(-0.24, 0.16, 0.12, 0.44)?);
    pb.finish()
}

fn map() -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(-0.48, -0.32);
    pb.line_to(-0.16, -0.42);
    pb.line_to(0.16, -0.32);
    pb.line_to(0.48, -0.42);
    pb.line_to(0.48, 0.32);
    pb.line_to(0.16, 0.42);
    pb.line_to(-0.16, 0.32);
    pb.line_to(-0.48, 0.42);
    pb.close();
    pb.move_to(-0.16, -0.42);
    pb.line_to(-0.16, 0.32);
    pb.move_to(0.16, -0.32);
    pb.line_to(0.16, 0.42);
    stroke_to_fill(pb.finish()?, 0.07)
}

fn sparkle() -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(0.0, -0.5);
    pb.quad_to(0.06, -0.06, 0.5, 0.0);
    pb.quad_to(0.06, 0.06, 0.0, 0.5);
    pb.quad_to(-0.06, 0.06, -0.5, 0.0);
    pb.quad_to(-0.06, -0.06, 0.0, -0.5);
    pb.close();
    pb.finish()
}

/// Lines from point to point, each `width` wide.
fn lines(all: &[&[(f32, f32)]], width: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for line in all {
        line.iter().enumerate().for_each(|(i, (x, y))| if i == 0 { pb.move_to(*x, *y) } else { pb.line_to(*x, *y) });
    }
    stroke_to_fill(pb.finish()?, width)
}

fn both(a: Option<Path>, b: Option<Path>) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.push_path(&a?);
    pb.push_path(&b?);
    pb.finish()
}

fn rain() -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(-0.28, 0.12);
    pb.cubic_to(-0.56, 0.12, -0.56, -0.24, -0.29, -0.23);
    pb.cubic_to(-0.24, -0.54, 0.2, -0.54, 0.24, -0.23);
    pb.cubic_to(0.54, -0.26, 0.54, 0.12, 0.28, 0.12);
    pb.close();
    both(pb.finish(), lines(&[&[(-0.22, 0.27), (-0.28, 0.44)], &[(0.02, 0.27), (-0.04, 0.44)], &[(0.26, 0.27), (0.2, 0.44)]], 0.09))
}

fn city() -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(-0.48, 0.44);
    for (x, y) in [(-0.48, -0.04), (-0.24, -0.04), (-0.24, -0.34), (-0.12, -0.46), (0.0, -0.34), (0.0, 0.04), (0.08, 0.04), (0.08, -0.2), (0.28, -0.2), (0.28, 0.12), (0.48, 0.12), (0.48, 0.44)] {
        pb.line_to(x, y);
    }
    pb.close();
    pb.finish()
}

fn home() -> Option<Path> {
    lines(&[&[(-0.46, -0.02), (0.0, -0.42), (0.46, -0.02)], &[(-0.32, -0.08), (-0.32, 0.4), (0.32, 0.4), (0.32, -0.08)], &[(0.0, 0.38), (0.0, 0.14)]], 0.1)
}

fn clock() -> Option<Path> {
    let face = PathBuilder::from_circle(0.0, 0.0, 0.42).and_then(|p| stroke_to_fill(p, 0.09));
    both(face, lines(&[&[(0.0, -0.24), (0.0, 0.0), (0.16, 0.1)]], 0.09))
}

fn film() -> Option<Path> {
    // A clapper, open.
    let mut pb = PathBuilder::new();
    pb.move_to(-0.46, -0.08);
    for (x, y) in [(0.46, -0.08), (0.46, 0.42), (-0.46, 0.42)] {
        pb.line_to(x, y);
    }
    pb.close();
    both(pb.finish(), lines(&[&[(-0.42, -0.2), (-0.26, -0.24)], &[(-0.1, -0.28), (0.08, -0.33)], &[(0.24, -0.37), (0.4, -0.41)]], 0.13))
}

fn butterfly() -> Option<Path> {
    let mut pb = PathBuilder::new();
    for k in [-1.0f32, 1.0] {
        pb.move_to(0.03 * k, -0.04);
        pb.cubic_to(0.12 * k, -0.46, 0.5 * k, -0.52, 0.48 * k, -0.24);
        pb.cubic_to(0.47 * k, -0.02, 0.24 * k, 0.04, 0.03 * k, 0.02);
        pb.close();
        pb.move_to(0.03 * k, 0.05);
        pb.cubic_to(0.24 * k, 0.04, 0.42 * k, 0.12, 0.35 * k, 0.32);
        pb.cubic_to(0.27 * k, 0.5, 0.08 * k, 0.36, 0.03 * k, 0.05);
        pb.close();
    }
    both(pb.finish(), lines(&[&[(0.0, -0.16), (0.0, 0.28)], &[(-0.1, -0.4), (0.0, -0.18), (0.1, -0.4)]], 0.045))
}

fn phone() -> Option<Path> {
    let edge = [(-0.24, -0.44), (0.24, -0.44), (0.24, 0.44), (-0.24, 0.44), (-0.24, -0.44), (0.24, -0.44)];
    lines(&[&edge, &[(-0.05, 0.3), (0.05, 0.3)]], 0.09)
}

fn key() -> Option<Path> {
    let bow = PathBuilder::from_circle(-0.26, 0.0, 0.19).and_then(|p| stroke_to_fill(p, 0.1));
    both(bow, lines(&[&[(-0.07, 0.0), (0.46, 0.0), (0.46, 0.18)], &[(0.27, 0.0), (0.27, 0.14)]], 0.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_icons_build() {
        for icon in [
            Icon::Eye, Icon::Moon, Icon::Waves, Icon::Heart, Icon::Star, Icon::Sun, Icon::Flame, Icon::Note,
            Icon::Map, Icon::Sparkle, Icon::Rain, Icon::City, Icon::Home, Icon::Clock, Icon::Film, Icon::Butterfly, Icon::Phone, Icon::Key,
        ] {
            assert!(path(icon).is_some(), "{icon:?}");
        }
    }

    #[test]
    fn lookup() {
        assert_eq!(icon_for("eyes,"), Some(Icon::Eye));
        assert_eq!(icon_for("Gece"), Some(Icon::Moon));
        assert_eq!(icon_for("table"), None);
    }
}
