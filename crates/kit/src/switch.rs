//! The switch for what's on or off, the same in every app and in Control Center. Drawn here
//! rather than by GTK, whose own takes its size and shape from the system's theme.

use gtk::{gdk, gio, glib, prelude::*, subclass::prelude::*};
use std::cell::{Cell, OnceCell};

pub const WIDTH: f64 = 40.0;
pub const HEIGHT: f64 = 24.0;
/// Between the knob and the edge around it.
pub const INSET: f64 = 3.0;
pub const KNOB: f64 = HEIGHT - 2.0 * INSET;
/// How strongly the ink shows in the pill while it's off.
pub const OFF: f64 = 0.18;

/// A press that moves further than this drags the knob.
const SLOP: f64 = 4.0;
const MOVE_MS: i64 = 260;

mod imp {
    use super::*;
    use crate::motion::{EMPHASIZED_DECEL, Tween};

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::Switch)]
    pub struct Switch {
        #[property(get, set = Self::turn, explicit_notify)]
        active: Cell<bool>,
        /// What [`bind_switch`] knows it as. GObject may tell of a change made while telling of
        /// another only once that's over, when it's no news anymore.
        pub known: Cell<bool>,
        knob: OnceCell<gtk::Box>,
        at: Cell<Tween>,
        /// Where the knob was when a drag took it, and where it's held.
        grabbed: Cell<Option<(f64, f64)>>,
        ticking: Cell<bool>,
    }

    impl Default for Switch {
        fn default() -> Self {
            Self { active: Cell::default(), known: Cell::default(), knob: OnceCell::new(), at: Cell::new(Tween::still(0.0)), grabbed: Cell::default(), ticking: Cell::default() }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Switch {
        const NAME: &'static str = "DigitSwitch";
        type Type = super::Switch;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("digit-switch");
            klass.set_accessible_role(gtk::AccessibleRole::Switch);
            klass.set_activate_signal_from_name("activate");
            for key in [gdk::Key::space, gdk::Key::KP_Space, gdk::Key::Return, gdk::Key::ISO_Enter, gdk::Key::KP_Enter] {
                klass.add_binding_signal(key, gdk::ModifierType::empty(), "activate");
            }
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for Switch {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> = std::sync::OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("activate")
                        .run_last()
                        .action()
                        .class_handler(|args| {
                            if let Ok(s) = args[0].get::<super::Switch>() { s.set_active(!s.active()); }
                            None
                        })
                        .build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let me = self.obj();
            me.set_focusable(true);
            me.set_valign(gtk::Align::Center);
            me.update_state(&[gtk::accessible::State::Checked(gtk::AccessibleTristate::False)]);
            let knob = gtk::Box::builder().css_name("knob").can_target(false).build();
            knob.set_parent(&*me);
            let _ = self.knob.set(knob);

            let drag = gtk::GestureDrag::new();
            drag.set_button(gdk::BUTTON_PRIMARY);
            let weak = me.downgrade();
            drag.connect_drag_begin(move |g, _, _| {
                // The row or list around it doesn't answer the same press.
                g.set_state(gtk::EventSequenceState::Claimed);
                if let Some(s) = weak.upgrade() { s.grab_focus(); }
            });
            let weak = me.downgrade();
            drag.connect_drag_update(move |_, x, _| {
                if let Some(s) = weak.upgrade() { s.imp().drag(x); }
            });
            let weak = me.downgrade();
            drag.connect_drag_end(move |g, x, y| {
                let Some(s) = weak.upgrade() else { return };
                let (from, here) = (g.start_point().unwrap_or_default(), s.imp());
                let on = match here.grabbed.take() {
                    Some((_, at)) => at >= 0.5,
                    // Let go beside it, like any button.
                    None => s.active() != ((0.0..f64::from(s.width())).contains(&(from.0 + x)) && (0.0..f64::from(s.height())).contains(&(from.1 + y))),
                };
                s.set_active(on);
                here.settle();
            });
            let weak = me.downgrade();
            drag.connect_cancel(move |_, _| {
                if let Some(s) = weak.upgrade().filter(|s| s.imp().grabbed.take().is_some()) { s.imp().settle(); }
            });
            me.add_controller(drag);
        }

        fn dispose(&self) {
            if let Some(knob) = self.knob.get() { knob.unparent(); }
        }
    }

    impl WidgetImpl for Switch {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let size = if orientation == gtk::Orientation::Horizontal { WIDTH } else { HEIGHT } as i32;
            (size, size, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let Some(knob) = self.knob.get() else { return };
            // It's wider while pressed, and leans away from the edge it's at.
            let wide = knob.measure(gtk::Orientation::Horizontal, -1).1;
            let high = knob.measure(gtk::Orientation::Vertical, wide).1;
            let travel = f64::from(width - wide) - 2.0 * INSET;
            let x = INSET + travel * if self.mirrored() { 1.0 - self.place() } else { self.place() };
            let at = gtk::graphene::Point::new(x as f32, (height - high) as f32 / 2.0);
            knob.allocate(wide, high, -1, Some(gtk::gsk::Transform::new().translate(&at)));
        }

        fn unmap(&self) {
            self.parent_unmap();
            // Off the screen it has nowhere to be on its way to.
            self.grabbed.set(None);
            self.at.set(Tween::still(self.end()));
        }
    }

    impl Switch {
        fn mirrored(&self) -> bool {
            self.obj().direction() == gtk::TextDirection::Rtl
        }

        fn end(&self) -> f64 {
            f64::from(u8::from(self.active.get()))
        }

        /// How far across the knob is, from off to on.
        fn place(&self) -> f64 {
            self.grabbed.get().map_or_else(|| self.at.get().value(self.obj().frame_clock().map_or_else(glib::monotonic_time, |c| c.frame_time())), |(_, at)| at)
        }

        fn turn(&self, on: bool) {
            if self.active.replace(on) == on { return; }
            let me = self.obj();
            if on { me.set_state_flags(gtk::StateFlags::CHECKED, false) } else { me.unset_state_flags(gtk::StateFlags::CHECKED) }
            me.update_state(&[gtk::accessible::State::Checked(if on { gtk::AccessibleTristate::True } else { gtk::AccessibleTristate::False })]);
            self.settle();
            me.notify_active();
        }

        fn drag(&self, x: f64) {
            let from = match self.grabbed.get() {
                Some((from, _)) => from,
                None if x.abs() <= SLOP => return,
                None => self.place(),
            };
            let across = x / (WIDTH - KNOB - 2.0 * INSET);
            let at = from + if self.mirrored() { -across } else { across };
            self.grabbed.set(Some((from, at.clamp(0.0, 1.0))));
            self.at.set(Tween::still(at.clamp(0.0, 1.0)));
            self.obj().queue_allocate();
        }

        /// Sends the knob to the side it belongs to.
        fn settle(&self) {
            let me = self.obj();
            let mut at = self.at.get();
            let now = me.frame_clock().map_or_else(glib::monotonic_time, |c| c.frame_time());
            if me.is_mapped() { at.go(self.end(), now, MOVE_MS, EMPHASIZED_DECEL) } else { at.set(self.end()) }
            self.at.set(at);
            me.queue_allocate();
            if at.settled(now) || self.ticking.replace(true) { return; }
            me.add_tick_callback(|s, clock| {
                s.queue_allocate();
                let here = s.imp();
                if here.at.get().settled(clock.frame_time()) {
                    here.ticking.set(false);
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        }
    }
}

glib::wrapper! {
    pub struct Switch(ObjectSubclass<imp::Switch>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Switch {
    fn default() -> Self {
        Self::new()
    }
}

impl Switch {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn is_active(&self) -> bool {
        self.active()
    }

    /// Shows what already is, without asking what's bound to it to make it so.
    pub fn put(&self, on: bool) {
        self.imp().known.set(on);
        self.set_active(on);
    }
}

/// Turns `action`, one that is on or off, and shows what it is as it's turned elsewhere.
pub fn bind_action(switch: &Switch, action: &gio::Action) {
    let on = |a: &gio::Action| a.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
    let turned = action.downgrade();
    bind_switch(switch, on(action), move |want| {
        let Some(action) = turned.upgrade() else { return false };
        action.activate(None);
        on(&action) == want
    });
    let weak = switch.downgrade();
    action.connect_state_notify(move |a| {
        if let Some(s) = weak.upgrade() { s.put(on(a)); }
    });
}

/// Runs `changed` when `switch` is turned; it goes back when that says it couldn't be.
pub fn bind_switch(switch: &Switch, initial: bool, changed: impl Fn(bool) -> bool + 'static) {
    switch.put(initial);
    switch.connect_active_notify(move |s| {
        let on = s.is_active();
        if s.imp().known.replace(on) != on && !changed(on) { s.put(!on); }
    });
}

/// Its look, for [`crate::style::css`].
pub fn css(main: &str, accent: &str, on_accent: &str) -> String {
    format!(
        r#"digit-switch {{ background: alpha({main}, {OFF}); border-radius: 999px; outline: 2px solid transparent; outline-offset: 2px; transition: background-color 220ms cubic-bezier(0.2, 0, 0, 1), opacity 220ms ease; }}
digit-switch:hover {{ background: alpha({main}, 0.24); }}
digit-switch:checked {{ background: {accent}; }}
digit-switch:checked:hover {{ background: mix({accent}, #ffffff, 0.12); }}
digit-switch:focus-visible {{ outline-color: {main}; }}
digit-switch:disabled {{ opacity: 0.45; }}
digit-switch > knob {{ background: {main}; border-radius: 999px; min-width: {KNOB}px; min-height: {KNOB}px; transition: background-color 220ms cubic-bezier(0.2, 0, 0, 1), min-width 160ms cubic-bezier(0.2, 0, 0, 1); }}
digit-switch:active > knob {{ min-width: {held}px; }}
digit-switch:checked > knob {{ background: {on_accent}; }}
"#,
        held = KNOB + 4.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn a_switch_turns_reports_once_and_goes_back_when_refused() {
        if !crate::alone("switch::tests::a_switch_turns_reports_once_and_goes_back_when_refused") || gtk::init().is_err() { return; }
        let size = |s: &Switch| [gtk::Orientation::Horizontal, gtk::Orientation::Vertical].map(|o| s.measure(o, -1).1);
        let switch = Switch::new();
        assert_eq!(size(&switch), [WIDTH as i32, HEIGHT as i32]);
        let (calls, takes) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(true)));
        let (c, t) = (calls.clone(), takes.clone());
        bind_switch(&switch, true, move |_| {
            c.set(c.get() + 1);
            t.get()
        });
        assert!(switch.is_active() && switch.state_flags().contains(gtk::StateFlags::CHECKED));
        assert_eq!(calls.get(), 0, "what it starts as is no change");
        assert!(switch.activate(), "the keyboard and screen readers turn it");
        assert!(!switch.is_active() && !switch.state_flags().contains(gtk::StateFlags::CHECKED));
        assert_eq!(calls.get(), 1);
        takes.set(false);
        switch.set_active(true);
        assert!(!switch.is_active(), "refused, it goes back");
        assert_eq!(calls.get(), 2, "going back asks for nothing");
        switch.put(true);
        assert!(switch.is_active() && calls.get() == 2);
        let action = gio::SimpleAction::new_stateful("shown", None, &true.to_variant());
        let switch = Switch::new();
        bind_action(&switch, action.upcast_ref());
        assert!(switch.is_active());
        switch.set_active(false);
        assert_eq!(action.state().and_then(|s| s.get::<bool>()), Some(false));
        action.activate(None);
        assert!(switch.is_active(), "turned elsewhere, it follows");
        // The pointer: a press turns it, unless let go beside it; a drag takes the knob along.
        let switch = Switch::new();
        switch.size_allocate(&gtk::Allocation::new(0, 0, WIDTH as i32, HEIGHT as i32), -1);
        let drag = switch.observe_controllers().iter::<glib::Object>().flatten().find_map(|c| c.downcast::<gtk::GestureDrag>().ok()).unwrap();
        let press = |moves: &[f64]| {
            drag.emit_by_name::<()>("drag-begin", &[&0f64, &0f64]);
            for x in moves { drag.emit_by_name::<()>("drag-update", &[x, &0f64]); }
            drag.emit_by_name::<()>("drag-end", &[moves.last().unwrap_or(&0.0), &0f64]);
            switch.is_active()
        };
        assert!(press(&[]) && !press(&[2.0]));
        drag.emit_by_name::<()>("drag-end", &[&0f64, &90f64]);
        assert!(!switch.is_active(), "let go beside it");
        assert!(!press(&[5.0]) && !press(&[16.0, 3.0]), "short of the middle, or back again");
        assert!(press(&[16.0]) && press(&[40.0]) && press(&[-6.0]) && !press(&[-30.0]));
    }
}
