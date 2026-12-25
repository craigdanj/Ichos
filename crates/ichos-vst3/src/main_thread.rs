//! Calls a function on the main thread at the audio thread's request.
//!
//! VST3 takes some news (a new latency) on the main thread only, and has no
//! way for a plugin to ask to be called there. So this goes through the
//! system's own event loop, which every host with windows runs.

#[cfg(any(target_os = "macos", all(windows, target_pointer_width = "64")))]
use std::rc::Rc;

/// Runs its function on the thread that made it, soon after [`wake`](Self::wake).
/// Make and drop it on the main thread.
///
/// On macOS and Windows only. Elsewhere (Linux, whose hosts run their own
/// kinds of event loop) `wake` does nothing, and the news waits for the
/// host's next call on the main thread.
pub(crate) struct MainThread(#[allow(dead_code)] Option<imp::Waker>);

type Callback = Box<dyn Fn()>;

impl MainThread {
    /// Whether [`wake`](Self::wake) works on this system.
    pub const WAKES: bool = cfg!(any(
        target_os = "macos",
        all(windows, target_pointer_width = "64")
    ));

    pub fn new(callback: impl Fn() + 'static) -> Self {
        Self(imp::Waker::new(Box::new(callback)))
    }

    /// Real-time safe: allocates nothing and doesn't wait. Any thread.
    pub fn wake(&self) {
        if let Some(waker) = &self.0 {
            waker.wake();
        }
    }
}

// SAFETY: other threads only call `wake`, which passes a handle to a system
// call that any thread may make. The function runs on the main thread.
unsafe impl Send for MainThread {}
unsafe impl Sync for MainThread {}

/// # Safety
/// `callback` came from `Rc::into_raw` on this thread and is still held.
#[cfg(any(target_os = "macos", all(windows, target_pointer_width = "64")))]
unsafe fn call(callback: *const Callback) {
    // held here too, in case the host drops the plugin during the call
    let callback = unsafe {
        Rc::increment_strong_count(callback);
        Rc::from_raw(callback)
    };
    // a panic must not cross into the system's event loop
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback()));
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Callback, Rc, call};
    use std::ffi::{c_int, c_void};

    // libdispatch, part of libSystem, which every program links
    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        static _dispatch_source_type_data_add: c_void;
        fn dispatch_source_create(
            kind: *const c_void,
            handle: usize,
            mask: usize,
            queue: *const c_void,
        ) -> *mut c_void;
        fn dispatch_set_context(object: *mut c_void, context: *mut c_void);
        fn dispatch_source_set_event_handler_f(
            source: *mut c_void,
            handler: extern "C" fn(*mut c_void),
        );
        fn dispatch_source_merge_data(source: *mut c_void, value: usize);
        fn dispatch_source_cancel(source: *mut c_void);
        fn dispatch_resume(object: *mut c_void);
        fn dispatch_release(object: *mut c_void);
        fn pthread_main_np() -> c_int;
    }

    /// A counter that the main queue watches. Raising it is a few atomic
    /// operations and at most a message to the main thread.
    pub struct Waker {
        source: *mut c_void,
        callback: *const Callback,
    }

    extern "C" fn fired(context: *mut c_void) {
        // SAFETY: `Waker` holds it until it has cancelled the source.
        unsafe { call(context as *const Callback) };
    }

    impl Waker {
        pub fn new(callback: Callback) -> Option<Self> {
            // SAFETY: plain libdispatch calls, in the documented order.
            unsafe {
                let source = dispatch_source_create(
                    &raw const _dispatch_source_type_data_add,
                    0,
                    0,
                    &raw const _dispatch_main_q,
                );
                if source.is_null() {
                    return None;
                }
                let callback = Rc::into_raw(Rc::new(callback));
                dispatch_set_context(source, callback.cast_mut().cast());
                dispatch_source_set_event_handler_f(source, fired);
                dispatch_resume(source);
                Some(Self { source, callback })
            }
        }

        pub fn wake(&self) {
            // SAFETY: `source` lives until drop.
            unsafe { dispatch_source_merge_data(self.source, 1) };
        }
    }

    impl Drop for Waker {
        fn drop(&mut self) {
            // SAFETY: a cancelled source never calls its handler again, and
            // on the main thread no call can be under way.
            unsafe {
                dispatch_source_cancel(self.source);
                dispatch_release(self.source);
                if pthread_main_np() != 0 {
                    drop(Rc::from_raw(self.callback));
                }
                // else the main thread may be in it right now: leak it
            }
        }
    }
}

#[cfg(all(windows, target_pointer_width = "64"))]
mod imp {
    use super::{Callback, Rc, call};
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(
            ex_style: u32,
            class: *const u16,
            name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: *mut c_void,
            menu: *mut c_void,
            instance: *mut c_void,
            param: *const c_void,
        ) -> *mut c_void;
        fn DestroyWindow(window: *mut c_void) -> i32;
        fn SetWindowLongPtrW(window: *mut c_void, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(window: *mut c_void, index: i32) -> isize;
        fn DefWindowProcW(window: *mut c_void, message: u32, w: usize, l: isize) -> isize;
        fn PostMessageW(window: *mut c_void, message: u32, w: usize, l: isize) -> i32;
    }

    /// Makes a window that only receives messages.
    const HWND_MESSAGE: *mut c_void = -3isize as *mut c_void;
    const GWLP_WNDPROC: i32 = -4;
    const GWLP_USERDATA: i32 = -21;
    const WAKE: u32 = 0x8000; // WM_APP

    /// An invisible window: posting it a message has the thread that made it
    /// handle that in its event loop.
    pub struct Waker {
        window: *mut c_void,
        callback: *const Callback,
    }

    unsafe extern "system" fn procedure(
        window: *mut c_void,
        message: u32,
        w: usize,
        l: isize,
    ) -> isize {
        if message == WAKE {
            // SAFETY: set in `new`, and `Waker` holds it until the window is gone.
            unsafe { call(GetWindowLongPtrW(window, GWLP_USERDATA) as *const Callback) };
            return 0;
        }
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    impl Waker {
        pub fn new(callback: Callback) -> Option<Self> {
            // A window of a class the system has already: one of our own
            // would outlive the plugin's library when the host unloads it.
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: plain user32 calls; `class` ends in a zero.
            unsafe {
                let window = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    null_mut(),
                    null(),
                );
                if window.is_null() {
                    return None;
                }
                let callback = Rc::into_raw(Rc::new(callback));
                SetWindowLongPtrW(window, GWLP_USERDATA, callback as isize);
                SetWindowLongPtrW(window, GWLP_WNDPROC, procedure as *const () as isize);
                Some(Self { window, callback })
            }
        }

        pub fn wake(&self) {
            // SAFETY: the window lives until drop.
            unsafe { PostMessageW(self.window, WAKE, 0, 0) };
        }
    }

    impl Drop for Waker {
        fn drop(&mut self) {
            // SAFETY: only the thread that made a window can destroy it, and
            // only that thread runs `procedure`, so then no call is under way.
            unsafe {
                if DestroyWindow(self.window) != 0 {
                    drop(Rc::from_raw(self.callback));
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", all(windows, target_pointer_width = "64"))))]
mod imp {
    pub enum Waker {}

    impl Waker {
        pub fn new(_: super::Callback) -> Option<Self> {
            None
        }

        pub fn wake(&self) {}
    }
}
