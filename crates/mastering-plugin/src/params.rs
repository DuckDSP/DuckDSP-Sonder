//! Host parameters, mirroring `mastering-protocol` (ADR 0002 §3.5).
//!
//! Ids are literals here because the derive needs them; const asserts
//! below fail the build if they ever drift from the protocol.
//!
//! Smoothing stays in the DSP (`smooth = "none"`), so the plugin and the
//! offline renderer produce the same numbers.

use std::sync::RwLock;

use mastering_protocol::{EngineState, EqField, PARAM_SCHEMA_VERSION, ParamId, ids};
use truce::core::custom_state::{StateCursor, StateField};
use truce::params::FloatParamReadF64;
use truce::prelude::*;

/// Protocol version of the saved parameter set. A new instance carries
/// the current version; loading an older project overwrites it with the
/// version that wrote it, which a future migration reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaVersion(pub u32);

impl Default for SchemaVersion {
    fn default() -> Self {
        Self(PARAM_SCHEMA_VERSION)
    }
}

impl StateField for SchemaVersion {
    fn write_field(&self, buf: &mut Vec<u8>) {
        self.0.write_field(buf);
    }
    fn read_field(cursor: &mut StateCursor) -> Option<Self> {
        u32::read_field(cursor).map(Self)
    }
}

/// Filter type, in protocol order.
#[derive(ParamEnum)]
pub enum FilterTypeParam {
    #[name = "Bell"]
    Bell,
    #[name = "Low Shelf"]
    LowShelf,
    #[name = "High Shelf"]
    HighShelf,
    #[name = "Low Pass"]
    LowPass,
    #[name = "High Pass"]
    HighPass,
}

/// Low/high-pass slope, in protocol order.
#[derive(ParamEnum)]
pub enum SlopeParam {
    #[name = "6 dB/Oct"]
    Db6,
    #[name = "12 dB/Oct"]
    Db12,
    #[name = "18 dB/Oct"]
    Db18,
    #[name = "24 dB/Oct"]
    Db24,
    #[name = "36 dB/Oct"]
    Db36,
    #[name = "48 dB/Oct"]
    Db48,
}

/// One EQ band. Local ids are the protocol's field offsets, so the host
/// id is `base + local`, with `base = 1000 + 16·band` set by `#[nested]`.
///
/// The derive needs literals, and each band has its own names and
/// default frequency, so the struct is generated once per band. The
/// conformance test compares every field against the protocol.
#[derive(Params)]
pub struct EqBand1 {
    #[param(id = 0, name = "EQ 1 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 1 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 1 Freq",
        range = "log(20, 20000)",
        default = 60.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 1 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 1 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 1 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

#[derive(Params)]
pub struct EqBand2 {
    #[param(id = 0, name = "EQ 2 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 2 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 2 Freq",
        range = "log(20, 20000)",
        default = 150.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 2 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 2 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 2 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

#[derive(Params)]
pub struct EqBand3 {
    #[param(id = 0, name = "EQ 3 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 3 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 3 Freq",
        range = "log(20, 20000)",
        default = 400.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 3 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 3 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 3 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

#[derive(Params)]
pub struct EqBand4 {
    #[param(id = 0, name = "EQ 4 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 4 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 4 Freq",
        range = "log(20, 20000)",
        default = 1000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 4 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 4 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 4 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

#[derive(Params)]
pub struct EqBand5 {
    #[param(id = 0, name = "EQ 5 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 5 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 5 Freq",
        range = "log(20, 20000)",
        default = 2500.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 5 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 5 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 5 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

#[derive(Params)]
pub struct EqBand6 {
    #[param(id = 0, name = "EQ 6 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 6 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 6 Freq",
        range = "log(20, 20000)",
        default = 5000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 6 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 6 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 6 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

#[derive(Params)]
pub struct EqBand7 {
    #[param(id = 0, name = "EQ 7 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 7 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 7 Freq",
        range = "log(20, 20000)",
        default = 10000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 7 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 7 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 7 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

#[derive(Params)]
pub struct EqBand8 {
    #[param(id = 0, name = "EQ 8 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "EQ 8 Type", default = 0)]
    pub kind: EnumParam<FilterTypeParam>,

