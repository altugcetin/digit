//! Where the pointer is on niri, which doesn't tell over its socket: a capture of the cursor
//! alone says so as it begins (ext-image-copy-capture, niri 26.12), and ends right after.

use crate::compositor;
use serde_json::{Value, json};
use wayland_client::protocol::{wl_output, wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::image_capture_source::v1::client::{ext_image_capture_source_v1 as source, ext_output_image_capture_source_manager_v1 as sources};
use wayland_protocols::ext::image_copy_capture::v1::client::{ext_image_copy_capture_cursor_session_v1 as cursor, ext_image_copy_capture_manager_v1 as copier};

#[derive(Default)]
struct St {
    seat: Option<wl_seat::WlSeat>,
    sources: Option<sources::ExtOutputImageCaptureSourceManagerV1>,
    copier: Option<copier::ExtImageCopyCaptureManagerV1>,
    /// The outputs and their names.
    outputs: Vec<(wl_output::WlOutput, String)>,
    /// Where the pointer is on the output with that place above, in its pixels.
    at: Vec<(usize, i32, i32)>,
}

/// The output the pointer is on, and where, from that output's top left corner. None while it's
/// hidden, too.
pub fn read() -> Option<(String, f64, f64)> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue = conn.new_event_queue::<St>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut st = St::default();
    queue.roundtrip(&mut st).ok()?;
    // What the outputs are called.
    queue.roundtrip(&mut st).ok()?;
    let (seat, sources, copier) = (st.seat.clone()?, st.sources.clone()?, st.copier.clone()?);
    let pointer = seat.get_pointer(&qh, ());
    for (i, (output, _)) in st.outputs.iter().enumerate() {
        let source = sources.create_source(output, &qh, ());
        copier.create_pointer_cursor_session(&source, &pointer, &qh, i);
        source.destroy();
    }
    queue.roundtrip(&mut st).ok()?;
    let screens = compositor::request(json!("Outputs"))?;
    st.at.iter().find_map(|&(i, x, y)| {
        let name = st.outputs.get(i)?.1.clone();
        let (x, y) = on(&screens["Outputs"][&name]["logical"], (x, y))?;
        Some((name, x, y))
    })
}

/// A point in the pixels of a screen as the compositor counts on it. None beside it, where only a
/// part of the cursor reaches over.
fn on(screen: &Value, (x, y): (i32, i32)) -> Option<(f64, f64)> {
    let scale = screen["scale"].as_f64().filter(|s| *s > 0.0)?;
    let (x, y) = (f64::from(x) / scale, f64::from(y) / scale);
    ((0.0..screen["width"].as_f64()?).contains(&x) && (0.0..screen["height"].as_f64()?).contains(&y)).then_some((x, y))
}

impl Dispatch<wl_registry::WlRegistry, ()> for St {
    fn event(s: &mut Self, r: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = e else { return };
        if interface == wl_seat::WlSeat::interface().name && s.seat.is_none() {
            s.seat = Some(r.bind(name, 1, qh, ()));
        } else if interface == wl_output::WlOutput::interface().name && version >= 4 {
            s.outputs.push((r.bind(name, 4, qh, ()), String::new()));
        } else if interface == sources::ExtOutputImageCaptureSourceManagerV1::interface().name {
            s.sources = Some(r.bind(name, 1, qh, ()));
        } else if interface == copier::ExtImageCopyCaptureManagerV1::interface().name {
            s.copier = Some(r.bind(name, 1, qh, ()));
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for St {
    fn event(s: &mut Self, o: &wl_output::WlOutput, e: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = e
            && let Some(known) = s.outputs.iter_mut().find(|k| &k.0 == o)
        {
            known.1 = name;
        }
    }
}

impl Dispatch<cursor::ExtImageCopyCaptureCursorSessionV1, usize> for St {
    fn event(s: &mut Self, _: &cursor::ExtImageCopyCaptureCursorSessionV1, e: cursor::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let cursor::Event::Position { x, y } = e {
            s.at.push((*i, x, y));
        }
    }
}

macro_rules! ignore {
    ($($t:ty),*) => {
        $(impl Dispatch<$t, ()> for St {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        })*
    };
}
ignore!(wl_seat::WlSeat, wl_pointer::WlPointer, sources::ExtOutputImageCaptureSourceManagerV1, source::ExtImageCaptureSourceV1, copier::ExtImageCopyCaptureManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_is_told_in_the_compositors_units_and_only_on_the_screen() {
        let screen = json!({ "x": 1920, "y": 0, "width": 2048, "height": 1152, "scale": 1.25 });
        assert_eq!(on(&screen, (1250, 250)), Some((1000.0, 200.0)));
        assert_eq!((on(&screen, (-3, 20)), on(&screen, (2560, 20)), on(&Value::Null, (1, 1))), (None, None, None));
    }
}
