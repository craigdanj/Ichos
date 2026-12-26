//! The LV2 UI: the plugin's own editor, embedded in the host's window.
//!
//! The UI reaches its plugin instance through instance-access (so it shares
//! the parameters the audio thread reads) and reports edits as control-port
//! values through the host's write function, which records them for
//! automation and sessions. Gestures go through `ui:touch` where the host has
//! it.

use crate::instance::{Handle, UiShared, feature};
use crate::sys::*;
use crate::ttl::plugin_uri;
use ichos_core::{EditorWindow, GuiHost, ParamEdit, ParentWindow, Plugin, QueuedHost};
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock, Weak};

/// The UI's URI: the plugin's, plus `#ui`.
pub fn ui_uri<P: Plugin>() -> String {
    format!("{}#ui", plugin_uri::<P>())
}

/// The UI descriptor for `P`. One UI per library.
pub fn ui_descriptor<P: Plugin>(index: u32) -> *const c_void {
    static DESCRIPTOR: OnceLock<usize> = OnceLock::new();
    if index != 0 {
        return std::ptr::null();
    }
    *DESCRIPTOR.get_or_init(|| {
        let uri = CString::new(ui_uri::<P>()).unwrap_or_default();
        Box::into_raw(Box::new(LV2UI_Descriptor {
            uri: uri.into_raw(),
            instantiate: instantiate::<P>,
            cleanup,
            port_event: Some(port_event),
            extension_data: Some(extension_data),
        })) as usize
    }) as *const c_void
}

/// Sends the editor's edits to the host as port values.
struct Link {
    shared: Arc<UiShared>,
    host: Arc<QueuedHost>,
    write: LV2UI_Write_Function,
    controller: LV2UI_Controller,
    touch: Option<LV2UI_Touch>,
}

// SAFETY: the controller and touch handle are only used on the host's UI
// thread: `flush` runs there (from `idle`, `cleanup`, or an edit made on that
// thread).
unsafe impl Send for Link {}
unsafe impl Sync for Link {}

impl Link {
    /// Hands queued edits to the host. UI thread.
    fn flush(&self) {
        let table = &self.shared.table;
        let params = self.shared.layout.params.clone();
        self.host.drain(|edit| {
            let (ParamEdit::Begin(hash) | ParamEdit::Set(hash, _) | ParamEdit::End(hash)) = edit;
            let Some((index, param)) = table.index_of(hash).and_then(|i| Some((i, table.get(i)?)))
            else {
                return;
            };
            let port = params.start + index as u32;
            match edit {
                ParamEdit::Set(_, normalized) => {
                    let value = if table.is_bypass(hash) {
                        // lv2:enabled is bypass the other way round
                        if normalized >= 0.5 { 0.0f32 } else { 1.0 }
                    } else {
                        param.host_plain_of(normalized)
                    };
                    unsafe {
                        (self.write)(self.controller, port, 4, 0, (&value as *const f32).cast())
                    };
                }
                ParamEdit::Begin(_) | ParamEdit::End(_) => {
                    if let Some(t) = self.touch {
                        unsafe { (t.touch)(t.handle, port, matches!(edit, ParamEdit::Begin(_))) };
                    }
                }
            }
        });
    }
}

struct Ui {
    link: Arc<Link>,
    window: Option<Box<dyn EditorWindow>>,
}

