//! Pictures and videos on the desktop show what's in them (see `kit::thumbs`) in place of the
//! icon of their type. Made off the main thread, they come in as they're ready.

use super::*;

/// When a file was changed (seconds, then microseconds) and its size: with another, its
/// thumbnail is another too.
pub(super) type Stamp = (u64, u32, i64);

/// How many are made at a time.
const WORKERS: usize = 2;
/// A file changed this recently may still be being written, in seconds.
const SETTLED: u64 = 2;

struct Kept {
    id: FileId,
    path: PathBuf,
    stamp: Stamp,
    px: i32,
    /// None for one that can't be made.
    texture: Option<gdk::Texture>,
}

struct Job {
    id: FileId,
    path: PathBuf,
    kind: String,
    stamp: Stamp,
    px: i32,
}

thread_local! {
    static KEPT: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
    static QUEUE: RefCell<std::collections::VecDeque<Job>> = const { RefCell::new(std::collections::VecDeque::new()) };
    static BUSY: Cell<usize> = const { Cell::new(0) };
}

/// The type of a file that has a thumbnail here.
pub(super) fn kind(info: &gio::FileInfo) -> Option<String> {
    let kind = info.attribute_string("standard::fast-content-type")?;
    (kind.starts_with("image/") || kind.starts_with("video/")).then(|| kind.to_string())
}

/// The thumbnail of `data`, `px` big, as far as it's there: one of the file before its last
/// change does until the new one is ready.
pub(super) fn have(data: &FileData, px: i32) -> Option<gdk::Texture> {
    data.media.as_ref()?;
    KEPT.with(|k| {
        let kept = k.borrow();
        let of = |k: &&Kept| k.px == px && k.texture.is_some();
        kept.iter().filter(of).find(|k| k.id == data.id && k.stamp == data.stamp).or_else(|| kept.iter().filter(of).find(|k| k.path == data.path)).and_then(|k| k.texture.clone())
    })
}

/// The thumbnail `item` shows, if it does.
pub(super) fn shown(item: &Item) -> Option<gdk::Texture> {
    item.data.media.as_ref()?;
    item.icon.clone().downcast::<gdk::Texture>().ok()
}

/// Asks for the thumbnails `files` don't have yet, and lets go of those of other files.
pub(super) fn want(files: &[FileData], px: i32) {
    KEPT.with(|k| k.borrow_mut().retain(|k| files.iter().any(|f| f.media.is_some() && (f.id == k.id || f.path == k.path))));
    QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        q.retain(|job| job.px != px);
        for f in files {
            let Some(kind) = f.media.clone().filter(|kind| kit::thumbs::wanted(kind)) else { continue };
            if !KEPT.with(|k| k.borrow().iter().any(|k| k.id == f.id && k.stamp == f.stamp && k.px == px)) {
                q.push_back(Job { id: f.id, path: f.path.clone(), kind, stamp: f.stamp, px });
            }
        }
    });
    pump();
}

fn pump() {
    while BUSY.get() < WORKERS {
        let Some(job) = QUEUE.with(|q| q.borrow_mut().pop_front()) else { return };
        BUSY.set(BUSY.get() + 1);
        glib::spawn_future_local(async move {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            if now.saturating_sub(job.stamp.0) < SETTLED {
                glib::timeout_future(Duration::from_secs(SETTLED)).await;
            }
            // Changed again meanwhile, or gone: that is asked for on its own.
            if on_desktop(&job) {
                let px = job.px;
                let made = made(&job.path, &job.kind, job.stamp, job.px).await;
                arrived(job, made.and_then(|t| framed(&t, px)));
            }
            BUSY.set(BUSY.get() - 1);
            pump();
        });
    }
}

fn on_desktop(job: &Job) -> bool {
    surfaces().iter().any(|d| d.borrow().items.iter().any(|i| i.data.id == job.id && i.data.stamp == job.stamp))
}

/// The plain thumbnail of a file, to be shown `px` big.
pub(super) async fn made(path: &Path, kind: &str, stamp: Stamp, px: i32) -> Option<gdk::Texture> {
    let (path, kind) = (path.to_path_buf(), kind.to_string());
    gio::spawn_blocking(move || kit::thumbs::make(&gio::File::for_path(&path).uri(), Some(&path), &kind, stamp.0 as i64, stamp.2, px > 128)).await.ok().flatten()
}

fn arrived(job: Job, texture: Option<gdk::Texture>) {
    KEPT.with(|k| {
        let mut kept = k.borrow_mut();
        kept.retain(|k| k.px != job.px || (k.id != job.id && k.path != job.path));
        kept.push(Kept { id: job.id, path: job.path.clone(), stamp: job.stamp, px: job.px, texture: texture.clone() });
    });
    let Some(texture) = texture else { return };
    for d in surfaces() {
        let shown = {
            let mut state = d.borrow_mut();
            let px = ICON * state.paint.scale_factor().max(1);
            let item = state.items.iter_mut().find(|i| i.data.id == job.id && i.data.stamp == job.stamp);
            item.filter(|_| px == job.px).map(|i| i.icon = texture.clone().upcast()).is_some()
        };
        if shown {
            animate(&d);
        }
    }
}

/// `picture` in an icon's square, `px` big: whole, with round corners and a soft shadow that
/// keeps it off a wallpaper of the same color. One that is clear at its corners has a shape of
/// its own, and is drawn as it is.
pub(super) fn framed(picture: &gdk::Texture, px: i32) -> Option<gdk::Texture> {
    let size = px as f64;
    let (w, h) = (picture.width().max(1) as f64, picture.height().max(1) as f64);
    let k = size * 0.94 / w.max(h);
    let (w, h) = ((w * k).round().max(1.0), (h * k).round().max(1.0));
    let clear = clear_corners(picture);
    kit::art::drawn(size, |s| {
        let area = graphene::Rect::new(((size - w) / 2.0).round() as f32, ((size - h) / 2.0).round() as f32, w as f32, h as f32);
        if clear {
            s.append_scaled_texture(picture, gtk::gsk::ScalingFilter::Trilinear, &area);
            return;
        }
        let shape = gtk::gsk::RoundedRect::from_rect(area, (size * 0.06).min(w.min(h) * 0.2) as f32);
        s.append_outset_shadow(&shape, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.35), 0.0, (size * 0.01) as f32, 0.0, (size * 0.03) as f32);
        s.push_rounded_clip(&shape);
        s.append_scaled_texture(picture, gtk::gsk::ScalingFilter::Trilinear, &area);
        s.pop();
    })
}

/// Whether any corner of `picture` can be seen through.
fn clear_corners(picture: &gdk::Texture) -> bool {
    let (w, h) = (picture.width().max(1) as usize, picture.height().max(1) as usize);
    let mut data = vec![0u8; w * h * 4];
    picture.download(&mut data, w * 4);
    [0, w - 1, (h - 1) * w, h * w - 1].into_iter().any(|at| data[at * 4 + 3] < 250)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_is_clear_at_a_corner_keeps_its_own_shape() {
        let picture = |corner: u8| {
            let mut data = vec![255u8; 4 * 4 * 4];
            data[3] = corner;
            gdk::MemoryTexture::new(4, 4, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(data), 16).upcast::<gdk::Texture>()
        };
        assert!(!clear_corners(&picture(255)) && clear_corners(&picture(0)));
    }
}
