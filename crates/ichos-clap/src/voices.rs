//! How many notes the plugin can play at once (`clap.voice-info`).

use crate::instance::with;
use clap_sys::ext::voice_info::{
    CLAP_VOICE_INFO_SUPPORTS_OVERLAPPING_NOTES, clap_plugin_voice_info, clap_voice_info,
};
use clap_sys::plugin::clap_plugin;
use ichos_core::Plugin;

pub(crate) fn vtable<P: Plugin>() -> clap_plugin_voice_info {
    clap_plugin_voice_info {
        get: Some(get::<P>),
    }
}

unsafe extern "C" fn get<P: Plugin>(plugin: *const clap_plugin, out: *mut clap_voice_info) -> bool {
    with::<P, _>(plugin, false, |this| {
        let voices = this.timing.get().and_then(|t| t.voices());
        let (Some(voices), false) = (voices, out.is_null()) else {
            return false;
        };
        unsafe {
            *out = clap_voice_info {
                voice_count: voices.count,
                voice_capacity: voices.capacity.max(voices.count),
                flags: if voices.overlapping {
                    CLAP_VOICE_INFO_SUPPORTS_OVERLAPPING_NOTES
                } else {
                    0
                },
            }
        };
        true
    })
}
