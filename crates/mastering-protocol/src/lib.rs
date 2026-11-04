//! Parameter and protocol definitions shared by every component.
//!
//! This crate has no dependency on any plugin framework, GUI toolkit
//! or audio code. The plugin adapter, the offline renderer, the UI and
//! the MCP agent all read parameter metadata from here; adapter tests
//! check that the framework-side declarations match these specs.
//!
//! Design: `docs/decisions/0002-phase1-decoupage-et-interfaces.md`, §3.1,
//! and `docs/decisions/0004-phase2-decoupage-et-interfaces.md`, §3.1.

pub mod api;
#[cfg(feature = "serde")]
pub mod bridge;
pub mod chain;
pub mod dynamics;
pub mod dyneq;
pub mod eq;
pub mod exciter;
pub mod imager;
pub mod monitor;
pub mod multiband;
pub mod snapshots;
pub mod state;

pub use api::{
    AppliedChange, Catalog, ChangeError, ParamChange, ParamValue, apply_changes, catalog, diff,
    host_value,
};
pub use chain::{
    CHAIN_SLOTS, ChainModule, ChainOrder, LEGACY_CHAIN_ORDER, chain_order, set_chain_order,
    slots_are_unique,
};
pub use dynamics::{
    COMP_PARAMS, CompField, CompressorSettings, Detection, LIMITER_PARAMS, LimiterField,
    LimiterSettings, TpOversampling,
};
pub use dyneq::{
    DYN_EQ_BAND_COUNT, DYN_EQ_BAND_PARAMS, DYN_EQ_BYPASS, DynEqBand, DynEqField, DynEqMode,
    DynEqType,
};
pub use eq::{EQ_BAND_COUNT, EQ_BAND_PARAMS, EqBand, EqChannel, EqField, FilterType, Slope};
pub use exciter::{
    EXCITER_PARAMS, EXCITER_TONE_MAX_HZ, EXCITER_TONE_MIN_HZ, ExciterCharacter, ExciterField,
    ExciterOversampling, ExciterSettings,
};
pub use imager::{
    IMAGER_BANDS, IMAGER_MONO_MAX_HZ, IMAGER_MONO_MIN_HZ, IMAGER_PARAMS, ImagerField,
    ImagerSettings,
};
pub use monitor::{Listen, ListenTap, Monitor, MonitorMode};
pub use multiband::{
    MB_BAND_PARAMS, MB_BANDS, MB_CROSSOVERS, MB_HEADER_PARAMS, MbBand, MbBandCount, MbBandField,
    MbField, MultibandSettings,
};
pub use snapshots::{SNAPSHOT_NAMES, SNAPSHOT_SLOTS, SnapshotBank};
pub use state::EngineState;
#[cfg(feature = "serde")]
pub use state::{LoadedPreset, LoadedState, Preset, StateError};

/// Version of the parameter set. Bump on any change to ids, ranges or
/// semantics, and add a migration step in [`state`].
///
/// - 1: phase 0 (output gain, global bypass).
/// - 2: phase 1 (EQ bypass, 8 EQ bands).
/// - 3: phase 2 (chain order, compressor, limiter).
/// - 4: phase 4 (chain slots replace `chain.order`; EQ band channel;
///   advanced modules).
/// - 5: global bypass level match (`global.bypass_match`).
pub const PARAM_SCHEMA_VERSION: u32 = 7;

/// Unit of a parameter's plain value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Decibels,
    Hertz,
    Milliseconds,
    Ratio,
    Percent,
    None,
}

/// Mapping between plain value and the host's normalized `0..=1` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taper {
    Linear,
    /// Logarithmic: equal ratios take equal knob travel. Needs `min > 0`.
    Log,
}

/// Value kind and range of a parameter, in plain units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamKind {
    /// Continuous value between `min` and `max`.
    Float {
        min: f64,
        max: f64,
        default: f64,
        taper: Taper,
    },
    /// Two-state switch. Plain value 0 or 1.
    Bool { default: bool },
    /// Choice among named variants. Plain value is the variant index;
    /// variant order is part of the stable format.
    Enum {
        variants: &'static [&'static str],
        default: u32,
    },
}

