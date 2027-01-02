//! What lies on the desktop of a screen, widgets and icons, for the overview to have it on
//! every workspace: as one picture, or as it goes on moving.

use crate::paint::Paint;
use gtk::{gdk, glib, graphene, gsk, prelude::*};
use gtk4_layer_shell::{Edge, LayerShell};

const ON_IT: [&str; 2] = ["digit-desktop", "digit-desktop-icons"];

/// Where something `size` large begins on a side `room` long, held `near` that far from its start
/// and `far` from its end, if at all: in the middle where it's held on neither or both.
fn begins(size: f64, room: f64, near: Option<i32>, far: Option<i32>) -> f64 {
    match (near.map(f64::from), far.map(f64::from)) {
        (Some(near), None) => near,
        (None, Some(far)) => room - far - size,
        (near, far) => {
            let near = near.unwrap_or(0.0);
            near + (room - near - far.unwrap_or(0.0) - size) / 2.0
        }
    }
}

/// What moves on the wallpaper of `output` under its widgets.
fn effects(output: &str) -> impl Iterator<Item = Paint> {
    [crate::glow::on(output), crate::snow::on(output)].into_iter().flatten()
}

/// The widgets and the icons of `output` and the windows they're in, the oldest first: later ones lie
/// over them.
fn widgets(output: &str) -> Vec<(gtk::Window, Paint)> {
    let all = gtk::Window::toplevels().iter::<glib::Object>().flatten().filter_map(|w| w.downcast::<gtk::Window>().ok()).collect::<Vec<_>>();
    all.into_iter()
        .filter(|w| w.is_visible() && w.is_layer_window() && w.namespace().is_some_and(|n| ON_IT.contains(&n.as_str())) && w.monitor().is_some_and(|m| kit::screens::name(&m) == output))
        .filter_map(|w| Some((w.clone(), w.child().and_downcast::<Paint>()?)))
        .collect()
}

/// Has only `node` draw all of it, or its own windows again.
pub fn hand_over(output: &str, on: bool) {
    // Snow that has stopped meanwhile, for a game say, too.
    crate::snow::paint(output).into_iter().chain(crate::glow::on(output)).chain(widgets(output).into_iter().map(|w| w.1)).for_each(|p| p.hand_over(on));
}

/// The desktop of `output`, `size` large, as it is right now; None with nothing on it. When it's `live`
/// there's what moves on the wallpaper too.
pub fn node(output: &str, size: (f64, f64), live: bool) -> Option<gsk::RenderNode> {
    let s = gtk::Snapshot::new();
    if live {
        effects(output).for_each(|p| p.draw_on(&s));
    }
    for (window, paint) in widgets(output) {
        let (w, h) = (f64::from(paint.width()), f64::from(paint.height()));
        let held = |edge: Edge| window.is_anchor(edge).then(|| window.margin(edge));
        let (x, y) = (begins(w, size.0, held(Edge::Left), held(Edge::Right)), begins(h, size.1, held(Edge::Top), held(Edge::Bottom)));
        s.save();
        s.translate(&graphene::Point::new(x as f32, y as f32));
        paint.draw_on(&s);
        s.restore();
    }
    s.to_node()
}

/// The same as a picture with `scale` as many pixels, without what moves on the wallpaper.
pub fn picture(renderer: &gsk::Renderer, output: &str, size: (f64, f64), scale: i32) -> Option<gdk::Texture> {
    let s = gtk::Snapshot::new();
    s.scale(scale as f32, scale as f32);
    s.append_node(node(output, size, false)?);
    let (w, h) = (size.0 * f64::from(scale), size.1 * f64::from(scale));
    Some(renderer.render_texture(s.to_node()?, Some(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widgets_are_where_their_edges_hold_them() {
        assert_eq!(begins(300.0, 1920.0, Some(64), None), 64.0);
        assert_eq!(begins(300.0, 1920.0, None, Some(20)), 1600.0);
        assert_eq!(begins(300.0, 1920.0, None, None), 810.0);
        // All over the screen, as the icons are.
        assert_eq!(begins(1920.0, 1920.0, Some(0), Some(0)), 0.0);
    }
}
