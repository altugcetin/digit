use crate::pane::{Pane, file_of, target_of};
use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Replace,
    Both,
    Skip,
    Stop,
}

#[derive(Clone)]
pub enum Undo {
    Created(Vec<gio::File>),
    Moved(Vec<(gio::File, gio::File)>),
    Trashed(Vec<PathBuf>),
    Renamed(gio::File, String),
    /// The icons folders had been given before.
    Icons(Vec<(PathBuf, Option<String>)>),
}

#[derive(Default)]
struct Shared {
    done: u64,
    total: u64,
    now: String,
    finished: bool,
    errors: Vec<String>,
    ask: Option<String>,
    answer: Option<(Answer, bool)>,
    undo: Option<Undo>,
    refused: Vec<gio::File>,
    wrong: bool,
}

/// A password on its way to a tool, wiped when it has been used.
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(text: &str) -> Self {
        // In one allocation, so no copy is left where it grew.
        let mut line = Vec::with_capacity(text.len() + 1);
        line.extend_from_slice(text.as_bytes());
        line.push(b'\n');
        Self(line)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        kit::secret::wipe(&mut self.0);
    }
}

/// Starts `cmd` away from the terminal Files itself may belong to. A tool that asks something
/// there, as unzip does for a password, would wait for an answer nobody sees it needs.
pub fn detach(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: the child only calls setsid, which is async-signal-safe and touches no memory.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

type State = Arc<(Mutex<Shared>, Condvar)>;

pub enum Plan {
    Copy(Vec<gio::File>, gio::File),
    Move(Vec<gio::File>, gio::File),
    Pairs(Vec<(gio::File, gio::File)>),
    Trash(Vec<gio::File>),
    Delete(Vec<gio::File>),
    Run(Vec<String>, PathBuf, Option<PathBuf>),
    Extract { argv: Vec<String>, dir: PathBuf, stage: PathBuf, name: String },
    /// A tool that makes `made` in the folder `stage` of its own, which then takes the place of
    /// `out`, a name from [`claim`].
    Staged { argv: Vec<String>, cwd: PathBuf, stage: PathBuf, made: PathBuf, out: PathBuf },
    Native(Box<dyn FnOnce() -> Result<(), String> + Send>),
}

thread_local! {
    static UNDO: RefCell<Vec<Undo>> = const { RefCell::new(Vec::new()) };
    static ASKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Keeps Files running while the clipboard holds what it copied, see `keep_clipboard`.
    static KEEP: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
    static WATCHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// On Wayland a copy lives in the app it came from: Files quitting took the files it copied
/// along, and nothing was left to paste. So Files keeps running, with no window, while the
/// clipboard holds its copy, and quits once something else is copied or a cut is pasted.
fn keep_clipboard(clipboard: &gdk::Clipboard) {
    let Some(app) = gio::Application::default() else { return };
    KEEP.with(|k| *k.borrow_mut() = Some(app.hold()));
    if !WATCHED.replace(true) {
        clipboard.connect_local_notify(|c| {
            if !c.is_local() {
                KEEP.take();
            }
        });
        clipboard.connect_content_notify(|c| {
            if c.content().is_none() {
                KEEP.take();
            }
        });
    }
}

fn push_undo(u: Undo) {
    UNDO.with(|s| {
        let mut s = s.borrow_mut();
        s.push(u);
        if s.len() > 30 {
            s.remove(0);
        }
    });
}

/// Takes back the undo of making `path`, once that file is gone again by other means.
pub fn forget_made(path: &std::path::Path) {
    let gone = gio::File::for_path(path);
    UNDO.with(|s| s.borrow_mut().retain(|u| !matches!(u, Undo::Created(files) if files.len() == 1 && files[0].equal(&gone))));
}

/// What kind of file `f` is, as a content type.
pub fn content_type(f: &gio::File) -> String {
    f.query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>)
        .ok()
        .and_then(|i| i.content_type())
        .map(|c| c.to_string())
        .unwrap_or_else(|| "application/octet-stream".into())
}

/// Opens each file with its default app; a kind of file with no default asks with Digit's own Open With.
pub fn open(files: &[gio::File]) {
    let ctx = gdk::Display::default().map(|d| d.app_launch_context());
    for f in files {
        let ct = content_type(f);
        match gio::AppInfo::default_for_type(&ct, !f.is_native()) {
            Some(app) => {
                if let Err(e) = app.launch(std::slice::from_ref(f), ctx.as_ref()) {
                    crate::toast(&format!("Couldn't open: {}", e.message()));
                }
            }
            None => choose_app(&ct, vec![f.clone()]),
        }
    }
}

pub fn dropped(files: Vec<gio::File>, dest: &gio::File, copy: bool) {
    if is_trash(dest) { trash(files); return; }
    let dest = dest.clone();
    glib::spawn_future_local(async move {
        let target = dest.clone();
        let Ok((moving, copying)) = gio::spawn_blocking(move || files.into_iter().partition::<Vec<_>, _>(|f| !copy && same_fs(f, &target))).await else { return };
        if !copying.is_empty() {
            run("Copying", Plan::Copy(copying, dest.clone()));
        }
        if !moving.is_empty() {
            run("Moving", Plan::Move(moving, dest));
        }
    });
}

fn same_fs(a: &gio::File, b: &gio::File) -> bool {
    let id = |f: &gio::File| f.query_info("id::filesystem", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>).ok().and_then(|i| i.attribute_string("id::filesystem")).map(|s| s.to_string());
    match (id(a), id(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

pub fn run(label: &str, plan: Plan) {
    run_with(label, plan, None, None);
}

/// Runs `plan` as a job, and `after` once this job is over (done, failed or cancelled), whatever
/// other jobs are still going. A tool is given `password`, and `after` told whether it was wrong.
fn run_with(label: &str, plan: Plan, password: Option<Secret>, after: Option<Box<dyn FnOnce(bool)>>) {
    let mut after = after;
    let extracting = matches!(plan, Plan::Extract { .. });
    let mut seen = std::collections::HashSet::new();
    let flights = match &plan {
        Plan::Trash(files) => crate::panes().iter().flat_map(|p| p.trash_flights(files)).filter(|flight| seen.insert(flight.uri.clone())).take(3).collect(),
        _ => Vec::new(),
    };
    let state: State = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
    let cancel = gio::Cancellable::new();
    let row = crate::jobs_row(label, &cancel);
    let st = state.clone();
    let c = cancel.clone();
    std::thread::spawn(move || {
        work_with(plan, password, &st, &c, flights);
        let (m, _) = &*st;
        if let Ok(mut s) = m.lock() {
            s.finished = true;
        }
    });
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let (m, cv) = &*state;
        let Ok(mut s) = m.lock() else { return glib::ControlFlow::Break };
        if s.total > 0 {
            row.1.set_fraction((s.done as f64 / s.total as f64).clamp(0.0, 1.0));
        } else if !s.finished {
            row.1.pulse();
        }
        if !s.now.is_empty() {
            row.2.set_text(&s.now);
        }
        if let Some(q) = s.ask.take() {
            drop(s);
            let st = state.clone();
            ASKING.with(|a| a.set(true));
            conflict(&q, move |answer, all| {
                ASKING.with(|a| a.set(false));
                let (m, cv) = &*st;
                if let Ok(mut s) = m.lock() {
                    s.answer = Some((answer, all));
                }
                cv.notify_all();
            });
            let _ = cv;
            return glib::ControlFlow::Continue;
        }
        if !s.finished {
            return glib::ControlFlow::Continue;
        }
        let errors = std::mem::take(&mut s.errors);
        let undo = s.undo.take();
        let refused = std::mem::take(&mut s.refused);
        let wrong = s.wrong;
        drop(s);
        crate::jobs_done(&row.0);
        if let Some(u) = undo {
            if extracting && let Undo::Created(files) = &u && let Some(file) = files.first() {
                crate::select_later(file);
            }
            push_undo(u);
        }
        if !errors.is_empty() {
            crate::toast(&if errors.len() == 1 { errors[0].clone() } else { format!("{} (+{} more problems)", errors[0], errors.len() - 1) });
        }
        if !refused.is_empty() {
            offer_delete(refused);
        }
        crate::refresh_all();
        if let Some(after) = after.take() {
            after(wrong);
        }
        glib::ControlFlow::Break
    });
}

fn ask(st: &State, question: String) -> (Answer, bool) {
    let (m, cv) = &**st;
    let Ok(mut s) = m.lock() else { return (Answer::Stop, true) };
    s.answer = None;
    s.ask = Some(question);
    loop {
        if let Some(a) = s.answer.take() {
            return a;
        }
        s = match cv.wait_timeout(s, Duration::from_millis(250)) {
            Ok((g, _)) => g,
            Err(_) => return (Answer::Stop, true),
        };
    }
}

fn note(st: &State, f: impl FnOnce(&mut Shared)) {
    if let Ok(mut s) = st.0.lock() {
        f(&mut s);
    }
}

fn name(f: &gio::File) -> String {
    f.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_else(|| f.uri().to_string())
}

pub fn unique(dir: &gio::File, wanted: impl AsRef<std::ffi::OsStr>) -> gio::File {
    let wanted = wanted.as_ref();
    let first = dir.child(std::path::Path::new(wanted));
    if !exists(&first, None) {
        return first;
    }
    let (stem, ext) = if let Some(text) = wanted.to_str() {
        let (stem, ext) = split_ext(text);
        (std::ffi::OsString::from(stem), std::ffi::OsString::from(ext))
    } else {
        let path = std::path::Path::new(wanted);
        let mut ext = std::ffi::OsString::new();
        if let Some(e) = path.extension() {
            ext.push(".");
            ext.push(e);
        }
        (path.file_stem().unwrap_or(wanted).to_os_string(), ext)
    };
    for n in 2..10_000 {
        let mut candidate = stem.clone();
        candidate.push(format!(" ({n})"));
        candidate.push(&ext);
        let candidate = dir.child(std::path::Path::new(&candidate));
        if !exists(&candidate, None) {
            return candidate;
        }
    }
    first
}

/// [`unique`], and taken at once with an empty file: of two jobs that want one name, the second
/// gets the next. The file is the caller's to fill, or to remove when nothing comes of it.
pub fn claim(dir: &std::path::Path, wanted: &str) -> std::io::Result<PathBuf> {
    let folder = gio::File::for_path(dir);
    for _ in 0..100 {
        let path = unique(&folder, wanted).path().ok_or_else(|| std::io::Error::other("no such folder"))?;
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

async fn unique_off_thread(dir: &gio::File, wanted: String) -> gio::File {
    let (folder, name) = (dir.clone(), wanted.clone());
    gio::spawn_blocking(move || unique(&folder, &name)).await.unwrap_or_else(|_| dir.child(wanted))
}

pub fn split_ext(name: &str) -> (String, String) {
    for multi in [".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2"] {
        if name.len() > multi.len() && name.to_lowercase().ends_with(multi) {
            let at = name.len() - multi.len();
            return (name[..at].to_string(), name[at..].to_string());
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

fn measure(f: &gio::File, cancel: &gio::Cancellable) -> u64 {
    let Ok(info) = f.query_info("standard::type,standard::size", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(cancel)) else { return 0 };
    if info.file_type() != gio::FileType::Directory {
        return info.size().max(0) as u64;
    }
    let mut sum = 0;
    if let Ok(children) = f.enumerate_children("standard::name,standard::type,standard::size", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(cancel)) {
        while let Ok(Some(c)) = children.next_file(Some(cancel)) {
            let child = f.child(c.name());
            sum += if c.file_type() == gio::FileType::Directory { measure(&child, cancel) } else { c.size().max(0) as u64 };
        }
    }
    sum
}

/// Also true for a symlink whose target is gone.
fn exists(f: &gio::File, cancel: Option<&gio::Cancellable>) -> bool {
    f.query_info("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, cancel).is_ok()
}

/// The same file reached by two names: a symlink to it, or a hard link.
fn same_item(a: &gio::File, b: &gio::File, cancel: &gio::Cancellable) -> bool {
    let id = |f: &gio::File| f.query_info("id::file", gio::FileQueryInfoFlags::NONE, Some(cancel)).ok().and_then(|i| i.attribute_string("id::file"));
    matches!((id(a), id(b)), (Some(x), Some(y)) if x == y)
}

/// Every name in a folder, or the error: a partial list must never look complete.
fn children(dir: &gio::File, cancel: &gio::Cancellable) -> Result<Vec<PathBuf>, String> {
    let list = dir.enumerate_children("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(cancel)).map_err(|e| format!("{}: {}", name(dir), e.message()))?;
    let mut names = Vec::new();
    loop {
        match list.next_file(Some(cancel)) {
            Ok(Some(child)) => names.push(child.name()),
            Ok(None) => return Ok(names),
            Err(e) => return Err(format!("{}: {}", name(dir), e.message())),
        }
    }
}

/// Moves `dst` out of the way, so a failed replace can put it back.
fn set_aside(dst: &gio::File, cancel: &gio::Cancellable) -> Result<Option<gio::File>, String> {
    let aside = dst.parent().map(|p| p.child(format!(".digit-replacing-{}", glib::random_int())));
    let Some(aside) = aside else { return Err(format!("{}: can't be replaced", name(dst))) };
    let flags = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::NO_FALLBACK_FOR_MOVE;
    backup_after_move(dst.move_(&aside, flags, Some(cancel), None), dst, &aside, cancel)
}

// None means neither backend operation can keep a backup; the caller must ask first.
fn backup_after_move(result: Result<(), glib::Error>, dst: &gio::File, aside: &gio::File, cancel: &gio::Cancellable) -> Result<Option<gio::File>, String> {
    match result {
        Ok(()) => Ok(Some(aside.clone())),
        Err(e) if e.matches(gio::IOErrorEnum::NotSupported) => {
            let hidden = aside.basename().ok_or("Missing backup name")?;
            let hidden = hidden.to_str().ok_or("Backup name is not valid UTF-8")?;
            match dst.set_display_name(hidden, Some(cancel)) {
                Ok(renamed) => Ok(Some(renamed)),
                Err(e) if e.matches(gio::IOErrorEnum::NotSupported) => Ok(None),
                Err(e) => Err(format!("{}: {}", name(dst), e.message())),
            }
        }
        Err(e) => Err(format!("{}: {}", name(dst), e.message())),
    }
}

/// The outermost items of a depth-first list, so nothing is undone twice.
fn tops_of(made: &[gio::File]) -> Vec<gio::File> {
    let mut tops: Vec<gio::File> = Vec::new();
    for file in made {
        if !tops.last().is_some_and(|top| file.has_prefix(top)) {
            tops.push(file.clone());
        }
    }
    tops
}

fn is_real_dir(f: &gio::File, cancel: &gio::Cancellable) -> bool {
    f.query_file_type(gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(cancel)) == gio::FileType::Directory
}

/// Reserve the name exclusively before using OVERWRITE. Only a completed copy
/// gets to keep it, even when the job's cancellable can no longer be used.
fn copy_new(dst: &gio::File, cancel: &gio::Cancellable, copy: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let out = dst.create(gio::FileCreateFlags::NONE, Some(cancel)).map_err(|e| format!("{}: {}", name(dst), e.message()))?;
    drop(out);
    if let Err(error) = copy() {
        if let Err(cleanup) = dst.delete(gio::Cancellable::NONE)
            && !cleanup.matches(gio::IOErrorEnum::NotFound)
        {
            return Err(format!("{error}; couldn't remove {}: {}", name(dst), cleanup.message()));
        }
        return Err(error);
    }
    Ok(())
}

enum Transfer {
    Done,
    CopiedForMove,
}

struct Ctx<'a> {
    st: &'a State,
    cancel: &'a gio::Cancellable,
    policy: Option<Answer>,
    made: Vec<gio::File>,
    moved: Vec<(gio::File, gio::File)>,
    base: u64,
}

impl Ctx<'_> {
    fn decide(&mut self, dst: &gio::File) -> Answer {
        if let Some(p) = self.policy {
            return p;
        }
        let place = dst.parent().map(|p| name(&p)).unwrap_or_default();
        let (a, all) = ask(self.st, format!("“{}” already exists in “{place}”", name(dst)));
        if all || a == Answer::Stop {
            self.policy = Some(a);
        }
        a
    }

    fn replace_without_backup(&mut self, dst: &gio::File) -> Result<bool, String> {
        // A remembered conflict policy must never authorize losing the backup.
        match ask(self.st, format!("“{}” can't be kept as a backup here. If this fails, it's lost. Replace it anyway?", name(dst))).0 {
            Answer::Replace => remove_tree(dst, self.cancel).map(|()| true),
            Answer::Stop => {
                self.policy = Some(Answer::Stop);
                Err("Cancelled".into())
            }
            _ => Ok(false),
        }
    }

    fn copy_tree(&mut self, src: &gio::File, dst: &gio::File) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        if is_real_dir(src, self.cancel) {
            match dst.make_directory(Some(self.cancel)) {
                Ok(()) => self.made.push(dst.clone()),
                Err(e) if e.matches(gio::IOErrorEnum::Exists) && is_real_dir(dst, self.cancel) => {}
                Err(e) => return Err(format!("{}: {}", name(dst), e.message())),
            }
            for child in children(src, self.cancel)? {
                self.place(&src.child(&child), dst.child(&child), false)?;
            }
            return Ok(());
        }
        note(self.st, |s| s.now = name(src));
        let base = self.base;
        let st = self.st.clone();
        let mut progress = |cur: i64, _: i64| note(&st, |s| s.done = base + cur.max(0) as u64);
        let flags = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA | gio::FileCopyFlags::OVERWRITE;
        copy_new(dst, self.cancel, || {
            src.copy(dst, flags, Some(self.cancel), Some(&mut progress)).map_err(|e| format!("{}: {}", name(src), e.message()))
        })?;
        self.made.push(dst.clone());
        let size = src.query_info("standard::size", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, None::<&gio::Cancellable>).map(|i| i.size().max(0) as u64).unwrap_or(0);
        self.base += size;
        note(self.st, |s| s.done = self.base);
        Ok(())
    }

    fn place(&mut self, src: &gio::File, mut dst: gio::File, moving: bool) -> Result<(), String> {
        let mut aside = None;
        if exists(&dst, Some(self.cancel)) {
            let merge = is_real_dir(src, self.cancel) && is_real_dir(&dst, self.cancel);
            match self.decide(&dst) {
                Answer::Skip => return Ok(()),
                Answer::Stop => return Err("Cancelled".into()),
                Answer::Both => dst = unique(&dst.parent().unwrap_or_else(|| dst.clone()), dst.basename().unwrap_or_default()),
                Answer::Replace if merge && moving => return self.merge(src, &dst),
                Answer::Replace if merge => return self.copy_tree(src, &dst),
                Answer::Replace if inside(src, &dst) || same_item(src, &dst, self.cancel) => return Err(format!("“{}” can't replace itself or a folder it's in", name(src))),
                Answer::Replace => {
                    aside = set_aside(&dst, self.cancel)?;
                    if aside.is_none() && !self.replace_without_backup(&dst)? {
                        return Ok(());
                    }
                }
            }
        }
        let before = self.made.len();
        let result = self.transfer(src, &dst, moving);
        // Once the copy is complete, deleting the source may succeed only in part.
        // Never roll back the destination after that point: it may be the only copy left.
        if let Ok(Transfer::CopiedForMove) = result {
            if let Err(e) = remove_tree(src, self.cancel) {
                let backup = aside.as_ref().map(|f| format!(" Previous item kept as {}.", name(f))).unwrap_or_default();
                return Err(format!("Copied “{}” but couldn't finish removing the original: {e}.{backup}", name(src)));
            }
            self.moved.push((src.clone(), dst.clone()));
        }
        let result = result.map(|_| ());
        let Some(aside) = aside else { return result };
        let cleanup = gio::Cancellable::new();
        if result.is_ok() {
            return remove_tree(&aside, &cleanup).map_err(|e| format!("{}: {e}", name(&dst)));
        }
        self.made.truncate(before);
        let _ = remove_tree(&dst, &cleanup);
        let flags = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::NO_FALLBACK_FOR_MOVE;
        if let Err(e) = backup_after_move(aside.move_(&dst, flags, Some(&cleanup), None), &aside, &dst, &cleanup)
            .and_then(|restored| restored.ok_or_else(|| "Backup restore is unsupported".into()))
        {
            return Err(format!("{}: the old item is kept as {}: {e}", name(&dst), name(&aside)));
        }
        result
    }

    fn transfer(&mut self, src: &gio::File, dst: &gio::File, moving: bool) -> Result<Transfer, String> {
        if !moving {
            return self.copy_tree(src, dst).map(|()| Transfer::Done);
        }
        let flags = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA | gio::FileCopyFlags::NO_FALLBACK_FOR_MOVE;
        match src.move_(dst, flags, Some(self.cancel), None) {
            Ok(()) => {
                self.moved.push((src.clone(), dst.clone()));
                self.base += measure(dst, self.cancel);
                note(self.st, |s| s.done = self.base);
                return Ok(Transfer::Done);
            }
            Err(e) if e.matches(gio::IOErrorEnum::NotSupported) || e.matches(gio::IOErrorEnum::WouldRecurse) || e.matches(gio::IOErrorEnum::WouldMerge) => {}
            Err(e) => return Err(format!("{}: {}", name(src), e.message())),
        }
        self.copy_for_move(src, dst)?;
        Ok(Transfer::CopiedForMove)
    }

    fn copy_for_move(&mut self, src: &gio::File, dst: &gio::File) -> Result<(), String> {
        let before = self.made.len();
        let result = self.copy_tree(src, dst);
        if result.is_err() {
            let cleanup = gio::Cancellable::new();
            for file in tops_of(&self.made[before..]) {
                if let Err(e) = remove_tree(&file, &cleanup) {
                    return Err(format!("{}; couldn't remove {}: {e}", result.unwrap_err(), name(&file)));
                }
            }
        }
        self.made.truncate(before);
        result
    }

    /// Moves a folder's items one by one; whatever was skipped stays where it was.
    fn merge(&mut self, src: &gio::File, dst: &gio::File) -> Result<(), String> {
        for child in children(src, self.cancel)? {
            self.place(&src.child(&child), dst.child(&child), true)?;
        }
        match src.delete(Some(self.cancel)) {
            Err(e) if !e.matches(gio::IOErrorEnum::NotEmpty) => Err(format!("{}: {}", name(src), e.message())),
            _ => Ok(()),
        }
    }
}

/// Whether `f` goes in one delete, folder and all: the trash refuses to change what's inside
/// an item it holds, and deletes a whole item, on any disk, when asked to.
fn whole(f: &gio::File) -> bool {
    f.uri_scheme().as_deref() == Some("trash")
}

fn remove_tree(f: &gio::File, cancel: &gio::Cancellable) -> Result<(), String> {
    if !whole(f) && is_real_dir(f, cancel) {
        for child in children(f, cancel)? {
            remove_tree(&f.child(child), cancel)?;
        }
    }
    f.delete(Some(cancel)).map_err(|e| e.message().to_string())
}

fn inside(child: &gio::File, parent: &gio::File) -> bool {
    child.equal(parent) || child.has_prefix(parent)
}

#[cfg(test)]
fn work(plan: Plan, st: &State, cancel: &gio::Cancellable, flights: Vec<crate::pane::TrashFlight>) {
    work_with(plan, None, st, cancel, flights);
}

fn work_with(plan: Plan, password: Option<Secret>, st: &State, cancel: &gio::Cancellable, flights: Vec<crate::pane::TrashFlight>) {
    let mut ctx = Ctx { st, cancel, policy: None, made: Vec::new(), moved: Vec::new(), base: 0 };
    let mut errors = Vec::new();
    match plan {
        Plan::Copy(files, dest) | Plan::Move(files, dest) if files.is_empty() => {
            let _ = dest;
        }
        Plan::Copy(files, dest) => {
            note(st, |s| s.now = "Preparing…".into());
            let total: u64 = files.iter().map(|f| measure(f, cancel)).sum();
            note(st, |s| s.total = total.max(1));
            let mut tops = Vec::new();
            for f in files {
                if inside(&dest, &f) && !f.parent().is_some_and(|p| p.equal(&dest)) {
                    errors.push(format!("Can't copy “{}” into itself", name(&f)));
                    continue;
                }
                let dst = if f.parent().is_some_and(|p| p.equal(&dest)) { unique(&dest, f.basename().unwrap_or_default()) } else { dest.child(f.basename().unwrap_or_default()) };
                let before = ctx.made.len();
                let result = ctx.place(&f, dst, false);
                tops.extend(tops_of(&ctx.made[before..]));
                if let Err(e) = result {
                    errors.push(e);
                    if cancel.is_cancelled() || ctx.policy == Some(Answer::Stop) {
                        break;
                    }
                }
            }
            note(st, |s| s.undo = (!tops.is_empty()).then(|| Undo::Created(tops)));
        }
        Plan::Move(files, dest) => {
            note(st, |s| s.now = "Preparing…".into());
            let total: u64 = files.iter().map(|f| measure(f, cancel)).sum();
            note(st, |s| s.total = total.max(1));
            for f in files {
                if inside(&dest, &f) {
                    errors.push(format!("Can't move “{}” into itself", name(&f)));
                    continue;
                }
                if f.parent().is_some_and(|p| p.equal(&dest)) {
                    continue;
                }
                if let Err(e) = ctx.place(&f, dest.child(f.basename().unwrap_or_default()), true) {
                    errors.push(e);
                    if cancel.is_cancelled() || ctx.policy == Some(Answer::Stop) {
                        break;
                    }
                }
            }
            let moved = std::mem::take(&mut ctx.moved);
            note(st, |s| s.undo = (!moved.is_empty()).then(|| Undo::Moved(moved)));
        }
        Plan::Pairs(pairs) => {
            note(st, |s| s.total = pairs.len() as u64);
            for (i, (src, dst)) in pairs.into_iter().enumerate() {
                if cancel.is_cancelled() || ctx.policy == Some(Answer::Stop) {
                    break;
                }
                if let Some(p) = dst.parent() {
                    let _ = p.make_directory_with_parents(Some(cancel));
                }
                if let Err(e) = ctx.place(&src, dst, true) {
                    errors.push(e);
                }
                note(st, |s| s.done = i as u64 + 1);
            }
        }
        Plan::Trash(files) => {
            note(st, |s| s.total = files.len() as u64);
            let mut gone = Vec::new();
            let mut refused = Vec::new();
            for (i, f) in files.iter().enumerate() {
                note(st, |s| s.now = name(f));
                match f.trash(Some(cancel)) {
                    Ok(()) => {
                        if let Some(flight) = flights.iter().find(|flight| flight.uri == f.uri()) {
                            flight.send();
                        }
                        if let Some(p) = f.path() {
                            gone.push(p);
                        }
                    }
                    Err(e) if e.matches(gio::IOErrorEnum::NotSupported) || e.matches(gio::IOErrorEnum::PermissionDenied) => refused.push(f.clone()),
                    Err(e) => errors.push(format!("{}: {}", name(f), e.message())),
                }
                note(st, |s| s.done = i as u64 + 1);
            }
            note(st, |s| {
                s.undo = (!gone.is_empty()).then(|| Undo::Trashed(gone));
                s.refused = refused;
            });
        }
        Plan::Delete(files) => {
            note(st, |s| s.total = files.len() as u64);
            for (i, f) in files.iter().enumerate() {
                note(st, |s| s.now = name(f));
                if let Err(e) = remove_tree(f, cancel) {
                    errors.push(format!("{}: {e}", name(f)));
                }
                note(st, |s| s.done = i as u64 + 1);
            }
        }
        Plan::Native(job) => {
            note(st, |s| s.now = "Working…".into());
            if let Err(e) = job() {
                errors.push(e);
            }
        }
        Plan::Run(argv, cwd, made) => {
            if tool(&argv, &cwd, made.as_deref(), password, st, cancel, &mut errors)
                && let Some(path) = made
            {
                if std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == 0) {
                    // It says it worked, and left the claimed name as empty as it was.
                    let _ = std::fs::remove_file(&path);
                    errors.push(format!("{} made nothing", program(&argv)));
                } else {
                    note(st, |s| s.undo = Some(Undo::Created(vec![gio::File::for_path(path)])));
                }
            }
        }
        Plan::Staged { argv, cwd, stage, made, out } => {
            let placed = tool(&argv, &cwd, Some(&stage), password, st, cancel, &mut errors).then(|| std::fs::rename(&made, &out));
            if let Some(Ok(())) = placed {
                note(st, |s| s.undo = Some(Undo::Created(vec![gio::File::for_path(out)])));
            } else {
                if placed.is_some() {
                    errors.push(format!("{} couldn't make “{}”", program(&argv), out.file_name().unwrap_or_default().to_string_lossy()));
                }
                let _ = std::fs::remove_file(&out);
            }
            let _ = std::fs::remove_dir_all(&stage);
        }
        Plan::Extract { argv, dir, stage, name } => {
            if tool(&argv, &dir, Some(&stage), password, st, cancel, &mut errors) {
                match crate::unpack::finish(&dir, &stage, &name) {
                    Ok(path) => note(st, |s| s.undo = Some(Undo::Created(vec![gio::File::for_path(path)]))),
                    Err(e) => errors.push(format!("Extracted to {}: {e}", stage.display())),
                }
            } else {
                // A spawn failure leaves the empty directory we made before launching.
                let _ = std::fs::remove_dir(stage);
            }
        }
    }
    if cancel.is_cancelled() {
        errors.retain(|e| e != "Cancelled");
    }
    note(st, |s| s.errors = errors);
}

fn offer_delete(files: Vec<gio::File>) {
    let n = files.len();
    let title = if n == 1 { format!("“{}” can't go to the trash", name(&files[0])) } else { format!("{n} items can't go to the trash") };
    kit::ui::ask(crate::window().as_ref(), &title, "This location has no trash. Delete permanently instead? This can't be undone.", "Cancel", "Delete Permanently", "danger", move || run("Deleting", Plan::Delete(files)));
}

pub fn trash(files: Vec<gio::File>) {
    if files.is_empty() {
        return;
    }
    run("Moving to trash", Plan::Trash(files));
}

pub fn delete(files: Vec<gio::File>) {
    if files.is_empty() {
        return;
    }
    let n = files.len();
    let title = if n == 1 { format!("Delete “{}” permanently?", name(&files[0])) } else { format!("Delete {n} items permanently?") };
    kit::ui::ask(crate::window().as_ref(), &title, "They won't go to the trash and can't be recovered.", "Cancel", "Delete", "danger", move || run("Deleting", Plan::Delete(files)));
}

pub fn restore(infos: Vec<gio::FileInfo>) {
    let pairs: Vec<(gio::File, gio::File)> = infos
        .iter()
        .filter_map(|i| {
            let src = file_of(i)?;
            let orig = kit::trash::original_path(i)?;
            Some((src, gio::File::for_path(orig)))
        })
        .collect();
    if !pairs.is_empty() {
        run("Restoring", Plan::Pairs(pairs));
    }
}

pub fn empty_trash() {
    kit::ui::ask(crate::window().as_ref(), "Empty the trash?", "Everything in the trash will be deleted permanently.", "Cancel", "Empty Trash", "danger", || {
        let trash = gio::File::for_uri("trash:///");
        let mut items = Vec::new();
        if let Ok(e) = trash.enumerate_children("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, None::<&gio::Cancellable>) {
            while let Ok(Some(c)) = e.next_file(None::<&gio::Cancellable>) {
                items.push(trash.child(c.name()));
            }
        }
        if !items.is_empty() {
            run("Emptying trash", Plan::Delete(items));
        }
    });
}

/// Runs a tool to its end, giving it `password` if it has one to read.
fn tool(argv: &[String], cwd: &std::path::Path, made: Option<&std::path::Path>, password: Option<Secret>, st: &State, cancel: &gio::Cancellable, errors: &mut Vec<String>) -> bool {
    use std::process::Stdio;
    let name = program(argv);
    note(st, |s| s.now = name.clone());
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(cwd).stdin(if password.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::null()).stderr(Stdio::piped());
    detach(&mut cmd);
    let unmake = || {
        if let Some(m) = made {
            let _ = remove_tree(&gio::File::for_path(m), &gio::Cancellable::new());
        }
        false
    };
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            errors.push(format!("{name}: {e}"));
            return unmake();
        }
    };
    // Read while it runs: a full pipe would stop the tool for good.
    let complaint = child.stderr.take().map(|e| std::thread::spawn(move || complaint(e)));
    let locked = password.is_some();
    if let (Some(password), Some(mut stdin)) = (password, child.stdin.take()) {
        use std::io::Write;
        let _ = stdin.write_all(&password.0);
    }
    loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return unmake();
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return true,
            Ok(Some(_)) => {
                let (last, wrong) = complaint.and_then(|c| c.join().ok()).unwrap_or_default();
                if locked && wrong {
                    note(st, |s| s.wrong = true);
                } else {
                    errors.push(last.map_or_else(|| format!("{name} failed"), plainly));
                }
                // What a tool that gave up had begun writing (often nothing yet: an empty
                // file) goes, as on a cancel. It is always a new name this job claimed, never
                // something that was there.
                return unmake();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(80)),
            Err(e) => {
                errors.push(e.to_string());
                return false;
            }
        }
    }
}

fn program(argv: &[String]) -> String {
    let real = if argv.first().is_some_and(|a| a == "bwrap") { argv.iter().skip_while(|w| *w != "--").nth(1) } else { argv.first() };
    real.map(|p| std::path::Path::new(p).file_name().map_or_else(|| p.clone(), |n| n.to_string_lossy().into_owned())).unwrap_or_default()
}

/// What a tool said last, and whether it ever said its password was wrong.
fn complaint(stream: impl std::io::Read) -> (Option<String>, bool) {
    use std::io::BufRead;
    let lines = std::io::BufReader::new(stream).split(b'\n').map_while(Result::ok);
    lines.map(|l| String::from_utf8_lossy(&l).trim().to_string()).filter(|l| !l.is_empty()).fold((None, false), |(_, wrong), l| {
        let wrong = wrong || l.contains("Wrong password");
        (Some(l), wrong)
    })
}

/// A tool's words, where they say little to someone who didn't start it.
fn plainly(said: String) -> String {
    if said.contains("unable to get password") || said.contains("need PK compat") { "This archive needs 7-Zip to open (install 7zip)".into() } else { said }
}

/// The folders picked, when all of them can be given a color: it's kept inside each.
pub fn paintable(picked: &[gio::FileInfo]) -> Option<Vec<PathBuf>> {
    picked
        .iter()
        .map(|i| {
            let dir = target_of(i).filter(|f| i.file_type() == gio::FileType::Directory && f.is_native())?;
            i.boolean("access::can-write").then(|| dir.path()).flatten()
        })
        .collect()
}

/// Gives folders an icon by name, or their own again.
pub fn give_icons(wanted: Vec<(PathBuf, Option<String>)>) {
    paint(wanted, true);
}

fn paint(wanted: Vec<(PathBuf, Option<String>)>, undoable: bool) {
    glib::spawn_future_local(async move {
        let painted = gio::spawn_blocking(move || {
            let (mut were, mut failed) = (Vec::new(), None);
            for (dir, icon) in wanted {
                match kit::foldericon::write(&dir, icon.as_deref()) {
                    Ok(was) if was != icon => were.push((dir, was)),
                    Ok(_) => {}
                    Err(e) => failed = Some(e),
                }
            }
            (were, failed)
        });
        let Ok((were, failed)) = painted.await else { return };
        if let Some(e) = failed {
            crate::toast(&format!("Couldn't change the color: {e}"));
        }
        if were.is_empty() {
            return;
        }
        let dirs: Vec<gio::File> = were.iter().map(|(d, _)| gio::File::for_path(d)).collect();
        kit::foldericon::announce(&dirs);
        crate::refresh_icons(dirs);
        if undoable {
            push_undo(Undo::Icons(were));
        }
    });
}

pub fn undo() {
    let Some(u) = UNDO.with(|s| s.borrow_mut().pop()) else {
        crate::toast("Nothing to undo");
        return;
    };
    match u {
        Undo::Created(files) => run("Undoing", Plan::Trash(files)),
        Undo::Moved(pairs) => run("Undoing", Plan::Pairs(pairs.into_iter().map(|(a, b)| (b, a)).collect())),
        Undo::Renamed(file, old) => match file.set_display_name(&old, None::<&gio::Cancellable>) {
            Ok(_) => crate::refresh_all(),
            Err(e) => crate::toast(&e.message().to_string()),
        },
        Undo::Icons(were) => paint(were, false),
        Undo::Trashed(paths) => {
            let trash = gio::File::for_uri("trash:///");
            let mut pairs = Vec::new();
            if let Ok(e) = trash.enumerate_children("standard::name,trash::orig-path,trash::deletion-date", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>) {
                let mut found: Vec<(gio::FileInfo, PathBuf)> = Vec::new();
                while let Ok(Some(c)) = e.next_file(None::<&gio::Cancellable>) {
                    if let Some(orig) = kit::trash::original_path(&c)
                        && paths.contains(&orig)
                    {
                        found.push((c, orig));
                    }
                }
                found.sort_by_key(|(c, _)| std::cmp::Reverse(c.deletion_date().map(|d| d.to_unix()).unwrap_or(0)));
                let mut seen: Vec<PathBuf> = Vec::new();
                for (c, orig) in found {
                    if seen.contains(&orig) {
                        continue;
                    }
                    seen.push(orig.clone());
                    pairs.push((trash.child(c.name()), gio::File::for_path(orig)));
                }
            }
            if pairs.is_empty() {
                crate::toast("Those items are no longer in the trash");
            } else {
                run("Undoing", Plan::Pairs(pairs));
            }
        }
    }
}

const GNOME: &str = "x-special/gnome-copied-files";

pub fn clip(files: &[gio::File], cut: bool) {
    let Some(display) = gdk::Display::default() else { return };
    if files.is_empty() {
        return;
    }
    let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
    let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
    let text = files.iter().map(|f| f.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| f.uri().to_string())).collect::<Vec<_>>().join("\n");
    let provider = gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_value(&gdk::FileList::from_array(files).to_value()),
        gdk::ContentProvider::for_bytes(GNOME, &glib::Bytes::from_owned(gnome.into_bytes())),
        gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from_owned(format!("{}\r\n", uris.join("\r\n")).into_bytes())),
        gdk::ContentProvider::for_bytes("text/plain;charset=utf-8", &glib::Bytes::from_owned(text.into_bytes())),
    ]);
    let clipboard = display.clipboard();
    if clipboard.set_content(Some(&provider)).is_ok() {
        keep_clipboard(&clipboard);
    }
    crate::set_cut(if cut { uris } else { Vec::new() });
}