impl ParamKind {
    #[must_use]
    pub const fn default_plain(&self) -> f64 {
        match *self {
            Self::Float { default, .. } => default,
            Self::Bool { default } => {
                if default {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Enum { default, .. } => default as f64,
        }
    }

    #[must_use]
    pub const fn bounds(&self) -> (f64, f64) {
        match *self {
            Self::Float { min, max, .. } => (min, max),
            Self::Bool { .. } => (0.0, 1.0),
            Self::Enum { variants, .. } => (0.0, (variants.len() - 1) as f64),
        }
    }

    /// Clamp a plain value into range and snap discrete kinds to a
    /// valid step. Non-finite input yields the default.
    #[must_use]
    pub fn sanitize(&self, value: f64) -> f64 {
        if !value.is_finite() {
            return self.default_plain();
        }
        let (min, max) = self.bounds();
        match self {
            Self::Float { .. } => value.clamp(min, max),
            Self::Bool { .. } => {
                if value >= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Enum { .. } => value.round().clamp(min, max),
        }
    }

    /// Plain value to normalized `0..=1`. Matches truce's `linear`,
    /// `log` and enum ranges, so the UI and the host agree.
    #[must_use]
    pub fn normalize(&self, plain: f64) -> f64 {
        let v = self.sanitize(plain);
        let (min, max) = self.bounds();
        if max <= min {
            return 0.0;
        }
        match self {
            Self::Float {
                taper: Taper::Log, ..
            } => ((v.ln() - min.ln()) / (max.ln() - min.ln())).clamp(0.0, 1.0),
            _ => ((v - min) / (max - min)).clamp(0.0, 1.0),
        }
    }

    /// Normalized `0..=1` to plain value, sanitized.
    #[must_use]
    pub fn denormalize(&self, normalized: f64) -> f64 {
        if !normalized.is_finite() {
            return self.default_plain();
        }
        let n = normalized.clamp(0.0, 1.0);
        let (min, max) = self.bounds();
        let v = match self {
            Self::Float {
                taper: Taper::Log, ..
            } => (min.ln() + n * (max.ln() - min.ln())).exp(),
            _ => min + n * (max - min),
        };
        self.sanitize(v)
    }
}

/// Module that owns a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleId {
    Global,
    Eq,
    Output,
    Compressor,
    Limiter,
    DynamicEq,
    Multiband,
    Imager,
    Exciter,
}

/// Complete description of one automatable parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamSpec {
    /// Stable textual id, used by presets, snapshots and the agent.
    /// Never reuse or rename once shipped.
    pub key: &'static str,
    /// Stable numeric id exposed to the host (AU parameter id, VST3
    /// ParamID, CLAP id). Never reuse or renumber once shipped.
    pub host_id: u32,
    pub name: &'static str,
    pub module: ModuleId,
    pub unit: Unit,
    pub kind: ParamKind,
    /// Smoothing (or crossfade) time applied by the DSP when the value
    /// changes.
    pub smoothing_ms: f64,
    /// Whether the host may automate it. Off for edit-time choices
    /// (chain order).
    pub automatable: bool,
    /// Schema version that introduced the parameter. A state written by
    /// an older version does not carry it: loading such a state resets it
    /// to its default (ADR 0004 §3.1).
    pub since: u32,
    pub description: &'static str,
}

pub mod ids {
    //! Host ids. Kept in one place so collisions are visible in review.
    //!
    //! Numbering (ADR 0002 §3.1), permanent once shipped:
    //! 1–99 global and output, 100–199 EQ header, EQ band `n` (0-based)
    //! at `1000 + 16·n + field`, later modules in blocks of 1000
    //! (compressor 2000…, limiter 3000…, ADR 0004 §3.1; dynamic EQ
    //! 4000…, multiband 5000…, ADR 0006 §3.1).

