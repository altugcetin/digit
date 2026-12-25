//! The open notch's edit mode, which the pencil beside the gear opens: the buttons, the parts of
//! the Nook tab and the other tabs, to drag into another order and to hide or show with a click.
//! All of it is where it is otherwise; what's hidden waits in a row under it.

use super::*;
use crate::feel;
use kit::notch::{FIT, Layout};

/// The space between two parts of the Nook tab, with their divider in the middle.
const PART_GAP: f64 = 28.0;
const MEDIA_W: f64 = 318.0;
const CAL_W: f64 = 262.0;

const PART_H: f64 = 120.0;
/// The row of what's hidden, and the line over it, from the top of the sheet's contents.
const POOL_Y: f64 = 152.0;
const HINT_Y: f64 = 139.0;
const CHIP_W: f64 = 92.0;
/// How far a part's backdrop reaches past it at either side.
const MARGIN: f64 = 8.0;
/// How dim a hidden tab is, and how far a press goes before it drags.
const DIM: f64 = 0.42;
const SLACK: f64 = 6.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Tool {
    Screenshot,
    Color,
    Quiet,
    Awake,
    Night,
    Record,
    Replay,
    ReplaySave,
    Mic,
    Clipboard,
    Wallpaper,
    Lock,
}

impl Tool {
    const ALL: [Tool; 12] = [Tool::Screenshot, Tool::Color, Tool::Quiet, Tool::Awake, Tool::Night, Tool::Record, Tool::Replay, Tool::ReplaySave, Tool::Mic, Tool::Clipboard, Tool::Wallpaper, Tool::Lock];

    /// Its name in the settings (see `kit::notch`).
    fn name(self) -> &'static str {
        kit::notch::BUTTONS[Self::ALL.iter().position(|t| *t == self).unwrap_or(0)]
    }

    fn of(name: &str) -> Option<Self> {
        kit::notch::BUTTONS.iter().position(|b| *b == name).map(|i| Self::ALL[i])
    }

    pub(super) fn look(self) -> (&'static str, &'static str) {
        match self {
            Tool::Screenshot => ("screenshot_region", "Screenshot"),
            Tool::Color => ("colorize", "Pick color"),
            Tool::Quiet => ("bedtime", "Do not disturb"),
            Tool::Awake => ("coffee", "Keep awake"),
            Tool::Night => ("light_mode", "Night Light"),
            Tool::Record => ("radio_button_checked", "Record"),
            Tool::Replay => ("replay", "Instant replay"),
            Tool::ReplaySave => ("fast_rewind", "Save replay"),
            Tool::Mic => ("mic_off", "Mute microphone"),
            Tool::Clipboard => ("content_paste", "Clipboard"),
            Tool::Wallpaper => ("wallpaper", "Wallpapers"),
            Tool::Lock => ("lock", "Lock"),
        }
    }
}

/// A part of the Nook tab.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Section {
    Media,
    Calendar,
    Tools,
}

impl Section {
    const ALL: [Section; 3] = [Section::Media, Section::Calendar, Section::Tools];

    fn name(self) -> &'static str {
        kit::notch::SECTIONS[Self::ALL.iter().position(|s| *s == self).unwrap_or(0)]
    }

    fn of(name: &str) -> Option<Self> {
        kit::notch::SECTIONS.iter().position(|s| *s == name).map(|i| Self::ALL[i])
    }
}

fn tab_name(tab: Tab) -> &'static str {
    if tab == Tab::Phone { "phone" } else { "tray" }
}

/// What can be moved.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Item {
    Tool(Tool),
    Section(Section),
    Tab(Tab),
}

impl Item {
    fn look(self) -> (&'static str, &'static str) {
        match self {
            Item::Tool(t) => t.look(),
            Item::Section(Section::Media) => ("music_note", "Media"),
            Item::Section(Section::Calendar) => ("calendar_today", "Calendar"),
            Item::Section(Section::Tools) => ("apps", "Buttons"),
            Item::Tab(tab) => TABS.iter().find(|t| t.0 == tab).map_or(("", ""), |t| (t.1, t.2)),
        }
    }
}

struct Drag {
    item: Item,
    /// Where in the item it's held, and where the pointer is.
    grab: (f64, f64),
    pointer: (f64, f64),
    /// It went far enough to be more than a click.
    moved: bool,
}

/// Where an item is on its way to its place.
struct Slot {
    item: Item,
    /// In the layout, rather than in the row of what's hidden.
    shown: bool,
    /// For a button that shows, from the left of their part, which may be moving too.
    x: Tween,
    y: Tween,
    w: Tween,
    fade: Tween,
}

pub(super) struct Edit {
    pub on: bool,
    /// How far what the edit mode adds to the layout has come in.
    show: Tween,
    slots: Vec<Slot>,
    drag: Option<Drag>,
}

