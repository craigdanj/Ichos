use std::ffi::c_char;

/// Copies `src` into a fixed C string buffer, truncating and null-terminating.
pub(crate) fn write_cstr(dst: &mut [c_char], src: &str) {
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
    // Don't cut a UTF-8 sequence in half.
    while n > 0 && n == max && (dst[n - 1] as u8) & 0xC0 == 0x80 {
        n -= 1;
    }
    dst[n] = 0;
}

/// Writes into a raw C buffer of `capacity` bytes.
///
/// # Safety
/// `ptr` must be valid for `capacity` writes.
pub(crate) unsafe fn write_cstr_raw(ptr: *mut c_char, capacity: u32, src: &str) -> bool {
    if ptr.is_null() || capacity == 0 {
        return false;
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(ptr, capacity as usize) };
    write_cstr(dst, src);
    true
}

/// Raw pointer that may cross threads. CLAP guarantees the host outlives the plugin.
#[derive(Clone, Copy)]
pub(crate) struct SendPtr<T>(pub *const T);
// SAFETY: only used for host-provided vtables that CLAP declares thread-safe
// where we call them from other threads (request_flush, request_callback).
unsafe impl<T> Send for SendPtr<T> {}
unsafe impl<T> Sync for SendPtr<T> {}

impl<T> SendPtr<T> {
    /// The pointer. A method (not `.0`) so closures capture the whole `SendPtr`.
    pub fn get(self) -> *const T {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_and_terminates() {
        let mut buf = [1 as c_char; 4];
        write_cstr(&mut buf, "hello");
        assert_eq!(buf.map(|c| c as u8), *b"hel\0");
        write_cstr(&mut buf, "é!"); // 2-byte char + '!' fits exactly
        assert_eq!(buf[3], 0);
    }
}