pub fn paste(dest: gio::File) {
    let Some(display) = gdk::Display::default() else { return };
    let clipboard = display.clipboard();
    let formats = clipboard.formats();
    glib::spawn_future_local(async move {
        if formats.contain_mime_type(GNOME) {
            if let Ok((stream, _)) = clipboard.read_future(&[GNOME], glib::Priority::DEFAULT).await {
                let out = gio::MemoryOutputStream::new_resizable();
                if out.splice_future(&stream, gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET, glib::Priority::DEFAULT).await.is_ok() {
                    let bytes = out.steal_as_bytes();
                    let text = String::from_utf8_lossy(&bytes).to_string();
                    let mut lines = text.lines();
                    let cut = lines.next() == Some("cut");
                    let files: Vec<gio::File> = lines.filter(|l| !l.is_empty()).map(gio::File::for_uri).collect();
                    if !files.is_empty() {
                        if cut {
                            crate::set_cut(Vec::new());
                            let _ = clipboard.set_content(None::<&gdk::ContentProvider>);
                            run("Moving", Plan::Move(files, dest));
                        } else {
                            run("Copying", Plan::Copy(files, dest));
                        }
                        return;
                    }
                }
            }
        }
        if formats.contains_type(gdk::FileList::static_type()) {
            if let Ok(v) = clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await {
                if let Ok(list) = v.get::<gdk::FileList>() {
                    let files = list.files();
                    if !files.is_empty() {
                        run("Copying", Plan::Copy(files, dest));
                        return;
                    }
                }
            }
        }
        let stamp = glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d %H.%M.%S").ok()).map(|s| s.to_string()).unwrap_or_default();
        if formats.contains_type(gdk::Texture::static_type()) {
            if let Ok(Some(tex)) = clipboard.read_texture_future().await {
                let target = unique_off_thread(&dest, format!("Pasted image {stamp}.png")).await;
                match target.path().map(|p| tex.save_to_png(p)) {
                    Some(Ok(())) => {
                        push_undo(Undo::Created(vec![target.clone()]));
                        crate::select_later(&target);
                    }
                    _ => crate::toast("Couldn't save the pasted image here"),
                }
                return;
            }
        }
        if let Ok(Some(text)) = clipboard.read_text_future().await {
            let target = unique_off_thread(&dest, format!("Pasted text {stamp}.txt")).await;
            match target.replace_contents(text.as_bytes(), None, false, gio::FileCreateFlags::NONE, None::<&gio::Cancellable>) {
                Ok(_) => {
                    push_undo(Undo::Created(vec![target.clone()]));
                    crate::select_later(&target);
                }
                Err(e) => crate::toast(&e.message().to_string()),
            }
            return;
        }
        crate::toast("Nothing to paste");
    });
}

