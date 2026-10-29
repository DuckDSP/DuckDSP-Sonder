//! Platform-independent math (phase 5, É9).
//!
//! The system libm differs between Linux and macOS in the last bit for
//! some inputs, which made a corpus render differ between the two (the
//! imager automation sweeps many coefficients). Everything the DSP
//! computes goes through the pure-Rust `libm` crate instead, so a render
//! is the same bit for bit on every platform.

/// Transcendental functions computed the same way everywhere.
pub trait Det: Copy {
    #[must_use]
    fn dexp(self) -> Self;
    #[must_use]
    fn dln(self) -> Self;
    #[must_use]
    fn dlog10(self) -> Self;
    #[must_use]
    fn dsin(self) -> Self;
    #[must_use]
    fn dcos(self) -> Self;
    #[must_use]
    fn dtan(self) -> Self;
    #[must_use]
    fn dtanh(self) -> Self;
    #[must_use]
    fn dpowf(self, e: Self) -> Self;
}

impl Det for f64 {
    fn dexp(self) -> Self {
        libm::exp(self)
    }
    fn dln(self) -> Self {
        libm::log(self)
    }
    fn dlog10(self) -> Self {
        libm::log10(self)
    }
    fn dsin(self) -> Self {
        libm::sin(self)
    }
    fn dcos(self) -> Self {
        libm::cos(self)
    }
    fn dtan(self) -> Self {
        libm::tan(self)
    }
    fn dtanh(self) -> Self {
        libm::tanh(self)
    }
    fn dpowf(self, e: Self) -> Self {
        libm::pow(self, e)
    }
}

impl Det for f32 {
    fn dexp(self) -> Self {
        libm::expf(self)
    }
    fn dln(self) -> Self {
        libm::logf(self)
    }
    fn dlog10(self) -> Self {
        libm::log10f(self)
    }
    fn dsin(self) -> Self {
        libm::sinf(self)
    }
    fn dcos(self) -> Self {
        libm::cosf(self)
    }
    fn dtan(self) -> Self {
        libm::tanf(self)
    }
    fn dtanh(self) -> Self {
        libm::tanhf(self)
    }
    fn dpowf(self, e: Self) -> Self {
        libm::powf(self, e)
    }
}

#[cfg(test)]
mod tests {
    use super::Det;

    #[test]
    fn close_to_std() {
        for x in [0.1f64, 0.5, 1.0, 2.5, 7.0] {
            assert!((x.dexp() - x.exp()).abs() <= 1e-12 * x.exp());
            assert!((x.dln() - x.ln()).abs() <= 1e-12);
            assert!((x.dsin() - x.sin()).abs() <= 1e-12);
            assert!((x.dpowf(1.7) - x.powf(1.7)).abs() <= 1e-12 * x.powf(1.7));
        }
    }
}
