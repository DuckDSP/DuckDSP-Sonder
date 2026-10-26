//! Scoped flush-to-zero for the offline renderer and tests.
//!
//! Plugin hosts call through the framework, which already sets the
//! flags around `process`; the offline path must set them the same way
//! so both paths produce identical numbers.

/// Sets FTZ/DAZ (x86_64) or FZ (aarch64) and restores the previous
/// control word on drop.
#[must_use = "the flush mode reverts when the guard is dropped"]
pub struct ScopedFlushToZero {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    saved: u64,
}

#[cfg(target_arch = "x86_64")]
const MXCSR_FTZ_DAZ: u32 = (1 << 15) | (1 << 6);
#[cfg(target_arch = "aarch64")]
const FPCR_FZ: u64 = 1 << 24;

impl ScopedFlushToZero {
    #[inline]
    pub fn new() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            let mut saved: u32 = 0;
            // SAFETY: MXCSR exists on every x86_64 CPU (SSE2 baseline).
            unsafe {
                std::arch::asm!("stmxcsr [{0}]", in(reg) &raw mut saved, options(nostack, preserves_flags));
                let new = saved | MXCSR_FTZ_DAZ;
                std::arch::asm!("ldmxcsr [{0}]", in(reg) &raw const new, options(nostack, preserves_flags));
            }
            Self {
                saved: u64::from(saved),
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            let saved: u64;
            // SAFETY: FPCR is readable/writable at EL0 on aarch64.
            unsafe {
                std::arch::asm!("mrs {0}, fpcr", out(reg) saved, options(nomem, nostack, preserves_flags));
                std::arch::asm!("msr fpcr, {0}", in(reg) saved | FPCR_FZ, options(nomem, nostack, preserves_flags));
            }
            Self { saved }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            Self {}
        }
    }
}

impl Default for ScopedFlushToZero {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ScopedFlushToZero {
    #[inline]
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        {
            #[allow(clippy::cast_possible_truncation)]
            let saved = self.saved as u32;
            // SAFETY: restores the value read in `new`.
            unsafe {
                std::arch::asm!("ldmxcsr [{0}]", in(reg) &raw const saved, options(nostack, preserves_flags));
            }
        }
        #[cfg(target_arch = "aarch64")]
        // SAFETY: restores the value read in `new`.
        unsafe {
            std::arch::asm!("msr fpcr, {0}", in(reg) self.saved, options(nomem, nostack, preserves_flags));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subnormal_products_flush_to_zero_inside_guard() {
        let tiny = std::hint::black_box(f32::MIN_POSITIVE);
        let half = std::hint::black_box(0.5f32);
        assert!((tiny * half).is_subnormal(), "baseline: gradual underflow");
        {
            let _g = ScopedFlushToZero::new();
            assert_eq!(std::hint::black_box(tiny) * std::hint::black_box(half), 0.0);
        }
        assert!(
            (tiny * half).is_subnormal(),
            "guard restored the control word"
        );
    }
}