type Ask = Rc<dyn Fn(&Sheet) -> glib::Propagation>;

#[derive(Clone)]
pub struct Sheet {
    root: gtk::Box,
    card: gtk::Box,
    shown: Rc<std::cell::Cell<bool>>,
    asks: Rc<RefCell<Vec<Ask>>>,
}

impl Sheet {
    pub fn present(&self) {
        if self.shown.replace(true) {
            return;
        }
        self.root.set_opacity(0.0);
        self.root.set_can_target(true);
        crate::overlay_add(&self.root);
        crate::look::play(&self.root, &self.card, SHEET_MARGIN, true, || {});
        let root = self.root.clone();
        glib::idle_add_local_once(move || {
            root.child_focus(gtk::DirectionType::TabForward);
        });
    }

    pub fn close(&self) {
        if !self.shown.get() {
            return;
        }
        let asks: Vec<Ask> = self.asks.borrow().clone();
        for ask in asks {
            if ask(self) == glib::Propagation::Stop {
                return;
            }
        }
        self.shown.set(false);
        self.root.set_can_target(false);
        let root = self.root.clone();
        crate::look::play(&self.root, &self.card, SHEET_MARGIN, false, move || crate::overlay_remove(&root));
    }

    pub fn is_shown(&self) -> bool {
        self.shown.get()
    }

