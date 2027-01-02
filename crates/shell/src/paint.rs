use gtk::prelude::WidgetExt;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk::glib::translate::ToGlibPtr;

mod ffi {
    #[link(name = "gtk4-layer-shell")]
    unsafe extern "C" {
        pub fn gtk_layer_get_namespace(window: *mut gtk::ffi::GtkWindow) -> *const std::ffi::c_char;
    }
}

pub(crate) fn layer_namespace(window: &gtk::Window) -> Option<String> {
    // gtk4-layer-shell 1.3 can report a session-lock window as a layer
    // window. Its native state has no namespace, so never query it.
    if crate::lock::is_worker() || window.has_css_class("digit-lock") { return None; }
    // SAFETY: callers pass live layer windows, excluding lock surfaces above.
    let ptr = unsafe { ffi::gtk_layer_get_namespace(window.to_glib_none().0) };
    // SAFETY: non-null, it is the window's NUL-terminated namespace, alive while `window` is borrowed.
    if ptr.is_null() { None } else { Some(unsafe { std::ffi::CStr::from_ptr(ptr) }.to_string_lossy().into_owned()) }
}

type Draw = Box<dyn Fn(&gtk::Snapshot)>;

mod imp {
    use gtk::glib;
    use gtk::subclass::prelude::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Paint {
        pub draw: RefCell<Option<super::Draw>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Paint {
        const NAME: &'static str = "DigitPaint";
        type Type = super::Paint;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Paint {}

    impl WidgetImpl for Paint {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if let Some(draw) = self.draw.borrow().as_ref() {
                draw(snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct Paint(ObjectSubclass<imp::Paint>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Paint {
    pub fn new(w: i32, h: i32) -> Self {
        let paint: Self = glib::Object::new();
        gtk::prelude::WidgetExt::set_size_request(&paint, w, h);
        paint
    }

    pub fn present(&self) {
        self.on_draw(|s| gtk::prelude::SnapshotExt::append_color(s, &gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.004), &gtk::graphene::Rect::new(0.0, 0.0, 8192.0, 8192.0)));
    }

    pub fn on_draw(&self, draw: impl Fn(&gtk::Snapshot) + 'static) {
        *self.imp().draw.borrow_mut() = Some(Box::new(draw));
    }
}

/// Refresh open panel canvases through the palette transition, even while they are idle.
pub fn refresh_palette(until: i64) {
    use gtk::prelude::*;
    use gtk4_layer_shell::LayerShell;
    use std::cell::Cell;

    thread_local! {
        static GENERATION: Cell<u64> = const { Cell::new(0) };
    }

    let generation = GENERATION.get() + 1;
    GENERATION.set(generation);
    if crate::lock::is_worker() { return; }
    for window in gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()) {
        if !window.is_mapped() || !window.is_layer_window() {
            continue;
        }
        if !matches!(layer_namespace(&window).as_deref(), Some(
            "digit-control" | "digit-dock" | "digit-dock-menu" | "digit-layouts" |
            "digit-desktop-icons" | "digit-menu" | "digit-session" | "digit-overview" | "digit-spaces" | "digit-switcher" | "digit-wallpapers"
        )) {
            continue;
        }
        let Some(canvas) = window.child() else { continue };
        canvas.queue_draw();
        if until > crate::app::App::now() {
            canvas.add_tick_callback(move |canvas, clock| {
                if GENERATION.get() != generation || !canvas.is_mapped() {
                    return glib::ControlFlow::Break;
                }
                canvas.queue_draw();
                if clock.frame_time() < until { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }
    }
}

pub fn scrim(monitor: Option<&gtk::gdk::Monitor>, on_click: impl Fn() + 'static) -> gtk::Window {
    use gtk::prelude::*;
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Top);
    window.set_namespace(Some("digit-scrim"));
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(e, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_monitor(monitor);
    window.add_css_class("digit");
    let paint = Paint::new(-1, -1);
    paint.present();
    let click = gtk::GestureClick::new();
    click.set_button(0);
    let on_click = std::rc::Rc::new(on_click);
    click.connect_pressed(move |_, _, _, _| {
        let f = on_click.clone();
        glib::idle_add_local_once(move || f());
    });
    paint.add_controller(click);
    window.set_child(Some(&paint));
    window.present();
    window
}
