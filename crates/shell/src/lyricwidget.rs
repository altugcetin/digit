//! The Lyrics desktop widget: the words of the song that's playing, moving as they're sung (see
//! `lyricwall`). In the middle of the screen they have all of it; in a corner, a small part. It
//! shows while a song with lyrics plays, and fades away when it's paused or there are none.
//! Where the words come from, and when they're sung, is in `lyrics`.

use crate::app::App;
use crate::batterywidget::CardRect;
use crate::deskcards::CARD_PAD;
use crate::lyricwall::{Beat, Due, Lean, Rgba, Shot, Song, Stage, StyleCfg, Theme};
use crate::draw;
use crate::paint::Paint;
use gtk::{cairo, gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::deskwidget::Ink;
use kit::motion::{self, Tween};
use kit::palette::{Palette, Rgb};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const AIR: f64 = 28.0;
/// How long the words take to get up, and to lie down.
const COME_MS: i64 = 720;
const GO_MS: i64 = 380;

/// The widget's measures, as designed, in the middle of the screen and in a corner.
struct Form {
    w: f64,
    h: f64,
    /// The size of a word, against the height.
    word: f64,
}

/// In the middle this is only where the words mostly are, and the card under them.
const LARGE: Form = Form { w: 1000.0, h: 440.0, word: 0.16 };
const COMPACT: Form = Form { w: 400.0, h: 210.0, word: 0.15 };
/// The size of a word that has the whole screen, against the screen.
const WORD: f64 = 0.085;

fn form(place: &str) -> &'static Form {
    if place == "center" { &LARGE } else { &COMPACT }
}

/// Its place on the screen `output`, when it's out there.
fn place_on(app: &App, output: &str) -> Option<String> {
    let i = kit::deskwidget::WIDGETS.iter().position(|w| *w == "lyrics")?;
    let place = crate::batterywidget::places(app, output)[i].clone();
    (!matches!(place.as_str(), "" | "off")).then_some(place)
}

/// How much larger or smaller than as designed it's drawn on a screen `width` wide: as set, but
/// never wider than the screen.
fn scale(app: &App, form: &Form, width: i32) -> f64 {
    app.prefs.borrow().size_of("lyrics").min((width as f64 - 2.0 * AIR) / form.w).max(0.1)
}

/// Where it sits on a screen `screen` big, in its coordinates, for desktop icons to keep out of
/// and a right click to find.
pub(crate) fn rect(app: &App, output: &str, screen: (i32, i32)) -> Option<CardRect> {
    let place = place_on(app, output)?;
    let form = form(&place);
    let k = scale(app, form, screen.0);
    let (w, h) = (form.w * k, form.h * k);
    let (top, left) = (place.starts_with("top"), place.ends_with("left"));
    let (side, bottom) = crate::deskcards::dock_margins(output, top, left);
    let (x, y) = if place == "center" {
        ((screen.0 as f64 - w) / 2.0, (screen.1 as f64 - h) / 2.0)
    } else {
        (
            if left { side as f64 + AIR } else { screen.0 as f64 - side as f64 - AIR - w },
            if top { crate::deskcards::top_margin(app, output, left) as f64 + AIR } else { screen.1 as f64 - bottom as f64 - AIR - h },
        )
    };
    let pad = if app.prefs.borrow().desktop_lyrics_bg { CARD_PAD * k } else { 0.0 };
    Some(CardRect { x: x - pad, y: y - pad, w: w + 2.0 * pad, h: h + 2.0 * pad })
}

/// What one screen's widget shows.
struct Live {
    /// The song it shows, still there while it fades away.
    song: Option<Arc<Song>>,
    view: Tween,
    /// It went, or goes, for another song, not for a rest.
    page: bool,
    /// When to draw again: with the next frame, in so many seconds, or once something changes.
    next: Option<Due>,
    ticking: bool,
    timer: Option<glib::SourceId>,
}

impl Default for Live {
    fn default() -> Self {
        Self { song: None, view: Tween::still(0.0), page: false, next: None, ticking: false, timer: None }
    }
}

