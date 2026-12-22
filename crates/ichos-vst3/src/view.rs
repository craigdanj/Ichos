//! IPlugView: the plugin editor inside the host's window.

use crate::component::Shared;
use ichos_core::{EditorWindow, GuiHost, ParentWindow, Plugin};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::sync::Arc;
use std::sync::atomic::Ordering;
#[cfg(target_os = "linux")]
use vst3::ComWrapper;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef};

#[cfg(target_os = "linux")]
use vst3::Steinberg::Linux::{IRunLoop, IRunLoopTrait, ITimerHandler, ITimerHandlerTrait};

#[cfg(target_os = "macos")]
const PLATFORM: &CStr = c"NSView";
#[cfg(target_os = "windows")]
const PLATFORM: &CStr = c"HWND";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const PLATFORM: &CStr = c"X11EmbedWindowID";

pub(crate) struct View<P: Plugin> {
    shared: Arc<Shared<P>>,
    window: RefCell<Option<Box<dyn EditorWindow>>>,
    frame: RefCell<Option<ComPtr<IPlugFrame>>>,
    scale: Cell<f64>,
    #[cfg(target_os = "linux")]
    timer: RefCell<Option<(ComPtr<IRunLoop>, ComPtr<ITimerHandler>)>>,
}

impl<P: Plugin> Class for View<P> {
    type Interfaces = (IPlugView, IPlugViewContentScaleSupport);
}

impl<P: Plugin> View<P> {
    pub fn new(shared: Arc<Shared<P>>) -> Self {
        Self {
            shared,
            window: RefCell::new(None),
            frame: RefCell::new(None),
            scale: Cell::new(1.0),
            #[cfg(target_os = "linux")]
            timer: RefCell::new(None),
        }
    }

    fn min_size(&self) -> (u32, u32) {
        self.shared
            .editor
            .lock()
            .ok()
            .and_then(|e| e.as_ref().map(|e| e.min_size()))
            .unwrap_or((1, 1))
    }

    /// The aspect ratio the editor keeps, if it scales rather than reflows.
    fn aspect_ratio(&self) -> Option<(u32, u32)> {
        self.shared
            .editor
            .lock()
            .ok()
            .and_then(|e| e.as_ref().and_then(|e| e.aspect_ratio()))
    }

    fn size(&self) -> (u32, u32) {
        if let Some(w) = self.window.borrow().as_ref() {
            return w.size();
        }
        self.shared
            .editor
            .lock()
            .ok()
            .and_then(|e| e.as_ref().map(|e| e.size()))
            .unwrap_or((400, 300))
    }

    /// Linux: flush GUI edits from the host's run loop (the window has its own thread).
    #[cfg(target_os = "linux")]
    fn start_timer(&self) {
        let Some(frame) = self.frame.borrow().clone() else {
            return;
        };
        let Some(run_loop) = frame.cast::<IRunLoop>() else {
            return;
        };
        let Some(handler) = ComWrapper::new(Timer {
            shared: self.shared.clone(),
        })
        .to_com_ptr::<ITimerHandler>() else {
            return;
        };
        if unsafe { run_loop.registerTimer(handler.as_ptr(), 30) } == kResultOk {
            self.shared.has_timer.store(true, Ordering::Relaxed);
            *self.timer.borrow_mut() = Some((run_loop, handler));
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn start_timer(&self) {}

    fn stop_timer(&self) {
        #[cfg(target_os = "linux")]
        if let Some((run_loop, handler)) = self.timer.borrow_mut().take() {
            unsafe { run_loop.unregisterTimer(handler.as_ptr()) };
        }
        self.shared.has_timer.store(false, Ordering::Relaxed);
    }
}

#[cfg(target_os = "linux")]
struct Timer<P: Plugin> {
    shared: Arc<Shared<P>>,
}

#[cfg(target_os = "linux")]
impl<P: Plugin> Class for Timer<P> {
    type Interfaces = (ITimerHandler,);
}

#[cfg(target_os = "linux")]
impl<P: Plugin> ITimerHandlerTrait for Timer<P> {
    unsafe fn onTimer(&self) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.shared.flush_gui_edits()
        }));
    }
}

