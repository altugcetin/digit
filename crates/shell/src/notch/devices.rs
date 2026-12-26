//! Where the Tray tab's files go: a card for each device nearby and each app that sends, which
//! fills as it sends.

use super::*;
use super::scroll::List;
use crate::feel;
use crate::share::{Status, To, Via};

const CARD_H: f64 = 56.0;
/// How long a card takes to fill when nothing slows it down.
const SWEEP_MS: f64 = 1500.0;

struct Sweep {
    via: Via,
    fill: Tween,
    show: Tween,
}

impl Sweep {
    fn fill_to(&mut self, part: f64, now: i64) {
        let way = (part - self.fill.value(now)).abs();
        let curve = if way > 0.5 { motion::IN_OUT_CUBIC } else { motion::STANDARD };
        self.fill.go(part, now, (SWEEP_MS * way).max(250.0) as i64, curve);
    }
}

/// The cards that fill, or fade back from it.
#[derive(Default)]
pub(super) struct Sweeps(Vec<Sweep>);

impl Sweeps {
    /// Follows how the sends are going; whether any card still moves.
    fn step(&mut self, sends: &[(Via, Status)], now: i64) -> bool {
        for (via, status) in sends {
            let part = match status {
                Status::Sending(part) => *part,
                Status::Sent => 1.0,
                _ => continue,
            };
            if matches!(status, Status::Sending(_)) && !self.filling(via) {
                self.0.retain(|s| s.via != *via);
                self.0.push(Sweep { via: via.clone(), fill: Tween::still(0.0), show: Tween::still(1.0) });
            }
            let Some(s) = self.0.iter_mut().find(|s| s.via == *via && s.show.target() > 0.0) else { continue };
            s.fill_to(part, now);
            // It says it's sent once it's full.
            if *status == Status::Sent && s.fill.settled(now) {
                s.show.go(0.0, now, motion::HOVER_OUT_MS, motion::STANDARD);
            }
        }
        for s in &mut self.0 {
            if !sends.iter().any(|(via, status)| *via == s.via && matches!(status, Status::Sending(_) | Status::Sent)) {
                s.show.go(0.0, now, motion::HOVER_OUT_MS, motion::STANDARD);
            }
        }
        self.0.retain(|s| s.show.target() > 0.0 || !s.show.settled(now));
        self.0.iter().any(|s| !s.fill.settled(now) || !s.show.settled(now))
    }

    /// Whether the card is on its way to full.
    pub(super) fn filling(&self, via: &Via) -> bool {
        self.0.iter().any(|s| s.via == *via && s.show.target() > 0.0)
    }

    /// How full the card is, and how much of that shows.
    fn at(&self, via: &Via, now: i64) -> (f64, f64) {
        self.0.iter().find(|s| s.via == *via).map_or((0.0, 0.0), |s| (s.fill.value(now).clamp(0.0, 1.0), s.show.value(now).clamp(0.0, 1.0)))
    }
}

/// What a card shows: its picture, a name and a line under it.
struct Card<'a> {
    icon: &'static str,
    picture: Option<&'a gdk::Paintable>,
    name: &'a str,
    sub: &'a str,
}

impl View {
    pub(super) fn share_rect(&self) -> Rect {
        Rect { x: LEFT + FILES_W + 14.0, y: self.body_top(), w: RIGHT - LEFT - FILES_W - 14.0, h: 120.0 }
    }

    /// The devices, or a card that says there are none, then the apps.
    pub(super) fn card_count(&self) -> usize {
        crate::share::devices().len().max(1) + crate::share::senders().len()
    }

    fn card_rect(&self, i: usize) -> Rect {
        let z = self.share_rect();
        // One alone has the room to itself.
        if self.card_count() == 1 {
            return z;
        }
        Rect { x: z.x, y: z.y + i as f64 * DEVICE - self.scrolled(List::Devices), w: z.w, h: CARD_H }
    }

    /// The corners of a card: one alone is as round as the files' beside it.
    fn card_corner(&self, r: &Rect) -> f32 {
        self.corner(if r.h > CARD_H { CARD_RADIUS } else { 17.0 }, r.h)
    }

    /// The device or app whose card is there.
    pub(super) fn card_at(&self, x: f64, y: f64) -> Option<Landing> {
        if !self.share_rect().contains(x, y) {
            return None;
        }
        let i = (0..self.card_count()).find(|&i| self.card_rect(i).contains(x, y))?;
        let devices = crate::share::devices().len();
        if i < devices { Some(Landing::Device(i)) } else { i.checked_sub(devices.max(1)).map(Landing::Sender) }
    }