    pub const OUTPUT_GAIN: u32 = 1;
    pub const GLOBAL_BYPASS: u32 = 2;
    /// Schema 3 `chain.order`, retired (never reuse).
    pub const CHAIN_ORDER: u32 = 3;
    /// `chain.slot1`..`chain.slot6`: 4 to 9 (ADR 0006 §3.1).
    pub const CHAIN_SLOT_BASE: u32 = 4;
    /// `global.bypass_match` (schema 5).
    pub const GLOBAL_BYPASS_MATCH: u32 = 10;
    /// `trim.<module>_db` (schema 6): 11 to 16, in [`crate::ChainModule`]
    /// order.
    pub const TRIM_BASE: u32 = 11;
    /// `output.dither` (schema 6).
    pub const DITHER: u32 = 17;
    /// Compressor adaptive release and auto gain (schema 6).
    pub const COMP_ADAPTIVE_RELEASE: u32 = 18;
    pub const COMP_AUTO_GAIN: u32 = 19;
    /// Whether each section module is in the chain (schema 7), 20 to 25
    /// in `ChainModule` order.
    pub const IN_CHAIN_BASE: u32 = 20;
    pub const COMP_BASE: u32 = 2000;
    pub const LIMITER_BASE: u32 = 3000;
    pub const EQ_BYPASS: u32 = 100;
    pub const EQ_BAND_BASE: u32 = 1000;
    pub const EQ_BAND_STRIDE: u32 = 16;
    /// Dynamic EQ band `n` (0-based) at `4000 + 16·n + field`; the
    /// header after the bands (ADR 0006 §3.1).
    pub const DYN_EQ_BAND_BASE: u32 = 4000;
    pub const DYN_EQ_BYPASS: u32 = 4900;
    /// Multiband header at `5000 + field`, band `n` (0-based) at
    /// `5100 + 16·n + field` (ADR 0006 §3.1).
    pub const MB_BASE: u32 = 5000;
    pub const MB_BAND_BASE: u32 = 5100;
    /// Imager at `6000 + field` (ADR 0006 §3.1).
    pub const IMAGER_BASE: u32 = 6000;
    /// Exciter at `7000 + field` (ADR 0006 §3.1).
    pub const EXCITER_BASE: u32 = 7000;

    /// Host id of `field` (see [`crate::EqField`]) in 0-based EQ band `band`.
    #[must_use]
    pub const fn eq_band(band: u32, field: u32) -> u32 {
        EQ_BAND_BASE + EQ_BAND_STRIDE * band + field
    }

    /// Host id of `field` (see [`crate::DynEqField`]) in 0-based dynamic
    /// EQ band `band`.
    #[must_use]
    pub const fn dyn_eq_band(band: u32, field: u32) -> u32 {
        DYN_EQ_BAND_BASE + EQ_BAND_STRIDE * band + field
    }

    /// Host id of `field` (see [`crate::MbBandField`]) in 0-based
    /// multiband band `band`.
    #[must_use]
    pub const fn mb_band(band: u32, field: u32) -> u32 {
        MB_BAND_BASE + EQ_BAND_STRIDE * band + field
    }
}

pub const OUTPUT_GAIN: ParamSpec = ParamSpec {
    key: "output.gain_db",
    host_id: ids::OUTPUT_GAIN,
    name: "Output Gain",
    module: ModuleId::Output,
    unit: Unit::Decibels,
    kind: ParamKind::Float {
        min: -24.0,
        max: 24.0,
        default: 0.0,
        taper: Taper::Linear,
    },
    smoothing_ms: 20.0,
    automatable: true,
    since: 1,
    description: "Broadband gain at the very end of the chain, after the limiter, in dB. Capped at 0 dB while the limiter is on, so the ceiling holds.",
};

pub const GLOBAL_BYPASS: ParamSpec = ParamSpec {
    key: "global.bypass",
    host_id: ids::GLOBAL_BYPASS,
    name: "Bypass",
    module: ModuleId::Global,
    unit: Unit::None,
    kind: ParamKind::Bool { default: false },
    smoothing_ms: 10.0,
    automatable: true,
    since: 1,
    description: "Bypass the whole chain with a click-free crossfade. Latency is kept constant.",
};

pub const GLOBAL_BYPASS_MATCH: ParamSpec = ParamSpec {
    key: "global.bypass_match",
    host_id: ids::GLOBAL_BYPASS_MATCH,
    name: "Bypass Level Match",
    module: ModuleId::Global,
    unit: Unit::None,
    kind: ParamKind::Bool { default: false },
    smoothing_ms: 50.0,
    automatable: true,
    since: 5,
    description: "Level match: the chain output is brought down to the loudness of the input (K-weighted, about 3 s average, at most 24 dB, never raised), so switching the global bypass compares the processing, not the level. The bypass itself plays the input as it is. Off (default): the chain at its own level.",
};

/// Range of a module's output trim, dB either way.
pub const TRIM_MAX_DB: f64 = 12.0;

const fn trim(key: &'static str, n: u32, name: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        host_id: ids::TRIM_BASE + n,
        name,
        module: ModuleId::Global,
        unit: Unit::Decibels,
        kind: ParamKind::Float {
            min: -TRIM_MAX_DB,
            max: TRIM_MAX_DB,
            default: 0.0,
            taper: Taper::Linear,
        },
        smoothing_ms: 20.0,
        automatable: true,
        since: 6,
        description: "Output trim of the module, in dB, applied after it (also when it is bypassed), for gain staging along the chain. Its Delta and solo include it.",
    }
}