    #[param(
        id = 2,
        name = "EQ 8 Freq",
        range = "log(20, 20000)",
        default = 16000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "EQ 8 Gain",
        range = "linear(-18, 18)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(
        id = 4,
        name = "EQ 8 Q",
        range = "log(0.1, 18)",
        default = std::f64::consts::FRAC_1_SQRT_2,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(id = 5, name = "EQ 8 Slope", default = 1)]
    pub slope: EnumParam<SlopeParam>,
}

/// Sonder's full parameter set.
#[derive(Params)]
pub struct SonderParams {
    #[param(
        id = 1,
        name = "Output Gain",
        range = "linear(-24, 24)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub gain: FloatParam,

    #[param(id = 2, name = "Bypass", flags = "automatable | bypass")]
    pub bypass: BoolParam,

    #[param(id = 100, name = "EQ Bypass", flags = "automatable")]
    pub eq_bypass: BoolParam,

    #[nested(base = 1000)]
    pub band1: EqBand1,
    #[nested(base = 1016)]
    pub band2: EqBand2,
    #[nested(base = 1032)]
    pub band3: EqBand3,
    #[nested(base = 1048)]
    pub band4: EqBand4,
    #[nested(base = 1064)]
    pub band5: EqBand5,
    #[nested(base = 1080)]
    pub band6: EqBand6,
    #[nested(base = 1096)]
    pub band7: EqBand7,
    #[nested(base = 1112)]
    pub band8: EqBand8,

    /// Saved with the host state so a future protocol version can
    /// migrate projects written by this one.
    /// Only read and written when the host saves or loads state, never
    /// on the audio thread.
    #[persist = "schema_version"]
    pub schema_version: RwLock<SchemaVersion>,

    /// Output peaks.
    #[meter]
    pub meter_left: MeterSlot,
    #[meter]
    pub meter_right: MeterSlot,
    /// Input peaks (added in É7, after the output meters so their ids
    /// do not move).
    #[meter]
    pub meter_in_left: MeterSlot,
    #[meter]
    pub meter_in_right: MeterSlot,
}

pub(crate) use SonderParamsParamId as P;

// The derive needs literal ids; these keep them tied to the protocol.
const _: () = assert!(ids::OUTPUT_GAIN == 1 && ids::GLOBAL_BYPASS == 2);
const _: () = assert!(ids::EQ_BYPASS == 100);
const _: () = {
    assert!(ids::EQ_BAND_BASE == 1000 && ids::EQ_BAND_STRIDE == 16);
    // Field order inside a band must match the protocol's offsets.
    assert!(EqField::Enabled as u32 == 0 && EqField::Type as u32 == 1);
    assert!(EqField::Freq as u32 == 2 && EqField::Gain as u32 == 3);
    assert!(EqField::Q as u32 == 4 && EqField::Slope as u32 == 5);
};

/// Target value of a float parameter, in f64 (truce exposes `value()`
/// through both an f32 and an f64 trait; name the f64 one).
#[inline]
fn plain(p: &FloatParam) -> f64 {
    FloatParamReadF64::value(p)
}

impl SonderParams {
    /// Current host values as an [`EngineState`]. Real-time safe: reads
    /// atomics into a fixed array, no allocation, no lock.
    #[must_use]
    pub fn to_state(&self) -> EngineState {
        let mut s = EngineState::default();
        s.set(ParamId::OUTPUT_GAIN, plain(&self.gain));
        s.set(
            ParamId::GLOBAL_BYPASS,
            f64::from(u8::from(self.bypass.value())),
        );
        s.set(
            ParamId::EQ_BYPASS,
            f64::from(u8::from(self.eq_bypass.value())),
        );
        // Each band is its own type (names and default frequency differ),
        // so they are read by name rather than through a slice.
        macro_rules! read_band {
            ($($index:literal => $field:ident),* $(,)?) => {$({
                let b = &self.$field;
                for (field, value) in [
                    (EqField::Enabled, f64::from(u8::from(b.enabled.value()))),
                    (EqField::Type, f64::from(b.kind.index())),
                    (EqField::Freq, plain(&b.freq)),
                    (EqField::Gain, plain(&b.gain)),
                    (EqField::Q, plain(&b.q)),
                    (EqField::Slope, f64::from(b.slope.index())),
                ] {
                    s.set(ParamId::eq($index, field), value);
                }
            })*};
        }
        read_band!(
            0 => band1, 1 => band2, 2 => band3, 3 => band4,
            4 => band5, 5 => band6, 6 => band7, 7 => band8,
        );
        s
    }
}
