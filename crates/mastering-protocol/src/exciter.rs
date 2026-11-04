//! Exciter parameters (ADR 0006 §3.1 and §3.3, É6): one saturation
//! stage with four characters, drive, high-passed wet path, mix, output
//! gain and oversampling.
//!
//! Bypassed by default: a state from an earlier schema sounds the same
//! once these parameters exist.

use crate::eq::index;
use crate::{EngineState, ModuleId, ParamId, ParamKind, ParamSpec, Taper, Unit, ids};

/// Schema version that introduced every parameter of this file.
const SINCE: u32 = 4;

pub const EXCITER_PARAMS: usize = 7;

/// Tone (wet path high-pass) range, Hz.
pub const EXCITER_TONE_MIN_HZ: f64 = 20.0;
pub const EXCITER_TONE_MAX_HZ: f64 = 8_000.0;

/// Exciter parameters. The discriminant is the host-id offset from
/// `ids::EXCITER_BASE` and the order in [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExciterField {
    Bypass = 0,
    Character = 1,
    Drive = 2,
    Mix = 3,
    Tone = 4,
    Output = 5,
    Oversampling = 6,
}

impl ExciterField {
    pub const ALL: [Self; EXCITER_PARAMS] = [
        Self::Bypass,
        Self::Character,
        Self::Drive,
        Self::Mix,
        Self::Tone,
        Self::Output,
        Self::Oversampling,
    ];
}

/// Saturation curve. Stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExciterCharacter {
    /// `tanh`: symmetric, odd harmonics, smooth.
    Tape,
    /// `tanh` plus its square: asymmetric, even harmonics.
    Tube,
    /// Cubic soft clip.
    WarmClip,
    /// Hard clip at full scale of the driven signal.
    HardClip,
}

impl ExciterCharacter {
    pub const ALL: [Self; 4] = [Self::Tape, Self::Tube, Self::WarmClip, Self::HardClip];
    pub const NAMES: &'static [&'static str] = &["Tape", "Tube", "Warm Clip", "Hard Clip"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }
}

/// Oversampling factor. Stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExciterOversampling {
    X1,
    X2,
    X4,
}

impl ExciterOversampling {
    pub const ALL: [Self; 3] = [Self::X1, Self::X2, Self::X4];
    pub const NAMES: &'static [&'static str] = &["1x", "2x", "4x"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }

    #[must_use]
    pub const fn factor(self) -> usize {
        match self {
            Self::X1 => 1,
            Self::X2 => 2,
            Self::X4 => 4,
        }
    }
}

/// Exciter settings read from a state, in DSP units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExciterSettings {
    pub bypass: bool,
    pub character: ExciterCharacter,
    pub drive_db: f64,
    /// 0 to 1.
    pub mix: f64,
    pub tone_hz: f64,
    pub output_db: f64,
    pub oversampling: ExciterOversampling,
}

impl ExciterSettings {
    #[must_use]
    pub fn from_state(s: &EngineState) -> Self {
        let g = |f| s.get(ParamId::exciter(f));
        Self {
            bypass: g(ExciterField::Bypass) >= 0.5 || !s.in_chain(crate::ChainModule::Exciter),
            character: ExciterCharacter::from_plain(g(ExciterField::Character)),
            drive_db: g(ExciterField::Drive),
            mix: g(ExciterField::Mix) / 100.0,
            tone_hz: g(ExciterField::Tone),
            output_db: g(ExciterField::Output),
            oversampling: ExciterOversampling::from_plain(g(ExciterField::Oversampling)),
        }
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
    field: ExciterField,
    key: &'static str,
    name: &'static str,
    unit: Unit,
    kind: ParamKind,
    smoothing_ms: f64,
    description: &'static str,
) -> ParamSpec {
    ParamSpec {
        key,
        host_id: ids::EXCITER_BASE + field as u32,
        name,
        module: ModuleId::Exciter,
        unit,
        kind,
        smoothing_ms,
        automatable: true,
        since: SINCE,
        description,
    }
}

pub(crate) const PARAMS: [ParamSpec; EXCITER_PARAMS] = [
    spec(
        ExciterField::Bypass,
        "exciter.bypass",
        "Exciter Bypass",
        Unit::None,
        ParamKind::Bool { default: true },
        10.0,
        "Bypass the exciter with a click-free crossfade. On by default; bypassed, the input passes untouched.",
    ),
    spec(
        ExciterField::Character,
        "exciter.character",
        "Exciter Character",
        Unit::None,
        ParamKind::Enum {
            variants: ExciterCharacter::NAMES,
            default: ExciterCharacter::Tape as u32,
        },
        10.0,
        "Saturation curve: Tape (tanh, odd harmonics), Tube (asymmetric, even harmonics), Warm Clip (cubic soft clip), Hard Clip. Changes crossfade.",
    ),
    spec(
        ExciterField::Drive,
        "exciter.drive_db",
        "Exciter Drive",
        Unit::Decibels,
        float(0.0, 24.0, 6.0, Taper::Linear),
        20.0,
        "Gain into the saturation, in dB. The saturated path is level-compensated so that a -12 dBFS sine keeps its level.",
    ),
    spec(
        ExciterField::Mix,
        "exciter.mix_pct",
        "Exciter Mix",
        Unit::Percent,
        float(0.0, 100.0, 50.0, Taper::Linear),
        20.0,
        "Amount of the saturated path above the tone frequency, in %; the clean signal below the tone frequency is always kept.",
    ),
    spec(
        ExciterField::Tone,
        "exciter.tone_hz",
        "Exciter Tone",
        Unit::Hertz,
        float(
            EXCITER_TONE_MIN_HZ,
            EXCITER_TONE_MAX_HZ,
            3_000.0,
            Taper::Log,
        ),
        20.0,
        "High-pass frequency of the saturated path (12 dB/oct), in Hz: the exciter only adds what lies above it.",
    ),
    spec(
        ExciterField::Output,
        "exciter.output_db",
        "Exciter Output",
        Unit::Decibels,
        float(-12.0, 12.0, 0.0, Taper::Linear),
        20.0,
        "Output gain of the exciter, in dB.",
    ),
    spec(
        ExciterField::Oversampling,
        "exciter.oversampling",
        "Exciter Oversampling",
        Unit::None,
        ParamKind::Enum {
            variants: ExciterOversampling::NAMES,
            default: ExciterOversampling::X4 as u32,
        },
        10.0,
        "Oversampling of the saturation (minimum-phase IIR half-bands, no latency): 4x keeps folded harmonics far below the signal. Changes crossfade.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_follow_the_rule() {
        for f in ExciterField::ALL {
            let s = ParamId::exciter(f).spec();
            assert_eq!(s.host_id, 7000 + f as u32, "{}", s.key);
            assert_eq!(s.module, ModuleId::Exciter);
            assert!(s.key.starts_with("exciter."));
        }
    }

    #[test]
    fn bypassed_by_default() {
        let s = ExciterSettings::from_state(&EngineState::default());
        assert!(s.bypass);
        assert_eq!(s.character, ExciterCharacter::Tape);
        assert_eq!(s.oversampling, ExciterOversampling::X4);
        assert_eq!(s.mix, 0.5);
    }
}
