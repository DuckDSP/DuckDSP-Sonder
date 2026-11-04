//! TPDF dither: triangular, ±1 LSB peak, white, from a fixed-seed
//! generator, so a render is reproducible bit for bit. Shared by the
//! plugin's last stage (`output.dither`) and the offline export.

/// Seed of the dither generator: fixed, so renders are reproducible.
pub const DITHER_SEED: u64 = 0x5D0D_E7A1_2026_1028;

/// xorshift64*: fast, good enough for dither, fully specified here so
/// the same seed gives the same noise on every platform.
#[derive(Debug, Clone)]
pub struct Dither {
    s: u64,
}

impl Default for Dither {
    fn default() -> Self {
        Self::new(DITHER_SEED)
    }
}

impl Dither {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self { s: seed.max(1) }
    }

    /// Uniform in [0, 1), 53 bits.
    fn uniform(&mut self) -> f64 {
        self.s ^= self.s >> 12;
        self.s ^= self.s << 25;
        self.s ^= self.s >> 27;
        let r = self.s.wrapping_mul(0x2545_F491_4F6C_DD1D);
        #[allow(clippy::cast_precision_loss)]
        let u = (r >> 11) as f64 / (1u64 << 53) as f64;
        u
    }

    /// One TPDF value in LSB: the difference of two uniforms, in (−1, 1).
    pub fn next_lsb(&mut self) -> f64 {
        self.uniform() - self.uniform()
    }

    /// `x` (full scale ±1) dithered and quantized to `bits`, still as a
    /// float on the `bits` grid (clipped to the format's range), so a
    /// host writing `bits` fixed point keeps it exactly.
    pub fn quantize_f32(&mut self, x: f32, bits: u32) -> f32 {
        let q = f64::from(1u32 << (bits - 1));
        let v = (f64::from(x) * q + self.next_lsb())
            .round()
            .clamp(-q, q - 1.0);
        #[allow(clippy::cast_possible_truncation)]
        let y = (v / q) as f32;
        y
    }
}
