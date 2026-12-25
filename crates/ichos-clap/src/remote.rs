//! Pages of parameters for hardware controllers (`clap.remote-controls`).

use crate::instance::with;
use crate::util::write_cstr;
use clap_sys::ext::remote_controls::{
    CLAP_REMOTE_CONTROLS_COUNT, clap_plugin_remote_controls, clap_remote_controls_page,
};
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::clap_plugin;
use ichos_core::{ControlPage, Plugin};

const _: () = assert!(ControlPage::KNOBS == CLAP_REMOTE_CONTROLS_COUNT);

pub(crate) fn vtable<P: Plugin>() -> clap_plugin_remote_controls {
    clap_plugin_remote_controls {
        count: Some(count::<P>),
        get: Some(get::<P>),
    }
}

unsafe extern "C" fn count<P: Plugin>(plugin: *const clap_plugin) -> u32 {
    with::<P, _>(plugin, 0, |this| {
        this.pages.get().map_or(0, |p| p.len() as u32)
    })
}

unsafe extern "C" fn get<P: Plugin>(
    plugin: *const clap_plugin,
    index: u32,
    out: *mut clap_remote_controls_page,
) -> bool {
    with::<P, _>(plugin, false, |this| {
        let (Some(page), false) = (
            this.pages.get().and_then(|p| p.get(index as usize)),
            out.is_null(),
        ) else {
            return false;
        };
        let out = unsafe { &mut *out };
        write_cstr(&mut out.section_name, &page.section);
        out.page_id = page.id;
        write_cstr(&mut out.page_name, &page.name);
        out.param_ids = page.params.map(|id| id.unwrap_or(CLAP_INVALID_ID));
        out.is_for_preset = false;
        true
    })
}
