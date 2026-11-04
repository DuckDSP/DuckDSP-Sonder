//! Phase 2 parameters: compressor, true-peak limiter
//! (ADR 0004 §3.1).
//!
//! Both modules are bypassed by default: a phase 1 project must sound
//! the same once these parameters exist.

use crate::{EngineState, ModuleId, ParamId, ParamKind, ParamSpec, Taper, Unit, ids};

/// Schema version that introduced every parameter of this file.
const SINCE: u32 = 3;

/// Compressor level detector. Stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detection {
    Peak,
    Rms,
}

impl Detection {
    pub const ALL: [Self; 2] = [Self::Peak, Self::Rms];
    pub const NAMES: &'static [&'static str] = &["Peak", "RMS"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }
}

/// Oversampling of the limiter's true-peak detection. Stored enum value:
/// never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TpOversampling {
    X4,
    X8,
}

impl TpOversampling {
    pub const ALL: [Self; 2] = [Self::X4, Self::X8];
    pub const NAMES: &'static [&'static str] = &["4x", "8x"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[index(plain, Self::ALL.len())]
    }

    #[must_use]
    pub const fn factor(self) -> usize {
        match self {
            Self::X4 => 4,
            Self::X8 => 8,
        }
    }
}

/// Compressor parameters. The discriminant is the host-id offset from
/// `ids::COMP_BASE` and the order in [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CompField {
    Bypass = 0,
    Threshold = 1,
    Ratio = 2,
    Attack = 3,
    Release = 4,
    Knee = 5,
    Makeup = 6,
    Detection = 7,
    StereoLink = 8,
    ScHpfOn = 9,
    ScHpfFreq = 10,
    Mix = 11,
}

pub const COMP_PARAMS: usize = 12;

impl CompField {
    pub const ALL: [Self; COMP_PARAMS] = [
        Self::Bypass,
        Self::Threshold,
        Self::Ratio,
        Self::Attack,
        Self::Release,
        Self::Knee,
        Self::Makeup,
        Self::Detection,
        Self::StereoLink,
        Self::ScHpfOn,
        Self::ScHpfFreq,
        Self::Mix,
    ];
}

/// Limiter parameters. The discriminant is the host-id offset from
/// `ids::LIMITER_BASE` and the order in [`crate::ALL_PARAMS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LimiterField {
    Bypass = 0,
    Input = 1,
    Ceiling = 2,
    Release = 3,
    AutoRelease = 4,
    TpOversampling = 5,
}

pub const LIMITER_PARAMS: usize = 6;

impl LimiterField {
    pub const ALL: [Self; LIMITER_PARAMS] = [
        Self::Bypass,
        Self::Input,
        Self::Ceiling,
        Self::Release,
        Self::AutoRelease,
        Self::TpOversampling,
    ];
}

const fn float(min: f64, max: f64, default: f64, taper: Taper) -> ParamKind {
    ParamKind::Float {
        min,
        max,
        default,
        taper,
    }
}

const fn comp(
    field: CompField,
    key: &'static str,
    name: &'static str,
    unit: Unit,
    kind: ParamKind,
    smoothing_ms: f64,
    description: &'static str,
) -> ParamSpec {
    ParamSpec {
        key,
        host_id: ids::COMP_BASE + field as u32,
        name,
        module: ModuleId::Compressor,
        unit,
        kind,
        smoothing_ms,
        automatable: true,
        since: SINCE,
        description,
    }
}

const fn limiter(
    field: LimiterField,
    key: &'static str,
    name: &'static str,
    unit: Unit,
    kind: ParamKind,
    smoothing_ms: f64,
    description: &'static str,
) -> ParamSpec {
    ParamSpec {
        key,
        host_id: ids::LIMITER_BASE + field as u32,
        name,
        module: ModuleId::Limiter,
        unit,
        kind,
        smoothing_ms,
        automatable: true,
        since: SINCE,
        description,
    }
}

