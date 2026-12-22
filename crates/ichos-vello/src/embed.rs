//! Vello editors embedded in a host window.

#![allow(unsafe_code)] // Wrapping a host-supplied native window handle.

use crate::render::VelloApp;
use ichos_core::{EditorError, EditorWindow, ParentWindow};
use ichos_wgpu_baseview::baseview::{Window, dpi::LogicalSize};
use ichos_wgpu_baseview::{WgpuWindow, WgpuWindowSettings};
use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};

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

pub(crate) struct EmbeddedWindow {
    window: Option<Window>,
    size: (u32, u32),
    min_size: (u32, u32),
    aspect: Option<(u32, u32)>,
}

impl EditorWindow for EmbeddedWindow {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn set_size(&mut self, width: u32, height: u32) -> bool {
        let (width, height) =
            ichos_core::fit_editor_size((width, height), self.min_size, self.aspect);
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
    settings: WgpuWindowSettings,
    app: VelloApp<S>,
    parent: ParentWindow,
    scale: f64,
    size: (u32, u32),
    min_size: (u32, u32),
    aspect: Option<(u32, u32)>,
) -> Result<Box<dyn EditorWindow>, EditorError> {
    let parent = Parent(raw_handle(parent)?);
    let settings = WgpuWindowSettings {
        fallback_scale_factor: (scale > 0.0).then_some(scale),
        ..settings
    }
    .with_parent(&parent);
    let window = WgpuWindow::create(settings, app)
        .map_err(|e| EditorError(format!("couldn't open editor window: {e}")))?;
    window
        .show()
        .map_err(|e| EditorError(format!("couldn't show editor window: {e}")))?;
    Ok(Box::new(EmbeddedWindow {
        window: Some(window),
        size,
        min_size,
        aspect,
    }))
}
