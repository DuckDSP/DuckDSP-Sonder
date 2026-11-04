//! Stereo imager parameters (ADR 0006 §3.1, É5): width of 4 bands split
//! by the multiband's Linkwitz-Riley crossovers, and mono bass.
//!
//! Bypassed by default: a state from an earlier schema sounds the same
//! once these parameters exist.

use crate::multiband::{MB_XOVER_MAX_HZ, MB_XOVER_MIN_HZ, spaced_crossovers};
use crate::{
    EngineState, MB_CROSSOVERS, ModuleId, ParamId, ParamKind, ParamSpec, Taper, Unit, ids,
};

/// Schema version that introduced every parameter of this file.
const SINCE: u32 = 4;

pub const IMAGER_BANDS: usize = 4;
pub const IMAGER_PARAMS: usize = 10;

/// Lowest and highest mono-bass frequencies, Hz.
pub const IMAGER_MONO_MIN_HZ: f64 = 20.0;
pub const IMAGER_MONO_MAX_HZ: f64 = 300.0;

/// Imager parameters. The discriminant is the host-id offset from
/// `ids::IMAGER_BASE` and the order in [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ImagerField {
    Bypass = 0,
    Xover1 = 1,
    Xover2 = 2,
    Xover3 = 3,
    Width1 = 4,
    Width2 = 5,
    Width3 = 6,
    Width4 = 7,
    MonoBass = 8,
    MonoFreq = 9,
}

impl ImagerField {
    pub const ALL: [Self; IMAGER_PARAMS] = [
        Self::Bypass,
        Self::Xover1,
        Self::Xover2,
        Self::Xover3,
        Self::Width1,
        Self::Width2,
        Self::Width3,
        Self::Width4,
        Self::MonoBass,
        Self::MonoFreq,
    ];
    pub const WIDTHS: [Self; IMAGER_BANDS] =
        [Self::Width1, Self::Width2, Self::Width3, Self::Width4];
}

/// Imager settings read from a state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImagerSettings {
    pub bypass: bool,
    /// As stored; see [`ImagerSettings::crossovers`] for the ones in use.
    pub xover_hz: [f64; MB_CROSSOVERS],
    /// Side gain of each band, 0 to 2 (0 to 200 %).
    pub width: [f64; IMAGER_BANDS],
    pub mono_bass: bool,
    pub mono_freq_hz: f64,
}

impl ImagerSettings {
    #[must_use]
    pub fn from_state(s: &EngineState) -> Self {
        let g = |f| s.get(ParamId::imager(f));
        Self {
            bypass: g(ImagerField::Bypass) >= 0.5 || !s.in_chain(crate::ChainModule::Imager),
            xover_hz: [
                g(ImagerField::Xover1),
                g(ImagerField::Xover2),
                g(ImagerField::Xover3),
            ],
            width: ImagerField::WIDTHS.map(|f| g(f) / 100.0),
            mono_bass: g(ImagerField::MonoBass) >= 0.5,
            mono_freq_hz: g(ImagerField::MonoFreq),
        }
    }

    /// Crossovers in use, as the multiband's: sorted, within range, at
    /// least a third of an octave apart.
    #[must_use]
    pub fn crossovers(&self) -> [f64; MB_CROSSOVERS] {
        spaced_crossovers(self.xover_hz)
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

const fn spec(
    field: ImagerField,
    key: &'static str,
    name: &'static str,
    unit: Unit,
    kind: ParamKind,
    smoothing_ms: f64,
    description: &'static str,
) -> ParamSpec {
    ParamSpec {
        key,
        host_id: ids::IMAGER_BASE + field as u32,
        name,
        module: ModuleId::Imager,
        unit,
        kind,
        smoothing_ms,
        automatable: true,
        since: SINCE,
        description,
    }
}

const XOVER_DESCRIPTION: &str = "Crossover frequency between two imager bands, in Hz (Linkwitz-Riley 24 dB/oct, the bands sum flat). Used sorted, at least a third of an octave apart.";
const WIDTH_DESCRIPTION: &str = "Stereo width of the band: side level in %. 100 % leaves the band as it is, 0 % makes it mono, 200 % doubles its side.";

const fn xover(
    field: ImagerField,
    key: &'static str,
    name: &'static str,
    default: f64,
) -> ParamSpec {
    spec(
        field,
        key,
        name,
        Unit::Hertz,
        float(MB_XOVER_MIN_HZ, MB_XOVER_MAX_HZ, default, Taper::Log),
        20.0,
        XOVER_DESCRIPTION,
    )
}

const fn width(field: ImagerField, key: &'static str, name: &'static str) -> ParamSpec {
    spec(
        field,
        key,
        name,
        Unit::Percent,
        float(0.0, 200.0, 100.0, Taper::Linear),
        20.0,
        WIDTH_DESCRIPTION,
    )
}

pub(crate) const PARAMS: [ParamSpec; IMAGER_PARAMS] = [
    spec(
        ImagerField::Bypass,
        "imager.bypass",
        "Imager Bypass",
        Unit::None,
        ParamKind::Bool { default: true },
        10.0,
        "Bypass the imager with a click-free crossfade. On by default.",
    ),
    xover(
        ImagerField::Xover1,
        "imager.xover1_hz",
        "Imager Crossover 1",
        200.0,
    ),
    xover(
        ImagerField::Xover2,
        "imager.xover2_hz",
        "Imager Crossover 2",
        2_000.0,
    ),
    xover(
        ImagerField::Xover3,
        "imager.xover3_hz",
        "Imager Crossover 3",
        6_000.0,
    ),
    width(
        ImagerField::Width1,
        "imager.band1.width_pct",
        "Imager 1 Width",
    ),
    width(
        ImagerField::Width2,
        "imager.band2.width_pct",
        "Imager 2 Width",
    ),
    width(
        ImagerField::Width3,
        "imager.band3.width_pct",
        "Imager 3 Width",
    ),
    width(
        ImagerField::Width4,
        "imager.band4.width_pct",
        "Imager 4 Width",
    ),
    spec(
        ImagerField::MonoBass,
        "imager.mono_bass",
        "Imager Mono Bass",
        Unit::None,
        ParamKind::Bool { default: false },
        20.0,
        "Remove the side below the mono-bass frequency (Linkwitz-Riley 48 dB/oct high-pass on the side), with a crossfade.",
    ),
    spec(
        ImagerField::MonoFreq,
        "imager.mono_freq_hz",
        "Imager Mono Freq",
        Unit::Hertz,
        float(IMAGER_MONO_MIN_HZ, IMAGER_MONO_MAX_HZ, 120.0, Taper::Log),
        20.0,
        "Frequency below which mono bass removes the side, in Hz.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_follow_the_rule() {
        for f in ImagerField::ALL {
            let s = ParamId::imager(f).spec();
            assert_eq!(s.host_id, 6000 + f as u32, "{}", s.key);
            assert_eq!(s.module, ModuleId::Imager);
            assert!(s.key.starts_with("imager."));
        }
    }

    #[test]
    fn bypassed_and_neutral_by_default() {
        let s = ImagerSettings::from_state(&EngineState::default());
        assert!(s.bypass);
        assert!(!s.mono_bass);
        assert_eq!(s.width, [1.0; IMAGER_BANDS]);
        assert_eq!(s.crossovers(), [200.0, 2_000.0, 6_000.0]);
        assert_eq!(s.mono_freq_hz, 120.0);
    }
}
