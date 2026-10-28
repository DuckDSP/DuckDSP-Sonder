//! Parametric EQ parameters: 8 bands of 7 parameters each.

use crate::{EngineState, ModuleId, ParamId, ParamKind, ParamSpec, Taper, Unit, ids};

pub const EQ_BAND_COUNT: usize = 8;
pub const EQ_BAND_PARAMS: usize = 7;

/// Parameters of one band. The discriminant is the host-id offset
/// within the band (`ids::eq_band`) and the order in [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EqField {
    Enabled = 0,
    Type = 1,
    Freq = 2,
    Gain = 3,
    Q = 4,
    Slope = 5,
    /// Schema 4 (ADR 0006, É2).
    Channel = 6,
}

impl EqField {
    pub const ALL: [Self; EQ_BAND_PARAMS] = [
        Self::Enabled,
        Self::Type,
        Self::Freq,
        Self::Gain,
        Self::Q,
        Self::Slope,
        Self::Channel,
    ];
}

/// Filter shape. The order is the stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterType {
    Bell,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

impl FilterType {
    pub const ALL: [Self; 5] = [
        Self::Bell,
        Self::LowShelf,
        Self::HighShelf,
        Self::LowPass,
        Self::HighPass,
    ];
    pub const NAMES: &'static [&'static str] =
        &["Bell", "Low Shelf", "High Shelf", "Low Pass", "High Pass"];

    /// Variant for a sanitized plain value (index).
    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }

    /// Whether the slope parameter applies (low/high pass only).
    #[must_use]
    pub const fn uses_slope(self) -> bool {
        matches!(self, Self::LowPass | Self::HighPass)
    }

    /// Whether the gain parameter applies (not for low/high pass).
    #[must_use]
    pub const fn uses_gain(self) -> bool {
        !self.uses_slope()
    }
}

/// Low/high-pass slope (Butterworth order × 6 dB/oct). The order is the
/// stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slope {
    Db6,
    Db12,
    Db18,
    Db24,
    Db36,
    Db48,
}

impl Slope {
    pub const ALL: [Self; 6] = [
        Self::Db6,
        Self::Db12,
        Self::Db18,
        Self::Db24,
        Self::Db36,
        Self::Db48,
    ];
    pub const NAMES: &'static [&'static str] = &[
        "6 dB/Oct",
        "12 dB/Oct",
        "18 dB/Oct",
        "24 dB/Oct",
        "36 dB/Oct",
        "48 dB/Oct",
    ];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }

    /// Butterworth filter order.
    #[must_use]
    pub const fn order(self) -> usize {
        match self {
            Self::Db6 => 1,
            Self::Db12 => 2,
            Self::Db18 => 3,
            Self::Db24 => 4,
            Self::Db36 => 6,
            Self::Db48 => 8,
        }
    }

    #[must_use]
    pub const fn db_per_octave(self) -> f64 {
        6.0 * self.order() as f64
    }
}

pub(crate) fn index(plain: f64, count: usize) -> usize {
    if !plain.is_finite() || plain <= 0.0 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let i = plain.round() as usize;
    i.min(count - 1)
}

/// Signal a band acts on. The order is the stored enum value: never
/// reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqChannel {
    /// Left and right alike.
    Stereo,
    /// Mid, `(L + R) / 2`; the side passes untouched.
    Mid,
    /// Side, `(L − R) / 2`; the mid passes untouched.
    Side,
}

impl EqChannel {
    pub const ALL: [Self; 3] = [Self::Stereo, Self::Mid, Self::Side];
    pub const NAMES: &'static [&'static str] = &["Stereo", "Mid", "Side"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }
}

/// Typed view of one band's plain values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqBand {
    pub enabled: bool,
    pub kind: FilterType,
    pub freq_hz: f64,
    pub gain_db: f64,
    pub q: f64,
    pub slope: Slope,
    pub channel: EqChannel,
}