/// Output trims of the section's modules, in [`ChainModule`] order.
pub const TRIMS: [ParamSpec; CHAIN_SLOTS] = [
    trim("trim.eq_db", 0, "EQ Trim"),
    trim("trim.dyn_eq_db", 1, "Dynamic EQ Trim"),
    trim("trim.comp_db", 2, "Compressor Trim"),
    trim("trim.mb_db", 3, "Multiband Trim"),
    trim("trim.imager_db", 4, "Imager Trim"),
    trim("trim.exciter_db", 5, "Exciter Trim"),
];

const fn in_chain(key: &'static str, n: u32, name: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        host_id: ids::IN_CHAIN_BASE + n,
        name,
        module: ModuleId::Global,
        unit: Unit::None,
        kind: ParamKind::Bool { default: true },
        smoothing_ms: 0.0,
        automatable: true,
        since: 7,
        description: "Whether the module is in the chain (+ Add / Remove). Removed, it is hidden and processed as bypassed: latency and settings are kept. On by default.",
    }
}

/// Chain membership of the section's modules, in [`ChainModule`] order.
/// The limiter is always in the chain, always last.
pub const IN_CHAIN: [ParamSpec; CHAIN_SLOTS] = [
    in_chain("eq.in_chain", 0, "EQ In Chain"),
    in_chain("dyneq.in_chain", 1, "Dynamic EQ In Chain"),
    in_chain("comp.in_chain", 2, "Compressor In Chain"),
    in_chain("mb.in_chain", 3, "Multiband In Chain"),
    in_chain("imager.in_chain", 4, "Imager In Chain"),
    in_chain("exciter.in_chain", 5, "Exciter In Chain"),
];

/// Bit depth of the plugin's dither. Stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DitherDepth {
    Off,
    Bits16,
    Bits24,
}

impl DitherDepth {
    pub const ALL: [Self; 3] = [Self::Off, Self::Bits16, Self::Bits24];
    pub const NAMES: &'static [&'static str] = &["Off", "16 bits", "24 bits"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        if plain >= 1.5 {
            Self::Bits24
        } else if plain >= 0.5 {
            Self::Bits16
        } else {
            Self::Off
        }
    }

    /// Bits, or `None` when off.
    #[must_use]
    pub const fn bits(self) -> Option<u32> {
        match self {
            Self::Off => None,
            Self::Bits16 => Some(16),
            Self::Bits24 => Some(24),
        }
    }
}

pub const DITHER: ParamSpec = ParamSpec {
    key: "output.dither",
    host_id: ids::DITHER,
    name: "Dither",
    module: ModuleId::Output,
    unit: Unit::None,
    kind: ParamKind::Enum {
        variants: DitherDepth::NAMES,
        default: 0,
    },
    smoothing_ms: 0.0,
    automatable: true,
    since: 6,
    description: "TPDF dither (fixed seed, white) and quantization to 16 or 24 bits, the very last stage after the limiter and the output gain, for when Sonder is last before a fixed-point bounce. Off by default; not applied while the global bypass is on. An offline integer export dithers once, itself, whatever this setting.",
};

pub const COMP_ADAPTIVE_RELEASE: ParamSpec = ParamSpec {
    key: "comp.adaptive_release",
    host_id: ids::COMP_ADAPTIVE_RELEASE,
    name: "Comp Adaptive Release",
    module: ModuleId::Compressor,
    unit: Unit::None,
    kind: ParamKind::Bool { default: false },
    smoothing_ms: 0.0,
    automatable: true,
    since: 6,
    description: "Program-dependent release: short peaks recover at the release time, sustained gain reduction recovers up to 4 times slower, which avoids pumping. Off by default.",
};

pub const COMP_AUTO_GAIN: ParamSpec = ParamSpec {
    key: "comp.auto_gain",
    host_id: ids::COMP_AUTO_GAIN,
    name: "Comp Auto Gain",
    module: ModuleId::Compressor,
    unit: Unit::None,
    kind: ParamKind::Bool { default: false },
    smoothing_ms: 0.0,
    automatable: true,
    since: 6,
    description: "Automatic makeup added to the makeup gain: half the static gain reduction at 0 dBFS, from threshold, ratio and knee only (never from the signal), so the level does not move by itself. Off by default.",
};

