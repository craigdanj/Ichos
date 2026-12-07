use crate::instance::with;
use clap_sys::ext::params::CLAP_PARAM_RESCAN_VALUES;
use clap_sys::plugin::clap_plugin;
use clap_sys::stream::{clap_istream, clap_ostream};
use ichos_core::Plugin;
use ichos_params::{load_state, save_state};

/// Largest state we'll read, so a corrupt stream can't exhaust memory.
const MAX_STATE: usize = 16 * 1024 * 1024;

pub(crate) unsafe extern "C" fn save<P: Plugin>(
    plugin: *const clap_plugin,
    stream: *const clap_ostream,
) -> bool {
    if stream.is_null() {
        return false;
    }
    with::<P, _>(plugin, false, |this| {
        let Some(table) = this.table() else {
            return false;
        };
        let text = save_state(table.params());
        let stream = unsafe { &*stream };
        let Some(write) = stream.write else {
            return false;
        };
        let mut bytes = text.as_bytes();
        while !bytes.is_empty() {
            let n = unsafe { write(stream, bytes.as_ptr().cast(), bytes.len() as u64) };
            if n <= 0 {
                return false;
            }
            bytes = &bytes[(n as usize).min(bytes.len())..];
        }
        true
    })
}

pub(crate) unsafe extern "C" fn load<P: Plugin>(
    plugin: *const clap_plugin,
    stream: *const clap_istream,
) -> bool {
    if stream.is_null() {
        return false;
    }
    with::<P, _>(plugin, false, |this| {
        let Some(table) = this.table() else {
            return false;
        };
        let stream = unsafe { &*stream };
        let Some(read) = stream.read else {
            return false;
        };
        let mut data = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = unsafe { read(stream, chunk.as_mut_ptr().cast(), chunk.len() as u64) };
            if n < 0 {
                return false;
            }
            if n == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..n as usize]);
            if data.len() > MAX_STATE {
                return false;
            }
        }
        let Ok(text) = std::str::from_utf8(&data) else {
            return false;
        };
        if load_state(table.params(), text).is_err() {
            return false;
        }
        // Tell the host the values changed (we're on the main thread).
        if let Some(exts) = this.host_exts.get() {
            let hp = exts.params.0;
            if !hp.is_null() {
                if let Some(rescan) = unsafe { (*hp).rescan } {
                    unsafe { rescan(this.host.0, CLAP_PARAM_RESCAN_VALUES) };
                }
            }
        }
        true
    })
}
