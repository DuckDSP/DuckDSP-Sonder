//! Multiband compressor parameters (ADR 0006 §3.1, É4): 3 or 4 bands
//! split by Linkwitz-Riley crossovers, one compressor per band.
//!
//! Bypassed by default: a state from an earlier schema sounds the same
//! once these parameters exist.

use crate::eq::index;
use crate::{Detection, EngineState, ModuleId, ParamId, ParamKind, ParamSpec, Taper, Unit, ids};

/// Schema version that introduced every parameter of this file.
const SINCE: u32 = 4;

pub const MB_BANDS: usize = 4;
pub const MB_CROSSOVERS: usize = MB_BANDS - 1;
pub const MB_HEADER_PARAMS: usize = 6;
pub const MB_BAND_PARAMS: usize = 7;

/// Lowest and highest crossover frequencies, Hz.
pub const MB_XOVER_MIN_HZ: f64 = 40.0;
pub const MB_XOVER_MAX_HZ: f64 = 16_000.0;
/// Smallest ratio between two crossovers once sorted (a third of an
/// octave).
pub const MB_XOVER_MIN_RATIO: f64 = 1.259_921_049_894_873_2; // 2^(1/3)

/// Header parameters. The discriminant is the host-id offset from
/// `ids::MB_BASE` and the order in [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MbField {
    Bypass = 0,
    BandCount = 1,
    Xover1 = 2,
    Xover2 = 3,
    Xover3 = 4,
    Detection = 5,
}

impl MbField {
    pub const ALL: [Self; MB_HEADER_PARAMS] = [
        Self::Bypass,
        Self::BandCount,
        Self::Xover1,
        Self::Xover2,
        Self::Xover3,
        Self::Detection,
    ];
}

/// Parameters of one band. The discriminant is the host-id offset
/// within the band (`ids::mb_band`) and the order in
/// [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MbBandField {
    Threshold = 0,
    Ratio = 1,
    Attack = 2,
    Release = 3,
    Makeup = 4,
    Bypass = 5,
    Solo = 6,
}

impl MbBandField {
    pub const ALL: [Self; MB_BAND_PARAMS] = [
        Self::Threshold,
        Self::Ratio,
        Self::Attack,
        Self::Release,
        Self::Makeup,
        Self::Bypass,
        Self::Solo,
    ];
}

/// Number of bands. Stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MbBandCount {
    Three,
    Four,
}

impl MbBandCount {
    pub const ALL: [Self; 2] = [Self::Three, Self::Four];
    pub const NAMES: &'static [&'static str] = &["3 Bands", "4 Bands"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }

    #[must_use]
    pub const fn bands(self) -> usize {
        match self {
            Self::Three => 3,
            Self::Four => 4,
        }
    }
}

/// One band's settings, in DSP units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MbBand {
    pub threshold_db: f64,
    pub ratio: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    pub makeup_db: f64,
    pub bypass: bool,
    pub solo: bool,
}

/// Multiband settings read from a state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MultibandSettings {
    pub bypass: bool,
    pub band_count: MbBandCount,
    /// As stored; see [`MultibandSettings::crossovers`] for the ones in use.
    pub xover_hz: [f64; MB_CROSSOVERS],
    pub detection: Detection,
    pub bands: [MbBand; MB_BANDS],
}

impl MultibandSettings {
    #[must_use]
    pub fn from_state(s: &EngineState) -> Self {
        let h = |f| s.get(ParamId::mb(f));
        Self {
            bypass: h(MbField::Bypass) >= 0.5 || !s.in_chain(crate::ChainModule::Multiband),
            band_count: MbBandCount::from_plain(h(MbField::BandCount)),
            xover_hz: [h(MbField::Xover1), h(MbField::Xover2), h(MbField::Xover3)],
            detection: Detection::from_plain(h(MbField::Detection)),
            bands: std::array::from_fn(|b| {
                let g = |f| s.get(ParamId::mb_band(b, f));
                MbBand {
                    threshold_db: g(MbBandField::Threshold),
                    ratio: g(MbBandField::Ratio),
                    attack_ms: g(MbBandField::Attack),
                    release_ms: g(MbBandField::Release),
                    makeup_db: g(MbBandField::Makeup),
                    bypass: g(MbBandField::Bypass) >= 0.5,
                    solo: g(MbBandField::Solo) >= 0.5,
                }
            }),
        }
    }

    /// Crossovers in use: sorted, within range, each at least a third of
    /// an octave above the previous one (pushed up from the lowest; the
    /// top ones pushed back down if they would pass the maximum).
    #[must_use]
    pub fn crossovers(&self) -> [f64; MB_CROSSOVERS] {
        spaced_crossovers(self.xover_hz)
    }
}