impl Default for Edit {
    fn default() -> Self {
        Self { on: false, show: Tween::still(0.0), slots: Vec::new(), drag: None }
    }
}

impl Edit {
    pub fn busy(&self, now: i64) -> bool {
        !self.show.settled(now) || self.slots.iter().any(|s| [&s.x, &s.y, &s.w, &s.fade].into_iter().any(|t| !t.settled(now)))
    }

    pub fn shown(&self, now: i64) -> f64 {
        self.show.value(now).clamp(0.0, 1.0)
    }

    fn slot(&self, item: Item) -> Option<&Slot> {
        self.slots.iter().find(|s| s.item == item)
    }

    /// Whether `item` is in the hand.
    fn holds(&self, item: Item) -> bool {
        self.drag.as_ref().is_some_and(|d| d.moved && d.item == item)
    }
}

/// In how many columns `n` buttons stand.
pub(super) fn columns(n: usize) -> usize {
    if n > 4 { n.div_ceil(2) } else { n.clamp(1, 2) }
}

/// Where the `i`th of `n` buttons is in their part, `w` wide.
pub(super) fn tool_place(i: usize, n: usize, w: f64) -> (f64, f64) {
    let cols = columns(n);
    let x0 = (w - (cols as f64 * PITCH - 8.0)) / 2.0;
    // One row is in the middle of the two there may be.
    let y0 = if n > cols { 12.0 } else { 38.0 };
    (x0 + (i % cols) as f64 * PITCH, y0 + (i / cols) as f64 * PITCH)
}

/// From one of `n` hidden buttons to the next, the first at `x`: closer together when they are many.
fn pool_pitch(n: usize, x: f64) -> f64 {
    ((RIGHT - x - 44.0) / n.saturating_sub(1).max(1) as f64).min(PITCH)
}

/// Where each of `sections` is and how wide, with `tools` buttons: these take what they need, and
/// the others share the rest.
fn spans(sections: &[Section], tools: usize) -> Vec<(Section, f64, f64)> {
    let sections: Vec<Section> = sections.iter().copied().filter(|s| *s != Section::Tools || tools > 0).collect();
    let room = RIGHT - LEFT - PART_GAP * sections.len().saturating_sub(1) as f64;
    let buttons = (columns(tools) as f64 * PITCH - 4.0).max(100.0);
    let rest = if sections.contains(&Section::Tools) { room - buttons } else { room };
    let both = sections.contains(&Section::Media) && sections.contains(&Section::Calendar);
    let media = (MEDIA_W + (rest - MEDIA_W - CAL_W) * 0.55).round();
    let mut x = LEFT;
    let alone = sections.len() == 1;
    sections
        .into_iter()
        .map(|s| {
            let w = match s {
                Section::Tools if alone => room,
                Section::Tools => buttons,
                Section::Media if both => media,
                Section::Calendar if both => rest - media,
                _ => rest,
            };
            let at = x;
            x += w + PART_GAP;
            (s, at, w)
        })
        .collect()
}

impl View {
    fn has(&self, tool: Tool) -> bool {
        match tool {
            Tool::Awake => self.app.awake.borrow().is_some(),
            Tool::Record | Tool::Replay | Tool::ReplaySave => crate::gsr::installed(),
            Tool::Wallpaper => self.app.cfg.wallpaper,
            Tool::Lock => crate::lock::supported(),
            _ => true,
        }
    }

    /// The buttons that show, in their order.
    pub(super) fn tools(&self) -> Vec<Tool> {
        let order = &self.layout.buttons;
        order.names().iter().filter(|n| order.shows(n)).filter_map(|n| Tool::of(n)).filter(|t| self.has(*t)).take(FIT).collect()
    }

    pub(super) fn tool_on(&self, tool: Tool) -> bool {
        match tool {
            Tool::Quiet => self.app.dnd.get(),
            Tool::Awake => self.app.awake.borrow().as_ref().is_some_and(|a| a.on()),
            Tool::Night => crate::night::active(&self.app),
            Tool::Record => crate::gsr::status().is_some_and(|s| s.taping || s.mode == crate::gsr::Mode::Record),
            Tool::Replay => crate::gsr::status().is_some_and(|s| s.mode == crate::gsr::Mode::Replay),
            Tool::Mic => self.app.mic_muted.get().unwrap_or(false),
            _ => false,
        }
    }

    /// Whether a click on it does anything now.
    pub(super) fn tool_live(&self, tool: Tool) -> bool {
        tool != Tool::ReplaySave || self.tool_on(Tool::Replay)
    }