unsafe extern "C" fn instantiate<P: Plugin>(
    _: *const LV2UI_Descriptor,
    plugin: *const c_char,
    _bundle: *const c_char,
    write: LV2UI_Write_Function,
    controller: LV2UI_Controller,
    widget: *mut *mut c_void,
    features: *const *const LV2_Feature,
) -> LV2UI_Handle {
    let ours = !plugin.is_null()
        && unsafe { CStr::from_ptr(plugin) }.to_bytes() == plugin_uri::<P>().as_bytes();
    let handle = unsafe { feature::<c_void>(features, INSTANCE_ACCESS) }.filter(|h| !h.is_null());
    let parent = unsafe { feature::<c_void>(features, UI_PARENT) }.filter(|p| !p.is_null());
    let (true, Some(handle), Some(parent)) = (ours, handle, parent) else {
        return std::ptr::null_mut(); // a UI for another plugin, or a host without what we need
    };
    let touch = unsafe { feature::<LV2UI_Touch>(features, UI_TOUCH) }
        .filter(|t| !t.is_null())
        .map(|t| unsafe { *t });
    let resize = unsafe { feature::<LV2UI_Resize>(features, UI_RESIZE) }.filter(|r| !r.is_null());
    let shared = unsafe { &*(handle as *const Handle<P>) }.ui.clone();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let link = Arc::new_cyclic(|weak: &Weak<Link>| {
            let weak = weak.clone();
            let mut host = QueuedHost::new(move || {
                // macOS and Windows editors run on the host's UI thread, so edits
                // go out at once; on Linux the window has its own thread and
                // `idle` sends them.
                if cfg!(not(target_os = "linux")) {
                    if let Some(link) = weak.upgrade() {
                        link.flush();
                    }
                }
            });
            if P::INFO.wants_midi {
                host = host.with_midi_map(shared.table.midi_map().clone());
            }
            host = host
                .with_presets(shared.table.preset_sync().clone())
                .with_process_load(shared.table.process_load().clone());
            Link {
                shared: shared.clone(),
                host: Arc::new(host),
                write,
                controller,
                touch,
            }
        });
        let mut editor = shared.editor.lock().unwrap_or_else(|e| e.into_inner());
        let editor = editor.as_mut()?;
        #[cfg(target_os = "macos")]
        let window = ParentWindow::AppKit(parent as *mut c_void);
        #[cfg(target_os = "windows")]
        let window = ParentWindow::Win32(parent as *mut c_void);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let window = ParentWindow::X11(parent as usize as u64);
        let opened = editor
            .attach(window, link.host.clone() as Arc<dyn GuiHost>, 1.0)
            .ok()?;
        if let Some(resize) = resize {
            let (w, h) = opened.size();
            let resize = unsafe { &*resize };
            unsafe { (resize.ui_resize)(resize.handle, w as i32, h as i32) };
        }
        Some(Box::new(Ui {
            link,
            window: Some(opened),
        }))
    }));
    match result {
        Ok(Some(ui)) => {
            if !widget.is_null() {
                // The editor is a child of `parent`; hosts that embed through
                // ui:parent take the parent as the widget.
                unsafe { *widget = parent as *mut c_void };
            }
            Box::into_raw(ui) as LV2UI_Handle
        }
        _ => std::ptr::null_mut(),
    }
}

unsafe extern "C" fn cleanup(ui: LV2UI_Handle) {
    if ui.is_null() {
        return;
    }
    let mut ui = unsafe { Box::from_raw(ui as *mut Ui) };
    let _ = catch_unwind(AssertUnwindSafe(move || {
        ui.window.take(); // closes the editor
        ui.link.flush();
    }));
}

/// Parameters are shared with the instance, so the editor already sees the
/// host's changes; nothing to do.
unsafe extern "C" fn port_event(_: LV2UI_Handle, _: u32, _: u32, _: u32, _: *const c_void) {}

unsafe extern "C" fn idle(ui: LV2UI_Handle) -> i32 {
    if !ui.is_null() {
        let ui = unsafe { &*(ui as *const Ui) };
        let _ = catch_unwind(AssertUnwindSafe(|| ui.link.flush()));
    }
    0
}

static IDLE: LV2UI_Idle_Interface = LV2UI_Idle_Interface { idle };

unsafe extern "C" fn extension_data(uri: *const c_char) -> *const c_void {
    if !uri.is_null() && unsafe { CStr::from_ptr(uri) }.to_bytes() == UI_IDLE_INTERFACE.as_bytes() {
        (&IDLE as *const LV2UI_Idle_Interface).cast()
    } else {
        std::ptr::null()
    }
}
