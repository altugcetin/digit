//! A folder's contents as a list model that stays up to date.
//!
//! GTK's DirectoryList watches its folder with moves on but drops move events: a file saved the
//! usual way (written under a temporary name, then renamed into place) never appears, and one
//! moved to the trash never leaves, until the folder is reloaded. This list handles every kind
//! of change, so the view follows the folder without F5.

use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How many entries are read before they're shown, so big folders fill in as they load.
const BATCH: i32 = 128;

pub struct Listing {
    store: gio::ListStore,
    /// The names listed, to tell at once whether an entry is already there.
    names: RefCell<std::collections::HashSet<String>>,
    attrs: String,
    file: RefCell<Option<gio::File>>,
    loading: Cell<bool>,
    error: RefCell<Option<glib::Error>>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    cancel: RefCell<Option<gio::Cancellable>>,
    /// Bumped whenever the folder changes, so late answers for an old folder are dropped.
    generation: Cell<u64>,
    loading_changed: RefCell<Vec<Box<dyn Fn()>>>,
    before_swap: RefCell<Option<Box<dyn Fn()>>>,
    /// How many of the folder before's entries still lead the list, kept showing until the new
    /// folder's are ready so the view swaps in one go instead of emptying and refilling.
    stale: Cell<u32>,
    /// The new folder's entries read while the old ones still show; `None` once swapped in.
    held: RefCell<Option<Vec<gio::FileInfo>>>,
}

/// How long the folder before stays on screen at most while the new one is read.
const SWAP_WAIT: std::time::Duration = std::time::Duration::from_millis(150);

impl Listing {
    pub fn new(attrs: &str, start: &gio::File) -> Rc<Self> {
        let l = Self::empty(attrs);
        l.set_file(Some(start));
        l
    }

    /// A listing of `dir` that starts with `entries`, read a moment ago (the folder a view was
    /// just showing), and only watches it from here on instead of reading it again.
    pub fn seeded(attrs: &str, dir: &gio::File, entries: &[gio::FileInfo]) -> Rc<Self> {
        let l = Self::empty(attrs);
        *l.file.borrow_mut() = Some(dir.clone());
        l.names.borrow_mut().extend(entries.iter().map(|i| i.name().to_string_lossy().into_owned()));
        l.store.extend_from_slice(entries);
        let cancel = gio::Cancellable::new();
        l.watch(dir, 0, &cancel);
        *l.cancel.borrow_mut() = Some(cancel);
        l
    }

    fn empty(attrs: &str) -> Rc<Self> {
        Rc::new(Self {
            store: gio::ListStore::new::<gio::FileInfo>(),
            names: RefCell::new(std::collections::HashSet::new()),
            attrs: attrs.to_string(),
            file: RefCell::new(None),
            loading: Cell::new(false),
            error: RefCell::new(None),
            monitor: RefCell::new(None),
            cancel: RefCell::new(None),
            generation: Cell::new(0),
            loading_changed: RefCell::new(Vec::new()),
            before_swap: RefCell::new(None),
            stale: Cell::new(0),
            held: RefCell::new(None),
        })
    }