    pub(super) fn spans(&self) -> Vec<(Section, f64, f64)> {
        let order = &self.layout.sections;
        let shown: Vec<Section> = order.names().iter().filter(|n| order.shows(n)).filter_map(|n| Section::of(n)).collect();
        spans(&shown, self.tools().len())
    }

    /// Where `section` is and how wide, if it shows.
    pub(super) fn span(&self, section: Section) -> Option<(f64, f64)> {
        let now = App::now();
        if self.edit.shown(now) > 0.0 && let Some(slot) = self.edit.slot(Item::Section(section)).filter(|s| s.shown) {
            let r = self.slot_rect(slot, now);
            return Some((r.x, r.w));
        }
        self.spans().into_iter().find(|s| s.0 == section).map(|(_, x, w)| (x, w))
    }

    /// Nook, then the others that show in their order; all of them in the edit mode.
    pub(super) fn tabs(&self) -> Vec<(Tab, &'static str, &'static str)> {
        let order = &self.layout.tabs;
        let mut tabs = vec![TABS[0]];
        tabs.extend(order.names().iter().filter(|n| self.edit.on || order.shows(n)).filter_map(|n| TABS[1..].iter().find(|t| tab_name(t.0) == *n)));
        tabs
    }

    fn order(&self, item: Item) -> (&kit::control::Order, &'static str) {
        match item {
            Item::Tool(t) => (&self.layout.buttons, t.name()),
            Item::Section(s) => (&self.layout.sections, s.name()),
            Item::Tab(t) => (&self.layout.tabs, tab_name(t)),
        }
    }

    fn order_mut(&mut self, item: Item) -> (&mut kit::control::Order, &'static str) {
        match item {
            Item::Tool(t) => (&mut self.layout.buttons, t.name()),
            Item::Section(s) => (&mut self.layout.sections, s.name()),
            Item::Tab(t) => (&mut self.layout.tabs, tab_name(t)),
        }
    }

    fn visible(&self, item: Item) -> bool {
        let (order, name) = self.order(item);
        order.shows(name)
    }

    /// Why a click on `item` changes nothing, if it doesn't.
    fn fixed(&self, item: Item) -> Option<String> {
        match item {
            Item::Tool(_) if !self.visible(item) && self.tools().len() >= FIT => Some(format!("{FIT} fit, hide one first")),
            Item::Section(_) if self.visible(item) && kit::notch::SECTIONS.iter().filter(|s| self.layout.sections.shows(s)).count() == 1 => Some("one has to stay".into()),
            _ => None,
        }
    }

    /// Every item, whether it shows, and its place: left, top and width.
    fn places(&self) -> Vec<(Item, bool, f64, f64, f64)> {
        let top = self.body_top();
        let spans = self.spans();
        let mut places: Vec<_> = spans.iter().map(|(s, x, w)| (Item::Section(*s), true, *x, top, *w)).collect();
        let mut x = LEFT;
        for section in self.layout.sections.names().iter().filter(|n| !self.layout.sections.shows(n)).filter_map(|n| Section::of(n)) {
            places.push((Item::Section(section), false, x, top + POOL_Y, CHIP_W));
            x += CHIP_W + 8.0;
        }
        // The buttons go with their part.
        if self.visible(Item::Section(Section::Tools)) {
            let tools = self.tools();
            let w = spans.iter().find(|s| s.0 == Section::Tools).map_or(0.0, |s| s.2);
            for (i, tool) in tools.iter().enumerate() {
                let (dx, dy) = tool_place(i, tools.len(), w);
                places.push((Item::Tool(*tool), true, dx, top + dy, 44.0));
            }
            let hidden: Vec<Tool> = self.layout.buttons.names().iter().filter_map(|n| Tool::of(n)).filter(|t| self.has(*t) && !tools.contains(t)).collect();
            let pitch = pool_pitch(hidden.len(), x);
            for tool in hidden {
                places.push((Item::Tool(tool), false, x.round(), top + POOL_Y, 44.0));
                x += pitch;
            }
        }
        for ((tab, _, _), (r, _, _)) in self.tabs().iter().zip(self.tab_rects()).skip(1) {
            places.push((Item::Tab(*tab), true, r.x, r.y, r.w));
        }
        places
    }

    /// Sends every item but the one that's dragged to its place; `at_once` without a way there.
    /// One that was hidden or shown fades in at its new place.
    fn arrange(&mut self, now: i64, at_once: bool) {
        let held = self.edit.drag.as_ref().filter(|d| d.moved).map(|d| d.item);
        let mut old = std::mem::take(&mut self.edit.slots);
        for (item, shown, x, y, w) in self.places() {
            let slot = match old.iter().position(|o| o.item == item && o.shown == shown).filter(|_| !at_once) {
                Some(k) => {
                    let mut slot = old.swap_remove(k);
                    for (tween, to) in [(&mut slot.x, x), (&mut slot.y, y), (&mut slot.w, w)] {
                        if held != Some(item) && tween.target() != to {
                            tween.go(to, now, 280, motion::SETTLE);
                        }
                    }
                    slot
                }
                None => {
                    let mut fade = Tween::still(if at_once || held == Some(item) { 1.0 } else { 0.0 });
                    fade.go(1.0, now, 240, motion::STANDARD);
                    Slot { item, shown, x: Tween::still(x), y: Tween::still(y), w: Tween::still(w), fade }
                }
            };
            self.edit.slots.push(slot);
        }
    }