pub(crate) const COMP: [ParamSpec; COMP_PARAMS] = [
    comp(
        CompField::Bypass,
        "comp.bypass",
        "Comp Bypass",
        Unit::None,
        ParamKind::Bool { default: true },
        10.0,
        "Bypass the compressor with a click-free crossfade. On by default.",
    ),
    comp(
        CompField::Threshold,
        "comp.threshold_db",
        "Comp Threshold",
        Unit::Decibels,
        float(-60.0, 0.0, -18.0, Taper::Linear),
        20.0,
        "Level above which gain reduction starts, in dBFS.",
    ),
    comp(
        CompField::Ratio,
        "comp.ratio",
        "Comp Ratio",
        Unit::Ratio,
        float(1.0, 20.0, 2.0, Taper::Log),
        20.0,
        "Input/output level ratio above the threshold (n:1).",
    ),
    comp(
        CompField::Attack,
        "comp.attack_ms",
        "Comp Attack",
        Unit::Milliseconds,
        float(0.1, 100.0, 10.0, Taper::Log),
        20.0,
        "Time constant of the gain reduction onset, in ms.",
    ),
    comp(
        CompField::Release,
        "comp.release_ms",
        "Comp Release",
        Unit::Milliseconds,
        float(10.0, 2000.0, 150.0, Taper::Log),
        20.0,
        "Time constant of the gain reduction recovery, in ms.",
    ),
    comp(
        CompField::Knee,
        "comp.knee_db",
        "Comp Knee",
        Unit::Decibels,
        float(0.0, 24.0, 6.0, Taper::Linear),
        20.0,
        "Width of the soft knee around the threshold, in dB (0 = hard knee).",
    ),
    comp(
        CompField::Makeup,
        "comp.makeup_db",
        "Comp Makeup",
        Unit::Decibels,
        float(0.0, 24.0, 0.0, Taper::Linear),
        20.0,
        "Gain added after compression, in dB.",
    ),
    comp(
        CompField::Detection,
        "comp.detection",
        "Comp Detection",
        Unit::None,
        ParamKind::Enum {
            variants: Detection::NAMES,
            default: Detection::Rms as u32,
        },
        10.0,
        "Level detector: Peak follows every peak; RMS (10 ms window) follows the average level and compresses more gently.",
    ),
    comp(
        CompField::StereoLink,
        "comp.stereo_link",
        "Comp Stereo Link",
        Unit::Percent,
        float(0.0, 100.0, 100.0, Taper::Linear),
        20.0,
        "How much the two channels share one detected level (100 % = fully linked).",
    ),
    comp(
        CompField::ScHpfOn,
        "comp.sc_hpf_on",
        "Comp SC HPF On",
        Unit::None,
        ParamKind::Bool { default: false },
        10.0,
        "High-pass filter on the detector (sidechain) signal, so the low end does not drive the gain reduction.",
    ),
    comp(
        CompField::ScHpfFreq,
        "comp.sc_hpf_hz",
        "Comp SC HPF Freq",
        Unit::Hertz,
        float(20.0, 500.0, 100.0, Taper::Log),
        20.0,
        "Cutoff of the sidechain high-pass filter, in Hz.",
    ),
    comp(
        CompField::Mix,
        "comp.mix",
        "Comp Mix",
        Unit::Percent,
        float(0.0, 100.0, 100.0, Taper::Linear),
        20.0,
        "Parallel compression: share of the compressed signal in the output.",
    ),
];

pub(crate) const LIMITER: [ParamSpec; LIMITER_PARAMS] = [
    limiter(
        LimiterField::Bypass,
        "limiter.bypass",
        "Limiter Bypass",
        Unit::None,
        ParamKind::Bool { default: true },
        10.0,
        "Bypass the limiter with a click-free crossfade. Latency is kept. On by default.",
    ),
    limiter(
        LimiterField::Input,
        "limiter.input_db",
        "Limiter Input",
        Unit::Decibels,
        float(0.0, 24.0, 0.0, Taper::Linear),
        20.0,
        "Gain into the limiter, in dB: drives the signal into the ceiling (louder output, more gain reduction).",
    ),
    limiter(
        LimiterField::Ceiling,
        "limiter.ceiling_db",
        "Limiter Ceiling",
        Unit::Decibels,
        float(-12.0, 0.0, -1.0, Taper::Linear),
        20.0,
        "Maximum true-peak output level, in dBTP as BS.1770 measures it (4x); content above 0.45 fs can peak higher between samples.",
    ),
    limiter(
        LimiterField::Release,
        "limiter.release_ms",
        "Limiter Release",
        Unit::Milliseconds,
        float(1.0, 1000.0, 100.0, Taper::Log),
        20.0,
        "Gain recovery time, in ms (scaled by the program when auto release is on).",
    ),
    limiter(
        LimiterField::AutoRelease,
        "limiter.auto_release",
        "Limiter Auto Release",
        Unit::None,
        ParamKind::Bool { default: true },
        10.0,
        "Program-dependent release: short for brief overs, long for sustained ones.",
    ),
    limiter(
        LimiterField::TpOversampling,
        "limiter.tp_oversampling",
        "Limiter TP Oversampling",
        Unit::None,
        ParamKind::Enum {
            variants: TpOversampling::NAMES,
            default: TpOversampling::X4 as u32,
        },
        10.0,
        "Oversampling of the true-peak detection. Latency does not change.",
    ),
];

