//! A CLAP host running in double precision: 64-bit output buffers.

// calling the plugin's C ABI
#![allow(unsafe_code)]

use ichos::clap::sys::audio_buffer::clap_audio_buffer;
use ichos::clap::sys::events::*;
use ichos::clap::sys::ext::audio_ports::*;
use ichos::clap::sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use ichos::clap::sys::host::clap_host;
use ichos::clap::sys::process::clap_process;
use ichos::clap::sys::version::CLAP_VERSION;
use poly_synth::clap_entry;
use std::ffi::{c_char, c_void};

unsafe extern "C" fn host_extension(_: *const clap_host, _: *const c_char) -> *const c_void {
    std::ptr::null()
}
unsafe extern "C" fn host_request(_: *const clap_host) {}

/// One note-on at frame 0.
unsafe extern "C" fn size(_: *const clap_input_events) -> u32 {
    1
}
unsafe extern "C" fn get(list: *const clap_input_events, _: u32) -> *const clap_event_header {
    unsafe { (*list).ctx as *const clap_event_header }
}
unsafe extern "C" fn try_push(_: *const clap_output_events, _: *const clap_event_header) -> bool {
    true
}

#[test]
fn plays_into_64_bit_buffers() {
    let entry = &clap_entry;
    assert!(unsafe { entry.init.unwrap()(c"".as_ptr()) });
    let plugins = unsafe { entry.get_factory.unwrap()(CLAP_PLUGIN_FACTORY_ID.as_ptr()) }
        .cast::<clap_plugin_factory>();
    let host = clap_host {
        clap_version: CLAP_VERSION,
        host_data: std::ptr::null_mut(),
        name: c"test".as_ptr(),
        vendor: c"".as_ptr(),
        url: c"".as_ptr(),
        version: c"".as_ptr(),
        get_extension: Some(host_extension),
        request_restart: Some(host_request),
        request_process: Some(host_request),
        request_callback: Some(host_request),
    };
    let plugin = unsafe {
        (*plugins).create_plugin.unwrap()(plugins, &host, c"dev.ichos.poly-synth".as_ptr())
    };
    let pl = unsafe { &*plugin };
    assert!(unsafe { pl.init.unwrap()(plugin) });

    // the output port says 64-bit audio is welcome
    let ports = unsafe { pl.get_extension.unwrap()(plugin, CLAP_EXT_AUDIO_PORTS.as_ptr()) }
        .cast::<clap_plugin_audio_ports>();
    let mut info: clap_audio_port_info = unsafe { std::mem::zeroed() };
    assert!(unsafe { (*ports).get.unwrap()(plugin, 0, false, &mut info) });
    assert_ne!(info.flags & CLAP_AUDIO_PORT_SUPPORTS_64BITS, 0);

    assert!(unsafe { pl.activate.unwrap()(plugin, 48_000.0, 1, 512) });
    assert!(unsafe { pl.start_processing.unwrap()(plugin) });
    let note = clap_event_note {
        header: clap_event_header {
            size: size_of::<clap_event_note>() as u32,
            time: 0,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_: CLAP_EVENT_NOTE_ON,
            flags: 0,
        },
        note_id: -1,
        port_index: 0,
        channel: 0,
        key: 60,
        velocity: 1.0,
    };
    let in_events = clap_input_events {
        ctx: (&note as *const clap_event_note).cast_mut().cast(),
        size: Some(size),
        get: Some(get),
    };
    let out_events = clap_output_events {
        ctx: std::ptr::null_mut(),
        try_push: Some(try_push),
    };
    let (mut left, mut right) = (vec![f64::NAN; 512], vec![f64::NAN; 512]);
    let mut channels = [left.as_mut_ptr(), right.as_mut_ptr()];
    let mut out = clap_audio_buffer {
        data32: std::ptr::null_mut(),
        data64: channels.as_mut_ptr(),
        channel_count: 2,
        latency: 0,
        constant_mask: 0,
    };
    let process = clap_process {
        steady_time: 0,
        frames_count: 512,
        transport: std::ptr::null(),
        audio_inputs: std::ptr::null(),
        audio_outputs: &mut out,
        audio_inputs_count: 0,
        audio_outputs_count: 1,
        in_events: &in_events,
        out_events: &out_events,
    };
    assert_ne!(
        unsafe { pl.process.unwrap()(plugin, &process) },
        ichos::clap::sys::process::CLAP_PROCESS_ERROR
    );
    assert!(
        left.iter().chain(&right).all(|s| s.is_finite()),
        "every sample written"
    );
    assert!(left.iter().any(|s| s.abs() > 1e-3), "the note sounds");
    assert_eq!(left, right, "mono synth copied to both sides");

    unsafe {
        pl.stop_processing.unwrap()(plugin);
        pl.deactivate.unwrap()(plugin);
        pl.destroy.unwrap()(plugin);
        entry.deinit.unwrap()();
    }
}