    pub fn connect_close_request(&self, f: impl Fn(&Sheet) -> glib::Propagation + 'static) {
        self.asks.borrow_mut().push(Rc::new(f));
    }
}

const SHEET_MARGIN: i32 = 24;

pub fn dialog(title: &str, detail: &str) -> (Sheet, gtk::Box, gtk::Box) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("sheet-backdrop");
    root.set_hexpand(true);
    root.set_vexpand(true);
    let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
    card.add_css_class("dialog");
    card.set_size_request(420, -1);
    card.set_halign(gtk::Align::Center);
    card.set_valign(gtk::Align::Center);
    card.set_vexpand(true);
    card.set_margin_start(24);
    card.set_margin_end(24);
    card.set_margin_top(SHEET_MARGIN + crate::look::DROP as i32);
    card.set_margin_bottom(SHEET_MARGIN - crate::look::DROP as i32);
    card.append(&kit::ui::text(title, "name big"));
    if !detail.is_empty() {
        let d = kit::ui::text(detail, "sub");
        d.set_wrap(true);
        d.set_max_width_chars(52);
        card.append(&d);
    }
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.append(&body);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.set_margin_top(6);
    card.append(&buttons);
    root.append(&card);
    let sheet = Sheet { root: root.clone(), card: card.clone(), shown: Rc::new(std::cell::Cell::new(false)), asks: Rc::new(RefCell::new(Vec::new())) };
    let keys = gtk::EventControllerKey::new();
    let me = sheet.clone();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape {
            me.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    root.add_controller(keys);
    let click = gtk::GestureClick::new();
    let (me, inner) = (sheet.clone(), card.clone());
    click.connect_released(move |g, _, x, y| {
        let Some(w) = g.widget() else { return };
        if !w.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|p| p == inner || p.is_ancestor(&inner)) {
            me.close();
        }
    });
    root.add_controller(click);
    (sheet, body, buttons)
}