pub const EQ_BYPASS: ParamSpec = ParamSpec {
    key: "eq.bypass",
    host_id: ids::EQ_BYPASS,
    name: "EQ Bypass",
    module: ModuleId::Eq,
    unit: Unit::None,
    kind: ParamKind::Bool { default: false },
    smoothing_ms: 10.0,
    automatable: true,
    since: 2,
    description: "Bypass the equalizer with a click-free crossfade. Latency is kept constant.",
};

/// Parameters before the EQ bands, in host order.
const HEADER: [ParamSpec; 3] = [OUTPUT_GAIN, GLOBAL_BYPASS, EQ_BYPASS];
const EQ_FIRST: usize = HEADER.len();
/// Later parameters follow the EQ bands, so phase 1 dense indices do
/// not move (they are internal, but tests and tools read them).
const COMP_FIRST: usize = EQ_FIRST + EQ_BAND_COUNT * EQ_BAND_PARAMS;
const LIMITER_FIRST: usize = COMP_FIRST + COMP_PARAMS;
const CHAIN_SLOT_FIRST: usize = LIMITER_FIRST + LIMITER_PARAMS;

const DYN_EQ_FIRST: usize = CHAIN_SLOT_FIRST + CHAIN_SLOTS;
const DYN_EQ_BANDS_FIRST: usize = DYN_EQ_FIRST + 1;

const MB_FIRST: usize = DYN_EQ_BANDS_FIRST + DYN_EQ_BAND_COUNT * DYN_EQ_BAND_PARAMS;
const MB_BANDS_FIRST: usize = MB_FIRST + MB_HEADER_PARAMS;

/// Number of parameters.
const IMAGER_FIRST: usize = MB_BANDS_FIRST + MB_BANDS * MB_BAND_PARAMS;
const EXCITER_FIRST: usize = IMAGER_FIRST + IMAGER_PARAMS;
/// Parameters added after schema 4 follow, so earlier dense indices
/// do not move.
const BYPASS_MATCH_INDEX: usize = EXCITER_FIRST + EXCITER_PARAMS;
/// Schema 6: module trims, then the dither.
const TRIM_FIRST: usize = BYPASS_MATCH_INDEX + 1;
const DITHER_INDEX: usize = TRIM_FIRST + CHAIN_SLOTS;
const COMP_ADAPTIVE_INDEX: usize = DITHER_INDEX + 1;
const COMP_AUTO_GAIN_INDEX: usize = COMP_ADAPTIVE_INDEX + 1;
const IN_CHAIN_FIRST: usize = COMP_AUTO_GAIN_INDEX + 1;
pub const PARAM_COUNT: usize = IN_CHAIN_FIRST + CHAIN_SLOTS;

