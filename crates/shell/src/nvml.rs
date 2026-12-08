//! NVIDIA's management library (NVML), read for the GPU's load in place of starting nvidia-smi
//! every time. It's opened from the driver's own `libnvidia-ml.so.1` when it is there. On a
//! computer with a battery the library is closed again after each reading: a session left open
//! keeps a laptop's NVIDIA GPU from powering down.

use std::ffi::{c_int, c_uint, c_void};
use std::sync::Mutex;

const SUCCESS: c_int = 0;

#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: c_uint,
    /// Filled in by NVML; not shown.
    _memory: c_uint,
}

type Init = unsafe extern "C" fn() -> c_int;
type Shutdown = unsafe extern "C" fn() -> c_int;
type ByIndex = unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int;
type Rates = unsafe extern "C" fn(*mut c_void, *mut Utilization) -> c_int;

#[derive(Clone, Copy)]
struct Lib {
    init: Init,
    shutdown: Shutdown,
    by_index: ByIndex,
    rates: Rates,
}

struct State {
    /// The library's functions, once looked up; `None` inside when it couldn't be.
    lib: Option<Option<Lib>>,
    /// The first GPU's handle while a session is open.
    device: Option<usize>,
}

static STATE: Mutex<State> = Mutex::new(State { lib: None, device: None });

fn open() -> Option<Lib> {
    // SAFETY: the library is opened once and never closed, so the looked-up functions stay
    // valid; each is cast to the signature NVML documents for it (nvml.h).
    unsafe {
        let lib = libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if lib.is_null() {
            return None;
        }
        let init = libc::dlsym(lib, c"nvmlInit_v2".as_ptr());
        let shutdown = libc::dlsym(lib, c"nvmlShutdown".as_ptr());
        let by_index = libc::dlsym(lib, c"nvmlDeviceGetHandleByIndex_v2".as_ptr());
        let rates = libc::dlsym(lib, c"nvmlDeviceGetUtilizationRates".as_ptr());
        if init.is_null() || shutdown.is_null() || by_index.is_null() || rates.is_null() {
            return None;
        }
        Some(Lib {
            init: std::mem::transmute::<*mut c_void, Init>(init),
            shutdown: std::mem::transmute::<*mut c_void, Shutdown>(shutdown),
            by_index: std::mem::transmute::<*mut c_void, ByIndex>(by_index),
            rates: std::mem::transmute::<*mut c_void, Rates>(rates),
        })
    }
}

/// Whether the library can be used at all, looking it up the first time.
pub fn available() -> bool {
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    st.lib.get_or_insert_with(open).is_some()
}

/// The first GPU's load (0 to 1), or `None` when NVML can't tell. Blocks while a session opens,
/// so call it off the main thread. `keep` leaves the session open for the next reading.
pub fn load(keep: bool) -> Option<f64> {
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let lib = (*st.lib.get_or_insert_with(open))?;
    if st.device.is_none() {
        let mut handle: *mut c_void = std::ptr::null_mut();
        // SAFETY: `init` takes no arguments; `by_index` writes a handle into `handle`, which
        // lives through the call. The lock keeps sessions from opening or closing at once.
        let ok = unsafe { (lib.init)() == SUCCESS && (lib.by_index)(0, &mut handle) == SUCCESS && !handle.is_null() };
        if !ok {
            // SAFETY: closing a session that may have opened; NVML ignores it otherwise.
            unsafe { (lib.shutdown)() };
            return None;
        }
        st.device = Some(handle as usize);
    }
    let mut rates = Utilization::default();
    // SAFETY: the handle came from `by_index` in the session still open; `rates` outlives the
    // call, which fills it.
    let read = unsafe { (lib.rates)(st.device? as *mut c_void, &mut rates) } == SUCCESS;
    if !keep || !read {
        st.device = None;
        // SAFETY: closes the session opened above; the handle is dropped with it.
        unsafe { (lib.shutdown)() };
    }
    read.then(|| (rates.gpu as f64 / 100.0).clamp(0.0, 1.0))
}
