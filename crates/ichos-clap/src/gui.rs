//! The CLAP GUI extension: embedded editors only (no floating windows).

use crate::instance::{Instance, with};
use clap_sys::ext::gui::*;
use clap_sys::plugin::clap_plugin;
use ichos_core::{EditorWindow, GuiHost, ParentWindow, Plugin};
use std::ffi::{CStr, c_char};
use std::sync::Arc;

#[cfg(target_os = "macos")]
const API: &CStr = CLAP_WINDOW_API_COCOA;
#[cfg(target_os = "windows")]
const API: &CStr = CLAP_WINDOW_API_WIN32;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const API: &CStr = CLAP_WINDOW_API_X11;

/// GUI state for one instance. Main thread only.
#[derive(Default)]
pub(crate) struct GuiState {
    created: bool,
    scale: f64,
    window: Option<Box<dyn EditorWindow>>,
}

pub(crate) fn vtable<P: Plugin>() -> clap_plugin_gui {
    clap_plugin_gui {
        is_api_supported: Some(is_api_supported),
        get_preferred_api: Some(get_preferred_api),
        create: Some(create::<P>),
        destroy: Some(destroy::<P>),
        set_scale: Some(set_scale::<P>),
        get_size: Some(get_size::<P>),
        can_resize: Some(can_resize::<P>),
        get_resize_hints: Some(get_resize_hints::<P>),
        adjust_size: Some(adjust_size::<P>),
        set_size: Some(set_size::<P>),
        set_parent: Some(set_parent::<P>),
        set_transient: Some(set_transient),
        suggest_title: Some(suggest_title),
        show: Some(show::<P>),
        hide: Some(hide::<P>),
    }
}

fn api_ok(api: *const c_char, floating: bool) -> bool {
    !floating && !api.is_null() && unsafe { CStr::from_ptr(api) } == API
}

unsafe extern "C" fn is_api_supported(
    _: *const clap_plugin,
    api: *const c_char,
    floating: bool,
) -> bool {
    api_ok(api, floating)
}

unsafe extern "C" fn get_preferred_api(
    _: *const clap_plugin,
    api: *mut *const c_char,
    floating: *mut bool,
) -> bool {
    if api.is_null() || floating.is_null() {
        return false;
    }
    unsafe {
        *api = API.as_ptr();
        *floating = false;
    }
    true
}

unsafe extern "C" fn create<P: Plugin>(
    plugin: *const clap_plugin,
    api: *const c_char,
    floating: bool,
) -> bool {
    if !api_ok(api, floating) {
        return false;
    }
    with::<P, _>(plugin, false, |this| {
        let mut gui = this.gui.lock().unwrap_or_else(|e| e.into_inner());
        gui.created = true;
        true
    })
}

unsafe extern "C" fn destroy<P: Plugin>(plugin: *const clap_plugin) {
    with::<P, _>(plugin, (), |this| {
        let mut gui = this.gui.lock().unwrap_or_else(|e| e.into_inner());
        gui.window = None; // closes the editor
        gui.created = false;
    })
}

unsafe extern "C" fn set_scale<P: Plugin>(plugin: *const clap_plugin, scale: f64) -> bool {
    with::<P, _>(plugin, false, |this| {
        this.gui.lock().unwrap_or_else(|e| e.into_inner()).scale = scale;
        true
    })
}

fn editor_size<P: Plugin>(this: &Instance<P>) -> Option<(u32, u32)> {
    let gui = this.gui.lock().ok()?;
    if let Some(w) = &gui.window {
        return Some(w.size());
    }
    this.editor.lock().ok()?.as_ref().map(|e| e.size())
}

unsafe extern "C" fn get_size<P: Plugin>(
    plugin: *const clap_plugin,
    width: *mut u32,
    height: *mut u32,
) -> bool {
    if width.is_null() || height.is_null() {
        return false;
    }
    with::<P, _>(plugin, false, |this| match editor_size(this) {
        Some((w, h)) => {
            unsafe {
                *width = w;
                *height = h;
            }
            true
        }
        None => false,
    })
}

unsafe extern "C" fn can_resize<P: Plugin>(plugin: *const clap_plugin) -> bool {
    with::<P, _>(plugin, false, |this| {
        this.editor
            .lock()
            .ok()
            .and_then(|e| e.as_ref().map(|e| e.resizable()))
            .unwrap_or(false)
    })
}

