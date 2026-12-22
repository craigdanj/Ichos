//! The CLAP surround and ambisonic extensions, from the plugin's
//! [`ChannelLayout`]s.

use clap_sys::ext::ambisonic::*;
use clap_sys::ext::audio_ports::{CLAP_PORT_MONO, CLAP_PORT_STEREO};
use clap_sys::ext::surround::*;
use clap_sys::plugin::clap_plugin;
use ichos_core::{ChannelLayout, Plugin};
use std::ffi::c_char;

/// The layout of the main audio port at `index`, or `None` for the sidechain
/// and ports that don't exist.
pub(crate) fn main_layout<P: Plugin>(is_input: bool, index: u32) -> Option<ChannelLayout> {
    let i = P::INFO;
    match (is_input, index) {
        (true, 0) if i.input_channels > 0 => Some(i.input_layout()),
        (false, 0) if i.output_channels > 0 => Some(i.output_layout()),
        _ => None,
    }
}

/// The `port_type` for a port with `channels` channels and, for a main
/// port, `layout`.
pub(crate) fn port_type(layout: Option<ChannelLayout>, channels: u32) -> *const c_char {
    match layout.unwrap_or(ChannelLayout::Auto).resolve(channels) {
        ChannelLayout::Mono => CLAP_PORT_MONO.as_ptr(),
        ChannelLayout::Stereo => CLAP_PORT_STEREO.as_ptr(),
        ChannelLayout::Ambisonic(_) => CLAP_PORT_AMBISONIC.as_ptr(),
        ChannelLayout::Discrete(_) | ChannelLayout::Auto => std::ptr::null(),
        _ => CLAP_PORT_SURROUND.as_ptr(),
    }
}

/// Whether the plugin has a port with a speaker (surround) layout.
pub(crate) fn has_surround<P: Plugin>() -> bool {
    [true, false]
        .into_iter()
        .any(|input| main_layout::<P>(input, 0).is_some_and(|l| l.clap_channel_map(0).is_some()))
}

/// Whether the plugin has an ambisonic port.
pub(crate) fn has_ambisonic<P: Plugin>() -> bool {
    [true, false]
        .into_iter()
        .any(|input| main_layout::<P>(input, 0).is_some_and(ChannelLayout::is_ambisonic))
}

pub(crate) fn surround_vtable<P: Plugin>() -> clap_plugin_surround {
    clap_plugin_surround {
        is_channel_mask_supported: Some(is_channel_mask_supported::<P>),
        get_channel_map: Some(get_channel_map::<P>),
    }
}

pub(crate) fn ambisonic_vtable<P: Plugin>() -> clap_plugin_ambisonic {
    clap_plugin_ambisonic {
        is_config_supported: Some(is_config_supported),
        get_config: Some(get_config::<P>),
    }
}

fn mask(map: &[u8]) -> u64 {
    map.iter().fold(0, |m, &p| m | 1 << p)
}

unsafe extern "C" fn is_channel_mask_supported<P: Plugin>(
    _: *const clap_plugin,
    channel_mask: u64,
) -> bool {
    // layouts are fixed: the plugin supports exactly its own
    [true, false].into_iter().any(|input| {
        main_layout::<P>(input, 0)
            .and_then(|l| l.clap_channel_map(0))
            .is_some_and(|map| mask(&map) == channel_mask)
    })
}

unsafe extern "C" fn get_channel_map<P: Plugin>(
    _: *const clap_plugin,
    is_input: bool,
    port_index: u32,
    channel_map: *mut u8,
    capacity: u32,
) -> u32 {
    let Some(map) = main_layout::<P>(is_input, port_index).and_then(|l| l.clap_channel_map(0))
    else {
        return 0;
    };
    if !channel_map.is_null() {
        let n = map.len().min(capacity as usize);
        // SAFETY: the host gives `capacity` writable bytes at `channel_map`
        unsafe { std::ptr::copy_nonoverlapping(map.as_ptr(), channel_map, n) };
    }
    map.len() as u32
}

unsafe extern "C" fn is_config_supported(
    _: *const clap_plugin,
    config: *const clap_ambisonic_config,
) -> bool {
    // SAFETY: the host passes a valid config or null
    unsafe { config.as_ref() }.is_some_and(|c| {
        c.ordering == CLAP_AMBISONIC_ORDERING_ACN
            && c.normalization == CLAP_AMBISONIC_NORMALIZATION_SN3D
    })
}

unsafe extern "C" fn get_config<P: Plugin>(
    _: *const clap_plugin,
    is_input: bool,
    port_index: u32,
    info: *mut clap_ambisonic_config,
) -> bool {
    let ambisonic = main_layout::<P>(is_input, port_index).is_some_and(|l| l.is_ambisonic());
    // SAFETY: the host passes a writable config or null
    match (ambisonic, unsafe { info.as_mut() }) {
        (true, Some(info)) => {
            info.ordering = CLAP_AMBISONIC_ORDERING_ACN;
            info.normalization = CLAP_AMBISONIC_NORMALIZATION_SN3D;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{Buffer, PluginInfo, ProcessContext, ProcessStatus};
    use ichos_params::NoParams;
    use std::ffi::CStr;
    use std::sync::Arc;

    #[derive(Default)]
    struct Bed;
    impl Plugin for Bed {
        const INFO: PluginInfo = PluginInfo {
            name: "Bed",
            id: "dev.ichos.test.bed",
            ..PluginInfo::effect()
        }
        .with_layouts(ChannelLayout::Ambisonic(1), ChannelLayout::Atmos714);
        type Params = NoParams;
        fn params(&self) -> Arc<NoParams> {
            Arc::new(NoParams)
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
    }

    #[test]
    fn surround_and_ambisonic_ports() {
        let ty = |input| unsafe {
            CStr::from_ptr(port_type(
                main_layout::<Bed>(input, 0),
                if input { 4 } else { 12 },
            ))
        };
        assert_eq!(ty(true), CLAP_PORT_AMBISONIC);
        assert_eq!(ty(false), CLAP_PORT_SURROUND);
        assert!(has_surround::<Bed>() && has_ambisonic::<Bed>());

        let mut map = [0u8; 16];
        let plugin = std::ptr::null();
        let n = unsafe { get_channel_map::<Bed>(plugin, false, 0, map.as_mut_ptr(), 16) };
        assert_eq!(
            &map[..n as usize],
            &[
                CLAP_SURROUND_FL,
                CLAP_SURROUND_FR,
                CLAP_SURROUND_FC,
                CLAP_SURROUND_LFE,
                CLAP_SURROUND_BL,
                CLAP_SURROUND_BR,
                CLAP_SURROUND_SL,
                CLAP_SURROUND_SR,
                CLAP_SURROUND_TFL,
                CLAP_SURROUND_TFR,
                CLAP_SURROUND_TBL,
                CLAP_SURROUND_TBR,
            ]
            .map(|p| p as u8)
        );
        assert_eq!(
            unsafe { get_channel_map::<Bed>(plugin, true, 0, map.as_mut_ptr(), 16) },
            0
        );
        assert!(unsafe { is_channel_mask_supported::<Bed>(plugin, mask(&map[..12])) });
        assert!(!unsafe { is_channel_mask_supported::<Bed>(plugin, 0b11_1111) });

        let mut config = clap_ambisonic_config {
            ordering: 0,
            normalization: 0,
        };
        assert!(unsafe { get_config::<Bed>(plugin, true, 0, &mut config) });
        assert_eq!(config.ordering, CLAP_AMBISONIC_ORDERING_ACN);
        assert!(!unsafe { get_config::<Bed>(plugin, false, 0, &mut config) });
    }
}