    /// Follows changes to `dir` from now on, for the listing of `generation`.
    fn watch(self: &Rc<Self>, dir: &gio::File, generation: u64, cancel: &gio::Cancellable) {
        if let Ok(m) = dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, Some(cancel)) {
            let weak = Rc::downgrade(self);
            m.connect_changed(move |_, file, other, event| {
                if let Some(l) = weak.upgrade() && l.generation.get() == generation {
                    l.changed(file, other, event);
                }
            });
            *self.monitor.borrow_mut() = Some(m);
        }
    }

    /// The model to show: one `gio::FileInfo` per entry, each carrying its file under
    /// "standard::file" as GTK's DirectoryList does.
    pub fn model(&self) -> &gio::ListStore {
        &self.store
    }

    pub fn file(&self) -> Option<gio::File> {
        self.file.borrow().clone()
    }

    /// Whether the folder before still shows while this one is read.
    pub fn swapping(&self) -> bool {
        self.held.borrow().is_some()
    }

    pub fn is_loading(&self) -> bool {
        self.loading.get()
    }

    pub fn error(&self) -> Option<glib::Error> {
        self.error.borrow().clone()
    }

    pub fn n_items(&self) -> u32 {
        self.store.n_items()
    }

    /// Runs `f` each time another folder's entries are about to take the place of the ones shown.
    pub fn before_swap(&self, f: impl Fn() + 'static) {
        *self.before_swap.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_loading_notify(&self, f: impl Fn() + 'static) {
        self.loading_changed.borrow_mut().push(Box::new(f));
    }

    fn set_loading(&self, on: bool) {
        if self.loading.replace(on) != on {
            for f in self.loading_changed.borrow().iter() {
                f();
            }
        }
    }

    /// Shows `file`'s contents (or nothing), reading them afresh.
    pub fn set_file(self: &Rc<Self>, file: Option<&gio::File>) {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        if let Some(c) = self.cancel.borrow_mut().take() {
            c.cancel();
        }
        if let Some(m) = self.monitor.borrow_mut().take() {
            m.cancel();
        }
        self.error.borrow_mut().take();
        self.names.borrow_mut().clear();
        *self.file.borrow_mut() = file.cloned();
        let Some(dir) = file.cloned() else {
            self.store.remove_all();
            self.stale.set(0);
            self.held.borrow_mut().take();
            self.set_loading(false);
            return;
        };
        // What shows stays until the new folder is read, or for `SWAP_WAIT` at most.
        self.stale.set(self.store.n_items());
        *self.held.borrow_mut() = Some(Vec::new());
        // On this thread's own main context, as the reading is.
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(SWAP_WAIT).await;
            if let Some(l) = weak.upgrade() && l.generation.get() == generation {
                l.swap();
            }
        });
        let cancel = gio::Cancellable::new();
        *self.cancel.borrow_mut() = Some(cancel.clone());
        // Watch before reading, so nothing that changes meanwhile is missed.
        self.watch(&dir, generation, &cancel);
        self.set_loading(true);
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let attrs = match me.upgrade() {
                Some(l) => l.attrs.clone(),
                None => return,
            };
            let result = async {
                let e = dir.enumerate_children_future(&attrs, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT).await?;
                loop {
                    let batch = e.next_files_future(BATCH, glib::Priority::DEFAULT).await?;
                    if batch.is_empty() {
                        return Ok::<(), glib::Error>(());
                    }
                    for i in &batch {
                        i.set_attribute_object("standard::file", &dir.child(i.name()));
                    }
                    give_icons(Some(&dir), &batch).await;
                    let Some(l) = me.upgrade() else { return Ok(()) };
                    if l.generation.get() != generation {
                        return Ok(());
                    }
                    let infos: Vec<gio::FileInfo> = {
                        let mut names = l.names.borrow_mut();
                        batch
                            .into_iter()
                            // Something the watch already added while this was reading.
                            .filter(|i| names.insert(i.name().to_string_lossy().into_owned()))
                            .collect()
                    };
                    l.put(&infos);
                }
            }
            .await;
            let Some(l) = me.upgrade() else { return };
            if l.generation.get() != generation {
                return;
            }
            if let Err(e) = result {
                if !e.matches(gio::IOErrorEnum::Cancelled) {
                    *l.error.borrow_mut() = Some(e);
                }
            }
            l.swap();
            l.set_loading(false);
        });
    }

    /// Adds entries of the folder being shown: held back while the one before still shows.
    fn put(&self, infos: &[gio::FileInfo]) {
        if let Some(held) = self.held.borrow_mut().as_mut() {
            held.extend_from_slice(infos);
            return;
        }
        self.store.extend_from_slice(infos);
    }

    /// Puts the new folder's entries read so far in place of the old folder's, in one change.
    fn swap(&self) {
        let Some(held) = self.held.borrow_mut().take() else { return };
        if let Some(f) = self.before_swap.borrow().as_ref() {
            f();
        }
        self.store.splice(0, self.stale.replace(0), &held);
    }

    fn position(&self, name: &str) -> Option<u32> {
        if !self.names.borrow().contains(name) {
            return None;
        }
        // Only among the new folder's entries, never one of the old folder's still showing.
        (self.stale.get()..self.store.n_items()).find(|&i| self.store.item(i).and_downcast::<gio::FileInfo>().is_some_and(|f| f.name().to_str() == Some(name)))
    }

    fn inside(&self, file: &gio::File) -> bool {
        let dir = self.file.borrow();
        file.parent().is_some_and(|p| dir.as_ref().is_some_and(|d| d.equal(&p)))
    }

    fn changed(self: &Rc<Self>, file: &gio::File, other: Option<&gio::File>, event: gio::FileMonitorEvent) {
        use gio::FileMonitorEvent as E;
        match event {
            E::Created | E::MovedIn => self.add(file),
            E::Deleted | E::MovedOut => self.remove(file),
            E::Renamed => match other.filter(|o| self.inside(o)) {
                // Renamed in place: the entry is replaced once the new name is read, so it never
                // leaves the list in between.
                Some(to) => self.add_for(to, Some(file)),
                None => self.remove(file),
            },
            // A finished write or a new mode, owner or time: read it again.
            E::ChangesDoneHint | E::AttributeChanged => self.add(file),
            _ => {}
        }
    }

    fn remove(&self, file: &gio::File) {
        let Some(name) = file.basename().and_then(|n| n.to_str().map(str::to_string)) else { return };
        if let Some(held) = self.held.borrow_mut().as_mut() {
            let before = held.len();
            held.retain(|i| i.name().to_str() != Some(name.as_str()));
            if held.len() < before {
                self.names.borrow_mut().remove(&name);
            }
        }
        if let Some(at) = self.position(&name) {
            self.names.borrow_mut().remove(&name);
            self.store.remove(at);
        }
    }

    /// Reads `file` and puts it in the list, replacing what was there under its name.
    fn add(self: &Rc<Self>, file: &gio::File) {
        self.add_for(file, None);
    }

    /// Reads `file` and puts it in the list in place of `was` (a name it had a moment ago) or
    /// of what's there under its own name.
    fn add_for(self: &Rc<Self>, file: &gio::File, was: Option<&gio::File>) {
        if !self.inside(file) {
            return;
        }
        let was = was.and_then(|w| w.basename()).and_then(|n| n.to_str().map(str::to_string));
        let generation = self.generation.get();
        let me = Rc::downgrade(self);
        let file = file.clone();
        glib::spawn_future_local(async move {
            let Some(attrs) = me.upgrade().map(|l| l.attrs.clone()) else { return };
            let read = file.query_info_future(&attrs, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT).await;
            if let Ok(info) = &read {
                info.set_attribute_object("standard::file", &file);
                give_icons(None, std::slice::from_ref(info)).await;
            }
            let Some(l) = me.upgrade() else { return };
            if l.generation.get() != generation {
                return;
            }
            let Ok(info) = read else {
                // Gone again before it could be read: the name it left goes too.
                if let Some(w) = &was {
                    l.remove(&file.parent().map_or_else(|| file.clone(), |p| p.child(w)));
                }
                return;
            };
            let name = info.name().to_string_lossy().into_owned();
            // Read while the folder before still shows: it joins the entries held back.
            if let Some(held) = l.held.borrow_mut().as_mut() {
                held.retain(|i| i.name().to_str() != Some(name.as_str()) && i.name().to_str() != was.as_deref());
                if let Some(was) = &was {
                    l.names.borrow_mut().remove(was);
                }
                l.names.borrow_mut().insert(name);
                held.push(info);
                return;
            }
            if let Some(w) = was.as_deref().filter(|w| *w != name) && l.position(w).is_some() {
                // Already listed under the new name too (written over): that one goes.
                if let Some(dup) = l.position(&name) {
                    l.store.remove(dup);
                }
                if let Some(at) = l.position(w) {
                    l.names.borrow_mut().remove(w);
                    l.names.borrow_mut().insert(name);
                    l.store.splice(at, 1, &[info]);
                    return;
                }
            }
            match l.position(&name) {
                // A folder that only looks different keeps its entry, and with it its selection.
                Some(at) if l.store.item(at).and_downcast::<gio::FileInfo>().is_some_and(|old| same_folder(&old, &info, &attrs)) => {
                    if let Some(old) = l.store.item(at).and_downcast::<gio::FileInfo>() {
                        crate::art::give(&old, crate::art::given(&info).as_deref());
                        crate::art::refresh_given();
                    }
                }
                Some(at) => l.store.splice(at, 1, &[info]),
                None => {
                    l.names.borrow_mut().insert(name);
                    l.store.append(&info);
                }
            }
        });
    }
}