    /// Where a slot's item is: on its way to its place, or in the hand.
    fn slot_rect(&self, slot: &Slot, now: i64) -> Rect {
        let h = match slot.item {
            Item::Section(_) if slot.shown => PART_H,
            Item::Tab(_) => 26.0,
            _ => 44.0,
        };
        let (w, y) = (slot.w.value(now).round(), slot.y.value(now).round());
        if let Some(d) = self.edit.drag.as_ref().filter(|_| self.edit.holds(slot.item)) {
            // Tabs stay in the header.
            let y = if matches!(slot.item, Item::Tab(_)) { y } else { d.pointer.1 - d.grab.1.min(h - 8.0) };
            return Rect { x: d.pointer.0 - d.grab.0.min(w - 8.0), y, w, h };
        }
        let from = if slot.shown && matches!(slot.item, Item::Tool(_)) { self.span(Section::Tools).map_or(0.0, |s| s.0) } else { 0.0 };
        Rect { x: from + slot.x.value(now).round(), y, w, h }
    }

    /// The dragged item takes the place it's over, down among what's hidden or up in the layout;
    /// the others make way.
    fn follow_drag(&mut self, now: i64) {
        let Some((item, x, y)) = self.edit.drag.as_ref().filter(|d| d.moved).map(|d| (d.item, d.pointer.0, d.pointer.1)) else { return };
        let was = self.layout.clone();
        let top = self.body_top();
        let shown = match item {
            Item::Tool(t) => self.tools().contains(&t),
            _ => self.visible(item),
        };
        let mut shows = shown;
        if !matches!(item, Item::Tab(_)) && shown != (y < top + PART_H + MARGIN) && self.fixed(item).is_none() {
            let (order, name) = self.order_mut(item);
            order.toggle(name);
            shows = !shown;
        }
        // How many of `others` it's past, by their middles.
        let past = |others: &[(Item, f64)]| others.iter().filter(|(i, mid)| *i != item && *mid < x).count();
        let (to, seen): (usize, Vec<&'static str>) = match item {
            Item::Tool(_) => {
                let tools = self.tools();
                let (left, w) = self.spans().iter().find(|s| s.0 == Section::Tools).map_or((0.0, 0.0), |s| (s.1, s.2));
                let far = |i: &usize| {
                    let (dx, dy) = tool_place(*i, tools.len(), w);
                    (left + dx + 22.0 - x).hypot(top + dy + 22.0 - y)
                };
                ((0..tools.len()).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(0), tools.iter().map(|t| t.name()).collect())
            }
            Item::Section(_) => {
                let spans = self.spans();
                let mids: Vec<_> = spans.iter().map(|(s, at, w)| (Item::Section(*s), at + w / 2.0)).collect();
                (past(&mids), spans.iter().map(|s| s.0.name()).collect())
            }
            Item::Tab(_) => {
                let mids: Vec<_> = self.tabs().iter().zip(self.tab_rects()).skip(1).map(|(t, (r, _, _))| (Item::Tab(t.0), r.x + r.w / 2.0)).collect();
                (past(&mids), kit::notch::TABS.to_vec())
            }
        };
        if shows {
            let (order, name) = self.order_mut(item);
            order.place(name, to, &seen);
        }
        if self.layout != was {
            self.arrange(now, false);
        }
    }

    fn done_rect(&self, now: i64) -> Rect {
        let g = self.gear_rect(now);
        let w = self.text_width("Done", 13.0, Face::Text(560)).ceil() + 26.0;
        Rect { x: g.x + g.w - w, w, ..g }
    }

    fn reset_rect(&self, now: i64) -> Rect {
        let done = self.done_rect(now);
        let w = self.text_width("Reset", 13.0, Face::Text(500)).ceil() + 24.0;
        Rect { x: done.x - 8.0 - w, w, ..done }
    }

    /// The badge that hides a part, at its corner; the last one has none.
    fn hide_rect(&self, section: Section, r: &Rect) -> Option<Rect> {
        self.fixed(Item::Section(section)).is_none().then_some(Rect { x: r.x - MARGIN - 9.0, y: r.y - 11.0, w: 24.0, h: 24.0 })
    }