impl<P: Plugin> IPlugViewTrait for View<P> {
    unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
        if !kind.is_null() && unsafe { CStr::from_ptr(kind as *const c_char) } == PLATFORM {
            kResultTrue
        } else {
            kResultFalse
        }
    }

    unsafe fn attached(&self, parent: *mut c_void, kind: FIDString) -> tresult {
        if parent.is_null() || unsafe { self.isPlatformTypeSupported(kind) } != kResultTrue {
            return kResultFalse;
        }
        #[cfg(target_os = "macos")]
        let parent = ParentWindow::AppKit(parent);
        #[cfg(target_os = "windows")]
        let parent = ParentWindow::Win32(parent);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let parent = ParentWindow::X11(parent as usize as u64);

        let shared = self.shared.clone();
        let scale = self.scale.get();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut editor = shared.editor.lock().unwrap_or_else(|e| e.into_inner());
            let host = shared.gui_host.clone() as Arc<dyn GuiHost>;
            editor.as_mut().map(|e| e.attach(parent, host, scale))
        }));
        match result {
            Ok(Some(Ok(window))) => {
                *self.window.borrow_mut() = Some(window);
                self.start_timer();
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn removed(&self) -> tresult {
        self.stop_timer();
        self.shared.flush_gui_edits();
        self.window.borrow_mut().take(); // closes the editor
        kResultOk
    }

    unsafe fn onWheel(&self, _distance: f32) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyDown(&self, _key: char16, _code: int16, _mods: int16) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyUp(&self, _key: char16, _code: int16, _mods: int16) -> tresult {
        kResultFalse
    }

    unsafe fn getSize(&self, rect: *mut ViewRect) -> tresult {
        if rect.is_null() {
            return kInvalidArgument;
        }
        let (w, h) = self.size();
        unsafe {
            *rect = ViewRect {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            }
        };
        kResultOk
    }

    unsafe fn onSize(&self, rect: *mut ViewRect) -> tresult {
        if rect.is_null() {
            return kInvalidArgument;
        }
        let r = unsafe { *rect };
        let (w, h) = ichos_core::fit_editor_size(
            (
                (r.right - r.left).max(1) as u32,
                (r.bottom - r.top).max(1) as u32,
            ),
            self.min_size(),
            self.aspect_ratio(),
        );
        if let Some(window) = self.window.borrow_mut().as_mut() {
            window.set_size(w, h);
        }
        kResultOk
    }

    unsafe fn onFocus(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        *self.frame.borrow_mut() = unsafe { ComRef::from_raw(frame) }.map(|f| f.to_com_ptr());
        kResultOk
    }

    unsafe fn canResize(&self) -> tresult {
        let resizable = self
            .shared
            .editor
            .lock()
            .ok()
            .and_then(|e| e.as_ref().map(|e| e.resizable()))
            .unwrap_or(false);
        if resizable { kResultTrue } else { kResultFalse }
    }

    unsafe fn checkSizeConstraint(&self, rect: *mut ViewRect) -> tresult {
        if unsafe { self.canResize() } != kResultTrue {
            return kResultFalse;
        }
        if !rect.is_null() {
            // Fit the rect to the editor's minimum and shape, keeping its
            // top left.
            let r = unsafe { &mut *rect };
            let (w, h) = ichos_core::fit_editor_size(
                (
                    (r.right - r.left).max(1) as u32,
                    (r.bottom - r.top).max(1) as u32,
                ),
                self.min_size(),
                self.aspect_ratio(),
            );
            r.right = r.left + w as i32;
            r.bottom = r.top + h as i32;
        }
        kResultTrue
    }
}

impl<P: Plugin> IPlugViewContentScaleSupportTrait for View<P> {
    unsafe fn setContentScaleFactor(
        &self,
        factor: IPlugViewContentScaleSupport_::ScaleFactor,
    ) -> tresult {
        self.scale.set(factor as f64);
        kResultOk
    }
}

impl<P: Plugin> Drop for View<P> {
    fn drop(&mut self) {
        self.stop_timer();
    }
}