const fn build_all() -> [ParamSpec; PARAM_COUNT] {
    let mut out = [OUTPUT_GAIN; PARAM_COUNT];
    let mut i = 0;
    while i < HEADER.len() {
        out[i] = HEADER[i];
        i += 1;
    }
    let mut b = 0;
    while b < EQ_BAND_COUNT {
        let mut f = 0;
        while f < EQ_BAND_PARAMS {
            out[EQ_FIRST + b * EQ_BAND_PARAMS + f] = eq::BANDS[b][f];
            f += 1;
        }
        b += 1;
    }
    let mut f = 0;
    while f < COMP_PARAMS {
        out[COMP_FIRST + f] = dynamics::COMP[f];
        f += 1;
    }
    let mut f = 0;
    while f < LIMITER_PARAMS {
        out[LIMITER_FIRST + f] = dynamics::LIMITER[f];
        f += 1;
    }
    let mut n = 0;
    while n < CHAIN_SLOTS {
        out[CHAIN_SLOT_FIRST + n] = chain::SLOTS[n];
        n += 1;
    }
    out[DYN_EQ_FIRST] = DYN_EQ_BYPASS;
    let mut b = 0;
    while b < DYN_EQ_BAND_COUNT {
        let mut f = 0;
        while f < DYN_EQ_BAND_PARAMS {
            out[DYN_EQ_BANDS_FIRST + b * DYN_EQ_BAND_PARAMS + f] = dyneq::BANDS[b][f];
            f += 1;
        }
        b += 1;
    }
    let mut f = 0;
    while f < MB_HEADER_PARAMS {
        out[MB_FIRST + f] = multiband::HEADER[f];
        f += 1;
    }
    let mut b = 0;
    while b < MB_BANDS {
        let mut f = 0;
        while f < MB_BAND_PARAMS {
            out[MB_BANDS_FIRST + b * MB_BAND_PARAMS + f] = multiband::BANDS[b][f];
            f += 1;
        }
        b += 1;
    }
    let mut f = 0;
    while f < IMAGER_PARAMS {
        out[IMAGER_FIRST + f] = imager::PARAMS[f];
        f += 1;
    }
    let mut f = 0;
    while f < EXCITER_PARAMS {
        out[EXCITER_FIRST + f] = exciter::PARAMS[f];
        f += 1;
    }
    out[BYPASS_MATCH_INDEX] = GLOBAL_BYPASS_MATCH;
    let mut n = 0;
    while n < CHAIN_SLOTS {
        out[TRIM_FIRST + n] = TRIMS[n];
        n += 1;
    }
    out[DITHER_INDEX] = DITHER;
    out[COMP_ADAPTIVE_INDEX] = COMP_ADAPTIVE_RELEASE;
    out[COMP_AUTO_GAIN_INDEX] = COMP_AUTO_GAIN;
    let mut n = 0;
    while n < CHAIN_SLOTS {
        out[IN_CHAIN_FIRST + n] = IN_CHAIN[n];
        n += 1;
    }
    out
}

/// Every parameter, in host order. `ALL_PARAMS[id.index()]` is the spec
/// of `id`.
pub const ALL_PARAMS: &[ParamSpec; PARAM_COUNT] = &build_all();

/// Dense index of a parameter in [`ALL_PARAMS`]. Internal to a build:
/// persist `key`, expose `host_id` to hosts, never this index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ParamId(u16);

impl ParamId {
    pub const OUTPUT_GAIN: Self = Self(0);
    pub const GLOBAL_BYPASS: Self = Self(1);
    pub const EQ_BYPASS: Self = Self(2);
    #[allow(clippy::cast_possible_truncation)]
    pub const GLOBAL_BYPASS_MATCH: Self = Self(BYPASS_MATCH_INDEX as u16);
    pub const DITHER: Self = Self(DITHER_INDEX as u16);
    pub const COMP_ADAPTIVE_RELEASE: Self = Self(COMP_ADAPTIVE_INDEX as u16);
    pub const COMP_AUTO_GAIN: Self = Self(COMP_AUTO_GAIN_INDEX as u16);

    /// Output trim of section module `m` (schema 6).
    #[must_use]
    pub const fn trim(m: ChainModule) -> Self {
        Self((TRIM_FIRST + m as usize) as u16)
    }

    /// Whether section module `m` is in the chain (schema 7).
    #[must_use]
    pub const fn in_chain(m: ChainModule) -> Self {
        Self((IN_CHAIN_FIRST + m as usize) as u16)
    }

    /// The section module whose chain membership this is.
    #[must_use]
    pub fn in_chain_module(self) -> Option<ChainModule> {
        let i = self.index();
        (IN_CHAIN_FIRST..IN_CHAIN_FIRST + CHAIN_SLOTS)
            .contains(&i)
            .then(|| ChainModule::ALL[i - IN_CHAIN_FIRST])
    }

    /// The section module whose trim this is.
    #[must_use]
    pub fn trim_module(self) -> Option<ChainModule> {
        let i = self.index();
        (TRIM_FIRST..TRIM_FIRST + CHAIN_SLOTS)
            .contains(&i)
            .then(|| ChainModule::ALL[i - TRIM_FIRST])
    }

    /// Parameter `field` of 0-based EQ band `band`.
    ///
    /// # Panics
    /// If `band >= EQ_BAND_COUNT` (at compile time in const contexts).
    #[must_use]
    pub const fn eq(band: usize, field: EqField) -> Self {
        assert!(band < EQ_BAND_COUNT, "EQ band out of range");
        #[allow(clippy::cast_possible_truncation)]
        Self((EQ_FIRST + band * EQ_BAND_PARAMS + field as usize) as u16)
    }