    pub(super) fn edit_at(&self, x: f64, y: f64, now: i64) -> Option<Hot> {
        if self.done_rect(now).contains(x, y) {
            return Some(Hot::Done);
        }
        if self.layout != Layout::default() && self.reset_rect(now).contains(x, y) {
            return Some(Hot::Reset);
        }
        if self.tab_rects().first().is_some_and(|(r, _, _)| r.contains(x, y)) {
            return Some(Hot::Tab(0));
        }
        let at = |slot: &&Slot| self.slot_rect(slot, now).contains(x, y);
        let section = |slot: &Slot| matches!(slot.item, Item::Section(_)) && slot.shown;
        // What's in a part is over it.
        if let Some(slot) = self.edit.slots.iter().filter(|s| !section(s)).find(at) {
            return Some(Hot::Item(slot.item));
        }
        self.edit.slots.iter().filter(|s| section(s)).find_map(|slot| {
            let Item::Section(part) = slot.item else { return None };
            let r = self.slot_rect(slot, now);
            if self.hide_rect(part, &r).is_some_and(|b| b.contains(x, y)) {
                return Some(Hot::Hide(part));
            }
            Rect { x: r.x - MARGIN, w: r.w + 2.0 * MARGIN, ..r }.contains(x, y).then_some(Hot::Item(slot.item))
        })
    }

    /// What a click on the pointed item does, or how all this works.
    fn hint(&self) -> String {
        match self.hot {
            Some(Hot::Hide(section)) => format!("Hide {}", Item::Section(section).look().1),
            Some(Hot::Item(item)) => {
                let shown = self.edit.slot(item).is_some_and(|s| s.shown) && self.visible(item);
                let does = match item {
                    Item::Section(_) if shown => "drag to move".into(),
                    _ => self.fixed(item).unwrap_or_else(|| if shown { "click to hide".into() } else { "click to show".into() }),
                };
                format!("{} · {does}", item.look().1)
            }
            _ => "Drag to move, click to hide or show".into(),
        }
    }

    /// The Nook tab as it is, with what the edit mode adds to it.
    pub(super) fn draw_edit(&self, s: &gtk::Snapshot, now: i64) {
        let pal = self.pal.get();
        let show = self.edit.shown(now);
        if show < 0.99 {
            s.push_opacity(1.0 - show);
            for (_, x, _) in self.spans().iter().skip(1) {
                self.divider(s, x - 14.0);
            }
            s.pop();
        }
        // What's in the hand is over the others.
        let (held, still): (Vec<&Slot>, Vec<&Slot>) = self.edit.slots.iter().partition(|slot| self.edit.holds(slot.item));
        for slot in still.iter().filter(|s| s.shown) {
            self.draw_part(s, slot, now);
        }
        s.push_opacity(show);
        self.text(s, &self.hint(), 12.5, REST, pal.ink_meta, LEFT, self.body_top() + HINT_Y, RIGHT - LEFT, pango::Alignment::Left);
        for slot in still.iter().filter(|s| !s.shown) {
            self.draw_slot(s, slot, now);
        }
        for slot in held {
            if slot.shown { self.draw_part(s, slot, now) }
            self.draw_slot(s, slot, now);
        }
        s.pop();
    }

    /// A part of the layout with what's in it, if `slot` is one.
    fn draw_part(&self, s: &gtk::Snapshot, slot: &Slot, now: i64) {
        let Item::Section(section) = slot.item else { return };
        let pal = self.pal.get();
        let show = self.edit.shown(now);
        let r = self.slot_rect(slot, now);
        let back = Rect { x: r.x - MARGIN, y: r.y - 4.0, w: r.w + 2.0 * MARGIN, h: r.h + 8.0 };
        let held = self.feel.on(Hot::Held(slot.item), self.edit.holds(slot.item), now);
        s.push_opacity(slot.fade.value(now).clamp(0.0, 1.0));
        feel::scaled(s, 1.0 + 0.015 * held, r.x + r.w / 2.0, r.y + r.h / 2.0, || {
            s.push_rounded_clip(&gsk::RoundedRect::from_rect(back.graphene(), self.corner(CARD_RADIUS, back.h)));
            if held > 0.01 {
                s.append_color(&pal.body.alpha(1.0).rgba(), &back.graphene());
            }
            s.append_color(&pal.ink_main.alpha(show * (0.04 + 0.04 * self.feel.glow(Hot::Item(slot.item), now).max(held))).rgba(), &back.graphene());
            s.pop();
            s.save();
            // They draw where the sheet has them, however far this one is dragged.
            s.translate(&graphene::Point::new(0.0, (r.y - self.body_top()) as f32));
            match section {
                Section::Media => self.draw_media(s, now),
                Section::Calendar => self.draw_calendar(s, now),
                Section::Tools => {
                    for tool in self.edit.slots.iter().filter(|t| t.shown && matches!(t.item, Item::Tool(_)) && !self.edit.holds(t.item)) {
                        self.draw_slot(s, tool, now);
                    }
                }
            }
            s.restore();
            if let Some(b) = self.hide_rect(section, &r) {
                self.badge_at(s, false, Hot::Hide(section), b.x + b.w / 2.0, b.y + b.h / 2.0, 9.0, now);
            }
        });
        s.pop();
    }

