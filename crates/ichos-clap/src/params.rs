use crate::instance::{Instance, with};
use crate::util::{write_cstr, write_cstr_raw};
use clap_sys::events::{
    CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_PARAM_VALUE, clap_event_param_value, clap_input_events,
    clap_output_events,
};
use clap_sys::ext::params::*;
use clap_sys::id::clap_id;
use clap_sys::plugin::clap_plugin;
use ichos_core::Plugin;
use ichos_core::wrapper::{from_stepped, stepped_value};
use ichos_params::Param;
use std::ffi::{CStr, c_char};

/// CLAP value for a parameter: `0..=1` for continuous ones, whole numbers
/// `0..=steps` for stepped ones (CLAP truncates stepped values to integers).
pub(crate) fn to_clap_value(param: &dyn Param, normalized: f32) -> f64 {
    match param.step_count() {
        Some(steps) => stepped_value(normalized, steps),
        None => param.host_of(normalized).clamp(0.0, 1.0) as f64,
    }
}

pub(crate) fn from_clap_value(param: &dyn Param, value: f64) -> f32 {
    match param.step_count() {
        Some(steps) => from_stepped(value, steps),
        None => param.normalized_of_host(from_stepped(value, 0)),
    }
}

pub(crate) fn vtable<P: Plugin>() -> clap_plugin_params {
    clap_plugin_params {
        count: Some(count::<P>),
        get_info: Some(get_info::<P>),
        get_value: Some(get_value::<P>),
        value_to_text: Some(value_to_text::<P>),
        text_to_value: Some(text_to_value::<P>),
        flush: Some(flush::<P>),
    }
}

unsafe extern "C" fn count<P: Plugin>(plugin: *const clap_plugin) -> u32 {
    with::<P, _>(plugin, 0, |this| this.table().map_or(0, |t| t.len() as u32))
}

unsafe extern "C" fn get_info<P: Plugin>(
    plugin: *const clap_plugin,
    index: u32,
    info: *mut clap_param_info,
) -> bool {
    if info.is_null() {
        return false;
    }
    with::<P, _>(plugin, false, |this| {
        let Some(table) = this.table() else {
            return false;
        };
        let Some(param) = table.get(index as usize) else {
            return false;
        };
        let info = unsafe { &mut *info };
        info.id = param.hash();
        info.flags = CLAP_PARAM_IS_AUTOMATABLE;
        if table.is_bypass(param.hash()) {
            info.flags |= CLAP_PARAM_IS_BYPASS | CLAP_PARAM_IS_STEPPED;
        }
        if param.is_poly_modulatable() {
            info.flags |= CLAP_PARAM_IS_MODULATABLE
                | CLAP_PARAM_IS_MODULATABLE_PER_NOTE_ID
                | CLAP_PARAM_IS_MODULATABLE_PER_KEY
                | CLAP_PARAM_IS_MODULATABLE_PER_CHANNEL
                | CLAP_PARAM_IS_MODULATABLE_PER_PORT;
        }
        info.cookie = std::ptr::null_mut();
        write_cstr(&mut info.name, param.name());
        write_cstr(&mut info.module, "");
        match param.step_count() {
            Some(steps) => {
                info.flags |= CLAP_PARAM_IS_STEPPED;
                info.min_value = 0.0;
                info.max_value = steps as f64;
            }
            None => {
                info.min_value = 0.0;
                info.max_value = 1.0;
            }
        }
        info.default_value = to_clap_value(param, param.default_normalized());
        true
    })
}

unsafe extern "C" fn get_value<P: Plugin>(
    plugin: *const clap_plugin,
    id: clap_id,
    out: *mut f64,
) -> bool {
    if out.is_null() {
        return false;
    }
    with::<P, _>(plugin, false, |this| {
        match this.table().and_then(|t| t.by_hash(id)) {
            Some(param) => {
                unsafe { *out = to_clap_value(param, param.normalized()) };
                true
            }
            None => false,
        }
    })
}

unsafe extern "C" fn value_to_text<P: Plugin>(
    plugin: *const clap_plugin,
    id: clap_id,
    value: f64,
    out: *mut c_char,
    capacity: u32,
) -> bool {
    with::<P, _>(plugin, false, |this| {
        match this.table().and_then(|t| t.by_hash(id)) {
            Some(param) => {
                let text = format!(
                    "{}{}",
                    param.format_normalized(from_clap_value(param, value)),
                    param.unit()
                );
                unsafe { write_cstr_raw(out, capacity, &text) }
            }
            None => false,
        }
    })
}

unsafe extern "C" fn text_to_value<P: Plugin>(
    plugin: *const clap_plugin,
    id: clap_id,
    text: *const c_char,
    out: *mut f64,
) -> bool {
    if text.is_null() || out.is_null() {
        return false;
    }
    let Ok(text) = unsafe { CStr::from_ptr(text) }.to_str() else {
        return false;
    };
    with::<P, _>(plugin, false, |this| {
        let Some(param) = this.table().and_then(|t| t.by_hash(id)) else {
            return false;
        };
        match param.parse(text) {
            Some(normalized) => {
                unsafe { *out = to_clap_value(param, normalized) };
                true
            }
            None => false,
        }
    })
}

/// Called when the plugin isn't processing: apply host changes, report GUI edits.
unsafe extern "C" fn flush<P: Plugin>(
    plugin: *const clap_plugin,
    input: *const clap_input_events,
    output: *const clap_output_events,
) {
    with::<P, _>(plugin, (), |this: &Instance<P>| {
        let Some(table) = this.table() else { return };
        if !input.is_null() {
            let list = unsafe { &*input };
            if let (Some(size), Some(get)) = (list.size, list.get) {
                for i in 0..unsafe { size(list) } {
                    let h = unsafe { get(list, i) };
                    if h.is_null() {
                        continue;
                    }
                    let header = unsafe { &*h };
                    if header.space_id == CLAP_CORE_EVENT_SPACE_ID
                        && header.type_ == CLAP_EVENT_PARAM_VALUE
                    {
                        let pv = unsafe { &*(h as *const clap_event_param_value) };
                        if let Some(param) = table.by_hash(pv.param_id) {
                            param.set_normalized(from_clap_value(param, pv.value));
                        }
                    }
                }
            }
        }
        if !output.is_null() {
            if let Some(gui) = this.gui_host.get() {
                unsafe { crate::events::write_param_edits(&*output, table, gui) };
            }
        }
    })
}