    /// Takes the devices' cards on; whether any still moves.
    pub(super) fn cards_step(&mut self, now: i64) -> bool {
        let ready = self.dropping || crate::tray::len() > 0;
        for (i, d) in crate::share::devices().iter().enumerate() {
            self.land.on(Landing::Device(i), ready || crate::share::status(&To::Device(d.via.clone())).is_some(), now);
        }
        self.sweeps.step(&crate::share::sends(), now)
    }

    pub(super) fn draw_cards(&self, s: &gtk::Snapshot, now: i64) {
        let pal = self.pal.get();
        let room = self.share_rect();
        let count = crate::tray::len();
        let files = match count {
            1 => "Send 1 file".to_string(),
            n => format!("Send {n} files"),
        };
        // Cards cut off by the edge keep to the corners of a whole one.
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(room.graphene(), self.card_corner(&self.card_rect(0))));
        let devices = crate::share::devices();
        if devices.is_empty() {
            let r = self.card_rect(0);
            draw::fill(s, &gsk::RoundedRect::from_rect(r.graphene(), self.card_corner(&r)), pal.ink_main.alpha(0.04));
            let name = if crate::share::scanning() { "Looking for devices…" } else { "No devices nearby" };
            self.draw_card(s, &r, &Card { icon: "devices", picture: None, name, sub: "LocalSend · KDE Connect" }, pal.ink_meta, pal.ink_faint);
        }
        for (i, d) in devices.iter().enumerate() {
            let r = self.card_rect(i);
            if r.y + r.h < room.y || r.y > room.y + room.h {
                continue;
            }
            let status = crate::share::status(&To::Device(d.via.clone()));
            let ready = self.land.on(Landing::Device(i), self.dropping || count > 0 || status.is_some(), now);
            let hover = if count > 0 { self.feel.glow(Hot::Device(i), now) } else { 0.0 };
            let sending = self.sweeps.filling(&d.via);
            let (sub, ink) = match &status {
                Some(Status::Waiting) => ("Waiting…", pal.ink_meta),
                Some(Status::Sending(_)) => ("Sending…", pal.ink_meta),
                Some(Status::Sent) if sending => ("Sending…", pal.ink_meta),
                Some(Status::Sent) => ("Sent", pal.ink_meta),
                Some(Status::Failed(e)) => (e.as_str(), pal.risk),
                None if hover > 0.5 => (files.as_str(), pal.ink_meta),
                None => (d.service(), pal.ink_meta),
            };
            let icon = if status == Some(Status::Sent) && !sending { "check" } else { d.icon() };
            let card = Card { icon, picture: None, name: &d.name, sub };
            let swell = self.feel.icon(Hot::Device(i), icon, now);
            s.push_opacity(0.4 + 0.6 * ready);
            feel::scaled(s, self.feel.scale(Hot::Device(i), feel::ROW, now), r.x + r.w / 2.0, r.y + r.h / 2.0, || {
                let shape = gsk::RoundedRect::from_rect(r.graphene(), self.card_corner(&r));
                draw::fill(s, &shape, pal.ink_main.alpha(0.08 + 0.06 * hover));
                self.draw_card_swelling(s, &r, &card, pal.ink_main, ink, swell);
                let (fill, show) = self.sweeps.at(&d.via, now);
                if fill > 0.0 && show > 0.0 {
                    // The same card again in the accent, as far as it's full.
                    let full = Rect { w: r.w * fill, ..r };
                    s.push_opacity(show);
                    s.push_rounded_clip(&shape);
                    s.push_clip(&full.graphene());
                    s.append_color(&pal.accent.rgba(), &full.graphene());
                    self.draw_card_swelling(s, &r, &card, pal.on_accent, pal.on_accent, swell);
                    s.pop();
                    s.pop();
                    s.pop();
                }
                self.draw_target(s, &r, self.card_corner(&r), self.land.glow(Landing::Device(i), now));
            });
            s.pop();
        }
        for (i, sender) in crate::share::senders().iter().enumerate() {
            let r = self.card_rect(devices.len().max(1) + i);
            if r.y + r.h < room.y || r.y > room.y + room.h {
                continue;
            }
            let hover = self.feel.glow(Hot::Sender(i), now);
            let status = crate::share::status(&To::App(sender.name.clone()));
            let (sub, ink) = match &status {
                Some(Status::Failed(e)) => (e.as_str(), pal.risk),
                _ if hover > 0.5 && count > 0 => (files.as_str(), pal.ink_meta),
                _ if hover > 0.5 => ("Open", pal.ink_meta),
                _ => ("App", pal.ink_meta),
            };
            feel::scaled(s, self.feel.scale(Hot::Sender(i), feel::ROW, now), r.x + r.w / 2.0, r.y + r.h / 2.0, || {
                let shape = gsk::RoundedRect::from_rect(r.graphene(), self.card_corner(&r));
                draw::fill(s, &shape, pal.ink_main.alpha(0.08 + 0.06 * hover));
                self.draw_card(s, &r, &Card { icon: "language", picture: sender.icon.as_ref(), name: &sender.name, sub }, pal.ink_main, ink);
                self.draw_target(s, &r, self.card_corner(&r), self.land.glow(Landing::Sender(i), now));
            });
        }
        self.draw_scrollbar(s, List::Devices, &room);
        s.pop();
    }

    fn draw_card(&self, s: &gtk::Snapshot, r: &Rect, card: &Card, ink: Rgb, sub: Rgb) {
        self.draw_card_swelling(s, r, card, ink, sub, 1.0);
    }

    fn draw_card_swelling(&self, s: &gtk::Snapshot, r: &Rect, card: &Card, ink: Rgb, sub: Rgb, swell: f64) {
        let start = pango::Alignment::Left;
        // Alone, it's laid out as the empty tray beside it.
        if r.h > CARD_H {
            match card.picture {
                Some(p) => self.draw_paintable(s, p, r.x + 24.0, r.y + 30.0, 28.0, 0.0),
                None => feel::scaled(s, swell, r.x + 38.0, r.y + 44.0, || self.icon(s, card.icon, 28.0, true, ink, r.x + 38.0, r.y + 44.0)),
            }
            self.text(s, card.name, 15.0, POINT, ink, r.x + 24.0, r.y + 78.0, r.w - 48.0, start);
            self.text(s, card.sub, 12.0, REST, sub, r.x + 24.0, r.y + 98.0, r.w - 48.0, start);
            return;
        }
        let (cx, mid) = (r.x + 24.0, r.y + r.h / 2.0);
        match card.picture {
            Some(p) => self.draw_paintable(s, p, cx - 12.0, mid - 12.0, 24.0, 0.0),
            None => feel::scaled(s, swell, cx, mid, || self.icon(s, card.icon, 20.0, true, ink, cx, mid)),
        }
        let (x, w) = (r.x + 46.0, r.w - 60.0);
        self.text(s, card.name, 14.0, Face::Text(540), ink, x, mid - 8.0, w, start);
        self.text(s, card.sub, 12.0, REST, sub, x, mid + 9.0, w, start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone() -> Via {
        Via::KdeConnect { id: "phone".into() }
    }

    #[test]
    fn a_card_fills_before_it_says_it_is_sent() {
        if motion::reduced() {
            return;
        }
        let mut sweeps = Sweeps::default();
        sweeps.step(&[(phone(), Status::Sending(0.0))], 0);
        // It went out at once, but the card still fills.
        let sent = [(phone(), Status::Sent)];
        assert!(sweeps.step(&sent, 1_000));
        assert!(sweeps.filling(&phone()));
        let half = sweeps.at(&phone(), 751_000).0;
        assert!((0.4..0.6).contains(&half), "{half}");
        assert!(sweeps.step(&sent, 1_600_000));
        assert!(!sweeps.filling(&phone()));
        assert!(!sweeps.step(&sent, 2_000_000));
        // Nor does it start over while that still shows.
        assert!(!sweeps.step(&sent, 2_100_000));
        assert_eq!(sweeps.at(&phone(), 2_100_000), (0.0, 0.0));
    }

    #[test]
    fn a_failed_send_fades_from_where_it_was() {
        if motion::reduced() {
            return;
        }
        let mut sweeps = Sweeps::default();
        sweeps.step(&[(phone(), Status::Sending(0.4))], 0);
        sweeps.step(&[(phone(), Status::Failed("Declined".into()))], 2_000_000);
        assert_eq!(sweeps.at(&phone(), 2_000_000), (0.4, 1.0));
        assert!(!sweeps.filling(&phone()));
        assert!(!sweeps.step(&[], 3_000_000));
        // Sending again starts empty.
        sweeps.step(&[(phone(), Status::Sending(0.0))], 3_000_000);
        assert_eq!(sweeps.at(&phone(), 3_000_000), (0.0, 1.0));
    }
}
