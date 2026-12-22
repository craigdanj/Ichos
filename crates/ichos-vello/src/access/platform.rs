//! The screen reader's side: an AccessKit adapter on the editor's native
//! view (an `NSView` on macOS, an `HWND` on Windows, AT-SPI on Linux).

#![allow(unsafe_code)] // Handing the window's native view to AccessKit.

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use ichos_wgpu_baseview::baseview::WindowContext;
use std::sync::{Arc, Mutex};

/// Requests from the screen reader, waiting for the next frame.
pub(crate) type Requests = Arc<Mutex<Vec<ActionRequest>>>;

/// The tree as of the last frame, for a screen reader that starts after
/// the editor opens.
pub(crate) type Latest = Arc<Mutex<Option<TreeUpdate>>>;

struct Activation(Latest);

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.lock().ok()?.clone()
    }
}

struct Actions(Requests);

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        if let Ok(mut queue) = self.0.lock() {
            // A screen reader can't flood the editor between frames.
            if queue.len() < 64 {
                queue.push(request);
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct Deactivation;

#[cfg(target_os = "linux")]
impl accesskit::DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {}
}

/// One adapter for the editor's window.
pub(crate) struct Adapter {
    #[cfg(target_os = "macos")]
    inner: accesskit_macos::SubclassingAdapter,
    #[cfg(target_os = "windows")]
    inner: accesskit_windows::SubclassingAdapter,
    #[cfg(target_os = "linux")]
    inner: accesskit_unix::Adapter,
}

impl std::fmt::Debug for Adapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Adapter").finish_non_exhaustive()
    }
}

// SAFETY: the adapter is made, used and dropped on the window's own thread,
// inside the window's handler; the `Send` bound on the handler is only for
// moving it there before the window exists, when there is no adapter yet.
unsafe impl Send for Adapter {}

impl Adapter {
    /// Attaches to `window`'s native view, or `None` where that isn't
    /// possible (an unsupported platform, or no handle).
    #[allow(unused_variables)]
    pub(crate) fn new(window: &WindowContext, requests: Requests, latest: Latest) -> Option<Self> {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[cfg(target_os = "macos")]
        {
            let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
                return None;
            };
            let view = handle.ns_view.as_ptr();
            // SAFETY: baseview's view lives as long as its window, which
            // outlives this adapter (it's dropped with the handler).
            let inner = std::panic::catch_unwind(|| unsafe {
                accesskit_macos::SubclassingAdapter::new(
                    view,
                    Activation(latest),
                    Actions(requests),
                )
            })
            .ok()?;
            Some(Self { inner })
        }
        #[cfg(target_os = "windows")]
        {
            let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
                return None;
            };
            let hwnd = accesskit_windows::HWND(handle.hwnd.get() as *mut std::ffi::c_void);
            // It refuses (panics) once the window is visible: an editor
            // opened that way just goes without.
            let inner = std::panic::catch_unwind(move || {
                accesskit_windows::SubclassingAdapter::new(
                    hwnd,
                    Activation(latest),
                    Actions(requests),
                )
            })
            .map_err(|_| log::info!("no screen reader support: the window was already shown"))
            .ok()?;
            Some(Self { inner })
        }
        #[cfg(target_os = "linux")]
        {
            let inner =
                accesskit_unix::Adapter::new(Activation(latest), Actions(requests), Deactivation);
            Some(Self { inner })
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        None
    }

    /// Sends the screen reader the tree, if one is listening.
    pub(crate) fn update(&mut self, update: impl FnOnce() -> TreeUpdate) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(events) = self.inner.update_if_active(update) {
            events.raise();
        }
        #[cfg(target_os = "linux")]
        self.inner.update_if_active(update);
    }

    /// Tells the screen reader whether the editor has keyboard focus.
    pub(crate) fn focused(&mut self, focused: bool) {
        #[cfg(target_os = "macos")]
        if let Some(events) = self.inner.update_view_focus_state(focused) {
            events.raise();
        }
        #[cfg(target_os = "windows")]
        let _ = focused; // the subclassing adapter follows window messages
        #[cfg(target_os = "linux")]
        self.inner.update_window_focus_state(focused);
    }
}