/// Compressor settings read from a state, in DSP units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressorSettings {
    pub bypass: bool,
    pub threshold_db: f64,
    pub ratio: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    pub knee_db: f64,
    pub makeup_db: f64,
    pub detection: Detection,
    /// 0 = independent channels, 1 = fully linked.
    pub stereo_link: f64,
    pub sc_hpf_on: bool,
    pub sc_hpf_hz: f64,
    /// 0 = dry only, 1 = compressed only.
    pub mix: f64,
    /// Program-dependent release (schema 6).
    pub adaptive_release: bool,
    /// Automatic makeup from threshold, ratio and knee (schema 6).
    pub auto_gain: bool,
}

impl CompressorSettings {
    #[must_use]
    pub fn from_state(s: &EngineState) -> Self {
        let g = |f| s.get(ParamId::comp(f));
        Self {
            bypass: g(CompField::Bypass) >= 0.5 || !s.in_chain(crate::ChainModule::Compressor),
            threshold_db: g(CompField::Threshold),
            ratio: g(CompField::Ratio),
            attack_ms: g(CompField::Attack),
            release_ms: g(CompField::Release),
            knee_db: g(CompField::Knee),
            makeup_db: g(CompField::Makeup),
            detection: Detection::from_plain(g(CompField::Detection)),
            stereo_link: g(CompField::StereoLink) / 100.0,
            sc_hpf_on: g(CompField::ScHpfOn) >= 0.5,
            sc_hpf_hz: g(CompField::ScHpfFreq),
            mix: g(CompField::Mix) / 100.0,
            adaptive_release: s.get(crate::ParamId::COMP_ADAPTIVE_RELEASE) >= 0.5,
            auto_gain: s.get(crate::ParamId::COMP_AUTO_GAIN) >= 0.5,
        }
    }
}

/// Limiter settings read from a state, in DSP units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimiterSettings {
    pub bypass: bool,
    pub input_db: f64,
    pub ceiling_db: f64,
    pub release_ms: f64,
    pub auto_release: bool,
    pub tp_oversampling: TpOversampling,
}

impl LimiterSettings {
    #[must_use]
    pub fn from_state(s: &EngineState) -> Self {
        let g = |f| s.get(ParamId::limiter(f));
        Self {
            bypass: g(LimiterField::Bypass) >= 0.5,
            input_db: g(LimiterField::Input),
            ceiling_db: g(LimiterField::Ceiling),
            release_ms: g(LimiterField::Release),
            auto_release: g(LimiterField::AutoRelease) >= 0.5,
            tp_oversampling: TpOversampling::from_plain(g(LimiterField::TpOversampling)),
        }
    }
}

