mod capture;
mod draw;
mod editor;
mod moving;
mod out;
mod select;
mod windows;

use gtk::{gdk, gio, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

pub const APP_ID: &str = "dev.digit.Snap";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Region,
    Screen,
    Window,
    Pick,
}

fn css() -> String {
    let i = kit::style::ink();
    let (main, meta, accent, on_accent) = (&i.main, &i.meta, &i.accent, &i.on_accent);
    format!(
        r#"{base}
window.snap, window.snap.background {{ background: transparent; }}
window.snap-window, window.snap-window.background {{ background: @d_base; border-radius: var(--r-card); }}
window.pin, window.pin.background {{ background: transparent; }}
.pinned {{ border-radius: var(--r-row); box-shadow: 0 10px 34px rgba(0,0,0,0.55), 0 0 0 1px alpha({main}, 0.07); margin: 18px; }}
.snapbar {{ background: alpha(@d_pop, 0.94); border-radius: 999px; padding: 5px 8px; box-shadow: 0 10px 30px rgba(0,0,0,0.5); }}
.snapbar button.ctl {{ color: {main}; min-width: 36px; min-height: 36px; }}
.snapbar, .snaphint {{ opacity: 0; transform: translateY(8px); }}
.snapbar.in, .snaphint.in {{ opacity: 1; transform: none; }}
.moves.in {{ transition: opacity 260ms cubic-bezier(0.33, 0, 0.15, 1), transform 360ms cubic-bezier(0.33, 0, 0.15, 1); }}
.moves button.ctl {{ transition: transform 200ms cubic-bezier(0.05, 0.7, 0.1, 1), background-color 160ms, color 160ms; }}
.moves button.ctl:active {{ transform: scale(0.9); transition-duration: 70ms, 160ms, 160ms; }}
.snapbar button.ctl .sym {{ font-size: 20px; }}
.snaphint {{ background: alpha(@d_pop, 0.86); color: {main}; border-radius: 999px; padding: 10px 18px; font-size: 13px; font-family: "Readex Pro", sans-serif; }}
button.ctl.act {{ color: {main}; min-width: 36px; min-height: 36px; }}
.editbar {{ padding: 8px 10px; }}
.editfoot {{ padding: 10px 14px 12px 14px; }}
.stage {{ background: mix(@d_base, @d_card, 0.35); border-radius: var(--r-row); margin: 0 10px; }}
button.toolbtn {{ background: transparent; border: none; box-shadow: none; border-radius: var(--r-ctl); min-width: 34px; min-height: 34px; padding: 0; color: {meta}; }}
button.toolbtn:hover {{ background: alpha({main}, 0.08); color: {main}; }}
button.toolbtn:checked {{ background: {accent}; color: {on_accent}; }}
button.toolbtn .sym {{ font-size: 20px; }}
button.swatch, menubutton.swatch > button {{ background: transparent; border: none; box-shadow: none; border-radius: 999px; min-width: 28px; min-height: 28px; padding: 2px; }}
button.swatch.on, button.swatch.on:hover {{ background: {accent}; }}
menubutton.swatch > button {{ color: {main}; }}
button.swatch:hover, menubutton.swatch > button:hover {{ background: alpha({main}, 0.10); }}
.bar-sep {{ background: transparent; min-width: 0; margin: 0 6px; }}
button.emoji {{ background: transparent; border: none; box-shadow: none; font-size: 24px; min-width: 44px; min-height: 44px; border-radius: var(--r-ctl); }}
button.emoji:hover {{ background: alpha({main}, 0.10); }}
button.framebtn {{ background: transparent; border: none; box-shadow: none; border-radius: var(--r-ctl); padding: 6px; }}
button.framebtn:hover {{ background: alpha({main}, 0.08); }}
menubutton.pillmenu > button {{ background: alpha({main}, 0.10); color: {main}; border-radius: 999px; padding: 6px 14px; border: none; box-shadow: none; }}
.toast {{ background: @d_raised; color: {main}; border-radius: 999px; padding: 9px 18px; box-shadow: 0 8px 24px rgba(0,0,0,0.5); }}
.countdown {{ background: alpha(@d_pop, 0.9); color: {main}; border-radius: 999px; padding: 14px 30px; font-size: 42px; font-weight: 700; font-family: "Rubik", sans-serif; }}
button.pill.accent {{ background: {accent}; color: {on_accent}; }}
"#,
        base = kit::style::css()
    )
}

fn countdown(app: &gtk::Application, secs: u32, then: impl FnOnce() + 'static) {
    if secs == 0 {
        then();
        return;
    }
    let win = gtk::Window::new();
    win.set_application(Some(app));
    win.add_css_class("snap");
    win.init_layer_shell();
    win.set_namespace(Some("digit-snap-timer"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_anchor(Edge::Top, true);
    win.set_margin(Edge::Top, 120);
    win.set_exclusive_zone(-1);
    let label = kit::ui::text(&secs.to_string(), "countdown");
    win.set_child(Some(&label));
    win.present();
    let left = std::rc::Rc::new(std::cell::Cell::new(secs));
    let then = std::cell::RefCell::new(Some(then));
    glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
        let n = left.get().saturating_sub(1);
        left.set(n);
        if n > 0 {
            label.set_text(&n.to_string());
            return glib::ControlFlow::Continue;
        }
        win.close();
        if let Some(f) = then.borrow_mut().take() {
            glib::timeout_add_local_once(std::time::Duration::from_millis(220), f);
        }
        glib::ControlFlow::Break
    });
}