/// Crossovers sorted, within range and spaced (see
/// [`MultibandSettings::crossovers`]); shared with the imager.
#[must_use]
pub(crate) fn spaced_crossovers(xover_hz: [f64; MB_CROSSOVERS]) -> [f64; MB_CROSSOVERS] {
    {
        let mut x = xover_hz.map(|f| {
            if f.is_finite() {
                f.clamp(MB_XOVER_MIN_HZ, MB_XOVER_MAX_HZ)
            } else {
                MB_XOVER_MIN_HZ
            }
        });
        x.sort_by(f64::total_cmp);
        for i in 1..MB_CROSSOVERS {
            x[i] = x[i].max(x[i - 1] * MB_XOVER_MIN_RATIO);
        }
        x[MB_CROSSOVERS - 1] = x[MB_CROSSOVERS - 1].min(MB_XOVER_MAX_HZ);
        for i in (0..MB_CROSSOVERS - 1).rev() {
            x[i] = x[i].min(x[i + 1] / MB_XOVER_MIN_RATIO);
        }
        x
    }
}

const fn float(min: f64, max: f64, default: f64, taper: Taper) -> ParamKind {
    ParamKind::Float {
        min,
        max,
        default,
        taper,
    }
}

const fn header(
    field: MbField,
    key: &'static str,
    name: &'static str,
    unit: Unit,
    kind: ParamKind,
    smoothing_ms: f64,
    description: &'static str,
) -> ParamSpec {
    ParamSpec {
        key,
        host_id: ids::MB_BASE + field as u32,
        name,
        module: ModuleId::Multiband,
        unit,
        kind,
        smoothing_ms,
        automatable: true,
        since: SINCE,
        description,
    }
}

const XOVER_DESCRIPTION: &str = "Crossover frequency, in Hz (Linkwitz-Riley 24 dB/oct). The crossovers are used sorted, at least a third of an octave apart; the third one only splits in 4-band mode.";

pub(crate) const HEADER: [ParamSpec; MB_HEADER_PARAMS] = [
    header(
        MbField::Bypass,
        "mb.bypass",
        "MB Bypass",
        Unit::None,
        ParamKind::Bool { default: true },
        10.0,
        "Bypass the multiband compressor with a click-free crossfade. On by default.",
    ),
    header(
        MbField::BandCount,
        "mb.band_count",
        "MB Bands",
        Unit::None,
        ParamKind::Enum {
            variants: MbBandCount::NAMES,
            default: MbBandCount::Three as u32,
        },
        10.0,
        "3 or 4 bands. In 3-band mode the top band covers what bands 3 and 4 would. A change lets the band compressors fade out, switches, and fades them back in.",
    ),
    header(
        MbField::Xover1,
        "mb.xover1_hz",
        "MB Crossover 1",
        Unit::Hertz,
        float(MB_XOVER_MIN_HZ, MB_XOVER_MAX_HZ, 120.0, Taper::Log),
        20.0,
        XOVER_DESCRIPTION,
    ),
    header(
        MbField::Xover2,
        "mb.xover2_hz",
        "MB Crossover 2",
        Unit::Hertz,
        float(MB_XOVER_MIN_HZ, MB_XOVER_MAX_HZ, 1_000.0, Taper::Log),
        20.0,
        XOVER_DESCRIPTION,
    ),
    header(
        MbField::Xover3,
        "mb.xover3_hz",
        "MB Crossover 3",
        Unit::Hertz,
        float(MB_XOVER_MIN_HZ, MB_XOVER_MAX_HZ, 5_000.0, Taper::Log),
        20.0,
        XOVER_DESCRIPTION,
    ),
    header(
        MbField::Detection,
        "mb.detection",
        "MB Detection",
        Unit::None,
        ParamKind::Enum {
            variants: Detection::NAMES,
            default: Detection::Rms as u32,
        },
        10.0,
        "Level detector of every band: peak or RMS (10 ms), left and right linked. Changes crossfade.",
    ),
];