impl Live {
    /// Follows what's playing at `now`: `playing` as `lyrics::now` has it, `on` whether anything
    /// moves at all. Where the song is, while its words are to be drawn.
    fn step(&mut self, playing: Option<(Arc<Song>, f64, bool)>, now: i64, on: bool) -> Option<f64> {
        let playing = playing.filter(|p| p.2);
        let same = |a: &Option<Arc<Song>>| matches!((a, &playing), (Some(a), Some((b, ..))) if Arc::ptr_eq(a, b));
        // Another song waits until the one before is gone.
        if let Some((song, ..)) = playing.as_ref().filter(|_| !same(&self.song)) && self.view.value(now) <= 0.001 {
            self.song = Some(song.clone());
            self.view.set(0.0);
        }
        let shows = same(&self.song);
        let to = if shows { 1.0 } else { 0.0 };
        if self.view.target() != to {
            if !shows {
                self.page = playing.is_some();
            }
            if on {
                self.view.go(to, now, if to > 0.0 { COME_MS } else { GO_MS }, motion::STANDARD);
            } else {
                self.view.set(to);
            }
        }
        playing.filter(|_| shows).map(|p| p.1)
    }
}

struct Card {
    window: gtk::Window,
    paint: Paint,
}

thread_local! {
    static CARDS: RefCell<Vec<Card>> = const { RefCell::new(Vec::new()) };
    static SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The song, its state, where it is or how it's to look changed.
pub fn changed() {
    CARDS.with_borrow(|c| c.iter().for_each(|c| c.paint.queue_draw()));
}

pub fn apply(app: &Rc<App>) {
    let mut places = Vec::new();
    let mut key = String::new();
    for m in kit::screens::all() {
        let Some(output) = m.connector().map(|c| c.to_string()) else { continue };
        let Some(place) = place_on(app, &output).filter(|_| app.cfg.wallpaper) else { continue };
        let k = scale(app, form(&place), m.geometry().width());
        let (top, left) = (place.starts_with("top"), place.ends_with("left"));
        let (side, bottom) = crate::deskcards::dock_margins(&output, top, left);
        let down = if top { crate::deskcards::top_margin(app, &output, left) } else { bottom };
        key.push_str(&format!("{output}:{place}@{k}:{side}:{down} "));
        places.push((m, output, place, k, side, down));
    }
    let out = !places.is_empty();
    let (alone, moves) = {
        let prefs = app.prefs.borrow();
        (prefs.desktop_lyrics_alone, prefs.desktop_motion && !motion::reduced())
    };
    let kept: Vec<String> = places.iter().filter(|_| alone).map(|p| p.1.clone()).collect();
    crate::alone::keep(&kept, moves);
    if SHOWN.with_borrow(|s| *s != key) || CARDS.with_borrow(Vec::len) != places.len() {
        SHOWN.set(key);
        for c in CARDS.take() {
            c.window.destroy();
        }
        for (m, output, place, k, side, down) in places {
            let card = build(app, &m, output, &place, k, (side, down));
            CARDS.with_borrow_mut(|c| c.push(card));
        }
    }
    // Also after "Look up online" was turned on or off, or how it looks changed.
    crate::lyrics::want(app, out);
}

fn build(app: &Rc<App>, m: &gdk::Monitor, output: String, place: &str, k: f64, (side, down): (i32, i32)) -> Card {
    let form = form(place);
    let (top, left, center) = (place.starts_with("top"), place.ends_with("left"), place == "center");
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Bottom);
    window.set_namespace(Some("digit-desktop"));
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_exclusive_zone(-1);
    window.set_monitor(Some(m));
    window.add_css_class("digit");
    if center {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
    } else {
        for (edge, margin) in [(if left { Edge::Left } else { Edge::Right }, side), (if top { Edge::Top } else { Edge::Bottom }, down)] {
            window.set_anchor(edge, true);
            window.set_margin(edge, margin);
        }
    }
    let (w, h) = (form.w * k, form.h * k);
    let screen = m.geometry();
    let size = if center { (screen.width(), screen.height()) } else { ((w + 2.0 * AIR).ceil() as i32, (h + 2.0 * AIR).ceil() as i32) };
    let paint = Paint::new(size.0, size.1);
    let body = ((size.0 as f64 - w) / 2.0, (size.1 as f64 - h) / 2.0, w, h);
    let stage = RefCell::new(Stage::new(draw::unhinted(&paint)));
    let live = Rc::new(RefCell::new(Live::default()));
    // The colors the words have right now, and since when.
    let colors = Cell::new(None::<(Theme, i64)>);
    let (weak, a) = (paint.downgrade(), Rc::downgrade(app));
    paint.on_draw(move |s| {
        let (Some(p), Some(app)) = (weak.upgrade(), a.upgrade()) else { return };
        let (font, moves, card, follows, alone) = {
            let prefs = app.prefs.borrow();
            (prefs.font_of("lyrics"), prefs.desktop_motion && !motion::reduced(), prefs.desktop_lyrics_bg, prefs.desktop_lyrics_beat, prefs.desktop_lyrics_alone)
        };
        let now = glib::monotonic_time();
        let look = crate::deskcards::look(&app, &output, top, card, "lyrics");
        let (mut l, mut stage) = (live.borrow_mut(), stage.borrow_mut());
        let at = l.step(crate::lyrics::now(now), now, moves);
        crate::alone::follow(&output, alone && l.view.target() > 0.0, moves);
        l.next = None;
        if let (Some(at), Some(song)) = (at, &l.song) {
            let behind = look.card.unwrap_or_else(|| {
                let luma = app.wallpapers.top_luma(&output, if top { 0.32 } else { 1.0 }).unwrap_or(0.0);
                Rgb::new(luma, luma, luma)
            });
            // In the middle of the screen, without a card to stay on, the words have all of it.
            let (sw, sh) = (size.0 as f64, size.1 as f64);
            let (area, word) = if center && !card { ((0.0, 0.0, sw, sh), WORD * sh.min(sw * 0.75) * k) } else { (body, form.word * h) };
            let tints = app.wallpapers.tints(&output);
            let theme = theme(&app.palette_at(now), look.ink, crate::deskcards::ink_of(&app, "lyrics"), behind, &tints);
            // With another wallpaper the colors change little by little.
            let theme = match colors.get().filter(|_| moves && l.view.value(now) > 0.05) {
                Some((had, at)) => had.toward(&theme, 1.0 - (-(now - at) as f32 / 350_000.0).exp()),
                None => theme,
            };
            colors.set(Some((theme, now)));
            stage.set_families(&if font.is_empty() { app.cfg.font.clone() } else { format!("{font},{}", app.cfg.font) });
            let due = stage.place(song, Shot {
                at,
                wall: if moves { now as f64 / 1e6 % 100_000.0 } else { 0.0 },
                area: (area.0 as f32, area.1 as f32, area.2 as f32, area.3 as f32),
                base: word as f32,
                style: StyleCfg { style: if moves { "auto" } else { "highlight" }.into(), drift: moves, shadow: !kit::effects::reduced(), ..StyleCfg::default() },
                theme,
                beat: if moves && follows { crate::spectrum::beat(&app, now) } else { Beat::default() },
                still: !moves,
            });
            l.next = Some(due);
        }
        let seen = l.view.value(now).clamp(0.0, 1.0);
        if !l.view.settled(now) {
            l.next = Some(Due { fast: true, wait: 0.0 });
        } else if at.is_none() && l.song.take().is_some() {
            // The song before is gone: another that waits comes in with the next frame.
            stage.clear();
            l.next = Some(Due { fast: true, wait: 0.0 });
        }
        if seen > 0.001 {
            s.push_opacity(seen);
            if let Some(fill) = look.card {
                let (pad, (x, y, w, h)) = (CARD_PAD * k, body);
                crate::deskcards::card(s, &app, (x - pad, y - pad, w + 2.0 * pad, h + 2.0 * pad), fill);
            }
            let away = if moves { Lean::away(1.0 - seen as f32, l.page, l.view.target() > 0.0) } else { Lean::default() };
            stage.draw(s, away, p.native().and_then(|n| n.surface()).map_or(1.0, |s| s.scale()));
            s.pop();
        }
        drop(l);
        keep_going(&p, &live);
    });
    window.set_child(Some(&paint));
    window.connect_realize(|w| {
        if let Some(surface) = w.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
    });
    window.present();
    Card { window, paint }
}