    /// What a click does, on the corner of what it does it to.
    #[allow(clippy::too_many_arguments)]
    fn badge_at(&self, s: &gtk::Snapshot, add: bool, key: Hot, cx: f64, cy: f64, r: f64, now: i64) {
        let pal = self.pal.get();
        s.push_opacity(self.edit.shown(now));
        feel::scaled(s, 1.0 + 0.12 * self.feel.glow(key, now), cx, cy, || {
            let disc = graphene::Rect::new((cx - r) as f32, (cy - r) as f32, (2.0 * r) as f32, (2.0 * r) as f32);
            s.push_rounded_clip(&gsk::RoundedRect::from_rect(disc, r as f32));
            s.append_color(&(if add { pal.accent } else { pal.ink_main }).alpha(1.0).rgba(), &disc);
            s.pop();
            self.icon(s, if add { "add" } else { "remove" }, 1.5 * r, true, if add { pal.on_accent } else { pal.body.alpha(1.0) }, cx, cy);
        });
        s.pop();
    }

    /// A button, or a part that's hidden.
    fn draw_slot(&self, s: &gtk::Snapshot, slot: &Slot, now: i64) {
        let pal = self.pal.get();
        let r = self.slot_rect(slot, now);
        let key = Hot::Item(slot.item);
        let held = self.feel.on(Hot::Held(slot.item), self.edit.holds(slot.item), now);
        let (cx, mid) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        if matches!(slot.item, Item::Tab(_)) || slot.shown && matches!(slot.item, Item::Section(_)) {
            return;
        }
        s.push_opacity(slot.fade.value(now).clamp(0.0, 1.0));
        feel::scaled(s, self.feel.scale(key, feel::TILE, now) + 0.06 * held, cx, mid, || {
            let shape = gsk::RoundedRect::from_rect(r.graphene(), self.corner(15.0, r.h));
            // Opaque, for the ones it's dragged over.
            s.push_rounded_clip(&shape);
            s.append_color(&pal.body.alpha(held).rgba(), &r.graphene());
            s.pop();
            if let Item::Tool(tool) = slot.item {
                self.draw_tool(s, tool, &r, key, self.tool_on(tool) as u8 as f64, now);
            } else {
                let (glyph, name) = slot.item.look();
                s.push_rounded_clip(&shape);
                s.append_color(&pal.ink_main.alpha(0.1 + 0.08 * self.feel.glow(key, now)).rgba(), &r.graphene());
                s.pop();
                self.icon(s, glyph, 18.0, false, pal.ink_main, r.x + 17.0, mid);
                self.text(s, name, 13.0, POINT, pal.ink_main, r.x + 30.0, mid, r.w - 32.0, pango::Alignment::Left);
            }
            self.badge_at(s, !slot.shown, key, r.x + 3.0, r.y + 3.0, 8.0, now);
        });
        s.pop();
    }

    /// A tab after Nook, in the header.
    pub(super) fn draw_edit_tab(&self, s: &gtk::Snapshot, tab: Tab, now: i64) {
        let item = Item::Tab(tab);
        let Some(slot) = self.edit.slot(item) else { return };
        let pal = self.pal.get();
        let r = self.slot_rect(slot, now);
        let key = Hot::Item(item);
        let visible = self.visible(item);
        let shown = self.feel.on(key, visible, now);
        let held = self.feel.on(Hot::Held(item), self.edit.holds(item), now);
        let mid = r.y + r.h / 2.0;
        let (glyph, name) = item.look();
        feel::scaled(s, self.feel.scale(key, feel::PILL, now) + 0.04 * held, r.x + r.w / 2.0, mid, || {
            s.push_rounded_clip(&gsk::RoundedRect::from_rect(r.graphene(), 13.0));
            s.append_color(&pal.body.alpha(held).rgba(), &r.graphene());
            s.append_color(&pal.ink_main.alpha(0.07 * self.edit.shown(now) + 0.07 * self.feel.glow(key, now)).rgba(), &r.graphene());
            s.pop();
            s.push_opacity(DIM + (1.0 - DIM) * shown);
            self.icon(s, glyph, 17.0, false, pal.ink_meta, r.x + 21.0, mid);
            self.text(s, name, 14.0, POINT, pal.ink_meta, r.x + 34.0, mid, r.w - 38.0, pango::Alignment::Left);
            s.pop();
            self.badge_at(s, !visible, key, r.x + 4.0, r.y + 4.0, 7.0, now);
        });
    }

