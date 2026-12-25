//! Which knobs the host has on a controller or automates
//! (`clap.param-indication`).

use crate::instance::with;
use clap_sys::color::clap_color;
use clap_sys::ext::param_indication::*;
use clap_sys::plugin::clap_plugin;
use ichos_core::{Automation, HardwareLink, Plugin};
use std::ffi::{CStr, c_char};

pub(crate) fn vtable<P: Plugin>() -> clap_plugin_param_indication {
    clap_plugin_param_indication {
        set_mapping: Some(set_mapping::<P>),
        set_automation: Some(set_automation::<P>),
    }
}

/// # Safety
/// `text` must be null or a C string.
unsafe fn text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    let text = unsafe { CStr::from_ptr(text) };
    text.to_string_lossy().trim().to_owned()
}

/// # Safety
/// `color` must be null or valid.
unsafe fn rgb(color: *const clap_color) -> Option<[u8; 3]> {
    let color = unsafe { color.as_ref() }?;
    // transparent is CLAP's "no color"
    (color.alpha > 0).then_some([color.red, color.green, color.blue])
}

unsafe extern "C" fn set_mapping<P: Plugin>(
    plugin: *const clap_plugin,
    param: u32,
    has_mapping: bool,
    color: *const clap_color,
    label: *const c_char,
    description: *const c_char,
) {
    with::<P, _>(plugin, (), |this| {
        let Some(table) = this.table().filter(|t| t.index_of(param).is_some()) else {
            return;
        };
        let link = has_mapping.then(|| unsafe {
            HardwareLink {
                label: text(label),
                description: text(description),
                color: rgb(color),
            }
        });
        table.param_marks().set_hardware(param, link);
    })
}

unsafe extern "C" fn set_automation<P: Plugin>(
    plugin: *const clap_plugin,
    param: u32,
    state: u32,
    color: *const clap_color,
) {
    with::<P, _>(plugin, (), |this| {
        let Some(table) = this.table().filter(|t| t.index_of(param).is_some()) else {
            return;
        };
        let automation = match state {
            CLAP_PARAM_INDICATION_AUTOMATION_PRESENT => Automation::Present,
            CLAP_PARAM_INDICATION_AUTOMATION_PLAYING => Automation::Playing,
            CLAP_PARAM_INDICATION_AUTOMATION_RECORDING => Automation::Recording,
            CLAP_PARAM_INDICATION_AUTOMATION_OVERRIDING => Automation::Overridden,
            _ => Automation::None,
        };
        let color = unsafe { rgb(color) };
        table.param_marks().set_automation(param, automation, color);
    })
}