/// The aspect ratio the editor keeps, if it scales rather than reflows.
unsafe fn aspect_ratio<P: Plugin>(plugin: *const clap_plugin) -> Option<(u32, u32)> {
    with::<P, _>(plugin, None, |this| {
        this.editor
            .lock()
            .ok()
            .and_then(|e| e.as_ref().and_then(|e| e.aspect_ratio()))
    })
}

unsafe extern "C" fn get_resize_hints<P: Plugin>(
    plugin: *const clap_plugin,
    hints: *mut clap_gui_resize_hints,
) -> bool {
    if hints.is_null() {
        return false;
    }
    let resizable = unsafe { can_resize::<P>(plugin) };
    let aspect = unsafe { aspect_ratio::<P>(plugin) };
    let (aspect_ratio_width, aspect_ratio_height) = aspect.unwrap_or((1, 1));
    unsafe {
        *hints = clap_gui_resize_hints {
            can_resize_horizontally: resizable,
            can_resize_vertically: resizable,
            preserve_aspect_ratio: resizable && aspect.is_some(),
            aspect_ratio_width,
            aspect_ratio_height,
        };
    }
    true
}

unsafe extern "C" fn adjust_size<P: Plugin>(
    plugin: *const clap_plugin,
    width: *mut u32,
    height: *mut u32,
) -> bool {
    // A resizable editor takes any size down to its minimum, in its shape
    // if it keeps one; fixed editors keep theirs.
    if unsafe { can_resize::<P>(plugin) } {
        if width.is_null() || height.is_null() {
            return false;
        }
        let min = with::<P, _>(plugin, (1, 1), |this| {
            this.editor
                .lock()
                .ok()
                .and_then(|e| e.as_ref().map(|e| e.min_size()))
                .unwrap_or((1, 1))
        });
        let aspect = unsafe { aspect_ratio::<P>(plugin) };
        unsafe {
            (*width, *height) = ichos_core::fit_editor_size((*width, *height), min, aspect);
        }
        true
    } else {
        unsafe { get_size::<P>(plugin, width, height) }
    }
}

unsafe extern "C" fn set_size<P: Plugin>(
    plugin: *const clap_plugin,
    width: u32,
    height: u32,
) -> bool {
    with::<P, _>(plugin, false, |this| {
        let mut gui = this.gui.lock().unwrap_or_else(|e| e.into_inner());
        match gui.window.as_mut() {
            Some(w) => w.set_size(width, height) || w.size() == (width, height),
            None => false,
        }
    })
}

unsafe extern "C" fn set_parent<P: Plugin>(
    plugin: *const clap_plugin,
    window: *const clap_window,
) -> bool {
    if window.is_null() {
        return false;
    }
    let window = unsafe { &*window };
    if !api_ok(window.api, false) {
        return false;
    }
    #[cfg(target_os = "macos")]
    let parent = ParentWindow::AppKit(unsafe { window.specific.cocoa });
    #[cfg(target_os = "windows")]
    let parent = ParentWindow::Win32(unsafe { window.specific.win32 });
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[allow(clippy::useless_conversion)] // c_ulong is 32-bit on some targets
    let parent = ParentWindow::X11(u64::from(unsafe { window.specific.x11 }));

    with::<P, _>(plugin, false, |this| {
        let mut gui = this.gui.lock().unwrap_or_else(|e| e.into_inner());
        if !gui.created {
            return false;
        }
        gui.window = None;
        let Some(host) = this.gui_host.get().cloned() else {
            return false;
        };
        let scale = if gui.scale > 0.0 { gui.scale } else { 1.0 };
        let mut editor = this.editor.lock().unwrap_or_else(|e| e.into_inner());
        let Some(editor) = editor.as_mut() else {
            return false;
        };
        match editor.attach(parent, host as Arc<dyn GuiHost>, scale) {
            Ok(w) => {
                gui.window = Some(w);
                true
            }
            Err(_) => false,
        }
    })
}

unsafe extern "C" fn set_transient(_: *const clap_plugin, _: *const clap_window) -> bool {
    false // floating windows aren't supported
}

unsafe extern "C" fn suggest_title(_: *const clap_plugin, _: *const c_char) {}

unsafe extern "C" fn show<P: Plugin>(plugin: *const clap_plugin) -> bool {
    with::<P, _>(plugin, false, |this| {
        this.gui.lock().is_ok_and(|g| g.window.is_some())
    })
}

unsafe extern "C" fn hide<P: Plugin>(plugin: *const clap_plugin) -> bool {
    // Embedded editors are shown and hidden with their parent window.
    unsafe { show::<P>(plugin) }
}