    /// Done and Reset, where the volume, the pencil and the gear are otherwise.
    pub(super) fn draw_edit_buttons(&self, s: &gtk::Snapshot, now: i64) {
        let pal = self.pal.get();
        let center = pango::Alignment::Center;
        let (done, reset) = (self.done_rect(now), self.reset_rect(now));
        let mid = done.y + done.h / 2.0;
        feel::scaled(s, self.feel.scale(Hot::Done, feel::PILL, now), done.x + done.w / 2.0, mid, || {
            s.push_rounded_clip(&gsk::RoundedRect::from_rect(done.graphene(), 13.0));
            s.append_color(&pal.accent.rgba(), &done.graphene());
            s.append_color(&pal.on_accent.alpha(0.12 * self.feel.glow(Hot::Done, now)).rgba(), &done.graphene());
            s.pop();
            self.text(s, "Done", 13.0, Face::Text(560), pal.on_accent, done.x, mid, done.w, center);
        });
        let own = self.feel.on(Hot::Reset, self.layout != Layout::default(), now);
        if own > 0.01 {
            s.push_opacity(own);
            feel::scaled(s, self.feel.scale(Hot::Reset, feel::PILL, now), reset.x + reset.w / 2.0, mid, || {
                s.push_rounded_clip(&gsk::RoundedRect::from_rect(reset.graphene(), 13.0));
                s.append_color(&pal.ink_main.alpha(0.08 + 0.06 * self.feel.glow(Hot::Reset, now)).rgba(), &reset.graphene());
                s.pop();
                self.text(s, "Reset", 13.0, Face::Text(500), pal.ink_meta, reset.x, mid, reset.w, center);
            });
            s.pop();
        }
    }
}

impl Notch {
    /// Opens the notch in its edit mode (`digit msg notch edit`).
    pub fn show_edit(&self) {
        self.set_open(true);
        self.set_edit(true);
    }

    /// Turns the edit mode of the Nook tab on or off. While it's on, the notch stays
    /// open when the pointer leaves.
    pub(super) fn set_edit(&self, on: bool) {
        {
            let mut v = self.0.borrow_mut();
            if v.edit.on == on || !v.open {
                return;
            }
            let now = App::now();
            v.edit.on = on;
            v.edit.drag = None;
            v.edit.show.go(if on { 1.0 } else { 0.0 }, now, 240, motion::STANDARD);
            v.tuning = false;
            v.tune.set(0.0);
            if v.tab != Tab::Nook {
                v.tab = Tab::Nook;
                v.tab_fade.set(0.0);
                v.tab_fade.go(1.0, now, 240, motion::STANDARD);
            }
            v.feel.retain(|h| matches!(h, Hot::Tab(_) | Hot::Gear | Hot::Edit | Hot::Volume));
            v.hot = None;
            v.arrange(now, true);
        }
        self.refresh();
        let at = self.0.borrow().pointer;
        self.point(at);
        self.kick();
    }

    /// A press on an item may become a drag.
    pub(super) fn grab_item(&self, x: f64, y: f64) -> bool {
        let mut v = self.0.borrow_mut();
        let now = App::now();
        let Some(Hot::Item(item)) = v.hot_at(x, y, now) else { return false };
        let Some(r) = v.edit.slot(item).map(|slot| v.slot_rect(slot, now)) else { return false };
        v.edit.drag = Some(Drag { item, grab: (x - r.x, y - r.y), pointer: (x, y), moved: false });
        true
    }

    /// The pointer moved by (`dx`, `dy`) since the press at (`x`, `y`); whether that drags an item.
    pub(super) fn drag_item(&self, (x, y): (f64, f64), (dx, dy): (f64, f64)) -> bool {
        {
            let mut v = self.0.borrow_mut();
            let Some(d) = v.edit.drag.as_mut() else { return false };
            d.pointer = (x + dx, y + dy);
            d.moved |= dx.hypot(dy) > SLACK;
            if !d.moved {
                return false;
            }
            v.follow_drag(App::now());
            v.canvas.queue_draw();
        }
        self.kick();
        true
    }