fn conflict(question: &str, done: impl Fn(Answer, bool) + 'static) {
    let backup = question.ends_with("Replace it anyway?");
    let detail = if backup { "Only Replace continues. Skip keeps both items where they are." } else { "Replacing it overwrites its contents. Folders are merged." };
    let (w, body, buttons) = dialog(question, detail);
    let all = gtk::CheckButton::with_label("Do this for every conflict");
    if !backup { body.append(&all); }
    let done = Rc::new(done);
    let answered = Rc::new(std::cell::Cell::new(false));
    for (label, answer, kind) in [("Stop", Answer::Stop, ""), ("Skip", Answer::Skip, ""), ("Keep Both", Answer::Both, ""), ("Replace", Answer::Replace, "accent")] {
        if backup && answer == Answer::Both { continue; }
        let b = kit::ui::button(label, kind);
        let (w2, all2, done2, answered2) = (w.clone(), all.clone(), done.clone(), answered.clone());
        b.connect_clicked(move |_| {
            answered2.set(true);
            done2(answer, all2.is_active());
            w2.close();
        });
        buttons.append(&b);
    }
    w.connect_close_request(move |_| {
        if !answered.get() {
            answered.set(true);
            done(Answer::Stop, true);
        }
        glib::Propagation::Proceed
    });
    w.present();
}

pub fn ask_name(title: &str, initial: &str, action: &str, select_stem: bool, extra: Option<gtk::Widget>, done: impl Fn(String, &Sheet) -> bool + 'static) {
    let (w, body, buttons) = dialog(title, "");
    let entry = gtk::Entry::new();
    entry.add_css_class("search");
    entry.set_text(initial);
    body.append(&entry);
    if let Some(x) = extra {
        body.append(&x);
    }
    let cancel = kit::ui::button("Cancel", "");
    let ok = kit::ui::button(action, "accent");
    let ww = w.clone();
    cancel.connect_clicked(move |_| ww.close());
    buttons.append(&cancel);
    buttons.append(&ok);
    let done = Rc::new(done);
    let commit = {
        let (w, entry, done) = (w.clone(), entry.clone(), done.clone());
        move || {
            if done(entry.text().trim().to_string(), &w) {
                w.close();
            }
        }
    };
    let c = commit.clone();
    ok.connect_clicked(move |_| c());
    entry.connect_activate(move |_| commit());
    w.present();
    entry.grab_focus();
    if select_stem {
        let (stem, _) = split_ext(initial);
        entry.select_region(0, stem.chars().count() as i32);
    } else {
        entry.select_region(0, -1);
    }
}

pub fn rename(info: &gio::FileInfo, new: &str) -> bool {
    let Some(file) = file_of(info) else { return false };
    let old = info.display_name().to_string();
    if let Err(error) = crate::pane::validate_name(new, false) {
        crate::toast(error);
        return false;
    }
    let taken = new != old && file.parent().is_some_and(|p| exists(&p.child(new), None));
    if let Err(error) = crate::pane::validate_name(new, taken) {
        crate::toast(error);
        return false;
    }
    if new == old { return true; }
    match file.set_display_name(new, None::<&gio::Cancellable>) {
        Ok(renamed) => {
            push_undo(Undo::Renamed(renamed.clone(), old));
            crate::select_later(&renamed);
            true
        }
        Err(e) => {
            crate::toast(e.message());
            false
        }
    }
}

/// Makes "New Folder" (numbered if taken) and renames it in place, like Finder.
pub fn new_folder(dest: gio::File) {
    glib::spawn_future_local(async move {
        let initial = name(&unique_off_thread(&dest, "New Folder".into()).await);
        let f = dest.child(&initial);
        match f.make_directory(None::<&gio::Cancellable>) {
            Ok(()) => {
                push_undo(Undo::Created(vec![f.clone()]));
                crate::rename_later(&f);
            }
            Err(e) => crate::toast(&e.message().to_string()),
        }
    });
}

pub fn templates() -> Vec<PathBuf> {
    let Some(dir) = glib::user_special_dir(glib::UserDirectory::Templates) else { return Vec::new() };
    if dir == glib::home_dir() {
        return Vec::new();
    }
    let mut out: Vec<PathBuf> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).collect()).unwrap_or_default();
    out.sort();
    out
}

/// Makes "New File.txt" (or a copy of a template, numbered if taken) and renames it in place,
/// with the name before the extension selected.
pub fn new_file(dest: gio::File, template: Option<PathBuf>) {
    let wanted = template.as_ref().and_then(|t| t.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "New File.txt".into());
    glib::spawn_future_local(async move {
        let initial = name(&unique_off_thread(&dest, wanted).await);
        let f = dest.child(&initial);
        let made = match &template {
            Some(t) => gio::File::for_path(t).copy(&f, gio::FileCopyFlags::NONE, None::<&gio::Cancellable>, None).map(|_| ()),
            None => f.create(gio::FileCreateFlags::NONE, None::<&gio::Cancellable>).map(|_| ()),
        };
        match made {
            Ok(()) => {
                push_undo(Undo::Created(vec![f.clone()]));
                crate::rename_later(&f);
            }
            Err(e) => crate::toast(&e.message().to_string()),
        }
    });
}

fn has(bin: &str) -> bool {
    glib::find_program_in_path(bin).is_some()
}

/// The archive formats a tool is installed for: (extension, tool).
pub fn archive_formats() -> Vec<(&'static str, &'static str)> {
    let mut formats = Vec::new();
    if has("zip") {
        formats.push((".zip", "zip"));
    }
    if has("tar") {
        formats.extend([(".tar.gz", "tar"), (".tar.xz", "tar"), (".tar.zst", "tar")]);
    }
    if has("7z") {
        formats.push((".7z", "7z"));
    }
    formats
}

/// Compresses `files` into one archive of format `ext` (the first available if empty), or each
/// into its own. A single new archive is then renamed in place, like Finder's Compress.
pub fn compress(files: Vec<gio::File>, ext: &str, each: bool) {
    let Some(dir) = files.first().and_then(|f| f.parent()) else { return };
    let (Some(cwd), true) = (dir.path(), files.iter().all(|f| f.parent().is_some_and(|p| p.equal(&dir)) && f.is_native())) else {
        crate::toast("Compressing works on local files in one folder");
        return;
    };
    let formats = archive_formats();
    let Some(&(ext, tool)) = formats.iter().find(|f| f.0 == ext).or(formats.first()) else {
        crate::toast("No archive tool found (zip, tar or 7z)");
        return;
    };
    let names: Vec<String> = files.iter().map(name).collect();
    let groups: Vec<(String, Vec<String>)> = if each && names.len() > 1 {
        names.iter().map(|n| (split_ext(n).0, vec![n.clone()])).collect()
    } else {
        let stem = if names.len() == 1 { split_ext(&names[0]).0 } else { "Archive".to_string() };
        vec![(stem, names.clone())]
    };
    let single = groups.len() == 1;
    for (stem, members) in groups {
        // zip and 7z take an empty file for a broken archive: they write beside it.
        let Some(stage) = glib::mkdtemp_full(cwd.join(".digit-compress-XXXXXX"), 0o777) else {
            return crate::toast("Couldn't compress in this folder");
        };
        let outp = match claim(&cwd, &format!("{stem}{ext}")) {
            Ok(path) => path,
            Err(e) => {
                let _ = std::fs::remove_dir(stage);
                return crate::toast(&format!("Couldn't compress: {e}"));
            }
        };
        let (out, made) = (gio::File::for_path(&outp), stage.join(format!("archive{ext}")));
        let to = made.to_string_lossy().into_owned();
        let mut argv: Vec<String> = match tool {
            "zip" => vec!["zip".into(), "-r".into(), "-q".into(), "-y".into(), to, "--".into()],
            "7z" => vec!["7z".into(), "a".into(), "-bd".into(), "-y".into(), to, "--".into()],
            _ => vec!["tar".into(), "-c".into(), "-a".into(), "-f".into(), to, "--".into()],
        };
        argv.extend(members);
        let plan = Plan::Staged { argv, cwd: cwd.clone(), stage, made, out: outp };
        if single {
            run_then("Compressing", plan, move || {
                if out.query_exists(None::<&gio::Cancellable>) {
                    crate::rename_later(&out);
                }
            });
        } else {
            run("Compressing", plan);
        }
    }
}

pub fn archive(info: &gio::FileInfo) -> bool {
    let n = info.name().to_string_lossy().to_lowercase();
    [".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tar.bz2", ".tbz2", ".7z", ".rar", ".gz", ".xz", ".zst", ".bz2", ".iso", ".jar", ".apk", ".deb", ".rpm", ".cab"].iter().any(|e| n.ends_with(e))
}

/// An app the Store can install straight from the file: a Flatpak bundle or link, an AppImage,
/// or a package for this system's package manager (the Store says so when it's for another).
pub fn installable(info: &gio::FileInfo) -> bool {
    let n = info.name().to_string_lossy().to_lowercase();
    [".flatpak", ".flatpakref", ".appimage", ".pkg.tar.zst", ".pkg.tar.xz", ".rpm", ".deb"].iter().any(|e| n.ends_with(e))
}

/// Hands the file to the Store, which shows what it is and asks before installing it.
pub fn install(file: &gio::File) {
    let Some(path) = file.path() else {
        crate::toast("Installing works on local files");
        return;
    };
    // Beside this binary first: a desktop launch's PATH may not include ~/.local/bin.
    let beside = std::fs::read_link("/proc/self/exe").ok().and_then(|e| Some(e.parent()?.join("digit-store"))).filter(|p| p.is_file());
    let store = beside.or_else(|| glib::find_program_in_path("digit-store"));
    let Some(store) = store else {
        crate::toast("Digit Store isn't installed");
        return;
    };
    let argv: [&std::ffi::OsStr; 2] = [store.as_os_str(), path.as_os_str()];
    if gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE).is_err() {
        crate::toast("Digit Store isn't installed");
    }
}

/// Runs `plan` as a job, then `after` when this job is over.
pub fn run_then(label: &str, plan: Plan, after: impl FnOnce() + 'static) {
    run_with(label, plan, None, Some(Box::new(move |_| after())));
}

/// Runs `plan`, a tool that reads `password`, as a job. `after` is told whether it was wrong.
pub fn run_unlocking(label: &str, plan: Plan, password: Secret, after: impl FnOnce(bool) + 'static) {
    run_with(label, plan, Some(password), Some(Box::new(after)));
}

pub fn terminal(dir: &gio::File) {
    let Some(path) = dir.path() else {
        crate::toast("Terminals open only in local folders");
        return;
    };
    let line = kit::terminal::command();
    let argv: Vec<&std::ffi::OsStr> = line.split_whitespace().map(std::ffi::OsStr::new).collect();
    let bin = argv.first().map(|b| b.to_string_lossy().into_owned()).unwrap_or_default();
    if argv.is_empty() || !has(&bin) {
        crate::toast("No terminal found");
        return;
    }
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
    launcher.set_cwd(&path);
    if launcher.spawn(&argv).is_err() {
        crate::toast(&format!("Couldn't start {bin}"));
    }
}

