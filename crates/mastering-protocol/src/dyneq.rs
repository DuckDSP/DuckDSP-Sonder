//! Dynamic EQ parameters (ADR 0006 §3.1, É3): 4 bands, each a bell or a
//! shelf whose gain follows the level of the band itself.
//!
//! Every band is off by default: a state from an earlier schema sounds
//! the same once these parameters exist.

use crate::eq::index;
use crate::{EngineState, EqChannel, ModuleId, ParamId, ParamKind, ParamSpec, Taper, Unit, ids};

/// Schema version that introduced every parameter of this file.
const SINCE: u32 = 4;

pub const DYN_EQ_BAND_COUNT: usize = 4;
pub const DYN_EQ_BAND_PARAMS: usize = 11;

/// Parameters of one band. The discriminant is the host-id offset
/// within the band (`ids::dyn_eq_band`) and the order in
/// [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DynEqField {
    Enabled = 0,
    Type = 1,
    Freq = 2,
    Q = 3,
    Threshold = 4,
    Ratio = 5,
    Range = 6,
    Mode = 7,
    Attack = 8,
    Release = 9,
    Channel = 10,
}

impl DynEqField {
    pub const ALL: [Self; DYN_EQ_BAND_PARAMS] = [
        Self::Enabled,
        Self::Type,
        Self::Freq,
        Self::Q,
        Self::Threshold,
        Self::Ratio,
        Self::Range,
        Self::Mode,
        Self::Attack,
        Self::Release,
        Self::Channel,
    ];
}

/// Shape of a dynamic band. Stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynEqType {
    Bell,
    LowShelf,
    HighShelf,
}

impl DynEqType {
    pub const ALL: [Self; 3] = [Self::Bell, Self::LowShelf, Self::HighShelf];
    pub const NAMES: &'static [&'static str] = &["Bell", "Low Shelf", "High Shelf"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }

    /// The static EQ shape with the same response.
    #[must_use]
    pub const fn filter_type(self) -> crate::FilterType {
        match self {
            Self::Bell => crate::FilterType::Bell,
            Self::LowShelf => crate::FilterType::LowShelf,
            Self::HighShelf => crate::FilterType::HighShelf,
        }
    }
}

/// When a dynamic band acts. Stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynEqMode {
    /// Above the threshold: a negative range compresses the band, a
    /// positive one boosts it when it gets loud.
    Above,
    /// Below the threshold: a negative range expands downward, a
    /// positive one lifts the band when it gets quiet.
    Below,
}

impl DynEqMode {
    pub const ALL: [Self; 2] = [Self::Above, Self::Below];
    pub const NAMES: &'static [&'static str] = &["Above", "Below"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }
}

/// Typed view of one band's plain values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynEqBand {
    pub enabled: bool,
    pub kind: DynEqType,
    pub freq_hz: f64,
    pub q: f64,
    pub threshold_db: f64,
    pub ratio: f64,
    /// Largest gain change, dB: negative cuts, positive boosts.
    pub range_db: f64,
    pub mode: DynEqMode,
    pub attack_ms: f64,
    pub release_ms: f64,
    pub channel: EqChannel,
}

impl DynEqBand {
    /// Read band `band` (0-based) from a state.
    #[must_use]
    pub fn from_state(state: &EngineState, band: usize) -> Self {
        let get = |f| state.get(ParamId::dyn_eq(band, f));
        Self {
            enabled: get(DynEqField::Enabled) >= 0.5,
            kind: DynEqType::from_plain(get(DynEqField::Type)),
            freq_hz: get(DynEqField::Freq),
            q: get(DynEqField::Q),
            threshold_db: get(DynEqField::Threshold),
            ratio: get(DynEqField::Ratio),
            range_db: get(DynEqField::Range),
            mode: DynEqMode::from_plain(get(DynEqField::Mode)),
            attack_ms: get(DynEqField::Attack),
            release_ms: get(DynEqField::Release),
            channel: EqChannel::from_plain(get(DynEqField::Channel)),
        }
    }
}

/// Default centre frequencies: low mids, mids, presence, sibilance.
pub const DEFAULT_FREQS_HZ: [f64; DYN_EQ_BAND_COUNT] = [200.0, 800.0, 3_000.0, 7_000.0];

pub const DYN_EQ_BYPASS: ParamSpec = ParamSpec {
    key: "dyneq.bypass",
    host_id: ids::DYN_EQ_BYPASS,
    name: "Dyn EQ Bypass",
    module: ModuleId::DynamicEq,
    unit: Unit::None,
    kind: ParamKind::Bool { default: false },
    smoothing_ms: 10.0,
    automatable: true,
    since: SINCE,
    description: "Bypass the dynamic EQ with a click-free crossfade.",
};

const fn float(min: f64, max: f64, default: f64, taper: Taper) -> ParamKind {
    ParamKind::Float {
        min,
        max,
        default,
        taper,
    }
}