    /// Lets go: what was dragged settles into its place.
    pub(super) fn drop_item(&self) {
        {
            let mut v = self.0.borrow_mut();
            let now = App::now();
            let Some(item) = v.edit.drag.as_ref().filter(|d| d.moved).map(|d| d.item) else {
                v.edit.drag = None;
                return;
            };
            let at = v.edit.slot(item).map(|slot| v.slot_rect(slot, now));
            let part = v.span(Section::Tools).map_or(0.0, |s| s.0);
            v.edit.drag = None;
            if let (Some(r), Some(slot)) = (at, v.edit.slots.iter_mut().find(|slot| slot.item == item)) {
                let from = if slot.shown && matches!(item, Item::Tool(_)) { part } else { 0.0 };
                (slot.x, slot.y) = (Tween::still(r.x - from), Tween::still(r.y));
            }
            v.arrange(now, false);
        }
        self.keep_layout();
    }

    /// A click hides a button or a tab, and shows whatever is hidden. A part that shows has its
    /// badge for that, being large enough to hit by accident.
    pub(super) fn click_item(&self, item: Item) {
        if matches!(item, Item::Section(_)) && self.0.borrow().visible(item) {
            return;
        }
        self.toggle_item(item);
    }

    /// Hides `item`, or shows it again.
    pub(super) fn toggle_item(&self, item: Item) {
        {
            let mut v = self.0.borrow_mut();
            if v.fixed(item).is_some() {
                return;
            }
            let (order, name) = v.order_mut(item);
            order.toggle(name);
            v.arrange(App::now(), false);
        }
        self.keep_layout();
    }

    /// Back to how it comes.
    pub(super) fn reset_layout(&self) {
        {
            let mut v = self.0.borrow_mut();
            v.layout = Layout::default();
            v.arrange(App::now(), false);
        }
        self.keep_layout();
    }

    fn keep_layout(&self) {
        let (app, layout) = {
            let v = self.0.borrow();
            (v.app.clone(), v.layout.clone())
        };
        if let Err(text) = kit::notch::save(&layout) {
            app.request(Peek::Note { text });
        }
        let at = self.0.borrow().pointer;
        self.point(at);
        self.0.borrow().canvas.queue_draw();
        self.kick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Section::{Calendar, Media, Tools};

    #[test]
    fn every_name_has_its_own_item() {
        for name in kit::notch::BUTTONS {
            assert_eq!(Tool::of(name).map(Tool::name), Some(name));
        }
        for name in kit::notch::SECTIONS {
            assert_eq!(Section::of(name).map(Section::name), Some(name));
        }
        for name in kit::notch::TABS {
            assert_eq!(TABS[1..].iter().filter(|t| tab_name(t.0) == name).count(), 1);
        }
    }

    #[test]
    fn as_it_comes_the_parts_are_where_they_were() {
        let calendar = LEFT + MEDIA_W + PART_GAP;
        assert_eq!(spans(&[Media, Calendar, Tools], 4), [(Media, LEFT, MEDIA_W), (Calendar, calendar, CAL_W), (Tools, calendar + CAL_W + PART_GAP, 100.0)]);
    }

    #[test]
    fn the_parts_fill_the_sheet_whichever_show() {
        for sections in [&[Media, Calendar, Tools][..], &[Tools, Media], &[Calendar, Tools], &[Calendar, Media], &[Media], &[Tools]] {
            for tools in 1..=FIT {
                let spans = spans(sections, tools);
                assert_eq!(spans.len(), sections.len());
                assert_eq!(spans.last().map(|(_, x, w)| x + w), Some(RIGHT), "{sections:?} with {tools}");
                assert!(spans.iter().all(|(_, _, w)| *w >= 100.0));
            }
        }
        // Without a button, theirs isn't there.
        assert_eq!(spans(&[Media, Tools], 0), [(Media, LEFT, RIGHT - LEFT)]);
    }

    #[test]
    fn the_buttons_stay_in_their_part() {
        for n in 1..=FIT {
            let (_, _, w) = spans(&[Media, Calendar, Tools], n)[2];
            for i in 0..n {
                let (x, y) = tool_place(i, n, w);
                assert!(x >= 0.0 && x + 44.0 <= w && y >= 0.0 && y + 44.0 <= PART_H, "{i} of {n}");
            }
        }
        // As they come, two by two.
        assert_eq!([0, 1, 2, 3].map(|i| tool_place(i, 4, 100.0)), [(2.0, 12.0), (54.0, 12.0), (2.0, 64.0), (54.0, 64.0)]);
    }

    #[test]
    fn everything_hidden_fits_in_its_row() {
        assert_eq!(pool_pitch(5, LEFT), PITCH);
        // Two parts at most, and every button.
        let (n, x) = (kit::notch::BUTTONS.len(), LEFT + 2.0 * (CHIP_W + 8.0));
        let pitch = pool_pitch(n, x);
        assert!(pitch > 44.0 && x + (n - 1) as f64 * pitch + 44.0 <= RIGHT + 0.01);
        const { assert!(10.0 + POOL_Y + 44.0 < EDIT_DEPTH) }
    }
}
