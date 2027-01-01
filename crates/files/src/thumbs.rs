use crate::pane::{file_of, is_dir};
use gtk::{gdk, gio, glib, prelude::*};
use kit::thumbs::{cache_dir, make, wanted};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const BUDGET: usize = 40 * 1024 * 1024;
const FAILED: usize = 512;
const WORKERS: usize = 3;

struct Cache<T> {
    entries: HashMap<String, (T, usize)>,
    order: VecDeque<String>,
    bytes: usize,
}

impl<T: Clone> Cache<T> {
    fn new() -> Self { Self { entries: HashMap::new(), order: VecDeque::new(), bytes: 0 } }

    fn get(&mut self, key: &str) -> Option<T> {
        let value = self.entries.get(key)?.0.clone();
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
        Some(value)
    }

    fn insert(&mut self, key: String, value: T, bytes: usize) {
        if let Some((_, old)) = self.entries.insert(key.clone(), (value, bytes)) { self.bytes -= old; }
        self.bytes += bytes;
        self.order.retain(|k| *k != key);
        self.order.push_back(key);
    }

    fn trim(&mut self, budget: usize, visible: &HashSet<String>) {
        // Visible widgets pin their thumbnails; trim any excess when they unbind.
        let mut left = self.order.len();
        while self.bytes > budget && left > 0 {
            left -= 1;
            let Some(key) = self.order.pop_front() else { break };
            if visible.contains(&key) { self.order.push_back(key); continue; }
            if let Some((_, bytes)) = self.entries.remove(&key) { self.bytes -= bytes; }
        }
    }
}

fn trim_cache() {
    let visible = MARK.with(|m| m.borrow().values().cloned().collect());
    CACHE.with(|c| c.borrow_mut().trim(BUDGET, &visible));
}

struct Job {
    key: String,
    uri: String,
    path: Option<PathBuf>,
    ct: String,
    mtime: i64,
    size: i64,
    big: bool,
    img: glib::WeakRef<gtk::Image>,
}

thread_local! {
    static CACHE: RefCell<Cache<gdk::Texture>> = RefCell::new(Cache::new());
    static QUEUE: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    static BUSY: Cell<usize> = const { Cell::new(0) };
    static MISS: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
    static MARK: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());
}

fn policy() -> String {
    thread_local! {
        static P: RefCell<Option<(String, Instant)>> = const { RefCell::new(None) };
    }
    P.with(|p| {
        let mut p = p.borrow_mut();
        if let Some((v, t)) = p.as_ref() {
            if t.elapsed() < Duration::from_secs(5) {
                return v.clone();
            }
        }
        let v = kit::prefs::text(&kit::prefs::read(), "files_thumbnails", "local");
        *p = Some((v.clone(), Instant::now()));
        v
    })
}

fn id(img: &gtk::Image) -> usize {
    img.as_ptr() as usize
}

pub fn forget(img: &gtk::Image) {
    let id = id(img);
    MARK.with(|m| m.borrow_mut().remove(&id));
    trim_cache();
}

pub fn load(img: &gtk::Image, info: &gio::FileInfo, px: i32) {
    let image_id = id(img);
    MARK.with(|m| m.borrow_mut().remove(&image_id));
    if is_dir(info) {
        return;
    }
    let mode = policy();
    if mode == "off" {
        return;
    }
    let Some(file) = file_of(info) else { return };
    if mode == "local" && !file.is_native() {
        return;
    }
    let ct = info.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_default();
    if !wanted(&ct) {
        return;
    }
    let big = px * img.scale_factor() > 128;
    let uri = file.uri().to_string();
    let key = format!("{}{uri}", if big { "L" } else { "N" });
    MARK.with(|m| m.borrow_mut().insert(image_id, key.clone()));
    if let Some(tex) = CACHE.with(|c| c.borrow_mut().get(&key)) {
        img.set_paintable(Some(&tex));
        return;
    }
    if MISS.with(|m| m.borrow().contains(&key)) {
        return;
    }
    let job = Job {
        key,
        uri,
        path: file.path(),
        ct,
        mtime: info.modification_date_time().map(|d| d.to_unix()).unwrap_or(0),
        size: info.size(),
        big,
        img: img.downgrade(),
    };
    QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        q.push_front(job);
        q.truncate(400);
    });
    pump();
}

