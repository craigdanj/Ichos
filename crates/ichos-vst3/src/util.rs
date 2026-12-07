use std::ffi::c_char;
use vst3::Steinberg::Vst::TChar;

pub(crate) fn copy_cstr(src: &str, dst: &mut [c_char]) {
    let Some(max) = dst.len().checked_sub(1) else {
        return;
    };
    let mut n = 0;
    for (d, b) in dst
        .iter_mut()
        .zip(src.bytes().filter(|b| *b != 0).take(max))
    {
        *d = b as c_char;
        n += 1;
    }
    dst[n] = 0;
}

pub(crate) fn copy_wstr(src: &str, dst: &mut [TChar]) {
    let Some(max) = dst.len().checked_sub(1) else {
        return;
    };
    let mut n = 0;
    for (d, u) in dst.iter_mut().zip(src.encode_utf16().take(max)) {
        *d = u as TChar;
        n += 1;
    }
    dst[n] = 0;
}

/// Reads a null-terminated UTF-16 string, up to 128 units.
///
/// # Safety
/// `ptr` must be null or point at a valid string.
pub(crate) unsafe fn read_wstr(ptr: *const TChar) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut units = Vec::new();
    for i in 0..128 {
        let u = unsafe { *ptr.add(i) };
        if u == 0 {
            break;
        }
        units.push(u as u16);
    }
    String::from_utf16(&units).ok()
}

/// A COM pointer that may cross threads. VST3 hosts guarantee their objects
/// outlive the plugin; we only call these from threads the spec allows.
pub(crate) struct SendPtr<T>(pub T);
// SAFETY: see above.
unsafe impl<T> Send for SendPtr<T> {}
unsafe impl<T> Sync for SendPtr<T> {}