    /// Compressor parameter `field`.
    #[must_use]
    pub const fn comp(field: CompField) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self((COMP_FIRST + field as usize) as u16)
    }

    /// Chain slot `slot` (0-based).
    ///
    /// # Panics
    /// If `slot >= CHAIN_SLOTS` (at compile time in const contexts).
    #[must_use]
    pub const fn chain_slot(slot: usize) -> Self {
        assert!(slot < CHAIN_SLOTS, "chain slot out of range");
        #[allow(clippy::cast_possible_truncation)]
        Self((CHAIN_SLOT_FIRST + slot) as u16)
    }

    /// Dynamic EQ bypass.
    #[allow(clippy::cast_possible_truncation)]
    pub const DYN_EQ_BYPASS: Self = Self(DYN_EQ_FIRST as u16);

    /// Parameter `field` of 0-based dynamic EQ band `band`.
    ///
    /// # Panics
    /// If `band >= DYN_EQ_BAND_COUNT` (at compile time in const contexts).
    #[must_use]
    pub const fn dyn_eq(band: usize, field: DynEqField) -> Self {
        assert!(band < DYN_EQ_BAND_COUNT, "dynamic EQ band out of range");
        #[allow(clippy::cast_possible_truncation)]
        Self((DYN_EQ_BANDS_FIRST + band * DYN_EQ_BAND_PARAMS + field as usize) as u16)
    }

    /// Multiband header parameter `field`.
    #[must_use]
    pub const fn mb(field: MbField) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self((MB_FIRST + field as usize) as u16)
    }

    /// Parameter `field` of 0-based multiband band `band`.
    ///
    /// # Panics
    /// If `band >= MB_BANDS` (at compile time in const contexts).
    #[must_use]
    pub const fn mb_band(band: usize, field: MbBandField) -> Self {
        assert!(band < MB_BANDS, "multiband band out of range");
        #[allow(clippy::cast_possible_truncation)]
        Self((MB_BANDS_FIRST + band * MB_BAND_PARAMS + field as usize) as u16)
    }

    /// Imager parameter `field`.
    #[must_use]
    pub const fn imager(field: ImagerField) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self((IMAGER_FIRST + field as usize) as u16)
    }

    /// Exciter parameter `field`.
    #[must_use]
    pub const fn exciter(field: ExciterField) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self((EXCITER_FIRST + field as usize) as u16)
    }

    /// Limiter parameter `field`.
    #[must_use]
    pub const fn limiter(field: LimiterField) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self((LIMITER_FIRST + field as usize) as u16)
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < PARAM_COUNT {
            #[allow(clippy::cast_possible_truncation)]
            Some(Self(index as u16))
        } else {
            None
        }
    }

    #[must_use]
    pub const fn spec(self) -> &'static ParamSpec {
        &ALL_PARAMS[self.0 as usize]
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        ALL_PARAMS
            .iter()
            .position(|p| p.key == key)
            .and_then(Self::from_index)
    }

    #[must_use]
    pub fn from_host_id(host_id: u32) -> Option<Self> {
        ALL_PARAMS
            .iter()
            .position(|p| p.host_id == host_id)
            .and_then(Self::from_index)
    }

    /// All parameters in host order.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..PARAM_COUNT).filter_map(Self::from_index)
    }

    /// Parameters a state written at schema `version` does not carry
    /// (introduced later). Loading such a state resets them to their
    /// defaults (ADR 0004 §3.1).
    pub fn added_after(version: u32) -> impl Iterator<Item = Self> {
        Self::all().filter(move |id| id.spec().since > version)
    }
}

#[must_use]
pub fn find_by_key(key: &str) -> Option<&'static ParamSpec> {
    ParamId::from_key(key).map(ParamId::spec)
}

