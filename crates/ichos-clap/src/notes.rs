//! Names for keys, such as the drums of a kit (`clap.note-name`).

use crate::instance::with;
use crate::util::write_cstr;
use clap_sys::ext::note_name::{clap_note_name, clap_plugin_note_name};
use clap_sys::plugin::clap_plugin;
use ichos_core::Plugin;

pub(crate) fn vtable<P: Plugin>() -> clap_plugin_note_name {
    clap_plugin_note_name {
        count: Some(count::<P>),
        get: Some(get::<P>),
    }
}

unsafe extern "C" fn count<P: Plugin>(plugin: *const clap_plugin) -> u32 {
    with::<P, _>(plugin, 0, |this| {
        this.note_names().map_or(0, |n| n.get().len() as u32)
    })
}

unsafe extern "C" fn get<P: Plugin>(
    plugin: *const clap_plugin,
    index: u32,
    out: *mut clap_note_name,
) -> bool {
    with::<P, _>(plugin, false, |this| {
        let name = this
            .note_names()
            .and_then(|n| n.get().into_iter().nth(index as usize));
        let (Some(name), false) = (name, out.is_null()) else {
            return false;
        };
        let out = unsafe { &mut *out };
        write_cstr(&mut out.name, &name.name);
        // -1 is every port, key or channel
        out.port = -1;
        out.key = name.key.map_or(-1, i16::from);
        out.channel = name.channel.map_or(-1, i16::from);
        true
    })
}