/// Variant index of a sanitized plain value; NaN → 0.
pub(crate) fn index(plain: f64, len: usize) -> usize {
    if plain.is_nan() {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let i = plain.round().max(0.0) as usize;
    i.min(len - 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ALL_PARAMS, PARAM_SCHEMA_VERSION};

    #[test]
    fn ids_follow_the_block_rule() {
        assert_eq!(crate::LEGACY_CHAIN_ORDER.host_id, 3);
        for n in 0..crate::CHAIN_SLOTS {
            assert_eq!(ParamId::chain_slot(n).spec().host_id, 4 + n as u32);
        }
        for f in CompField::ALL {
            let spec = ParamId::comp(f).spec();
            assert_eq!(spec.host_id, 2000 + f as u32, "{}", spec.key);
            assert_eq!(spec.module, ModuleId::Compressor);
            assert!(spec.key.starts_with("comp."));
        }
        for f in LimiterField::ALL {
            let spec = ParamId::limiter(f).spec();
            assert_eq!(spec.host_id, 3000 + f as u32, "{}", spec.key);
            assert_eq!(spec.module, ModuleId::Limiter);
            assert!(spec.key.starts_with("limiter."));
        }
    }

    #[test]
    fn new_modules_are_neutral_by_default() {
        let s = EngineState::default();
        assert!(CompressorSettings::from_state(&s).bypass);
        assert!(LimiterSettings::from_state(&s).bypass);
        assert_eq!(crate::chain_order(&s), crate::ChainModule::CANONICAL);
    }

    #[test]
    fn phase2_params_are_tagged_v3_and_older_ones_are_not() {
        let slot = |p: &ParamSpec| p.key.starts_with("chain.slot");
        let v4 = |p: &ParamSpec| {
            slot(p)
                || p.key.ends_with(".channel")
                || matches!(
                    p.module,
                    ModuleId::DynamicEq
                        | ModuleId::Multiband
                        | ModuleId::Imager
                        | ModuleId::Exciter
                )
        };
        for p in ALL_PARAMS {
            let new = matches!(p.module, ModuleId::Compressor | ModuleId::Limiter) && p.since != 6;
            assert_eq!(p.since == 3, new, "{}", p.key);
            assert_eq!(p.since == 4, v4(p), "{}", p.key);
            assert_eq!(p.since == 5, p.key == "global.bypass_match", "{}", p.key);
            let v6 = p.key.starts_with("trim.")
                || ["output.dither", "comp.adaptive_release", "comp.auto_gain"].contains(&p.key);
            assert_eq!(p.since == 6, v6, "{}", p.key);
            assert!((1..=PARAM_SCHEMA_VERSION).contains(&p.since), "{}", p.key);
        }
        // Only the chain slots are not automatable.
        for p in ALL_PARAMS {
            assert_eq!(p.automatable, !slot(p), "{}", p.key);
        }
    }

    #[test]
    fn enum_names_match_variants() {
        assert_eq!(crate::ChainOrder::NAMES.len(), crate::ChainOrder::ALL.len());
        assert_eq!(
            crate::ChainModule::NAMES.len(),
            crate::ChainModule::ALL.len()
        );
        for (i, v) in crate::ChainModule::ALL.iter().enumerate() {
            assert_eq!(*v as usize, i);
        }
        assert_eq!(Detection::NAMES.len(), Detection::ALL.len());
        assert_eq!(TpOversampling::NAMES.len(), TpOversampling::ALL.len());
        for (i, v) in crate::ChainOrder::ALL.iter().enumerate() {
            assert_eq!(*v as usize, i);
        }
        for (i, v) in Detection::ALL.iter().enumerate() {
            assert_eq!(*v as usize, i);
        }
        for (i, v) in TpOversampling::ALL.iter().enumerate() {
            assert_eq!(*v as usize, i);
            assert_eq!(TpOversampling::NAMES[i], format!("{}x", v.factor()));
        }
        assert_eq!(Detection::from_plain(f64::NAN), Detection::Peak);
        assert_eq!(TpOversampling::from_plain(9.0), TpOversampling::X8);
    }

    #[test]
    fn settings_convert_percent_to_fraction() {
        let mut s = EngineState::default();
        s.set(ParamId::comp(CompField::StereoLink), 25.0);
        s.set(ParamId::comp(CompField::Mix), 40.0);
        s.set(ParamId::comp(CompField::Detection), 0.0);
        s.set(ParamId::limiter(LimiterField::TpOversampling), 1.0);
        let c = CompressorSettings::from_state(&s);
        assert!((c.stereo_link - 0.25).abs() < 1e-15);
        assert!((c.mix - 0.4).abs() < 1e-15);
        assert_eq!(c.detection, Detection::Peak);
        let l = LimiterSettings::from_state(&s);
        assert_eq!(l.tp_oversampling, TpOversampling::X8);
        assert!((l.ceiling_db + 1.0).abs() < 1e-15);
    }
}
