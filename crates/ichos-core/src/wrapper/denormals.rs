#![allow(unsafe_code)] // Reads and writes the CPU's floating-point control register.

/// Turns on flush-to-zero (and denormals-are-zero on x86) for the current
/// thread while alive, then restores the previous mode.
///
/// Denormal numbers (tiny values in decaying filters and reverbs) can make
/// some CPUs run many times slower. Wrappers hold one of these around
/// `process`, so plugin code doesn't have to care.
#[derive(Debug)]
pub struct DenormalGuard {
    #[allow(dead_code)]
    previous: usize,
}

impl DenormalGuard {
    #[cfg(target_arch = "x86_64")]
    pub fn new() -> Self {
        #[allow(deprecated)]
        use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
        const FTZ_DAZ: u32 = 0x8040;
        // SAFETY: SSE is always present on x86_64; only the FTZ and DAZ bits change.
        #[allow(deprecated)]
        let previous = unsafe {
            let csr = _mm_getcsr();
            _mm_setcsr(csr | FTZ_DAZ);
            csr
        };
        Self {
            previous: previous as usize,
        }
    }

    #[cfg(target_arch = "aarch64")]
    pub fn new() -> Self {
        const FZ: usize = 1 << 24;
        let previous: usize;
        // SAFETY: reading/writing FPCR only changes this thread's FP behaviour.
        unsafe {
            std::arch::asm!("mrs {}, fpcr", out(reg) previous);
            std::arch::asm!("msr fpcr, {}", in(reg) previous | FZ);
        }
        Self { previous }
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub fn new() -> Self {
        Self { previous: 0 }
    }
}

impl Default for DenormalGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DenormalGuard {
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        {
            #[allow(deprecated)]
            use std::arch::x86_64::_mm_setcsr;
            // SAFETY: restores the value read in `new`.
            #[allow(deprecated)]
            unsafe {
                _mm_setcsr(self.previous as u32)
            };
        }
        #[cfg(target_arch = "aarch64")]
        // SAFETY: restores the value read in `new`.
        unsafe {
            std::arch::asm!("msr fpcr, {}", in(reg) self.previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flushes_denormals_while_held() {
        let tiny = std::hint::black_box(f32::MIN_POSITIVE);
        let half = std::hint::black_box(0.5f32);
        assert!((tiny * half).is_subnormal());
        {
            let _guard = DenormalGuard::new();
            #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
            assert_eq!(std::hint::black_box(tiny) * std::hint::black_box(half), 0.0);
        }
        assert!((std::hint::black_box(tiny) * std::hint::black_box(half)).is_subnormal());
    }
}
