//! Plugin editors embedded in a host window, via baseview.

#![allow(unsafe_code)] // Wrapping a host-supplied native window handle.

use crate::Inner;
use ichos_core::{EditorError, EditorWindow, ParentWindow, UndoHost};
use ichos_egui_baseview::baseview::{Window, dpi::LogicalSize};
use ichos_egui_baseview::{EguiWindow, EguiWindowSettings, Frame};
use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A host window handle, in the form baseview accepts.
struct Parent(RawWindowHandle);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the host guarantees the parent window outlives the editor
        // (CLAP and VST3 both require closing the editor before destroying it).
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

fn raw_handle(parent: ParentWindow) -> Result<RawWindowHandle, EditorError> {
    use raw_window_handle::*;
    let null = || EditorError("the host passed a null window".into());
    Ok(match parent {
        ParentWindow::X11(id) => {
            if id == 0 {
                return Err(null());
            }
            RawWindowHandle::Xlib(XlibWindowHandle::new(id as std::ffi::c_ulong))
        }
        ParentWindow::AppKit(view) => RawWindowHandle::AppKit(AppKitWindowHandle::new(
            std::ptr::NonNull::new(view).ok_or_else(null)?,
        )),
        ParentWindow::Win32(hwnd) => RawWindowHandle::Win32(Win32WindowHandle::new(
            std::num::NonZeroIsize::new(hwnd as isize).ok_or_else(null)?,
        )),
        _ => return Err(EditorError("this window system isn't supported".into())),
    })
}

/// The most frames a second an embedded editor draws.
const MAX_FRAME_RATE: f64 = 60.0;

struct PluginApp<S> {
    inner: Arc<Mutex<Inner<S>>>,
    host: Arc<UndoHost>,
}

impl<S: Send + 'static> ichos_egui_baseview::App for PluginApp<S> {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut Frame) {
        if let Ok(mut inner) = self.inner.lock() {
            egui::CentralPanel::default().show(ui, |panel| inner.draw(panel, &self.host));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
}

pub(crate) struct EmbeddedWindow {
    window: Option<Window>,
    size: (u32, u32),
    min_size: (u32, u32),
}

impl EditorWindow for EmbeddedWindow {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn set_size(&mut self, width: u32, height: u32) -> bool {
        let (width, height) = ichos_core::clamp_editor_size((width, height), self.min_size);
        match &self.window {
            Some(w) if w.is_resizable() => {
                let ok = w
                    .resize(LogicalSize::new(width as f64, height as f64))
                    .is_ok();
                if ok {
                    self.size = (width, height);
                }
                ok
            }
            _ => false,
        }
    }
}

impl Drop for EmbeddedWindow {
    fn drop(&mut self) {
        if let Some(w) = self.window.take() {
            w.close();
        }
    }
}

pub(crate) fn attach<S: Send + 'static>(
    inner: Arc<Mutex<Inner<S>>>,
    size: (u32, u32),
    min_size: (u32, u32),
    resizable: bool,
    parent: ParentWindow,
    host: Arc<UndoHost>,
    scale: f64,
) -> Result<Box<dyn EditorWindow>, EditorError> {
    let parent = Parent(raw_handle(parent)?);
    let settings = EguiWindowSettings::new()
        .with_title("Ichos editor")
        .with_size(LogicalSize::new(size.0 as f64, size.1 as f64))
        .with_resizable(resizable)
        .with_min_size(Some(LogicalSize::new(min_size.0 as f64, min_size.1 as f64)))
        .with_fallback_scale_factor((scale > 0.0).then_some(scale))
        // Plenty for animation, and spares the DAW's CPU on 120 Hz displays.
        .with_max_frame_rate(MAX_FRAME_RATE)
        .with_parent(&parent);
    let window = EguiWindow::create(settings, PluginApp { inner, host })
        .map_err(|e| EditorError(format!("couldn't open editor window: {e}")))?;
    window
        .show()
        .map_err(|e| EditorError(format!("couldn't show editor window: {e}")))?;
    Ok(Box::new(EmbeddedWindow {
        window: Some(window),
        size,
        min_size,
    }))
}