pub fn open_with(infos: Vec<gio::FileInfo>) {
    let Some(first) = infos.first() else { return };
    let ct = first.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_else(|| "application/octet-stream".into());
    choose_app(&ct, infos.iter().filter_map(target_of).collect());
}

pub fn choose_app(ct: &str, files: Vec<gio::File>) {
    let ct = ct.to_string();
    let (w, body, buttons) = dialog("Open With", &gio::content_type_get_description(&ct));
    let mut apps = gio::AppInfo::recommended_for_type(&ct);
    for a in gio::AppInfo::all_for_type(&ct) {
        if !apps.iter().any(|b| b.id() == a.id()) {
            apps.push(a);
        }
    }
    let default = gio::AppInfo::default_for_type(&ct, false).and_then(|a| a.id());
    let always = gtk::CheckButton::with_label("Always use for this kind of file");
    let list = gtk::ListBox::new();
    list.add_css_class("picker");
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_min_content_height(260.min(56 * apps.len().max(1) as i32));
    scroll.set_max_content_height(360);
    scroll.set_propagate_natural_height(true);
    scroll.set_child(Some(&list));
    for a in &apps {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.add_css_class("row");
        let img = a.icon().map(|i| gtk::Image::from_gicon(&i)).unwrap_or_else(|| gtk::Image::from_icon_name("application-x-executable"));
        img.set_pixel_size(32);
        row.append(&img);
        let l = kit::ui::text(&a.display_name(), "name");
        l.set_hexpand(true);
        l.set_ellipsize(pango::EllipsizeMode::End);
        row.append(&l);
        if a.id() == default {
            row.append(&kit::ui::badge("Default", "accent"));
        }
        list.append(&row);
    }
    if apps.is_empty() {
        body.append(&kit::ui::text("No installed app opens this kind of file.", "dim"));
    } else {
        body.append(&scroll);
        body.append(&always);
    }
    let close = kit::ui::button("Cancel", "");
    let ww = w.clone();
    close.connect_clicked(move |_| ww.close());
    buttons.append(&close);
    let ww = w.clone();
    list.connect_row_activated(move |_, row| {
        let Some(app) = apps.get(row.index() as usize) else { return };
        if always.is_active() {
            let _ = app.set_as_default_for_type(&ct);
        }
        let ctx = gdk::Display::default().map(|d| d.app_launch_context());
        if let Err(e) = app.launch(&files, ctx.as_ref()) {
            crate::toast(&e.message().to_string());
        }
        ww.close();
    });
    w.present();
}

pub fn copy_paths(files: &[gio::File]) {
    let text = files.iter().map(|f| f.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| f.uri().to_string())).collect::<Vec<_>>().join("\n");
    if let Some(d) = gdk::Display::default() {
        d.clipboard().set_text(&text);
        keep_clipboard(&d.clipboard());
        crate::toast(if files.len() == 1 { "Path copied" } else { "Paths copied" });
    }
}

pub fn batch_rename(infos: Vec<gio::FileInfo>) {
    let (w, body, buttons) = dialog(&format!("Rename {} Items", infos.len()), "");
    let mode = kit::ui::dropdown(&["Replace text", "Number in order", "Add text", "Change case"], 0);
    body.append(&mode);
    let a = gtk::Entry::new();
    let b = gtk::Entry::new();
    let start = gtk::SpinButton::with_range(0.0, 100_000.0, 1.0);
    start.set_value(1.0);
    let pad = gtk::SpinButton::with_range(1.0, 8.0, 1.0);
    pad.set_value(2.0);
    let case = kit::ui::dropdown(&["lowercase", "UPPERCASE", "Title Case"], 0);
    let at_end = gtk::CheckButton::with_label("Add at the end");
    for e in [&a, &b] {
        e.add_css_class("search");
    }
    let fields = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.append(&fields);
    let preview = gtk::ListBox::new();
    preview.add_css_class("picker");
    preview.set_selection_mode(gtk::SelectionMode::None);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_min_content_height(200);
    scroll.set_max_content_height(320);
    scroll.set_child(Some(&preview));
    body.append(&scroll);
    let names: Vec<String> = infos.iter().map(|i| i.display_name().to_string()).collect();
    let compute: Rc<dyn Fn() -> Vec<String>> = {
        let (mode, a, b, start, pad, case, at_end, names) = (mode.clone(), a.clone(), b.clone(), start.clone(), pad.clone(), case.clone(), at_end.clone(), names.clone());
        Rc::new(move || {
            names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let (stem, ext) = split_ext(n);
                    match mode.selected() {
                        0 => {
                            let find = a.text();
                            if find.is_empty() { n.clone() } else { format!("{}{ext}", stem.replace(find.as_str(), b.text().as_str())) }
                        }
                        1 => {
                            let base = a.text();
                            let num = format!("{:0width$}", start.value() as i64 + i as i64, width = pad.value() as usize);
                            let base = if base.is_empty() { stem.clone() } else { base.to_string() };
                            format!("{base} {num}{ext}")
                        }
                        2 => {
                            if at_end.is_active() { format!("{stem}{}{ext}", a.text()) } else { format!("{}{stem}{ext}", a.text()) }
                        }
                        _ => {
                            let s = match case.selected() {
                                0 => stem.to_lowercase(),
                                1 => stem.to_uppercase(),
                                _ => stem.split(' ').map(|w| {
                                    let mut c = w.chars();
                                    c.next().map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()).unwrap_or_default()
                                }).collect::<Vec<_>>().join(" "),
                            };
                            format!("{s}{ext}")
                        }
                    }
                })
                .collect()
        })
    };
    let refresh: Rc<dyn Fn()> = {
        let (mode, fields, a, b, start, pad, case, at_end, preview, compute, names) = (mode.clone(), fields.clone(), a.clone(), b.clone(), start.clone(), pad.clone(), case.clone(), at_end.clone(), preview.clone(), compute.clone(), names.clone());
        Rc::new(move || {
            kit::ui::clear(&fields);
            let field = |label: &str, w: &gtk::Widget| {
                let r = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                let l = kit::ui::text(label, "sub");
                l.set_size_request(90, -1);
                r.append(&l);
                w.set_hexpand(true);
                r.append(w);
                r
            };
            match mode.selected() {
                0 => {
                    fields.append(&field("Find", a.upcast_ref()));
                    fields.append(&field("Replace with", b.upcast_ref()));
                }
                1 => {
                    fields.append(&field("Name", a.upcast_ref()));
                    fields.append(&field("Start at", start.upcast_ref()));
                    fields.append(&field("Digits", pad.upcast_ref()));
                }
                2 => {
                    fields.append(&field("Text", a.upcast_ref()));
                    fields.append(&at_end);
                }
                _ => fields.append(&field("Case", case.upcast_ref())),
            }
            while let Some(c) = preview.first_child() {
                preview.remove(&c);
            }
            let new = compute();
            let mut seen = std::collections::HashSet::new();
            for (old, n) in names.iter().zip(new.iter()).take(200) {
                let r = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                r.add_css_class("row");
                let o = kit::ui::text(old, "dim");
                o.set_ellipsize(pango::EllipsizeMode::Middle);
                o.set_hexpand(true);
                o.set_width_chars(16);
                let arrow = kit::ui::sym("arrow_forward");
                let nl = kit::ui::text(n, if seen.insert(n.clone()) { "name" } else { "warn" });
                nl.set_ellipsize(pango::EllipsizeMode::Middle);
                nl.set_hexpand(true);
                nl.set_width_chars(16);
                r.append(&o);
                r.append(&arrow);
                r.append(&nl);
                preview.append(&r);
            }
        })
    };
    refresh();
    let r = refresh.clone();
    mode.connect_selected_notify(move |_| r());
    for e in [&a, &b] {
        let r = refresh.clone();
        e.connect_changed(move |_| r());
    }
    for s in [&start, &pad] {
        let r = refresh.clone();
        s.connect_value_changed(move |_| r());
    }
    let r = refresh.clone();
    case.connect_selected_notify(move |_| r());
    let r = refresh.clone();
    at_end.connect_toggled(move |_| r());
    let cancel = kit::ui::button("Cancel", "");
    let ok = kit::ui::button("Rename", "accent");
    let ww = w.clone();
    cancel.connect_clicked(move |_| ww.close());
    let ww = w.clone();
    ok.connect_clicked(move |_| {
        let new = compute();
        let unique: std::collections::HashSet<&String> = new.iter().collect();
        if unique.len() != new.len() || new.iter().any(|n| n.is_empty() || n.contains('/')) {
            crate::toast("Some new names collide or are invalid");
            return;
        }
        let files: Vec<gio::File> = infos.iter().filter_map(file_of).collect();
        let mut temps = Vec::new();
        for (i, f) in files.iter().enumerate() {
            if names[i] == new[i] {
                continue;
            }
            match f.set_display_name(&format!(".digit-rename-{i}-{}", glib::random_int()), None::<&gio::Cancellable>) {
                Ok(t) => temps.push((t, i)),
                Err(e) => crate::toast(&e.message().to_string()),
            }
        }
        let mut failed = 0;
        for (t, i) in temps {
            let target = t.parent().map(|p| p.child(&new[i]));
            let taken = target.as_ref().is_some_and(|x| x.query_exists(None::<&gio::Cancellable>));
            let name = if taken { names[i].clone() } else { new[i].clone() };
            match t.set_display_name(&name, None::<&gio::Cancellable>) {
                Ok(done) => {
                    if !taken {
                        push_undo(Undo::Renamed(done, names[i].clone()));
                    } else {
                        failed += 1;
                    }
                }
                Err(_) => failed += 1,
            }
        }
        if failed > 0 {
            crate::toast(&format!("{failed} item(s) kept their names because the new name was taken"));
        }
        crate::refresh_all();
        ww.close();
    });
    buttons.append(&cancel);
    buttons.append(&ok);
    w.present();
}

pub fn pane_of_trash(p: &Pane) -> bool {
    p.location().uri_scheme().is_some_and(|s| s == "trash")
}

pub fn sizes(file: gio::File, done: impl FnOnce(u64, u64) + 'static) -> Arc<std::sync::atomic::AtomicBool> {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s = stop.clone();
    glib::spawn_future_local(async move {
        let r = gio::spawn_blocking(move || {
            let Some(root) = file.path() else { return (0, 0) };
            let mut bytes = 0u64;
            let mut count = 0u64;
            let mut stack = vec![root];
            while let Some(d) = stack.pop() {
                if s.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let Ok(read) = std::fs::read_dir(&d) else { continue };
                for e in read.flatten() {
                    let Ok(m) = e.metadata() else { continue };
                    count += 1;
                    if m.is_dir() {
                        stack.push(e.path());
                    } else {
                        bytes += m.len();
                    }
                }
            }
            (bytes, count)
        })
        .await
        .unwrap_or((0, 0));
        done(r.0, r.1);
    });
    stop
}

pub fn is_trash(f: &gio::File) -> bool {
    f.uri_scheme().is_some_and(|s| s == "trash")
}