/// Reads the icons the folders among `infos` were given, on a worker.
async fn give_icons(parent: Option<&gio::File>, infos: &[gio::FileInfo]) {
    let (dirs, paths): (Vec<&gio::FileInfo>, Vec<std::path::PathBuf>) = infos
        .iter()
        .filter(|i| crate::pane::is_dir(i))
        .filter_map(|i| Some((i, crate::pane::target_of(i).filter(|f| f.is_native())?.path()?)))
        .unzip();
    if dirs.is_empty() {
        return;
    }
    let parent = parent.cloned();
    let icons = gio::spawn_blocking(move || kit::foldericon::read_all(parent.as_ref(), &paths)).await.unwrap_or_default();
    for (info, icon) in dirs.into_iter().zip(icons) {
        crate::art::give(info, icon.as_deref());
    }
}

/// Whether two readings of a folder say the same in all of `attrs`.
fn same_folder(a: &gio::FileInfo, b: &gio::FileInfo, attrs: &str) -> bool {
    crate::pane::is_dir(a)
        && crate::pane::is_dir(b)
        // Its themed icon isn't shown, and is an object of its own in each reading; its size is
        // the room its list of names takes, which isn't shown either.
        && attrs.split(',').filter(|n| !matches!(*n, "standard::icon" | "standard::size")).all(|n| a.attribute_as_string(n) == b.attribute_as_string(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs this thread's main loop until `done` holds or two seconds pass.
    fn wait(done: impl Fn() -> bool) -> bool {
        let ctx = glib::MainContext::thread_default().expect("a thread-default context");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !done() && std::time::Instant::now() < until {
            ctx.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        done()
    }

    #[test]
    fn going_to_another_folder_never_shows_an_empty_list_in_between() {
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(swaps_in_one_go).expect("thread-default context");
    }

    fn swaps_in_one_go() {
        let root = std::env::temp_dir().join(format!("digit-swap-{}", std::process::id()));
        for (dir, n) in [("a", 3), ("b", 300)] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            for i in 0..n {
                std::fs::write(root.join(dir).join(format!("{i}")), "x").unwrap();
            }
        }
        let l = Listing::new("standard::name", &gio::File::for_path(root.join("a")));
        assert!(wait(|| !l.is_loading() && l.n_items() == 3));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        l.model().connect_items_changed(move |m, _, _, _| s.borrow_mut().push(m.n_items()));
        l.set_file(Some(&gio::File::for_path(root.join("b"))));
        assert_eq!(l.n_items(), 3, "the folder before shows until the new one is read");
        assert!(wait(|| !l.is_loading()));
        assert_eq!(l.n_items(), 300);
        // Straight from the old folder to the new, never empty between; read slowly (a busy
        // machine), what was read by the deadline comes first and the rest after it.
        let seen = seen.borrow();
        assert!(!seen.is_empty() && seen.iter().all(|&n| n > 0), "never empty in between: {seen:?}");
        assert_eq!(seen.last(), Some(&300));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn files_saved_by_rename_or_moved_away_follow_the_folder() {
        // A context of its own: other tests use the default one on their threads.
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(saved_and_moved).expect("thread-default context");
    }

    fn saved_and_moved() {
        let dir = std::env::temp_dir().join(format!("digit-listing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kept.txt"), "x").unwrap();
        let away = dir.with_extension("away");
        std::fs::create_dir_all(&away).unwrap();
        let l = Listing::new("standard::name", &gio::File::for_path(&dir));
        assert!(wait(|| !l.is_loading() && l.n_items() == 1));
        // Saved the usual way: written under a temporary name, then renamed into place.
        std::fs::write(dir.join(".saved.tmp"), "x").unwrap();
        std::fs::rename(dir.join(".saved.tmp"), dir.join("saved.txt")).unwrap();
        assert!(wait(|| l.position("saved.txt").is_some() && l.position(".saved.tmp").is_none()), "renamed-in file missing");
        // Moved out of the folder, as the trash does.
        std::fs::rename(dir.join("kept.txt"), away.join("kept.txt")).unwrap();
        assert!(wait(|| l.position("kept.txt").is_none()), "moved-out file still listed");
        let names: Vec<String> = (0..l.n_items()).filter_map(|i| l.model().item(i).and_downcast::<gio::FileInfo>()).map(|f| f.name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["saved.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&away);
    }

    #[test]
    fn a_folder_given_a_color_shows_it_and_keeps_its_entry() {
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(colored).expect("thread-default context");
    }

    fn colored() {
        let root = std::env::temp_dir().join(format!("digit-listing-color-{}", std::process::id()));
        for dir in ["red", "plain"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("red/.directory"), "[Desktop Entry]\nIcon=folder-red\n").unwrap();
        let l = Listing::new(crate::pane::ATTRS, &gio::File::for_path(&root));
        assert!(wait(|| !l.is_loading() && l.n_items() == 2));
        let entry = |name: &str| l.position(name).and_then(|at| l.model().item(at)).and_downcast::<gio::FileInfo>().unwrap();
        assert_eq!(crate::art::look(&entry("red")).color, "red");
        let plain = entry("plain");
        assert_eq!(crate::art::look(&plain).color, "");
        kit::foldericon::write(&root.join("plain"), Some("folder-blue")).unwrap();
        assert!(wait(|| crate::art::look(&entry("plain")).color == "blue"), "the new color isn't shown");
        assert_eq!(entry("plain"), plain, "its entry was replaced, and its selection with it");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