macro_rules! band {
    ($n:literal) => {{
        const fn spec(
            field: DynEqField,
            key: &'static str,
            name: &'static str,
            unit: Unit,
            kind: ParamKind,
            smoothing_ms: f64,
            description: &'static str,
        ) -> ParamSpec {
            ParamSpec {
                key,
                host_id: ids::dyn_eq_band($n - 1, field as u32),
                name,
                module: ModuleId::DynamicEq,
                unit,
                kind,
                smoothing_ms,
                automatable: true,
                since: SINCE,
                description,
            }
        }
        [
            spec(
                DynEqField::Enabled,
                concat!("dyneq.band", $n, ".enabled"),
                concat!("Dyn EQ ", $n, " On"),
                Unit::None,
                ParamKind::Bool { default: false },
                10.0,
                "Band on/off, with a click-free crossfade.",
            ),
            spec(
                DynEqField::Type,
                concat!("dyneq.band", $n, ".type"),
                concat!("Dyn EQ ", $n, " Type"),
                Unit::None,
                ParamKind::Enum {
                    variants: DynEqType::NAMES,
                    default: DynEqType::Bell as u32,
                },
                10.0,
                "Shape: bell, low shelf or high shelf, as in the EQ. The band's level is detected through the same shape (band-pass for a bell, low/high pass for a shelf). Changes fade the band out and back in.",
            ),
            spec(
                DynEqField::Freq,
                concat!("dyneq.band", $n, ".freq_hz"),
                concat!("Dyn EQ ", $n, " Freq"),
                Unit::Hertz,
                float(20.0, 20_000.0, DEFAULT_FREQS_HZ[$n - 1], Taper::Log),
                20.0,
                "Centre (bell) or corner (shelf) frequency, in Hz; also tunes the detection.",
            ),
            spec(
                DynEqField::Q,
                concat!("dyneq.band", $n, ".q"),
                concat!("Dyn EQ ", $n, " Q"),
                Unit::None,
                float(0.1, 18.0, 1.0, Taper::Log),
                20.0,
                "Bandwidth (bell) or shelf slope; also the bandwidth of the detection.",
            ),
            spec(
                DynEqField::Threshold,
                concat!("dyneq.band", $n, ".threshold_db"),
                concat!("Dyn EQ ", $n, " Threshold"),
                Unit::Decibels,
                float(-60.0, 0.0, -24.0, Taper::Linear),
                20.0,
                "Level of the band, in dBFS, above (or below) which the gain starts to move.",
            ),
            spec(
                DynEqField::Ratio,
                concat!("dyneq.band", $n, ".ratio"),
                concat!("Dyn EQ ", $n, " Ratio"),
                Unit::Ratio,
                float(1.0, 10.0, 2.0, Taper::Log),
                20.0,
                "How fast the gain moves with the level past the threshold (n:1, as in a compressor), up to the range.",
            ),
            spec(
                DynEqField::Range,
                concat!("dyneq.band", $n, ".range_db"),
                concat!("Dyn EQ ", $n, " Range"),
                Unit::Decibels,
                float(-18.0, 18.0, -6.0, Taper::Linear),
                20.0,
                "Largest gain change, in dB: negative cuts the band, positive boosts it. 0 = no effect.",
            ),
            spec(
                DynEqField::Mode,
                concat!("dyneq.band", $n, ".mode"),
                concat!("Dyn EQ ", $n, " Mode"),
                Unit::None,
                ParamKind::Enum {
                    variants: DynEqMode::NAMES,
                    default: DynEqMode::Above as u32,
                },
                10.0,
                "Act above the threshold (compression with a negative range) or below it (downward expansion with a negative range, upward lift with a positive one). Changes fade the band out and back in.",
            ),
            spec(
                DynEqField::Attack,
                concat!("dyneq.band", $n, ".attack_ms"),
                concat!("Dyn EQ ", $n, " Attack"),
                Unit::Milliseconds,
                float(0.1, 100.0, 5.0, Taper::Log),
                0.0,
                "Time constant of the gain moving toward a larger change, in ms.",
            ),
            spec(
                DynEqField::Release,
                concat!("dyneq.band", $n, ".release_ms"),
                concat!("Dyn EQ ", $n, " Release"),
                Unit::Milliseconds,
                float(5.0, 2000.0, 100.0, Taper::Log),
                0.0,
                "Time constant of the gain returning toward 0 dB, in ms.",
            ),
            spec(
                DynEqField::Channel,
                concat!("dyneq.band", $n, ".channel"),
                concat!("Dyn EQ ", $n, " Channel"),
                Unit::None,
                ParamKind::Enum {
                    variants: EqChannel::NAMES,
                    default: EqChannel::Stereo as u32,
                },
                10.0,
                "Signal the band detects and acts on: stereo (left and right, linked), mid ((L+R)/2) or side ((L-R)/2), the other one untouched. Changes fade the band out and back in.",
            ),
        ]
    }};
}

pub(crate) const BANDS: [[ParamSpec; DYN_EQ_BAND_PARAMS]; DYN_EQ_BAND_COUNT] =
    [band!(1), band!(2), band!(3), band!(4)];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_params_follow_the_id_rule() {
        for b in 0..DYN_EQ_BAND_COUNT {
            for f in DynEqField::ALL {
                let s = ParamId::dyn_eq(b, f).spec();
                #[allow(clippy::cast_possible_truncation)]
                let want = 4000 + 16 * b as u32 + f as u32;
                assert_eq!(s.host_id, want, "{}", s.key);
                assert!(s.key.starts_with(&format!("dyneq.band{}.", b + 1)));
                assert_eq!(s.module, ModuleId::DynamicEq);
                assert_eq!(s.since, 4);
            }
        }
        assert_eq!(crate::find_by_key("dyneq.bypass"), Some(&DYN_EQ_BYPASS));
    }

    #[test]
    fn defaults_leave_every_band_off() {
        let s = EngineState::default();
        for (b, &freq) in DEFAULT_FREQS_HZ.iter().enumerate() {
            let band = DynEqBand::from_state(&s, b);
            assert!(!band.enabled);
            assert_eq!(band.freq_hz, freq);
            assert_eq!(band.kind, DynEqType::Bell);
            assert_eq!(band.mode, DynEqMode::Above);
            assert_eq!(band.channel, EqChannel::Stereo);
        }
    }
}
