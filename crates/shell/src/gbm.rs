//! Buffers in the graphics card's memory, from libgbm. It's looked up as digit runs: a computer
//! without it only goes without these.

use std::ffi::{CStr, c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, OnceLock};

/// GBM_BO_USE_RENDERING
const RENDERING: u32 = 1 << 2;

struct Lib {
    create_device: unsafe extern "C" fn(c_int) -> *mut c_void,
    device_destroy: unsafe extern "C" fn(*mut c_void),
    create: unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const u64, u32, u32) -> *mut c_void,
    destroy: unsafe extern "C" fn(*mut c_void),
    planes: unsafe extern "C" fn(*mut c_void) -> c_int,
    fd: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    stride: unsafe extern "C" fn(*mut c_void, c_int) -> u32,
    offset: unsafe extern "C" fn(*mut c_void, c_int) -> u32,
    modifier: unsafe extern "C" fn(*mut c_void) -> u64,
}

/// The function `name` of `lib`.
///
/// # Safety
/// `F` must be the type of that function.
unsafe fn function<F: Copy>(lib: *mut c_void, name: &CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    // SAFETY: a library that is never unloaded, and a NUL-terminated name.
    let found = unsafe { libc::dlsym(lib, name.as_ptr()) };
    // SAFETY: not null, and as large as `F`, which the caller vouches for.
    (!found.is_null()).then(|| unsafe { std::mem::transmute_copy(&found) })
}

fn lib() -> Option<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY: loads the system's library, which GTK's drivers use too, and keeps it loaded. The
        // types are those of gbm.h.
        unsafe {
            let lib = libc::dlopen(c"libgbm.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if lib.is_null() {
                return None;
            }
            Some(Lib {
                create_device: function(lib, c"gbm_create_device")?,
                device_destroy: function(lib, c"gbm_device_destroy")?,
                create: function(lib, c"gbm_bo_create_with_modifiers2")?,
                destroy: function(lib, c"gbm_bo_destroy")?,
                planes: function(lib, c"gbm_bo_get_plane_count")?,
                fd: function(lib, c"gbm_bo_get_fd_for_plane")?,
                stride: function(lib, c"gbm_bo_get_stride_for_plane")?,
                offset: function(lib, c"gbm_bo_get_offset")?,
                modifier: function(lib, c"gbm_bo_get_modifier")?,
            })
        }
    })
    .as_ref()
}

#[derive(Clone)]
pub struct Plane {
    pub fd: Arc<OwnedFd>,
    pub stride: u32,
    pub offset: u32,
}

/// A buffer, kept by whoever holds its planes.
#[derive(Clone)]
pub struct Bo {
    pub planes: Vec<Plane>,
    pub modifier: u64,
}

pub struct Device {
    lib: &'static Lib,
    raw: *mut c_void,
    _node: std::fs::File,
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: made by this library, and nothing of it is left: buffers live on in their planes.
        unsafe { (self.lib.device_destroy)(self.raw) };
    }
}

impl Device {
    /// The graphics card with the device number `dev`, through its render node.
    pub fn open(dev: u64) -> Option<Self> {
        let lib = lib()?;
        let drm = format!("/sys/dev/char/{}:{}/device/drm", libc::major(dev), libc::minor(dev));
        let node = std::fs::read_dir(drm).ok()?.flatten().find(|e| e.file_name().to_string_lossy().starts_with("renderD"))?;
        let path = std::path::Path::new("/dev/dri").join(node.file_name());
        let node = std::fs::OpenOptions::new().read(true).write(true).open(path).ok()?;
        // A name that points elsewhere isn't a card.
        if libc::major(node.metadata().ok()?.rdev()) != libc::major(dev) {
            return None;
        }
        // SAFETY: an open render node, kept open for as long as the device.
        let raw = unsafe { (lib.create_device)(node.as_raw_fd()) };
        (!raw.is_null()).then_some(Self { lib, raw, _node: node })
    }

    /// A buffer of the format `fourcc`, laid out in one of the ways `modifiers`.
    pub fn buffer(&self, (w, h): (u32, u32), fourcc: u32, modifiers: &[u64]) -> Option<Bo> {
        let lib = self.lib;
        // SAFETY: a live device, and as many modifiers as it's told.
        let raw = unsafe { (lib.create)(self.raw, w, h, fourcc, modifiers.as_ptr(), modifiers.len() as u32, RENDERING) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: a live buffer until it's destroyed below, and planes it has. Each descriptor is a
        // new one that nothing else owns, and keeps the memory.
        unsafe {
            let planes = (0..(lib.planes)(raw))
                .map(|i| {
                    let fd = (lib.fd)(raw, i);
                    (fd >= 0).then(|| Plane { fd: Arc::new(OwnedFd::from_raw_fd(fd)), stride: (lib.stride)(raw, i), offset: (lib.offset)(raw, i) })
                })
                .collect::<Option<Vec<_>>>();
            let modifier = (lib.modifier)(raw);
            (lib.destroy)(raw);
            planes.filter(|p| !p.is_empty()).map(|planes| Bo { planes, modifier })
        }
    }
}