#[must_use]
pub fn find_by_host_id(id: u32) -> Option<&'static ParamSpec> {
    ParamId::from_host_id(id).map(ParamId::spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_host_ids_are_unique() {
        for (i, a) in ALL_PARAMS.iter().enumerate() {
            for b in &ALL_PARAMS[i + 1..] {
                assert_ne!(a.key, b.key);
                assert_ne!(a.host_id, b.host_id);
                assert_ne!(a.name, b.name);
            }
        }
    }

    #[test]
    fn host_ids_fit_below_truce_meter_range() {
        // truce reserves ids from 1 << 24 for meters.
        assert!(
            ALL_PARAMS
                .iter()
                .all(|p| p.host_id > 0 && p.host_id < 1 << 24)
        );
    }

    #[test]
    fn phase0_host_ids_and_keys_are_unchanged() {
        // Logic projects saved in phase 0 depend on these.
        assert_eq!(find_by_host_id(1).unwrap().key, "output.gain_db");
        assert_eq!(find_by_host_id(2).unwrap().key, "global.bypass");
    }

    #[test]
    fn defaults_are_in_range() {
        for p in ALL_PARAMS {
            let (min, max) = p.kind.bounds();
            let d = p.kind.default_plain();
            assert!(min < max, "{}", p.key);
            assert!((min..=max).contains(&d), "{}", p.key);
            assert_eq!(p.kind.sanitize(d), d, "{}", p.key);
            assert!(p.smoothing_ms >= 0.0);
            if let ParamKind::Float {
                taper: Taper::Log, ..
            } = p.kind
            {
                assert!(min > 0.0, "{}: log range needs min > 0", p.key);
            }
        }
    }

    #[test]
    fn sanitize_rejects_non_finite_clamps_and_snaps() {
        let k = OUTPUT_GAIN.kind;
        assert_eq!(k.sanitize(f64::NAN), 0.0);
        assert_eq!(k.sanitize(f64::INFINITY), 0.0);
        assert_eq!(k.sanitize(100.0), 24.0);
        assert_eq!(k.sanitize(-100.0), -24.0);
        assert_eq!(GLOBAL_BYPASS.kind.sanitize(0.7), 1.0);
        let e = ParamId::eq(0, EqField::Slope).spec().kind;
        assert_eq!(e.sanitize(2.4), 2.0);
        assert_eq!(e.sanitize(99.0), 5.0);
        assert_eq!(e.sanitize(-3.0), 0.0);
        assert_eq!(e.sanitize(f64::NAN), e.default_plain());
    }

    #[test]
    fn normalize_round_trips_and_follows_taper() {
        for p in ALL_PARAMS {
            let (min, max) = p.kind.bounds();
            for i in 0..=20 {
                let n = f64::from(i) / 20.0;
                let plain = p.kind.denormalize(n);
                assert!((min..=max).contains(&plain), "{}", p.key);
                let back = p.kind.denormalize(p.kind.normalize(plain));
                assert!(
                    (back - plain).abs() <= 1e-9 * plain.abs().max(1.0),
                    "{}: {plain} -> {back}",
                    p.key
                );
            }
            assert_eq!(
                p.kind.normalize(f64::NAN),
                p.kind.normalize(p.kind.default_plain())
            );
        }
        // Log taper: the geometric mean sits at mid travel.
        let f = ParamId::eq(0, EqField::Freq).spec().kind;
        assert!((f.normalize((20.0f64 * 20_000.0).sqrt()) - 0.5).abs() < 1e-12);
        assert!((f.denormalize(0.5) - (20.0f64 * 20_000.0).sqrt()).abs() < 1e-9);
        // Enum: index / (count - 1).
        let s = ParamId::eq(0, EqField::Slope).spec().kind;
        assert_eq!(s.normalize(5.0), 1.0);
        assert!((s.normalize(1.0) - 0.2).abs() < 1e-12);
    }

    #[test]
    fn param_ids_index_all_params() {
        assert_eq!(ParamId::all().count(), PARAM_COUNT);
        for id in ParamId::all() {
            assert_eq!(ParamId::from_key(id.spec().key), Some(id));
            assert_eq!(ParamId::from_host_id(id.spec().host_id), Some(id));
        }
        assert_eq!(ParamId::OUTPUT_GAIN.spec(), &OUTPUT_GAIN);
        assert_eq!(ParamId::GLOBAL_BYPASS.spec(), &GLOBAL_BYPASS);
        assert_eq!(ParamId::EQ_BYPASS.spec(), &EQ_BYPASS);
        assert!(ParamId::from_index(PARAM_COUNT).is_none());
    }

    #[test]
    fn lookup() {
        assert_eq!(find_by_key("output.gain_db"), Some(&OUTPUT_GAIN));
        assert_eq!(find_by_host_id(2), Some(&GLOBAL_BYPASS));
        assert_eq!(
            find_by_key("eq.band3.freq_hz").map(|p| p.host_id),
            Some(1000 + 16 * 2 + 2)
        );
        assert!(find_by_key("nope").is_none());
        assert!(find_by_host_id(9999).is_none());
    }
}