impl EqBand {
    /// Read band `band` (0-based) from a state.
    #[must_use]
    pub fn from_state(state: &EngineState, band: usize) -> Self {
        let get = |f| state.get(ParamId::eq(band, f));
        Self {
            enabled: get(EqField::Enabled) >= 0.5,
            kind: FilterType::from_plain(get(EqField::Type)),
            freq_hz: get(EqField::Freq),
            gain_db: get(EqField::Gain),
            q: get(EqField::Q),
            slope: Slope::from_plain(get(EqField::Slope)),
            channel: EqChannel::from_plain(get(EqField::Channel)),
        }
    }
}

/// Default centre frequencies, spread over the audio band.
pub const DEFAULT_FREQS_HZ: [f64; EQ_BAND_COUNT] = [
    60.0, 150.0, 400.0, 1_000.0, 2_500.0, 5_000.0, 10_000.0, 16_000.0,
];

macro_rules! band {
    ($n:literal) => {
        [
            ParamSpec {
                key: concat!("eq.band", $n, ".enabled"),
                host_id: ids::eq_band($n - 1, EqField::Enabled as u32),
                name: concat!("EQ ", $n, " On"),
                module: ModuleId::Eq,
                unit: Unit::None,
                kind: ParamKind::Bool { default: false },
                smoothing_ms: 10.0,
                automatable: true,
                since: 2,
                description: "Band on/off, with a click-free crossfade.",
            },
            ParamSpec {
                key: concat!("eq.band", $n, ".type"),
                host_id: ids::eq_band($n - 1, EqField::Type as u32),
                name: concat!("EQ ", $n, " Type"),
                module: ModuleId::Eq,
                unit: Unit::None,
                kind: ParamKind::Enum {
                    variants: FilterType::NAMES,
                    default: FilterType::Bell as u32,
                },
                smoothing_ms: 10.0,
                automatable: true,
                since: 2,
                description: "Filter shape: bell, low/high shelf, low/high pass. Changes crossfade.",
            },
            ParamSpec {
                key: concat!("eq.band", $n, ".freq_hz"),
                host_id: ids::eq_band($n - 1, EqField::Freq as u32),
                name: concat!("EQ ", $n, " Freq"),
                module: ModuleId::Eq,
                unit: Unit::Hertz,
                kind: ParamKind::Float {
                    min: 20.0,
                    max: 20_000.0,
                    default: DEFAULT_FREQS_HZ[$n - 1],
                    taper: Taper::Log,
                },
                smoothing_ms: 20.0,
                automatable: true,
                since: 2,
                description: "Centre (bell), corner (shelf) or cutoff (pass) frequency, in Hz.",
            },
            ParamSpec {
                key: concat!("eq.band", $n, ".gain_db"),
                host_id: ids::eq_band($n - 1, EqField::Gain as u32),
                name: concat!("EQ ", $n, " Gain"),
                module: ModuleId::Eq,
                unit: Unit::Decibels,
                kind: ParamKind::Float {
                    min: -18.0,
                    max: 18.0,
                    default: 0.0,
                    taper: Taper::Linear,
                },
                smoothing_ms: 20.0,
                automatable: true,
                since: 2,
                description: "Boost or cut in dB (bell and shelves; ignored by low/high pass).",
            },
            ParamSpec {
                key: concat!("eq.band", $n, ".q"),
                host_id: ids::eq_band($n - 1, EqField::Q as u32),
                name: concat!("EQ ", $n, " Q"),
                module: ModuleId::Eq,
                unit: Unit::None,
                kind: ParamKind::Float {
                    min: 0.1,
                    max: 18.0,
                    default: std::f64::consts::FRAC_1_SQRT_2,
                    taper: Taper::Log,
                },
                smoothing_ms: 20.0,
                automatable: true,
                since: 2,
                description: "Bandwidth (bell), shelf slope, or resonance of low/high pass (0.707 = Butterworth).",
            },
            ParamSpec {
                key: concat!("eq.band", $n, ".slope"),
                host_id: ids::eq_band($n - 1, EqField::Slope as u32),
                name: concat!("EQ ", $n, " Slope"),
                module: ModuleId::Eq,
                unit: Unit::None,
                kind: ParamKind::Enum {
                    variants: Slope::NAMES,
                    default: Slope::Db12 as u32,
                },
                smoothing_ms: 10.0,
                automatable: true,
                since: 2,
                description: "Low/high-pass slope, 6 to 48 dB/oct. Ignored by other shapes. Changes crossfade.",
            },
            ParamSpec {
                key: concat!("eq.band", $n, ".channel"),
                host_id: ids::eq_band($n - 1, EqField::Channel as u32),
                name: concat!("EQ ", $n, " Channel"),
                module: ModuleId::Eq,
                unit: Unit::None,
                kind: ParamKind::Enum {
                    variants: EqChannel::NAMES,
                    default: EqChannel::Stereo as u32,
                },
                smoothing_ms: 10.0,
                automatable: true,
                since: 4,
                description: "Signal the band acts on: stereo (left and right alike), mid ((L+R)/2, the side untouched) or side ((L-R)/2, the mid untouched). Changes crossfade.",
            },
        ]
    };
}