/// Runs `plan` with `password` here and now: whether it was wrong, and how many errors came.
#[cfg(test)]
pub fn unlocked(plan: Plan, password: Secret) -> (bool, usize) {
    let st: State = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
    work_with(plan, Some(password), &st, &gio::Cancellable::new(), Vec::new());
    let s = st.0.lock().unwrap();
    (s.wrong, s.errors.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_sandboxed_tool_goes_by_its_own_name() {
        let argv = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(program(&argv(&["7z", "x", "--", "a.7z"])), "7z");
        assert_eq!(program(&argv(&["bwrap", "--ro-bind", "/usr", "/usr", "--", "/usr/bin/tar", "-x", "--", "a"])), "tar");
        assert_eq!(program(&[]), "");
    }

    #[test]
    fn copy_and_move_preserve_non_utf8_names() {
        use std::os::unix::ffi::OsStringExt;
        for moving in [false, true] {
            let t = Scratch::new(if moving { "raw-move" } else { "raw-copy" });
            let raw = std::ffi::OsString::from_vec(b"file\xff.txt".to_vec());
            let src = t.0.join(&raw);
            fs::write(&src, "data").unwrap();
            let dest = t.0.join("dest");
            fs::create_dir(&dest).unwrap();
            let plan = if moving { Plan::Move(vec![file(&src)], file(&dest)) } else { Plan::Copy(vec![file(&src)], file(&dest)) };
            let st = state();
            work(plan, &st, &gio::Cancellable::new(), Vec::new());
            assert!(st.0.lock().unwrap().errors.is_empty());
            assert_eq!(fs::read_to_string(dest.join(&raw)).unwrap(), "data");
            let expected = std::ffi::OsString::from_vec(b"file\xff (2).txt".to_vec());
            assert_eq!(unique(&file(&dest), &raw).basename().unwrap(), PathBuf::from(expected));
        }
    }

    #[test]
    fn a_job_hands_over_when_it_is_done_not_when_every_job_is() {
        if !crate::alone("ops::tests::a_job_hands_over_when_it_is_done_not_when_every_job_is") || gtk::init().is_err() {
            return;
        }
        let sh = |script: &str| vec!["sh".to_string(), "-c".to_string(), script.to_string()];
        let (slow, quick) = (Rc::new(std::cell::Cell::new(false)), Rc::new(std::cell::Cell::new(false)));
        let s = slow.clone();
        run_then("Slow", Plan::Run(sh("sleep 3"), std::env::temp_dir(), None), move || s.set(true));
        let q = quick.clone();
        run_then("Quick", Plan::Run(sh("true"), std::env::temp_dir(), None), move || q.set(true));
        let ctx = glib::MainContext::default();
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while !quick.get() && std::time::Instant::now() < until {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(quick.get(), "the quick job's follow-up waited for the slow one");
        assert!(!slow.get());
    }

    #[test]
    fn a_tool_that_fails_leaves_no_empty_file_but_one_that_works_keeps_its_result() {
        let t = Scratch::new("failed-tool");
        let out = t.0.join("out (smaller).pdf");
        let sh = |script: &str| vec!["sh".to_string(), "-c".to_string(), script.to_string()];
        let st = state();
        work(Plan::Run(sh("touch 'out (smaller).pdf'; exit 1"), t.0.clone(), Some(out.clone())), &st, &gio::Cancellable::new(), Vec::new());
        assert!(!out.exists(), "the empty file a failed tool began stays");
        assert_eq!(st.0.lock().unwrap().errors.len(), 1);
        let st = state();
        work(Plan::Run(sh("printf x > 'out (smaller).pdf'"), t.0.clone(), Some(out.clone())), &st, &gio::Cancellable::new(), Vec::new());
        assert!(out.exists());
        assert!(st.0.lock().unwrap().errors.is_empty());
    }

    #[test]
    fn jobs_that_want_one_name_each_get_their_own() {
        let t = Scratch::new("claim");
        t.write("photo.png", "mine");
        let start = std::sync::Barrier::new(8);
        let mut got: Vec<String> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| {
                start.wait();
                claim(&t.0, "photo.png").unwrap().file_name().unwrap().to_string_lossy().into_owned()
            })).collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        got.sort();
        assert_eq!(got, (2..10).map(|n| format!("photo ({n}).png")).collect::<Vec<_>>());
        assert_eq!(fs::read_to_string(t.0.join("photo.png")).unwrap(), "mine");
        assert!(claim(&t.0.join("missing"), "a").is_err());
    }

    #[test]
    fn a_job_that_comes_to_nothing_takes_only_its_own_file_along() {
        let sh = |script: &str| vec!["sh".to_string(), "-c".to_string(), script.to_string()];
        let stopped = gio::Cancellable::new();
        stopped.cancel();
        let going = gio::Cancellable::new();
        for (argv, cancel) in [(sh("exit 1"), &going), (sh("sleep 5"), &stopped), (sh("true"), &going), (vec!["digit-no-such-tool".to_string()], &going)] {
            for staged in [false, true] {
                let t = Scratch::new("claim-fail");
                let first = claim(&t.0, "photo.png").unwrap();
                fs::write(&first, "done").unwrap();
                let out = claim(&t.0, "photo.png").unwrap();
                let plan = if staged {
                    fs::create_dir(t.0.join("stage")).unwrap();
                    Plan::Staged { argv: argv.clone(), cwd: t.0.clone(), stage: t.0.join("stage"), made: t.0.join("stage/made"), out }
                } else {
                    Plan::Run(argv.clone(), t.0.clone(), Some(out))
                };
                let st = state();
                work(plan, &st, cancel, Vec::new());
                assert_eq!(t.names(""), ["photo.png"], "{argv:?} {staged}");
                assert_eq!(fs::read_to_string(first).unwrap(), "done");
                let s = st.0.lock().unwrap();
                assert!(s.undo.is_none() && s.errors.len() == usize::from(!cancel.is_cancelled()), "{argv:?} {staged} {:?}", s.errors);
            }
        }
    }

    #[test]
    fn what_a_tool_made_aside_takes_the_claimed_name_and_can_be_undone() {
        let t = Scratch::new("staged");
        fs::create_dir(t.0.join("stage")).unwrap();
        let out = claim(&t.0, "a.zip").unwrap();
        let argv = ["sh", "-c", "printf x > stage/made"].map(String::from).to_vec();
        let st = state();
        work(Plan::Staged { argv, cwd: t.0.clone(), stage: t.0.join("stage"), made: t.0.join("stage/made"), out: out.clone() }, &st, &gio::Cancellable::new(), Vec::new());
        assert_eq!((t.names(""), fs::read_to_string(&out).unwrap()), (vec!["a.zip".to_string()], "x".to_string()));
        assert!(matches!(&st.0.lock().unwrap().undo, Some(Undo::Created(files)) if files[0].equal(&file(&out))));
    }

    #[test]
    fn extraction_records_the_published_item_for_undo() {
        for (entry, expected) in [("foo/doc", "foo"), ("docs/doc", "docs"), ("doc", "doc")] {
            let t = Scratch::new("extract");
            t.write(&format!("stage/{entry}"), "data");
            let plan = Plan::Extract {
                argv: vec!["true".into()], dir: t.0.clone(), stage: t.0.join("stage"), name: "foo".into(),
            };
            let st = state();
            work(plan, &st, &gio::Cancellable::new(), Vec::new());
            let s = st.0.lock().unwrap();
            assert!(s.errors.is_empty(), "{:?}", s.errors);
            assert_eq!(t.names(""), [expected]);
            assert_eq!(fs::read_to_string(t.0.join(entry)).unwrap(), "data");
            assert!(matches!(&s.undo, Some(Undo::Created(files)) if files.len() == 1 && files[0].equal(&file(&t.0.join(expected)))));
        }
    }

    #[test]
    fn extraction_keeps_the_wrapper_for_multiple_entries_or_an_occupied_name() {
        let t = Scratch::new("extract-conflict");
        std::os::unix::fs::symlink("missing", t.0.join("doc")).unwrap();
        t.write("stage/doc", "data");
        let finish = || crate::unpack::finish(&t.0, &t.0.join("stage"), "foo").unwrap();
        assert_eq!(finish(), t.0.join("foo"));
        assert!(t.0.join("doc").is_symlink());
        assert_eq!(fs::read_to_string(t.0.join("foo/doc")).unwrap(), "data");
        t.write("stage/a", "a");
        t.write("stage/b", "b");
        assert_eq!(finish(), t.0.join("foo (2)"));
        assert_eq!(t.names("foo (2)"), ["a", "b"]);
        t.write("stage/foo/doc", "new");
        assert_eq!(finish(), t.0.join("foo (3)"));
        assert_eq!(fs::read_to_string(t.0.join("foo (3)/doc")).unwrap(), "new");
        assert_eq!(fs::read_to_string(t.0.join("foo/doc")).unwrap(), "data");
    }

    #[test]
    fn cancelling_after_reserving_a_copy_removes_only_the_new_file() {
        let t = Scratch::new("cancel-copy");
        let src = file(&t.write("src", "data"));
        let dst = file(&t.0.join("dst"));
        let cancel = gio::Cancellable::new();
        let result = copy_new(&dst, &cancel, || {
            assert!(exists(&dst, None));
            cancel.cancel();
            src.copy(&dst, gio::FileCopyFlags::OVERWRITE, Some(&cancel), None).map_err(|e| e.to_string())
        });
        assert!(result.is_err());
        assert_eq!(t.names(""), ["src"]);
        let existing = t.write("dst", "keep");
        assert!(copy_new(&dst, &gio::Cancellable::new(), || panic!("name already taken")).is_err());
        assert_eq!(fs::read_to_string(existing).unwrap(), "keep");
    }

    #[test]
    fn failed_copy_removes_the_reserved_name_and_keeps_completed_copies_undoable() {
        let t = Scratch::new("failed-copy");
        let src = t.write("source/ok", "data");
        let dest = t.0.join("dest");
        fs::create_dir(&dest).unwrap();
        let st = state();
        let plan = Plan::Copy(vec![file(&src), file(&t.0.join("source/missing"))], file(&dest));
        work(plan, &st, &gio::Cancellable::new(), Vec::new());
        let s = st.0.lock().unwrap();
        assert_eq!(s.errors.len(), 1);
        assert_eq!(t.names("dest"), ["ok"]);
        assert!(matches!(&s.undo, Some(Undo::Created(files)) if files.len() == 1 && files[0].equal(&file(&dest.join("ok")))));
    }

    #[test]
    fn stopping_restore_skips_even_later_items_without_conflicts() {
        let t = Scratch::new("stop-restore");
        let first = t.write("trash/first", "restore");
        let second = t.write("trash/second", "later");
        let existing = t.write("dest/first", "keep");
        let later = t.0.join("other/second");
        let plan = Plan::Pairs(vec![(file(&first), file(&existing)), (file(&second), file(&later))]);
        let st = state();
        let worker = st.clone();
        let job = std::thread::spawn(move || work(plan, &worker, &gio::Cancellable::new(), Vec::new()));
        let (m, cv) = &*st;
        let mut shared = m.lock().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while shared.ask.is_none() {
            assert!(std::time::Instant::now() < deadline, "Restore conflict was never asked");
            shared = cv.wait_timeout(shared, Duration::from_millis(10)).unwrap().0;
        }
        shared.answer = Some((Answer::Stop, false));
        cv.notify_all();
        drop(shared);
        job.join().unwrap();
        assert_eq!(fs::read_to_string(existing).unwrap(), "keep");
        assert!(first.exists() && second.exists());
        assert!(!later.parent().unwrap().exists());
    }

    #[test]
    fn failed_move_copy_removes_only_created_items() {
        let t = Scratch::new("failed-move-copy");
        let fifo = |path: &std::path::Path| {
            let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        };
        let src = t.0.join("fifo");
        fifo(&src);
        let (st, cancel) = (state(), gio::Cancellable::new());
        let mut ctx = Ctx { st: &st, cancel: &cancel, policy: None, made: Vec::new(), moved: Vec::new(), base: 0 };
        let dst = t.0.join("partial");
        assert!(ctx.copy_for_move(&file(&src), &file(&dst)).is_err());
        assert!(!dst.exists());
        assert!(ctx.made.is_empty());
        fs::write(&dst, "keep").unwrap();
        assert!(ctx.copy_for_move(&file(&src), &file(&dst)).is_err());
        assert_eq!(fs::read_to_string(&dst).unwrap(), "keep");
        fs::create_dir(t.0.join("source")).unwrap();
        fs::write(t.0.join("source/data"), "data").unwrap();
        fifo(&t.0.join("source/fifo"));
        let tree = t.0.join("tree");
        assert!(ctx.copy_for_move(&file(&t.0.join("source")), &file(&tree)).is_err());
        assert!(!tree.exists());
        assert!(t.0.join("source/data").exists());
        cancel.cancel();
        assert!(ctx.copy_for_move(&file(&src), &file(&tree)).is_err());
        assert!(!tree.exists());
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("digit-ops-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, path: &str, text: &str) -> PathBuf {
            let file = self.0.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, text).unwrap();
            file
        }

        fn names(&self, path: &str) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.0.join(path)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn state() -> State {
        Arc::new((Mutex::new(Shared::default()), Condvar::new()))
    }

    fn file(path: &std::path::Path) -> gio::File {
        gio::File::for_path(path)
    }

    fn place(policy: Answer, src: &std::path::Path, dst: &std::path::Path, moving: bool) -> Result<(), String> {
        let (st, cancel) = (state(), gio::Cancellable::new());
        let mut ctx = Ctx { st: &st, cancel: &cancel, policy: Some(policy), made: Vec::new(), moved: Vec::new(), base: 0 };
        ctx.place(&file(src), file(dst), moving)
    }

    #[test]
    fn a_trashed_folder_is_deleted_whole_not_from_the_inside() {
        // gvfs refuses "Items in the trash may not be modified" for anything below an item.
        assert!(whole(&gio::File::for_uri("trash:///Photos")));
        assert!(whole(&gio::File::for_uri("trash:///%5Cmnt%5Cdata%5C.Trash-1000%5Cfiles%5CPhotos")));
        assert!(!whole(&gio::File::for_path("/home/someone/Photos")));
    }

    #[test]
    fn unsupported_move_tries_rename_without_deleting_the_backup() {
        let t = Scratch::new("rename-backup");
        let dst = file(&t.write("file", "old"));
        let aside = file(&t.0.join(".hidden"));
        let unsupported = Err(glib::Error::new(gio::IOErrorEnum::NotSupported, "Unsupported"));
        let backup = backup_after_move(unsupported, &dst, &aside, &gio::Cancellable::new()).unwrap().unwrap();
        assert!(backup.equal(&aside));
        assert_eq!(fs::read_to_string(aside.path().unwrap()).unwrap(), "old");
        assert!(!dst.query_exists(gio::Cancellable::NONE));
        let unsupported = Err(glib::Error::new(gio::IOErrorEnum::NotSupported, "Unsupported"));
        backup_after_move(unsupported, &aside, &dst, &gio::Cancellable::new()).unwrap().unwrap();
        assert_eq!(fs::read_to_string(dst.path().unwrap()).unwrap(), "old");
        assert!(!aside.query_exists(gio::Cancellable::NONE));
    }

    #[test]
    fn refusing_unbacked_replace_ignores_policy_and_keeps_both_items() {
        for answer in [Answer::Skip, Answer::Both, Answer::Stop] {
            let t = Scratch::new("refuse-backup");
            let src = t.write("src", "new");
            let dst = t.write("dst", "old");
            let st = state();
            let worker = st.clone();
            let dest = dst.clone();
            let job = std::thread::spawn(move || {
                let cancel = gio::Cancellable::new();
                let mut ctx = Ctx { st: &worker, cancel: &cancel, policy: Some(Answer::Replace), made: Vec::new(), moved: Vec::new(), base: 0 };
                let result = ctx.replace_without_backup(&file(&dest));
                assert_eq!(ctx.policy == Some(Answer::Stop), answer == Answer::Stop);
                result
            });
            let (m, cv) = &*st;
            let mut shared = m.lock().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while shared.ask.is_none() {
                assert!(std::time::Instant::now() < deadline, "Backup question was never asked");
                shared = cv.wait_timeout(shared, Duration::from_millis(10)).unwrap().0;
            }
            assert_eq!(shared.ask.as_deref(), Some("“dst” can't be kept as a backup here. If this fails, it's lost. Replace it anyway?"));
            shared.answer = Some((answer, true));
            cv.notify_all();
            drop(shared);
            let result = job.join().unwrap();
            if answer == Answer::Stop { assert!(result.is_err()); } else { assert_eq!(result, Ok(false)); }
            assert_eq!(fs::read_to_string(src).unwrap(), "new");
            assert_eq!(fs::read_to_string(dst).unwrap(), "old");
        }
    }

    #[test]
    fn a_skipped_file_stays_in_the_folder_being_merged() {
        let t = Scratch::new("skip");
        t.write("a/box/same.txt", "source");
        t.write("a/box/new.txt", "new");
        t.write("b/box/same.txt", "other");
        let (st, cancel) = (state(), gio::Cancellable::new());
        let mut ctx = Ctx { st: &st, cancel: &cancel, policy: Some(Answer::Skip), made: Vec::new(), moved: Vec::new(), base: 0 };
        ctx.merge(&file(&t.0.join("a/box")), &file(&t.0.join("b/box"))).unwrap();
        assert_eq!(fs::read_to_string(t.0.join("a/box/same.txt")).unwrap(), "source");
        assert_eq!(fs::read_to_string(t.0.join("b/box/same.txt")).unwrap(), "other");
        assert_eq!(t.names("b/box"), ["new.txt", "same.txt"]);
    }

    #[test]
    fn undoing_a_merge_only_touches_what_was_moved() {
        let t = Scratch::new("undo");
        t.write("a/box/new.txt", "new");
        t.write("b/box/old.txt", "old");
        let (st, cancel) = (state(), gio::Cancellable::new());
        let mut ctx = Ctx { st: &st, cancel: &cancel, policy: Some(Answer::Replace), made: Vec::new(), moved: Vec::new(), base: 0 };
        ctx.place(&file(&t.0.join("a/box")), file(&t.0.join("b/box")), true).unwrap();
        assert!(!t.0.join("a/box").exists());
        assert_eq!(ctx.moved.len(), 1);
        assert_eq!(ctx.moved[0].1.path().unwrap(), t.0.join("b/box/new.txt"));
    }

    #[test]
    fn a_file_cant_replace_the_folder_it_is_in() {
        let t = Scratch::new("parent");
        let src = t.write("b/b", "precious");
        assert!(place(Answer::Replace, &src, &t.0.join("b"), true).is_err());
        assert!(place(Answer::Replace, &src, &t.0.join("b"), false).is_err());
        assert_eq!(fs::read_to_string(src).unwrap(), "precious");
    }

    #[test]
    fn a_link_cant_replace_its_own_target() {
        let t = Scratch::new("link");
        let target = t.write("b/file", "precious");
        fs::create_dir(t.0.join("a")).unwrap();
        std::os::unix::fs::symlink(&target, t.0.join("a/file")).unwrap();
        assert!(place(Answer::Replace, &t.0.join("a/file"), &target, false).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "precious");
    }

    #[test]
    fn partial_source_cleanup_keeps_the_complete_cross_device_copy() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let t = Scratch::new("partial-source");
        let parent = t.0.join("parent");
        let src = t.write("parent/tree/a", "valuable");
        let path = PathBuf::from("/dev/shm").join(format!("digit-ops-{}", glib::uuid_string_random()));
        if fs::create_dir(&path).is_err() { return; }
        let dst = Scratch(path);
        if fs::metadata(&parent).unwrap().dev() == fs::metadata(&dst.0).unwrap().dev() { return; }
        let old = dst.write("tree", "previous");
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
        let result = place(Answer::Replace, &parent.join("tree"), &old, true);
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read_to_string(old.join("a")).unwrap(), "valuable");
        if result.is_err() {
            assert!(dst.names("").iter().any(|n| fs::read_to_string(dst.0.join(n)).is_ok_and(|v| v == "previous")));
        }
    }

    #[test]
    fn a_failed_replace_puts_the_old_item_back() {
        let t = Scratch::new("restore");
        let dst = t.write("b/file", "old");
        assert!(place(Answer::Replace, &t.0.join("missing"), &dst, true).is_err());
        assert_eq!(fs::read_to_string(&dst).unwrap(), "old");
        assert_eq!(t.names("b"), ["file"]);
    }

    #[test]
    fn replacing_leaves_only_the_new_item() {
        let t = Scratch::new("replace");
        let src = t.write("a/file", "new");
        let dst = t.write("b/file", "old");
        place(Answer::Replace, &src, &dst, true).unwrap();
        assert_eq!(fs::read_to_string(&dst).unwrap(), "new");
        assert_eq!(t.names("b"), ["file"]);
        assert!(!src.exists());
    }

    #[test]
    fn a_dangling_link_counts_as_taken() {
        let t = Scratch::new("dangling");
        std::os::unix::fs::symlink(t.0.join("gone"), t.0.join("name")).unwrap();
        assert_eq!(unique(&file(&t.0), "name").path().unwrap(), t.0.join("name (2)"));
    }

    #[test]
    fn undo_keeps_only_the_outermost_items() {
        let made: Vec<_> = ["/x/a", "/x/a/1", "/x/a/1/2", "/x/b", "/x/c/1"].map(gio::File::for_path).to_vec();
        let tops: Vec<_> = tops_of(&made).iter().map(|f| f.path().unwrap()).collect();
        assert_eq!(tops, ["/x/a", "/x/b", "/x/c/1"].map(PathBuf::from));
    }

    #[test]
    fn a_noisy_tool_finishes_and_reports_its_last_line() {
        let st = state();
        let script = "yes noise | head -c 300000 >&2; echo broken >&2; exit 3";
        let plan = Plan::Run(["sh", "-c", script].map(String::from).to_vec(), std::env::temp_dir(), None);
        let (done, finished) = std::sync::mpsc::channel();
        let job = st.clone();
        std::thread::spawn(move || {
            work(plan, &job, &gio::Cancellable::new(), Vec::new());
            let _ = done.send(());
        });
        finished.recv_timeout(Duration::from_secs(10)).expect("the tool hung on its own output");
        assert_eq!(st.0.lock().unwrap().errors, ["broken"]);
    }
}