/// After a frame of `paint`: draws the next one when it's due.
fn keep_going(paint: &Paint, live: &Rc<RefCell<Live>>) {
    let mut l = live.borrow_mut();
    if let Some(id) = l.timer.take() {
        id.remove();
    }
    match l.next {
        Some(Due { fast: true, .. }) if !l.ticking => {
            l.ticking = true;
            let live = live.clone();
            paint.add_tick_callback(move |paint, _| {
                let mut l = live.borrow_mut();
                l.ticking = l.next.is_some_and(|n| n.fast);
                if !l.ticking {
                    return glib::ControlFlow::Break;
                }
                paint.queue_draw();
                glib::ControlFlow::Continue
            });
        }
        Some(Due { fast: false, wait }) => {
            let (weak, live) = (paint.downgrade(), Rc::downgrade(live));
            l.timer = Some(glib::timeout_add_local_once(Duration::from_secs_f64(wait), move || {
                if let Some(l) = live.upgrade() {
                    l.borrow_mut().timer = None;
                }
                if let Some(p) = weak.upgrade() {
                    p.queue_draw();
                }
            }));
        }
        _ => {}
    }
}

/// The colors for the words over `behind`: those of the wallpaper, its `tints`, or else, for a
/// grey one, digit's: the one being sung in the accent, the others in `ink`, the other widgets' color
/// here. A color that was `set` is that of them all.
fn theme(palette: &Palette, ink: Rgb, set: Ink, behind: Rgb, tints: &[Rgb]) -> Theme {
    let of = |c: Rgb| Rgba::new(c.r as f32, c.g as f32, c.b as f32, 1.0);
    let (own, ink) = (set != Ink::Auto, of(ink));
    let theme = Theme::new(of(palette.accent), own.then_some(ink), if own { ink.with_alpha(0.72) } else { ink }, of(behind)).with_tints(&tints.iter().map(|c| of(*c)).collect::<Vec<_>>(), of(behind));
    if own || tints.is_empty() { theme } else { theme.in_tints(of(behind)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Arc<Song> {
        let words = crate::lyricwall::lrc::parse("[00:10]one two three\n[00:14]four five", None, 2.5).unwrap();
        Arc::new(Song { track: Default::default(), words: Arc::new(words), ahead: 0.0 })
    }

    #[test]
    fn it_shows_while_a_song_with_lyrics_plays() {
        kit::motion::apply(false);
        let (mut live, a) = (Live::default(), song());
        assert_eq!(live.step(None, 0, true), None);
        assert_eq!(live.step(Some((a.clone(), 2.0, true)), 1_000_000, true), Some(2.0));
        assert_eq!(live.view.target(), 1.0);
        // Paused, it goes, and comes back with the same song.
        assert_eq!(live.step(Some((a.clone(), 11.0, false)), 7_000_000, true), None);
        assert_eq!(live.view.target(), 0.0);
        assert_eq!(live.step(Some((a, 11.0, true)), 9_000_000, true), Some(11.0));
        assert_eq!(live.view.target(), 1.0);
    }

    #[test]
    fn another_song_waits_until_the_one_before_is_gone() {
        kit::motion::apply(false);
        let (mut live, a, b) = (Live::default(), song(), song());
        live.step(Some((a.clone(), 11.0, true)), 0, true);
        assert_eq!(live.step(Some((b.clone(), 1.0, true)), 2_000_000, true), None);
        assert!(live.song.as_ref().is_some_and(|s| Arc::ptr_eq(s, &a)) && live.view.target() == 0.0);
        assert_eq!(live.step(Some((b.clone(), 2.0, true)), 3_000_000, true), Some(2.0));
        assert!(live.song.as_ref().is_some_and(|s| Arc::ptr_eq(s, &b)));
    }

    #[test]
    fn the_words_have_digits_colors() {
        let mut palette = Palette::new(kit::palette::Roles::default(), Rgb::new(0.0, 0.0, 0.0));
        palette.accent = Rgb::new(1.0, 0.5, 0.0);
        let (white, black) = (Rgb::new(1.0, 1.0, 1.0), Rgb::new(0.0, 0.0, 0.0));
        let auto = theme(&palette, white, Ink::Auto, black, &[]);
        assert_eq!((auto.active.hex(), auto.passive.hex()), ("#ff8000".into(), "#ffffff".into()));
        // Over a light wallpaper the accent is made to read; a color that was set stays.
        assert_ne!(theme(&palette, black, Ink::Auto, white, &[]).active.hex(), "#ff8000");
        assert_eq!(theme(&palette, white, Ink::White, white, &[]).active.hex(), "#ffffff");
        // Those of the wallpaper go before the accent, not before a color that was set.
        let red = Rgb::new(1.0, 0.25, 0.2);
        assert_eq!(theme(&palette, white, Ink::Auto, black, &[red]).active.hex(), "#ff4033");
        assert_eq!(theme(&palette, white, Ink::White, black, &[red]).active.hex(), "#ffffff");
    }
}