pub(crate) const BANDS: [[ParamSpec; EQ_BAND_PARAMS]; EQ_BAND_COUNT] = [
    band!(1),
    band!(2),
    band!(3),
    band!(4),
    band!(5),
    band!(6),
    band!(7),
    band!(8),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_params_follow_the_id_rule() {
        let suffix = [
            "enabled", "type", "freq_hz", "gain_db", "q", "slope", "channel",
        ];
        for (b, &default_freq) in DEFAULT_FREQS_HZ.iter().enumerate() {
            for f in EqField::ALL {
                let spec = ParamId::eq(b, f).spec();
                #[allow(clippy::cast_possible_truncation)]
                let expected = 1000 + 16 * b as u32 + f as u32;
                assert_eq!(spec.host_id, expected, "{}", spec.key);
                assert_eq!(spec.key, format!("eq.band{}.{}", b + 1, suffix[f as usize]));
                assert_eq!(spec.module, ModuleId::Eq);
            }
            let freq = ParamId::eq(b, EqField::Freq).spec().kind.default_plain();
            assert_eq!(freq, default_freq);
        }
    }

    #[test]
    fn enum_names_match_variants() {
        assert_eq!(FilterType::NAMES.len(), FilterType::ALL.len());
        assert_eq!(Slope::NAMES.len(), Slope::ALL.len());
        assert_eq!(EqChannel::NAMES.len(), EqChannel::ALL.len());
        for (i, c) in EqChannel::ALL.iter().enumerate() {
            assert_eq!(*c as usize, i);
        }
        for (i, t) in FilterType::ALL.iter().enumerate() {
            assert_eq!(*t as usize, i);
            #[allow(clippy::cast_precision_loss)]
            let plain = i as f64;
            assert_eq!(FilterType::from_plain(plain), *t);
        }
        for (i, s) in Slope::ALL.iter().enumerate() {
            assert_eq!(*s as usize, i);
            #[allow(clippy::cast_precision_loss)]
            let plain = i as f64;
            assert_eq!(Slope::from_plain(plain), *s);
            assert_eq!(Slope::NAMES[i], format!("{} dB/Oct", s.db_per_octave()));
        }
        assert_eq!(Slope::from_plain(f64::NAN), Slope::Db6);
        assert_eq!(Slope::from_plain(42.0), Slope::Db48);
    }

    #[test]
    fn slopes_are_the_ones_vincent_asked_for() {
        let db: Vec<f64> = Slope::ALL.iter().map(|s| s.db_per_octave()).collect();
        assert_eq!(db, [6.0, 12.0, 18.0, 24.0, 36.0, 48.0]);
    }

    #[test]
    fn default_band_is_off_bell_12db() {
        let s = EngineState::default();
        for b in 0..EQ_BAND_COUNT {
            let band = EqBand::from_state(&s, b);
            assert!(!band.enabled);
            assert_eq!(band.kind, FilterType::Bell);
            assert_eq!(band.slope, Slope::Db12);
            assert_eq!(band.channel, EqChannel::Stereo);
            assert_eq!(band.gain_db, 0.0);
            assert!((band.q - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-15);
        }
        assert!(FilterType::LowPass.uses_slope() && !FilterType::LowPass.uses_gain());
        assert!(FilterType::Bell.uses_gain() && !FilterType::Bell.uses_slope());
    }
}
