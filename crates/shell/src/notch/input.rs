//! The notch's pointer, drag and drop handling: hover, clicks, scrubbing, the volume tuner.

use super::*;
use super::edit::Tool;

impl Notch {
    pub(super) fn hover(&self, inside: bool) {
        let (open, peek, hover) = {
            let mut v = self.0.borrow_mut();
            v.hovered = inside;
            v.leave += 1;
            v.dwell += 1;
            (v.open, v.app.peek.borrow().is_some(), v.app.prefs.borrow().hover)
        };
        if inside {
            if hover && !open && !peek {
                self.dwell();
            }
        } else {
            let generation = self.0.borrow().leave;
            let weak = Rc::downgrade(&self.0);
            glib::timeout_add_local_once(Duration::from_millis(crate::app::LEAVE_MS), move || {
                if let Some(v) = weak.upgrade() {
                    let fold = {
                        let v = v.borrow();
                        v.leave == generation && !v.hovered && !v.edit.on && v.app.prefs.borrow().notch_close == "leave"
                    };
                    if fold {
                        Notch(v).set_open(false);
                    }
                }
            });
        }
    }

    pub(super) fn dwell(&self) {
        let generation = {
            let mut v = self.0.borrow_mut();
            v.dwell += 1;
            v.dwell
        };
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(v) = weak.upgrade() {
                let open = {
                    let v = v.borrow();
                    let now = App::now();
                    let morphing = !v.float.settled(now) || !v.widen.settled(now);
                    v.dwell == generation && v.hovered && !v.open && !morphing && v.app.peek.borrow().is_none()
                };
                if open {
                    Notch(v).set_open(true);
                }
            }
        });
    }

    pub(super) fn point(&self, at: Option<(f64, f64)>) {
        let (canvas, changed, inside, was) = {
            let mut v = self.0.borrow_mut();
            v.pointer = at;
            let now = App::now();
            let inside = at.is_some_and(|(x, y)| v.over_body(x, y, now));
            let was = v.hovered;
            let changed = v.aim(now);
            if changed && v.hot == Some(Hot::Lights) {
                crate::privacy::look(&v.app);
            }
            (v.canvas.clone(), changed.then_some(v.hot.is_some_and(|h| h != Hot::Lights)), inside, was)
        };
        if inside != was {
            self.hover(inside);
        }
        if let Some(pointer) = changed {
            canvas.set_cursor_from_name(pointer.then_some("pointer"));
            self.kick();
        }
    }

    pub(super) fn press(&self, x: f64, y: f64) {
        {
            let v = self.0.borrow();
            let now = App::now();
            match v.hot_at(x, y, now) {
                // The bars are dragged, not pressed; what's on them is.
                Some(Hot::Seek | Hot::Lights) | None => return,
                Some(Hot::Volume) if v.tuning && !v.tuner(now).is_some_and(|t| t.icon.contains(x, y)) => return,
                Some(Hot::Tool(i)) if !v.tools().get(i).is_some_and(|t| v.tool_live(*t)) => return,
                Some(hot) => v.feel.press(hot, now),
            }
        }
        self.kick();
    }

    pub(super) fn release(&self) {
        self.0.borrow().feel.release(App::now());
        self.kick();
    }

    pub(super) fn switch_tab(&self, tab: Tab) {
        self.set_edit(false);
        let app = {
            let mut v = self.0.borrow_mut();
            if v.tab == tab {
                return;
            }
            v.turn(tab, App::now());
            v.scrolls = Default::default();
            // The other tab's buttons start as they are.
            v.feel.retain(|h| matches!(h, Hot::Tab(_) | Hot::Gear | Hot::Power | Hot::Edit | Hot::Volume));
            v.hot = None;
            v.app.clone()
        };
        if tab == Tab::Tray {
            crate::share::forget_senders();
            crate::share::scan(&app);
        }
        if tab == Tab::Phone {
            crate::phone::refresh(&app);
        }
        let at = self.0.borrow().pointer;
        self.point(at);
        self.kick();
    }

    pub(super) fn tool(&self, i: usize) {
        let (app, tool) = {
            let v = self.0.borrow();
            let Some(tool) = v.tools().get(i).copied() else { return };
            (v.app.clone(), tool)
        };
        match tool {
            Tool::Screenshot => {
                self.set_open(false);
                glib::timeout_add_local_once(Duration::from_millis(motion::paced(320) as u64), || {
                    glib::spawn_future_local(async {
                        let _ = gtk::gio::spawn_blocking(crate::compositor::screenshot).await;
                    });
                });
            }
            Tool::Color => {
                self.set_open(false);
                let weak = Rc::downgrade(&app);
                glib::timeout_add_local_once(Duration::from_millis(motion::paced(320) as u64), move || {
                    let argv: [&std::ffi::OsStr; 2] = ["digit-snap".as_ref(), "pick".as_ref()];
                    if gtk::gio::Subprocess::newv(&argv, gtk::gio::SubprocessFlags::STDOUT_SILENCE | gtk::gio::SubprocessFlags::STDERR_SILENCE).is_ok() {
                        return;
                    }
                    glib::spawn_future_local(async move {
                        let Ok(Some([r, g, b])) = gtk::gio::spawn_blocking(crate::compositor::pick_color).await else { return };
                        let hex = format!("#{:02X}{:02X}{:02X}", (r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8);
                        let _ = crate::child::spawn(&["wl-copy".as_ref(), hex.as_ref()], gtk::gio::SubprocessFlags::NONE);
                        if let Some(app) = weak.upgrade() {
                            app.request(crate::app::Peek::Note { text: format!("{hex} copied") });
                        }
                    });
                });
            }
            Tool::Quiet => {
                app.set_dnd(!app.dnd.get());
                app.history_changed();
            }
            Tool::Awake => {
                let on = app.awake.borrow().as_ref().is_some_and(|a| a.on());
                crate::awake::set(&app, !on);
                app.history_changed();
            }
            Tool::Night => {
                crate::night::force(&app, !crate::night::active(&app));
                app.history_changed();
            }
            Tool::Record => {
                self.set_open(false);
                crate::gsr::toggle_record(&app);
            }
            Tool::Replay => {
                self.set_open(false);
                if let Err(e) = crate::gsr::switch(&app, crate::gsr::Mode::Replay, None) {
                    crate::gsr::notify("Instant replay", &e);
                }
            }
            Tool::ReplaySave => {
                crate::gsr::save_replay(None);
            }
            Tool::Mic => audio::ask(Ask::MicFlip),
            Tool::Clipboard => {
                self.set_open(false);
                crate::launcher::clipboard(&app);
            }
            Tool::Wallpaper => {
                self.set_open(false);
                crate::picker::toggle(&app);
            }
            Tool::Lock => {
                self.set_open(false);
                crate::lock::lock(&app);
            }
        }
        self.0.borrow().canvas.queue_draw();
    }

    fn drag_enter(&self) {
        self.0.borrow_mut().dropping = true;
        if !self.is_open() {
            self.0.borrow_mut().tab = Tab::Tray;
            self.set_open(true);
        } else {
            self.switch_tab(Tab::Tray);
        }
        let app = self.0.borrow().app.clone();
        crate::share::scan(&app);
        self.kick();
    }

    /// Files are dragged to a point of the surface, most of which isn't the notch; whether they're
    /// over it.
    pub(super) fn drag_motion(&self, x: f64, y: f64) -> bool {
        let (over, was) = {
            let v = self.0.borrow();
            (v.over_body(x, y, App::now()), v.dropping)
        };
        if !over {
            self.drag_leave();
            return false;
        }
        if !was {
            self.drag_enter();
        }
        let changed = {
            let mut v = self.0.borrow_mut();
            let at = v.landing_at(x, y);
            let changed = at != v.landing;
            if changed {
                v.aim_drop(at, App::now());
            }
            changed
        };
        if changed {
            self.kick();
        }
        true
    }

    pub(super) fn drag_leave(&self) {
        {
            let mut v = self.0.borrow_mut();
            if !v.dropping {
                return;
            }
            v.dropping = false;
            v.aim_drop(None, App::now());
        }
        self.kick();
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(500), move || {
            if let Some(v) = weak.upgrade() {
                let idle = {
                    let v = v.borrow();
                    !v.hovered && !v.dropping
                };
                if idle {
                    Notch(v).set_open(false);
                }
            }
        });
    }

    pub(super) fn dropped(&self, paths: Vec<std::path::PathBuf>, landing: DropLanding) -> bool {
        let app = self.0.borrow().app.clone();
        if paths.is_empty() {
            crate::share::failed(&app, crate::share::To::Tray, "Couldn't add image");
            if !self.is_open() {
                app.request(crate::app::Peek::Note { text: "Couldn't add image".into() });
            }
            return false;
        }
        match landing {
            // One that's still at it leaves these in the tray.
            DropLanding::Device(device) if !crate::share::busy(&device.via) => crate::share::send(&app, &device, paths),
            DropLanding::Sender(sender) => crate::share::send_with(&app, &sender, paths),
            DropLanding::Files | DropLanding::Device(_) => {
                self.0.borrow_mut().rearrange(App::now(), |v| {
                    crate::tray::add(paths);
                    // They go first.
                    v.scrolls = Default::default();
                });
                self.kick();
            }
        }
        self.0.borrow().canvas.queue_draw();
        true
    }

    pub(super) fn tile_at(&self, x: f64, y: f64) -> Option<usize> {
        let v = self.0.borrow();
        if !v.open || v.tab != Tab::Tray {
            return None;
        }
        if !v.tiles_rect().contains(x, y) {
            return None;
        }
        (0..crate::tray::len()).find(|&i| v.tile_rect(i).contains(x, y) && !v.remove_rect(i).contains(x, y))
    }

    pub(super) fn set_level(&self, level: f64) {
        let app = self.0.borrow().app.clone();
        let muted = app.volume.get().is_some_and(|v| v.1);
        let level = level.clamp(0.0, 1.0);
        app.volume.set(Some((level, muted)));
        audio::ask(Ask::Level(level));
        app.history_changed();
        self.0.borrow().canvas.queue_draw();
    }

    pub(super) fn tune(&self, on: bool) {
        {
            let mut v = self.0.borrow_mut();
            if v.tuning == on {
                return;
            }
            v.tuning = on;
            let now = App::now();
            if on {
                v.tune.go(1.0, now, 380, motion::DEFAULT_SPATIAL);
            } else {
                v.tune.go(0.0, now, 200, motion::FAST_EFFECTS);
            }
        }
        let at = self.0.borrow().pointer;
        self.0.borrow_mut().hot = None;
        self.point(at);
        self.kick();
    }

    pub(super) fn wheel(&self, dy: f64) -> bool {
        let inside = {
            let v = self.0.borrow();
            let now = App::now();
            v.open && v.pointer.is_some_and(|(x, y)| v.volume_zone(now).is_some_and(|z| z.contains(x, y)))
        };
        if !inside {
            return false;
        }
        let Some((level, _)) = self.0.borrow().app.volume.get() else { return false };
        self.tune(true);
        self.set_level(level - dy * 0.02);
        true
    }

    /// Scrolling over the clock steps through the workspaces when the pill lives in the notch.
    pub(super) fn scroll_spaces_at_pointer(&self, dy: f64) -> bool {
        let over = {
            let v = self.0.borrow();
            // The pill takes the clock's place, so scrolling over the clock switches workspaces.
            v.pill_in_notch() && !v.open && v.pointer.is_some_and(|(x, y)| y <= v.header() && (x - CX).abs() <= v.centre() / 2.0)
        };
        if over {
            self.scroll_spaces(dy);
        }
        over
    }

    /// Down or right goes to the next workspace in use on this output, up or left to the previous
    /// one; it stops at either end. Touchpads add up small deltas into one step.
    pub(super) fn scroll_spaces(&self, dy: f64) {
        let v = self.0.borrow();
        let travel = v.space_scroll.get() + dy;
        if travel.abs() < 1.0 {
            v.space_scroll.set(travel);
            return;
        }
        v.space_scroll.set(0.0);
        let (list, active) = v.spaces();
        let now = App::now();
        // Steps can come faster than the compositor reports the switch: go on from the last aim.
        let from = v.space_aim.get().filter(|&(_, at)| now - at < 800_000)
            .and_then(|(id, _)| list.iter().position(|s| s.id == id))
            .unwrap_or(active);
        let Some(to) = step_space(from, list.len(), travel) else { return };
        let id = list[to].id;
        v.space_aim.set(Some((id, now)));
        glib::spawn_future_local(async move {
            let _ = gtk::gio::spawn_blocking(move || crate::compositor::focus_space(id)).await;
        });
    }

    pub(super) fn begin_drag(&self, x: f64, y: f64) -> bool {
        if self.grab_item(x, y) {
            // It's a click until it moves.
            return false;
        }
        let level = {
            let mut v = self.0.borrow_mut();
            let now = App::now();
            match v.tuner(now) {
                Some(t) if v.tuning && x >= t.track.x - 8.0 && x <= t.track.x + t.track.w + 8.0 && (y - (t.track.y + t.track.h / 2.0)).abs() <= 12.0 => {
                    v.sliding = true;
                    Some(((x - t.track.x) / t.track.w).clamp(0.0, 1.0))
                }
                _ => None,
            }
        };
        match level {
            Some(l) => {
                self.set_level(l);
                true
            }
            None => self.begin_scrub(x, y),
        }
    }

    pub(super) fn move_drag(&self, x: f64) {
        let level = {
            let v = self.0.borrow();
            if !v.sliding {
                None
            } else {
                v.tuner(App::now()).map(|t| ((x - t.track.x) / t.track.w).clamp(0.0, 1.0))
            }
        };
        match level {
            Some(l) => self.set_level(l),
            None => self.move_scrub(x),
        }
    }

    pub(super) fn end_drag(&self, x: f64) {
        let sliding = std::mem::replace(&mut self.0.borrow_mut().sliding, false);
        if sliding {
            self.move_drag_end(x);
        } else {
            self.end_scrub(x);
        }
    }

    pub(super) fn move_drag_end(&self, x: f64) {
        let level = self.0.borrow().tuner(App::now()).map(|t| ((x - t.track.x) / t.track.w).clamp(0.0, 1.0));
        if let Some(l) = level {
            self.set_level(l);
        }
        self.0.borrow().canvas.queue_draw();
    }

    pub(super) fn seek_fraction(v: &View, x: f64) -> Option<f64> {
        let p = v.player(App::now()).filter(|_| v.tab == Tab::Nook)?;
        Some(((x - p.seek.x) / p.seek.w).clamp(0.0, 1.0))
    }

    pub(super) fn begin_scrub(&self, x: f64, y: f64) -> bool {
        let mut v = self.0.borrow_mut();
        let seekable = {
            let m = v.app.media.borrow();
            m.timing == Timing::Timed && m.can_seek
        };
        let Some(p) = v.player(App::now()).filter(|_| v.tab == Tab::Nook) else { return false };
        if !v.open || v.edit.on || !seekable || !p.seek.contains(x, y) {
            return false;
        }
        v.scrub = Self::seek_fraction(&v, x);
        v.canvas.queue_draw();
        true
    }

    pub(super) fn move_scrub(&self, x: f64) {
        let mut v = self.0.borrow_mut();
        if v.scrub.is_some() {
            v.scrub = Self::seek_fraction(&v, x);
            v.canvas.queue_draw();
        }
    }

    pub(super) fn end_scrub(&self, x: f64) {
        let (app, fraction) = {
            let mut v = self.0.borrow_mut();
            if v.scrub.take().is_none() {
                return;
            }
            (v.app.clone(), Self::seek_fraction(&v, x))
        };
        if let (Some(f), Some(p)) = (fraction, app.players.borrow().as_ref()) {
            p.seek_to(f);
        }
        self.0.borrow().canvas.queue_draw();
    }

    pub(super) fn click(&self, x: f64, y: f64) {
        let outside = {
            let v = self.0.borrow();
            !v.open && !v.over_body(x, y, App::now())
        };
        if outside {
            return;
        }
        let (zone, tuner, tuning) = {
            let v = self.0.borrow();
            let now = App::now();
            (if v.open { v.volume_zone(now) } else { None }, v.tuner(now), v.tuning)
        };
        if let Some(zone) = zone.filter(|z| z.contains(x, y)) {
            if !tuning {
                self.tune(true);
                return;
            }
            if tuner.is_some_and(|t| t.icon.contains(x, y)) {
                let app = self.0.borrow().app.clone();
                if let Some((level, muted)) = app.volume.get() {
                    app.volume.set(Some((level, !muted)));
                    audio::ask(Ask::Mute(!muted));
                    app.history_changed();
                    self.0.borrow().canvas.queue_draw();
                }
            }
            let _ = zone;
            return;
        }
        if tuning && y <= self.0.borrow().header() {
            self.tune(false);
            return;
        }
        let hot = {
            let v = self.0.borrow();
            v.hot_at(x, y, App::now())
        };
        let app = self.0.borrow().app.clone();
        match hot {
            Some(Hot::CallMute) => {
                audio::ask(Ask::MicFlip);
                return;
            }
            Some(Hot::CallSwitch) => {
                {
                    let mut v = self.0.borrow_mut();
                    v.media_over_call.set(!v.media_over_call.get());
                    v.flip.set(0.0);
                    v.flip.go(1.0, App::now(), 240, motion::STANDARD);
                }
                let at = self.0.borrow().pointer;
                self.point(at);
                self.kick();
                return;
            }
            Some(Hot::CallOpen) => {
                let who = app.call.borrow().as_ref().map(|c| c.who.to_lowercase());
                self.set_open(false);
                if let Some(who) = who {
                    let apps = app.apps.clone();
                    let target = crate::compositor::windows().into_iter().find(|w| apps.display_name(&w.app_id).to_lowercase() == who || w.app_id.to_lowercase().contains(&who)).map(|w| w.id);
                    if let Some(id) = target {
                        glib::spawn_future_local(async move {
                            let _ = gtk::gio::spawn_blocking(move || crate::compositor::focus(id)).await;
                        });
                    }
                }
                return;
            }
            Some(Hot::Gear) => {
                self.set_open(false);
                crate::config::settings("overview", &app.cfg);
                return;
            }
            Some(Hot::Power) => {
                self.set_open(false);
                crate::session::toggle(&app);
                return;
            }
            Some(Hot::Edit) => {
                let on = self.0.borrow().edit.on;
                self.set_edit(!on);
                return;
            }
            Some(Hot::Done) => {
                self.set_edit(false);
                return;
            }
            Some(Hot::Reset) => {
                self.reset_layout();
                return;
            }
            Some(Hot::Item(item)) => {
                self.click_item(item);
                return;
            }
            Some(Hot::Hide(section)) => {
                self.toggle_item(edit::Item::Section(section));
                return;
            }
            Some(Hot::Tab(i)) => {
                let tab = self.0.borrow().tabs().get(i).map(|t| t.0);
                if let Some(tab) = tab {
                    self.switch_tab(tab);
                }
                return;
            }
            Some(Hot::PhoneAction(i)) => {
                if let Some(a) = crate::phone::actions().get(i) {
                    crate::phone::act(&app, a.0);
                }
                return;
            }
            Some(Hot::PhoneSwitch) => {
                crate::phone::switch(&app);
                return;
            }
            Some(Hot::PhoneDismiss(i)) => {
                if let Some(n) = crate::phone::phone().and_then(|p| p.notes.get(i).cloned()) {
                    crate::phone::dismiss(&n);
                }
                return;
            }
            Some(Hot::Tool(i)) => {
                self.tool(i);
                return;
            }
            Some(Hot::Day(i)) => {
                self.0.borrow_mut().day = i as i32 - 3;
                self.0.borrow().canvas.queue_draw();
                return;
            }
            Some(Hot::Remove(i)) => {
                self.0.borrow_mut().rearrange(App::now(), |_| crate::tray::remove(i));
                self.kick();
                let at = self.0.borrow().pointer;
                self.0.borrow_mut().hot = None;
                self.point(at);
                self.0.borrow().canvas.queue_draw();
                return;
            }
            Some(Hot::Clear) => {
                crate::tray::clear();
                let at = self.0.borrow().pointer;
                self.point(at);
                self.kick();
                self.0.borrow().canvas.queue_draw();
                return;
            }
            Some(Hot::Tile(i)) => {
                if let Some(path) = crate::tray::path(i) {
                    let uri = gtk::gio::File::for_path(path).uri();
                    let context = gtk::gio::AppLaunchContext::new();
                    crate::apps::prepare(&context);
                    let _ = gtk::gio::AppInfo::launch_default_for_uri(&uri, Some(&context));
                    self.set_open(false);
                }
                return;
            }
            Some(Hot::Device(i)) => {
                let files: Vec<std::path::PathBuf> = (0..crate::tray::len()).filter_map(crate::tray::path).collect();
                if let Some(d) = crate::share::devices().get(i).filter(|d| !self.0.borrow().sweeps.filling(&d.via)) {
                    crate::share::send(&app, d, files);
                }
                return;
            }
            Some(Hot::Sender(i)) => {
                let files: Vec<std::path::PathBuf> = (0..crate::tray::len()).filter_map(crate::tray::path).collect();
                if let Some(sender) = crate::share::senders().get(i) {
                    crate::share::send_with(&app, sender, files);
                }
                return;
            }
            _ => {}
        }
        let (app, open, action) = {
            let v = self.0.borrow();
            let action = if v.open && v.tab == Tab::Nook && !v.edit.on {
                v.player(App::now()).and_then(|p| p.controls.into_iter().find(|(r, _)| r.contains(x, y)).map(|(_, a)| a))
            } else {
                None
            };
            (v.app.clone(), v.open, action)
        };
        if let Some(action) = action {
            let cmd = match action {
                Action::Previous => media::Command::Previous,
                Action::Toggle => media::Command::PlayPause,
                Action::Next => media::Command::Next,
            };
            let players = app.players.borrow().clone();
            if let Some(p) = players {
                p.press(cmd);
            }
            return;
        }
        if open {
            if y <= app.cfg.header() && !self.0.borrow().edit.on {
                self.set_open(false);
            }
            return;
        }
        let peeking = app.peek.borrow().is_some();
        let action = {
            let v = self.0.borrow();
            match (&v.head, v.hot_at(x, y, App::now())) {
                (Head::Peek(Peek::Notification { actions, .. }), Some(Hot::Action(i))) => actions.get(i).map(|a| a.0.clone()),
                _ => None,
            }
        };
        if let Some(key) = action {
            app.dismiss(Ending::Action(key));
        } else if peeking {
            app.dismiss(Ending::Clicked);
        } else {
            self.set_open(true);
        }
    }

    pub(super) fn kick(&self) {
        let (canvas, already, over) = {
            let mut v = self.0.borrow_mut();
            let over = v.above && v.over.is_some();
            let already = v.ticking && v.tick_over == over;
            v.ticking = true;
            v.tick_over = over;
            let canvas = v.over.as_ref().filter(|_| over).map_or_else(|| v.canvas.clone(), |(_, c)| c.clone());
            (canvas, already, over)
        };
        if already {
            return;
        }
        let weak: Weak<RefCell<View>> = Rc::downgrade(&self.0);
        canvas.add_tick_callback(move |_, clock| {
            let Some(view) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let Ok(mut v) = view.try_borrow_mut() else {
                return glib::ControlFlow::Continue;
            };
            // The other surface's clock took over.
            if v.tick_over != over {
                return glib::ControlFlow::Break;
            }
            let busy = v.step(clock.frame_time());
            v.canvas.queue_draw();
            if let Some((_, c)) = &v.over {
                c.queue_draw();
            }
            if busy {
                glib::ControlFlow::Continue
            } else {
                v.ticking = false;
                glib::ControlFlow::Break
            }
        });
    }
}

/// The workspace `travel` scrolls to from position `from` of `n`, or None at either end.
fn step_space(from: usize, n: usize, travel: f64) -> Option<usize> {
    let to = if travel > 0.0 { from + 1 } else { from.checked_sub(1)? };
    (to < n).then_some(to)
}

#[cfg(test)]
mod tests {
    use super::step_space;

    #[test]
    fn scrolling_steps_one_workspace_and_stops_at_the_ends() {
        assert_eq!(step_space(1, 4, 1.0), Some(2));
        assert_eq!(step_space(1, 4, -1.0), Some(0));
        assert_eq!(step_space(3, 4, 1.0), None);
        assert_eq!(step_space(0, 4, -1.0), None);
    }
}