macro_rules! band {
    ($n:literal) => {{
        const fn spec(
            field: MbBandField,
            key: &'static str,
            name: &'static str,
            unit: Unit,
            kind: ParamKind,
            smoothing_ms: f64,
            description: &'static str,
        ) -> ParamSpec {
            ParamSpec {
                key,
                host_id: ids::mb_band($n - 1, field as u32),
                name,
                module: ModuleId::Multiband,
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
                MbBandField::Threshold,
                concat!("mb.band", $n, ".threshold_db"),
                concat!("MB ", $n, " Threshold"),
                Unit::Decibels,
                float(-60.0, 0.0, -20.0, Taper::Linear),
                20.0,
                "Level of the band, in dBFS, above which gain reduction starts (6 dB soft knee).",
            ),
            spec(
                MbBandField::Ratio,
                concat!("mb.band", $n, ".ratio"),
                concat!("MB ", $n, " Ratio"),
                Unit::Ratio,
                float(1.0, 20.0, 2.0, Taper::Log),
                20.0,
                "Input/output level ratio of the band above the threshold (n:1).",
            ),
            spec(
                MbBandField::Attack,
                concat!("mb.band", $n, ".attack_ms"),
                concat!("MB ", $n, " Attack"),
                Unit::Milliseconds,
                float(0.1, 100.0, 10.0, Taper::Log),
                0.0,
                "Time constant of the band's gain reduction growing, in ms.",
            ),
            spec(
                MbBandField::Release,
                concat!("mb.band", $n, ".release_ms"),
                concat!("MB ", $n, " Release"),
                Unit::Milliseconds,
                float(10.0, 2000.0, 150.0, Taper::Log),
                0.0,
                "Time constant of the band's gain reduction falling back, in ms.",
            ),
            spec(
                MbBandField::Makeup,
                concat!("mb.band", $n, ".makeup_db"),
                concat!("MB ", $n, " Makeup"),
                Unit::Decibels,
                float(0.0, 24.0, 0.0, Taper::Linear),
                20.0,
                "Gain added to the band after compression, in dB.",
            ),
            spec(
                MbBandField::Bypass,
                concat!("mb.band", $n, ".bypass"),
                concat!("MB ", $n, " Bypass"),
                Unit::None,
                ParamKind::Bool { default: false },
                10.0,
                "The band passes uncompressed (its crossovers stay), with a crossfade.",
            ),
            spec(
                MbBandField::Solo,
                concat!("mb.band", $n, ".solo"),
                concat!("MB ", $n, " Solo"),
                Unit::None,
                ParamKind::Bool { default: false },
                10.0,
                "Listen to the soloed bands only (several can be soloed). For listening: a solo changes the output level.",
            ),
        ]
    }};
}

pub(crate) const BANDS: [[ParamSpec; MB_BAND_PARAMS]; MB_BANDS] =
    [band!(1), band!(2), band!(3), band!(4)];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_follow_the_rule() {
        for f in MbField::ALL {
            assert_eq!(ParamId::mb(f).spec().host_id, 5000 + f as u32);
        }
        for b in 0..MB_BANDS {
            for f in MbBandField::ALL {
                let s = ParamId::mb_band(b, f).spec();
                #[allow(clippy::cast_possible_truncation)]
                let want = 5100 + 16 * b as u32 + f as u32;
                assert_eq!(s.host_id, want, "{}", s.key);
                assert!(s.key.starts_with(&format!("mb.band{}.", b + 1)));
                assert_eq!(s.module, ModuleId::Multiband);
            }
        }
    }

    #[test]
    fn bypassed_by_default() {
        let s = MultibandSettings::from_state(&EngineState::default());
        assert!(s.bypass);
        assert_eq!(s.band_count, MbBandCount::Three);
        assert_eq!(s.crossovers(), [120.0, 1_000.0, 5_000.0]);
    }

    #[test]
    fn crossovers_are_sorted_and_spaced() {
        let mut s = MultibandSettings::from_state(&EngineState::default());
        let check = |x: [f64; 3]| {
            assert!(
                x[0] >= MB_XOVER_MIN_HZ && x[2] <= MB_XOVER_MAX_HZ * (1.0 + 1e-12),
                "{x:?}"
            );
            for i in 1..3 {
                assert!(
                    x[i] >= x[i - 1] * MB_XOVER_MIN_RATIO * (1.0 - 1e-12),
                    "{x:?}"
                );
            }
        };
        for xs in [
            [5_000.0, 120.0, 1_000.0],
            [1_000.0, 1_000.0, 1_000.0],
            [16_000.0, 16_000.0, 16_000.0],
            [40.0, 40.0, 40.0],
            [f64::NAN, 300.0, 1e9],
        ] {
            s.xover_hz = xs;
            check(s.crossovers());
        }
        s.xover_hz = [5_000.0, 120.0, 1_000.0];
        assert_eq!(s.crossovers(), [120.0, 1_000.0, 5_000.0]);
    }
}