fn live(job: &Job) -> bool {
    job.img.upgrade().is_some_and(|i| MARK.with(|m| m.borrow().get(&id(&i)) == Some(&job.key)))
}

fn pump() {
    while BUSY.with(|b| b.get()) < WORKERS {
        let job = loop {
            let next = QUEUE.with(|q| q.borrow_mut().pop_front());
            let Some(job) = next else { return };
            if live(&job) { break job; }
        };
        BUSY.with(|b| b.set(b.get() + 1));
        let (uri, path, ct, mtime, size, big) = (job.uri.clone(), job.path.clone(), job.ct.clone(), job.mtime, job.size, job.big);
        glib::spawn_future_local(async move {
            let tex = gio::spawn_blocking(move || make(&uri, path.as_deref(), &ct, mtime, size, big)).await.ok().flatten();
            BUSY.with(|b| b.set(b.get() - 1));
            match tex {
                Some(t) => {
                    let bytes = t.width().max(0) as usize * t.height().max(0) as usize * 4;
                    CACHE.with(|c| c.borrow_mut().insert(job.key.clone(), t.clone(), bytes));
                    trim_cache();
                    if live(&job) {
                        if let Some(i) = job.img.upgrade() {
                            i.set_paintable(Some(&t));
                        }
                    }
                }
                None => {
                    MISS.with(|m| {
                        let mut m = m.borrow_mut();
                        m.retain(|k| *k != job.key);
                        m.push_back(job.key.clone());
                        while m.len() > FAILED { m.pop_front(); }
                    });
                }
            }
            pump();
        });
    }
}

// Resolve the on-disk image behind a loaded thumbnail for shell IPC.
pub fn icon(img: &gtk::Image) -> Option<gio::Icon> {
    img.paintable()?.downcast::<gdk::Texture>().ok()?;
    let key = MARK.with(|m| m.borrow().get(&id(img)).cloned())?;
    let md5 = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &key[1..])?;
    for big in if key.starts_with('L') { vec![true] } else { vec![false, true] } {
        let path = cache_dir(big).join(format!("{md5}.png"));
        if path.exists() { return Some(gio::FileIcon::new(&gio::File::for_path(path)).upcast()); }
    }
    None
}

pub fn texture_for(file: &gio::File, info: &gio::FileInfo, done: impl FnOnce(Option<gdk::Texture>) + 'static) {
    let ct = info.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_default();
    if is_dir(info) || !wanted(&ct) {
        done(None);
        return;
    }
    let (uri, path, mtime, size) = (file.uri().to_string(), file.path(), info.modification_date_time().map(|d| d.to_unix()).unwrap_or(0), info.size());
    glib::spawn_future_local(async move {
        let t = gio::spawn_blocking(move || make(&uri, path.as_deref(), &ct, mtime, size, true)).await.ok().flatten();
        done(t);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_budget_evicts_oldest_unpinned_and_accounts_replacements() {
        let mut c = Cache::new();
        c.insert("visible".into(), 1, 30);
        c.insert("old".into(), 2, 20);
        c.insert("recent".into(), 3, 10);
        c.trim(40, &HashSet::from(["visible".into()]));
        assert_eq!(c.bytes, 40);
        assert!(!c.entries.contains_key("old"));
        assert!(c.entries.contains_key("visible"));
        c.insert("recent".into(), 4, 5);
        assert_eq!(c.bytes, 35);
        c.trim(10, &HashSet::new());
        assert_eq!(c.get("recent"), Some(4));
        assert_eq!(c.bytes, 5);
    }

    #[test]
    fn visible_thumbnails_survive_until_unbound() {
        let mut c = Cache::new();
        c.insert("visible".into(), (), 50);
        c.trim(40, &HashSet::from(["visible".into()]));
        assert_eq!(c.bytes, 50);
        c.trim(40, &HashSet::new());
        assert_eq!(c.bytes, 0);
    }
}