fn shoot(app: &gtk::Application, mode: Mode) {
    let hold = app.hold();
    let cursor = out::prefs().cursor && mode != Mode::Pick;
    let app = app.clone();
    glib::spawn_future_local(async move {
        let _hold = hold;
        let window = (mode == Mode::Window).then(windows::focused).flatten();
        if mode == Mode::Window && window.is_none() {
            out::notify("Can't capture the focused window", "Select a region instead.", None);
            return;
        }
        let shots = match capture::grab(cursor) {
            Ok(s) => s,
            // The portal image has no reliable mapping to a particular output.
            Err(_) if window.is_some() => {
                out::notify("Can't capture the focused window", "Select a region instead.", None);
                return;
            }
            Err(_) => match capture::portal().await {
                Ok(s) => s,
                Err(e) => {
                    out::notify("Screenshot failed", &e, None);
                    return;
                }
            },
        };
        match mode {
            Mode::Region => select::open(&app, shots, false),
            Mode::Pick => select::open(&app, shots, true),
            Mode::Window => {
                if let Some((_, output, rect)) = window.filter(|w| windows::focused().as_ref() == Some(w))
                    && let Some(shot) = shots.into_iter().find(|s| s.name == output)
                    && rect.0 < shot.w as f64 && rect.1 < shot.h as f64 && rect.0 + rect.2 > 0.0 && rect.1 + rect.3 > 0.0
                {
                    finish(&app, shot, rect);
                } else {
                    out::notify("Can't capture the focused window", "The window moved or is no longer available.", None);
                }
            }
            Mode::Screen => {
                let focus = kit::wm::focused_output();
                let idx = focus.and_then(|f| shots.iter().position(|s| s.name == f)).unwrap_or(0);
                let Some(shot) = shots.into_iter().nth(idx) else { return };
                let rect = (0.0, 0.0, shot.w as f64, shot.h as f64);
                finish(&app, shot, rect);
            }
        }
    });
}

fn finish(app: &gtk::Application, shot: capture::Shot, r: windows::Rect) {
    let Some(base) = draw::Base::new(shot.data, shot.pw, shot.ph, shot.stride) else { return };
    let k = shot.pw as f64 / shot.w.max(1) as f64;
    let (px, py, pw, ph) = ((r.0 * k).round(), (r.1 * k).round(), (r.2 * k).round(), (r.3 * k).round());
    let Ok(surface) = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, pw.max(1.0) as i32, ph.max(1.0) as i32) else { return };
    if let Ok(cr) = gtk::cairo::Context::new(&surface) {
        let _ = cr.set_source_surface(&base.surface, -px, -py);
        let _ = cr.paint();
    }
    let prefs = out::prefs();
    match prefs.after.as_str() {
        "edit" => editor::open(app, surface, shot.name, r),
        _ => {
            let Some(tex) = out::texture(&surface) else { return };
            out::deliver(&tex, app, &prefs, prefs.after == "save");
        }
    }
}

kit::layer_shell_first!();

fn main() -> glib::ExitCode {
    kit::app::lean("DIGIT_SNAP_RENDERER");
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name(APP_ID);
        if let Some(display) = gdk::Display::default() {
            kit::style::live(&display, css);
        }
    });
    app.connect_command_line(|app, cmd| {
        let args: Vec<String> = cmd.arguments().iter().skip(1).filter_map(|a| a.to_str().map(str::to_string)).collect();
        if select::busy() {
            return glib::ExitCode::SUCCESS;
        }
        let mut mode = Mode::Region;
        let mut delay = 0u32;
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "screen" | "--screen" => mode = Mode::Screen,
                "window" | "--window" => mode = Mode::Window,
                "region" | "--region" => mode = Mode::Region,
                "pick" | "--pick" | "color" => mode = Mode::Pick,
                "--delay" | "-d" => {
                    delay = args.get(i + 1).and_then(|d| d.parse().ok()).unwrap_or(3).min(60);
                    i += 1;
                }
                "edit" => {
                    if let Some(f) = args.get(i + 1) {
                        let path = cmd.create_file_for_arg(f).path();
                        if !path.is_some_and(|p| editor::open_file(app, &p)) {
                            eprintln!("digit-snap: can't open {f}");
                        }
                    }
                    return glib::ExitCode::SUCCESS;
                }
                _ => {}
            }
            i += 1;
        }
        let a = app.clone();
        countdown(app, delay, move || shoot(&a, mode));
        glib::ExitCode::SUCCESS
    });
    app.run()
}
