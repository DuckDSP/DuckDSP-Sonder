//! Host parameters, mirroring `mastering-protocol` (ADR 0002 §3.5).
//!
//! Ids are literals here because the derive needs them; const asserts
//! below fail the build if they ever drift from the protocol.
//!
//! Smoothing stays in the DSP (`smooth = "none"`), so the plugin and the
//! offline renderer produce the same numbers.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use mastering_analysis::AnalysisShared;
use mastering_protocol::{
    CHAIN_SLOTS, ChainOrder, CompField, DynEqField, EngineState, EqField, ExciterField,
    ImagerField, LimiterField, MbBandField, MbField, PARAM_SCHEMA_VERSION, ParamId, ids,
};
use truce::core::custom_state::{PersistField, StateCursor, StateField};
use truce::params::FloatParamReadF64;
use truce::prelude::*;

/// Protocol version of the parameter values the instance holds, saved
/// with the host state (persist key `schema_version`, a `u32` as in
/// phase 1).
///
/// A new instance holds the current version. Loading an older project
/// overwrites it with the version that wrote it; the audio thread then
/// resets the parameters that version did not have and marks the
/// instance current ([`SonderParams::migrate_loaded_state`], ADR 0004
/// §3.1). An atomic rather than a lock, so the audio thread can check it
/// every block without blocking.
///
/// The same entry carries the editor zoom (É10), as an `f32` after the
/// version: one entry, read whole on every load, so a state written
/// before É10 (version only) puts the zoom back to 100 % instead of
/// keeping the instance's, and readers of the version alone still find
/// it first. Not a parameter: no automation, no undo.
#[derive(Debug)]
pub struct SchemaVersionCell(AtomicU32, AtomicU32);

impl Default for SchemaVersionCell {
    fn default() -> Self {
        Self(
            AtomicU32::new(PARAM_SCHEMA_VERSION),
            AtomicU32::new(1.0f32.to_bits()),
        )
    }
}

impl SchemaVersionCell {
    #[must_use]
    pub fn get(&self) -> u32 {
        self.0.load(Ordering::Acquire)
    }

    pub fn set(&self, version: u32) {
        self.0.store(version, Ordering::Release);
    }

    /// Editor zoom saved with the state: finite and positive, 1.0
    /// otherwise (the editor clamps it to its zoom range).
    #[must_use]
    pub fn ui_scale(&self) -> f32 {
        let s = f32::from_bits(self.1.load(Ordering::Relaxed));
        if s.is_finite() && s > 0.0 { s } else { 1.0 }
    }

    pub fn set_ui_scale(&self, scale: f32) {
        self.1.store(scale.to_bits(), Ordering::Relaxed);
    }

    /// Mark the instance current if it still holds `loaded`. `false` if
    /// another load changed the version in between.
    fn claim(&self, loaded: u32) -> bool {
        self.0
            .compare_exchange(
                loaded,
                PARAM_SCHEMA_VERSION,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }
}

impl PersistField for SchemaVersionCell {
    fn persist_write(&self, buf: &mut Vec<u8>) {
        self.get().write_field(buf);
        self.ui_scale().write_field(buf);
    }
    fn persist_read(&self, cursor: &mut StateCursor) {
        if let Some(v) = u32::read_field(cursor) {
            self.set(v);
            self.set_ui_scale(f32::read_field(cursor).unwrap_or(1.0));
        }
    }
}

/// Snapshots A–D (ADR 0009), saved with the session state (persist key
/// `snapshots`, the bank's JSON), not in presets. Written by the editor
/// off the audio thread; the live slot also goes to the bridge, for the
/// agent to read.
#[derive(Debug, Default)]
pub struct SnapshotCell {
    bank: std::sync::Mutex<Option<mastering_protocol::SnapshotBank>>,
    /// The bridge, told the live slot.
    pub bridge: std::sync::OnceLock<std::sync::Arc<crate::bridge::BridgeShared>>,
}

impl SnapshotCell {
    #[must_use]
    pub fn get(&self) -> Option<mastering_protocol::SnapshotBank> {
        *self
            .bank
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn set(&self, bank: mastering_protocol::SnapshotBank) {
        *self
            .bank
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(bank);
        if let Some(b) = self.bridge.get() {
            b.set_snapshot(bank.active);
        }
    }
}

impl PersistField for SnapshotCell {
    fn persist_write(&self, buf: &mut Vec<u8>) {
        self.get()
            .map(|b| b.to_json())
            .unwrap_or_default()
            .write_field(buf);
    }
    fn persist_read(&self, cursor: &mut StateCursor) {
        if let Some(json) = String::read_field(cursor)
            && let Some(bank) = mastering_protocol::SnapshotBank::from_json(&json)
        {
            self.set(bank);
        }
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

/// Schema 3 EQ / compressor order, in protocol order (retired, read on
/// migration only).
#[derive(ParamEnum)]
pub enum ChainOrderParam {
    #[name = "EQ > Comp"]
    EqThenComp,
    #[name = "Comp > EQ"]
    CompThenEq,
}

/// EQ band channel, in protocol order (`EqChannel`).
#[derive(ParamEnum)]
pub enum EqChannelParam {
    #[name = "Stereo"]
    Stereo,
    #[name = "Mid"]
    Mid,
    #[name = "Side"]
    Side,
}

/// Compressor detector, in protocol order.
#[derive(ParamEnum)]
pub enum DetectionParam {
    #[name = "Peak"]
    Peak,
    #[name = "RMS"]
    Rms,
}

/// Limiter true-peak detection oversampling, in protocol order.
#[derive(ParamEnum)]
pub enum TpOversamplingParam {
    #[name = "4x"]
    X4,
    #[name = "8x"]
    X8,
}

/// Reorderable module, in protocol order (`ChainModule`).
#[derive(ParamEnum)]
pub enum ChainModuleParam {
    #[name = "EQ"]
    Eq,
    #[name = "Dynamic EQ"]
    DynamicEq,
    #[name = "Compressor"]
    Compressor,
    #[name = "Multiband"]
    Multiband,
    #[name = "Imager"]
    Imager,
    #[name = "Exciter"]
    Exciter,
}

/// Schema 3 chain order (ADR 0004 §3.1), host id 3. Retired in schema 4
/// (ADR 0006 §3.1) and not a protocol parameter any more, but still
/// declared, hidden: a Logic project saved in schema 3 hands its value
/// back, and [`SonderParams::migrate_loaded_state`] turns it into slots.
/// Nothing writes it in this version.
#[derive(Params)]
pub struct ChainParams {
    #[param(id = 0, name = "Chain Order", default = 0, flags = "hidden")]
    pub order: EnumParam<ChainOrderParam>,
}

/// Chain slots (ADR 0006 §3.1), host ids 4 to 9. Not automatable:
/// reordering is an edit, and it dips the level while it happens.
/// truce's derive has no "not automatable" flag on its own (no flag
/// means automatable), so they are hidden from the host's lists:
/// Sonder's own UI sets them, the host still saves them with the project.
#[derive(Params)]
pub struct ChainSlotParams {
    #[param(id = 0, name = "Chain Slot 1", default = 0, flags = "hidden")]
    pub slot1: EnumParam<ChainModuleParam>,
    #[param(id = 1, name = "Chain Slot 2", default = 1, flags = "hidden")]
    pub slot2: EnumParam<ChainModuleParam>,
    #[param(id = 2, name = "Chain Slot 3", default = 2, flags = "hidden")]
    pub slot3: EnumParam<ChainModuleParam>,
    #[param(id = 3, name = "Chain Slot 4", default = 3, flags = "hidden")]
    pub slot4: EnumParam<ChainModuleParam>,
    #[param(id = 4, name = "Chain Slot 5", default = 5, flags = "hidden")]
    pub slot5: EnumParam<ChainModuleParam>,
    #[param(id = 5, name = "Chain Slot 6", default = 4, flags = "hidden")]
    pub slot6: EnumParam<ChainModuleParam>,
}

/// Compressor (ADR 0004 §3.1). Local ids are the protocol's field
/// offsets (`CompField`), host id `2000 + local`.
#[derive(Params)]
pub struct CompressorParams {
    #[param(id = 0, name = "Comp Bypass", default = true, flags = "automatable")]
    pub bypass: BoolParam,

    #[param(
        id = 1,
        name = "Comp Threshold",
        range = "linear(-60, 0)",
        default = -18.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 2,
        name = "Comp Ratio",
        range = "log(1, 20)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 3,
        name = "Comp Attack",
        range = "log(0.1, 100)",
        default = 10.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 4,
        name = "Comp Release",
        range = "log(10, 2000)",
        default = 150.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(
        id = 5,
        name = "Comp Knee",
        range = "linear(0, 24)",
        default = 6.0,
        unit = "dB",
        smooth = "none"
    )]
    pub knee: FloatParam,

    #[param(
        id = 6,
        name = "Comp Makeup",
        range = "linear(0, 24)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub makeup: FloatParam,

    #[param(id = 7, name = "Comp Detection", default = 1)]
    pub detection: EnumParam<DetectionParam>,

    #[param(
        id = 8,
        name = "Comp Stereo Link",
        range = "linear(0, 100)",
        default = 100.0,
        unit = "%",
        smooth = "none"
    )]
    pub stereo_link: FloatParam,

    #[param(id = 9, name = "Comp SC HPF On", flags = "automatable")]
    pub sc_hpf_on: BoolParam,

    #[param(
        id = 10,
        name = "Comp SC HPF Freq",
        range = "log(20, 500)",
        default = 100.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub sc_hpf_freq: FloatParam,

    #[param(
        id = 11,
        name = "Comp Mix",
        range = "linear(0, 100)",
        default = 100.0,
        unit = "%",
        smooth = "none"
    )]
    pub mix: FloatParam,
}

/// True-peak limiter (ADR 0004 §3.1). Local ids are the protocol's
/// field offsets (`LimiterField`), host id `3000 + local`.
#[derive(Params)]
pub struct LimiterParams {
    #[param(id = 0, name = "Limiter Bypass", default = true, flags = "automatable")]
    pub bypass: BoolParam,

    #[param(
        id = 1,
        name = "Limiter Input",
        range = "linear(0, 24)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub input: FloatParam,

    #[param(
        id = 2,
        name = "Limiter Ceiling",
        range = "linear(-12, 0)",
        default = -1.0,
        unit = "dB",
        smooth = "none"
    )]
    pub ceiling: FloatParam,

    #[param(
        id = 3,
        name = "Limiter Release",
        range = "log(1, 1000)",
        default = 100.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(
        id = 4,
        name = "Limiter Auto Release",
        default = true,
        flags = "automatable"
    )]
    pub auto_release: BoolParam,

    #[param(id = 5, name = "Limiter TP Oversampling", default = 0)]
    pub tp_oversampling: EnumParam<TpOversamplingParam>,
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

    #[param(id = 6, name = "EQ 1 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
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

    #[param(id = 6, name = "EQ 2 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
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

    #[param(id = 6, name = "EQ 3 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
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

    #[param(id = 6, name = "EQ 4 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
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

    #[param(id = 6, name = "EQ 5 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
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

    #[param(id = 6, name = "EQ 6 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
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

    #[param(id = 6, name = "EQ 7 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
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

    #[param(id = 6, name = "EQ 8 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
}

/// Dynamic EQ shape, in protocol order (`DynEqType`).
#[derive(ParamEnum)]
pub enum DynEqTypeParam {
    #[name = "Bell"]
    Bell,
    #[name = "Low Shelf"]
    LowShelf,
    #[name = "High Shelf"]
    HighShelf,
}

/// Dynamic EQ mode, in protocol order (`DynEqMode`).
#[derive(ParamEnum)]
pub enum DynEqModeParam {
    #[name = "Above"]
    Above,
    #[name = "Below"]
    Below,
}

/// Dynamic EQ header (ADR 0006 §3.1), host id 4900.
#[derive(Params)]
pub struct DynEqParams {
    #[param(id = 0, name = "Dyn EQ Bypass", flags = "automatable")]
    pub bypass: BoolParam,
}

/// One dynamic EQ band. Local ids are the protocol's field offsets
/// (`DynEqField`), host id `4000 + 16·band + local`; generated once per
/// band like the EQ bands.
#[derive(Params)]
pub struct DynEqBand1 {
    #[param(id = 0, name = "Dyn EQ 1 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "Dyn EQ 1 Type", default = 0)]
    pub kind: EnumParam<DynEqTypeParam>,

    #[param(
        id = 2,
        name = "Dyn EQ 1 Freq",
        range = "log(20, 20000)",
        default = 200.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "Dyn EQ 1 Q",
        range = "log(0.1, 18)",
        default = 1.0,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(
        id = 4,
        name = "Dyn EQ 1 Threshold",
        range = "linear(-60, 0)",
        default = -24.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 5,
        name = "Dyn EQ 1 Ratio",
        range = "log(1, 10)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 6,
        name = "Dyn EQ 1 Range",
        range = "linear(-18, 18)",
        default = -6.0,
        unit = "dB",
        smooth = "none"
    )]
    pub range: FloatParam,

    #[param(id = 7, name = "Dyn EQ 1 Mode", default = 0)]
    pub mode: EnumParam<DynEqModeParam>,

    #[param(
        id = 8,
        name = "Dyn EQ 1 Attack",
        range = "log(0.1, 100)",
        default = 5.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 9,
        name = "Dyn EQ 1 Release",
        range = "log(5, 2000)",
        default = 100.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(id = 10, name = "Dyn EQ 1 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
}

#[derive(Params)]
pub struct DynEqBand2 {
    #[param(id = 0, name = "Dyn EQ 2 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "Dyn EQ 2 Type", default = 0)]
    pub kind: EnumParam<DynEqTypeParam>,

    #[param(
        id = 2,
        name = "Dyn EQ 2 Freq",
        range = "log(20, 20000)",
        default = 800.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "Dyn EQ 2 Q",
        range = "log(0.1, 18)",
        default = 1.0,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(
        id = 4,
        name = "Dyn EQ 2 Threshold",
        range = "linear(-60, 0)",
        default = -24.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 5,
        name = "Dyn EQ 2 Ratio",
        range = "log(1, 10)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 6,
        name = "Dyn EQ 2 Range",
        range = "linear(-18, 18)",
        default = -6.0,
        unit = "dB",
        smooth = "none"
    )]
    pub range: FloatParam,

    #[param(id = 7, name = "Dyn EQ 2 Mode", default = 0)]
    pub mode: EnumParam<DynEqModeParam>,

    #[param(
        id = 8,
        name = "Dyn EQ 2 Attack",
        range = "log(0.1, 100)",
        default = 5.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 9,
        name = "Dyn EQ 2 Release",
        range = "log(5, 2000)",
        default = 100.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(id = 10, name = "Dyn EQ 2 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
}

#[derive(Params)]
pub struct DynEqBand3 {
    #[param(id = 0, name = "Dyn EQ 3 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "Dyn EQ 3 Type", default = 0)]
    pub kind: EnumParam<DynEqTypeParam>,

    #[param(
        id = 2,
        name = "Dyn EQ 3 Freq",
        range = "log(20, 20000)",
        default = 3000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "Dyn EQ 3 Q",
        range = "log(0.1, 18)",
        default = 1.0,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(
        id = 4,
        name = "Dyn EQ 3 Threshold",
        range = "linear(-60, 0)",
        default = -24.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 5,
        name = "Dyn EQ 3 Ratio",
        range = "log(1, 10)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 6,
        name = "Dyn EQ 3 Range",
        range = "linear(-18, 18)",
        default = -6.0,
        unit = "dB",
        smooth = "none"
    )]
    pub range: FloatParam,

    #[param(id = 7, name = "Dyn EQ 3 Mode", default = 0)]
    pub mode: EnumParam<DynEqModeParam>,

    #[param(
        id = 8,
        name = "Dyn EQ 3 Attack",
        range = "log(0.1, 100)",
        default = 5.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 9,
        name = "Dyn EQ 3 Release",
        range = "log(5, 2000)",
        default = 100.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(id = 10, name = "Dyn EQ 3 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
}

#[derive(Params)]
pub struct DynEqBand4 {
    #[param(id = 0, name = "Dyn EQ 4 On", flags = "automatable")]
    pub enabled: BoolParam,

    #[param(id = 1, name = "Dyn EQ 4 Type", default = 0)]
    pub kind: EnumParam<DynEqTypeParam>,

    #[param(
        id = 2,
        name = "Dyn EQ 4 Freq",
        range = "log(20, 20000)",
        default = 7000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub freq: FloatParam,

    #[param(
        id = 3,
        name = "Dyn EQ 4 Q",
        range = "log(0.1, 18)",
        default = 1.0,
        smooth = "none"
    )]
    pub q: FloatParam,

    #[param(
        id = 4,
        name = "Dyn EQ 4 Threshold",
        range = "linear(-60, 0)",
        default = -24.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 5,
        name = "Dyn EQ 4 Ratio",
        range = "log(1, 10)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 6,
        name = "Dyn EQ 4 Range",
        range = "linear(-18, 18)",
        default = -6.0,
        unit = "dB",
        smooth = "none"
    )]
    pub range: FloatParam,

    #[param(id = 7, name = "Dyn EQ 4 Mode", default = 0)]
    pub mode: EnumParam<DynEqModeParam>,

    #[param(
        id = 8,
        name = "Dyn EQ 4 Attack",
        range = "log(0.1, 100)",
        default = 5.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 9,
        name = "Dyn EQ 4 Release",
        range = "log(5, 2000)",
        default = 100.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(id = 10, name = "Dyn EQ 4 Channel", default = 0)]
    pub channel: EnumParam<EqChannelParam>,
}

/// Global parameters added after schema 4, host ids from 10.
#[derive(Params)]
pub struct GlobalTailParams {
    #[param(
        id = 0,
        name = "Bypass Level Match",
        default = false,
        flags = "automatable"
    )]
    pub bypass_match: BoolParam,
    /// Schema 6: module output trims (host ids 11 to 16) and the dither
    /// (17).
    #[param(
        id = 1,
        name = "EQ Trim",
        range = "linear(-12, 12)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub trim_eq: FloatParam,
    #[param(
        id = 2,
        name = "Dynamic EQ Trim",
        range = "linear(-12, 12)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub trim_dyn_eq: FloatParam,
    #[param(
        id = 3,
        name = "Compressor Trim",
        range = "linear(-12, 12)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub trim_comp: FloatParam,
    #[param(
        id = 4,
        name = "Multiband Trim",
        range = "linear(-12, 12)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub trim_mb: FloatParam,
    #[param(
        id = 5,
        name = "Imager Trim",
        range = "linear(-12, 12)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub trim_imager: FloatParam,
    #[param(
        id = 6,
        name = "Exciter Trim",
        range = "linear(-12, 12)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub trim_exciter: FloatParam,
    #[param(id = 7, name = "Dither", flags = "automatable")]
    pub dither: EnumParam<DitherParam>,
    /// Schema 6: compressor adaptive release (18) and auto gain (19).
    #[param(
        id = 8,
        name = "Comp Adaptive Release",
        default = false,
        flags = "automatable"
    )]
    pub comp_adaptive_release: BoolParam,
    #[param(
        id = 9,
        name = "Comp Auto Gain",
        default = false,
        flags = "automatable"
    )]
    pub comp_auto_gain: BoolParam,
    /// Schema 7: chain membership (host ids 20 to 25).
    #[param(id = 10, name = "EQ In Chain", default = true, flags = "automatable")]
    pub in_chain_eq: BoolParam,
    #[param(
        id = 11,
        name = "Dynamic EQ In Chain",
        default = true,
        flags = "automatable"
    )]
    pub in_chain_dyn_eq: BoolParam,
    #[param(
        id = 12,
        name = "Compressor In Chain",
        default = true,
        flags = "automatable"
    )]
    pub in_chain_comp: BoolParam,
    #[param(
        id = 13,
        name = "Multiband In Chain",
        default = true,
        flags = "automatable"
    )]
    pub in_chain_mb: BoolParam,
    #[param(
        id = 14,
        name = "Imager In Chain",
        default = true,
        flags = "automatable"
    )]
    pub in_chain_imager: BoolParam,
    #[param(
        id = 15,
        name = "Exciter In Chain",
        default = true,
        flags = "automatable"
    )]
    pub in_chain_exciter: BoolParam,
}

/// Dither depth, in protocol order (`DitherDepth`).
#[derive(ParamEnum)]
pub enum DitherParam {
    #[name = "Off"]
    Off,
    #[name = "16 bits"]
    Bits16,
    #[name = "24 bits"]
    Bits24,
}

/// Sonder's full parameter set.
/// Exciter character, in protocol order (`ExciterCharacter`).
#[derive(ParamEnum)]
pub enum ExciterCharacterParam {
    #[name = "Tape"]
    Tape,
    #[name = "Tube"]
    Tube,
    #[name = "Warm Clip"]
    WarmClip,
    #[name = "Hard Clip"]
    HardClip,
}

/// Exciter oversampling, in protocol order (`ExciterOversampling`).
#[derive(ParamEnum)]
pub enum ExciterOversamplingParam {
    #[name = "1x"]
    X1,
    #[name = "2x"]
    X2,
    #[name = "4x"]
    X4,
}

/// Exciter (ADR 0006 §3.3), host ids 7000–7006. Local ids are the
/// protocol's field offsets (`ExciterField`).
#[derive(Params)]
pub struct ExciterParams {
    #[param(id = 0, name = "Exciter Bypass", default = true, flags = "automatable")]
    pub bypass: BoolParam,

    #[param(id = 1, name = "Exciter Character", default = 0)]
    pub character: EnumParam<ExciterCharacterParam>,

    #[param(
        id = 2,
        name = "Exciter Drive",
        range = "linear(0, 24)",
        default = 6.0,
        unit = "dB",
        smooth = "none"
    )]
    pub drive: FloatParam,

    #[param(
        id = 3,
        name = "Exciter Mix",
        range = "linear(0, 100)",
        default = 50.0,
        unit = "%",
        smooth = "none"
    )]
    pub mix: FloatParam,

    #[param(
        id = 4,
        name = "Exciter Tone",
        range = "log(20, 8000)",
        default = 3000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub tone: FloatParam,

    #[param(
        id = 5,
        name = "Exciter Output",
        range = "linear(-12, 12)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub output: FloatParam,

    #[param(id = 6, name = "Exciter Oversampling", default = 2)]
    pub oversampling: EnumParam<ExciterOversamplingParam>,
}

/// Stereo imager (ADR 0006 §3.2), host ids 6000–6009. Local ids are the
/// protocol's field offsets (`ImagerField`).
#[derive(Params)]
pub struct ImagerParams {
    #[param(id = 0, name = "Imager Bypass", default = true, flags = "automatable")]
    pub bypass: BoolParam,

    #[param(
        id = 1,
        name = "Imager Crossover 1",
        range = "log(40, 16000)",
        default = 200.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub xover1: FloatParam,

    #[param(
        id = 2,
        name = "Imager Crossover 2",
        range = "log(40, 16000)",
        default = 2000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub xover2: FloatParam,

    #[param(
        id = 3,
        name = "Imager Crossover 3",
        range = "log(40, 16000)",
        default = 6000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub xover3: FloatParam,

    #[param(
        id = 4,
        name = "Imager 1 Width",
        range = "linear(0, 200)",
        default = 100.0,
        unit = "%",
        smooth = "none"
    )]
    pub width1: FloatParam,

    #[param(
        id = 5,
        name = "Imager 2 Width",
        range = "linear(0, 200)",
        default = 100.0,
        unit = "%",
        smooth = "none"
    )]
    pub width2: FloatParam,

    #[param(
        id = 6,
        name = "Imager 3 Width",
        range = "linear(0, 200)",
        default = 100.0,
        unit = "%",
        smooth = "none"
    )]
    pub width3: FloatParam,

    #[param(
        id = 7,
        name = "Imager 4 Width",
        range = "linear(0, 200)",
        default = 100.0,
        unit = "%",
        smooth = "none"
    )]
    pub width4: FloatParam,

    #[param(id = 8, name = "Imager Mono Bass", flags = "automatable")]
    pub mono_bass: BoolParam,

    #[param(
        id = 9,
        name = "Imager Mono Freq",
        range = "log(20, 300)",
        default = 120.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub mono_freq: FloatParam,
}

/// Multiband band count, in protocol order (`MbBandCount`).
#[derive(ParamEnum)]
pub enum MbBandCountParam {
    #[name = "3 Bands"]
    Three,
    #[name = "4 Bands"]
    Four,
}

/// Multiband compressor header (ADR 0006 §3.2), host ids 5000–5005.
#[derive(Params)]
pub struct MbParams {
    #[param(id = 0, name = "MB Bypass", default = true, flags = "automatable")]
    pub bypass: BoolParam,

    #[param(id = 1, name = "MB Bands", default = 0)]
    pub band_count: EnumParam<MbBandCountParam>,

    #[param(
        id = 2,
        name = "MB Crossover 1",
        range = "log(40, 16000)",
        default = 120.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub xover1: FloatParam,

    #[param(
        id = 3,
        name = "MB Crossover 2",
        range = "log(40, 16000)",
        default = 1000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub xover2: FloatParam,

    #[param(
        id = 4,
        name = "MB Crossover 3",
        range = "log(40, 16000)",
        default = 5000.0,
        unit = "Hz",
        smooth = "none"
    )]
    pub xover3: FloatParam,

    #[param(id = 5, name = "MB Detection", default = 1)]
    pub detection: EnumParam<DetectionParam>,
}

/// One multiband band. Local ids are the protocol's field offsets
/// (`MbBandField`), host id `5100 + 16·band + local`.
#[derive(Params)]
pub struct MbBand1 {
    #[param(
        id = 0,
        name = "MB 1 Threshold",
        range = "linear(-60, 0)",
        default = -20.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 1,
        name = "MB 1 Ratio",
        range = "log(1, 20)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 2,
        name = "MB 1 Attack",
        range = "log(0.1, 100)",
        default = 10.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 3,
        name = "MB 1 Release",
        range = "log(10, 2000)",
        default = 150.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(
        id = 4,
        name = "MB 1 Makeup",
        range = "linear(0, 24)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub makeup: FloatParam,

    #[param(id = 5, name = "MB 1 Bypass", flags = "automatable")]
    pub bypass: BoolParam,

    #[param(id = 6, name = "MB 1 Solo", flags = "automatable")]
    pub solo: BoolParam,
}

#[derive(Params)]
pub struct MbBand2 {
    #[param(
        id = 0,
        name = "MB 2 Threshold",
        range = "linear(-60, 0)",
        default = -20.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 1,
        name = "MB 2 Ratio",
        range = "log(1, 20)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 2,
        name = "MB 2 Attack",
        range = "log(0.1, 100)",
        default = 10.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 3,
        name = "MB 2 Release",
        range = "log(10, 2000)",
        default = 150.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(
        id = 4,
        name = "MB 2 Makeup",
        range = "linear(0, 24)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub makeup: FloatParam,

    #[param(id = 5, name = "MB 2 Bypass", flags = "automatable")]
    pub bypass: BoolParam,

    #[param(id = 6, name = "MB 2 Solo", flags = "automatable")]
    pub solo: BoolParam,
}

#[derive(Params)]
pub struct MbBand3 {
    #[param(
        id = 0,
        name = "MB 3 Threshold",
        range = "linear(-60, 0)",
        default = -20.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 1,
        name = "MB 3 Ratio",
        range = "log(1, 20)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 2,
        name = "MB 3 Attack",
        range = "log(0.1, 100)",
        default = 10.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 3,
        name = "MB 3 Release",
        range = "log(10, 2000)",
        default = 150.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(
        id = 4,
        name = "MB 3 Makeup",
        range = "linear(0, 24)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub makeup: FloatParam,

    #[param(id = 5, name = "MB 3 Bypass", flags = "automatable")]
    pub bypass: BoolParam,

    #[param(id = 6, name = "MB 3 Solo", flags = "automatable")]
    pub solo: BoolParam,
}

#[derive(Params)]
pub struct MbBand4 {
    #[param(
        id = 0,
        name = "MB 4 Threshold",
        range = "linear(-60, 0)",
        default = -20.0,
        unit = "dB",
        smooth = "none"
    )]
    pub threshold: FloatParam,

    #[param(
        id = 1,
        name = "MB 4 Ratio",
        range = "log(1, 20)",
        default = 2.0,
        smooth = "none"
    )]
    pub ratio: FloatParam,

    #[param(
        id = 2,
        name = "MB 4 Attack",
        range = "log(0.1, 100)",
        default = 10.0,
        unit = "ms",
        smooth = "none"
    )]
    pub attack: FloatParam,

    #[param(
        id = 3,
        name = "MB 4 Release",
        range = "log(10, 2000)",
        default = 150.0,
        unit = "ms",
        smooth = "none"
    )]
    pub release: FloatParam,

    #[param(
        id = 4,
        name = "MB 4 Makeup",
        range = "linear(0, 24)",
        default = 0.0,
        unit = "dB",
        smooth = "none"
    )]
    pub makeup: FloatParam,

    #[param(id = 5, name = "MB 4 Bypass", flags = "automatable")]
    pub bypass: BoolParam,

    #[param(id = 6, name = "MB 4 Solo", flags = "automatable")]
    pub solo: BoolParam,
}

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

    /// Phase 2 (ADR 0004). Nested so it is listed after the phase 1
    /// parameters, in protocol order (truce lists a struct's own
    /// parameters before its nested ones).
    #[nested(base = 3)]
    pub chain: ChainParams,
    #[nested(base = 2000)]
    pub comp: CompressorParams,
    #[nested(base = 3000)]
    pub limiter: LimiterParams,
    /// Phase 4 (ADR 0006): after the limiter, in protocol order.
    #[nested(base = 4)]
    pub slots: ChainSlotParams,
    #[nested(base = 4900)]
    pub dyn_eq: DynEqParams,
    #[nested(base = 4000)]
    pub dyn_band1: DynEqBand1,
    #[nested(base = 4016)]
    pub dyn_band2: DynEqBand2,
    #[nested(base = 4032)]
    pub dyn_band3: DynEqBand3,
    #[nested(base = 4048)]
    pub dyn_band4: DynEqBand4,
    #[nested(base = 5000)]
    pub mb: MbParams,
    #[nested(base = 5100)]
    pub mb_band1: MbBand1,
    #[nested(base = 5116)]
    pub mb_band2: MbBand2,
    #[nested(base = 5132)]
    pub mb_band3: MbBand3,
    #[nested(base = 5148)]
    pub mb_band4: MbBand4,
    #[nested(base = 6000)]
    pub imager: ImagerParams,
    #[nested(base = 7000)]
    pub exciter: ExciterParams,

    /// Schema 5. Nested so it comes after the exciter, as in the
    /// protocol's order (direct fields are listed before nested ones).
    #[nested(base = 10)]
    pub tail: GlobalTailParams,

    /// Saved with the host state so a later protocol version can
    /// migrate projects written by this one (see [`SchemaVersionCell`]).
    #[persist = "schema_version"]
    pub schema_version: SchemaVersionCell,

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

    /// Audio → editor transport (ADR 0004 §3.3): sample rings for the
    /// spectrum, meter readings, editor commands. Not a parameter, not
    /// saved. Built with the parameters, off the audio thread.
    #[skip]
    pub analysis: Arc<AnalysisShared>,

    /// Logic bridge (ADR 0007): what the agent reads, the changes it
    /// queued and their journal. Not a parameter; saved only for the
    /// user's agent control switch (É7).
    #[persist = "bridge"]
    pub bridge: crate::bridge::BridgeCell,

    /// Snapshots A–D (ADR 0009): session state, not parameters.
    #[persist = "snapshots"]
    pub snapshots: SnapshotCell,

    /// This instance's bridge listener, started at the first `reset`
    /// (macOS only); dropped with the parameters.
    #[skip]
    pub bridge_server: std::sync::Mutex<Option<crate::bridge::ServerSlot>>,
}

pub(crate) use SonderParamsParamId as P;

// The derive needs literal ids; these keep them tied to the protocol.
const _: () = assert!(ids::OUTPUT_GAIN == 1 && ids::GLOBAL_BYPASS == 2);
const _: () = assert!(ids::EQ_BYPASS == 100 && ids::GLOBAL_BYPASS_MATCH == 10);
const _: () = assert!(
    ids::TRIM_BASE == 11
        && ids::DITHER == 17
        && ids::COMP_ADAPTIVE_RELEASE == 18
        && ids::COMP_AUTO_GAIN == 19
        && ids::IN_CHAIN_BASE == 20
);
const _: () = {
    assert!(ids::CHAIN_ORDER == 3 && ids::CHAIN_SLOT_BASE == 4 && CHAIN_SLOTS == 6);
    assert!(ids::COMP_BASE == 2000 && ids::LIMITER_BASE == 3000);
    // Local ids inside the compressor and limiter structs are the
    // protocol's field offsets.
    assert!(CompField::Bypass as u32 == 0 && CompField::Threshold as u32 == 1);
    assert!(CompField::Ratio as u32 == 2 && CompField::Attack as u32 == 3);
    assert!(CompField::Release as u32 == 4 && CompField::Knee as u32 == 5);
    assert!(CompField::Makeup as u32 == 6 && CompField::Detection as u32 == 7);
    assert!(CompField::StereoLink as u32 == 8 && CompField::ScHpfOn as u32 == 9);
    assert!(CompField::ScHpfFreq as u32 == 10 && CompField::Mix as u32 == 11);
    assert!(LimiterField::Bypass as u32 == 0 && LimiterField::Input as u32 == 1);
    assert!(LimiterField::Ceiling as u32 == 2 && LimiterField::Release as u32 == 3);
    assert!(LimiterField::AutoRelease as u32 == 4 && LimiterField::TpOversampling as u32 == 5);
};
const _: () = {
    assert!(ids::EQ_BAND_BASE == 1000 && ids::EQ_BAND_STRIDE == 16);
    // Field order inside a band must match the protocol's offsets.
    assert!(EqField::Enabled as u32 == 0 && EqField::Type as u32 == 1);
    assert!(EqField::Freq as u32 == 2 && EqField::Gain as u32 == 3);
    assert!(EqField::Q as u32 == 4 && EqField::Slope as u32 == 5);
    assert!(EqField::Channel as u32 == 6);
};

/// Target value of a float parameter, in f64 (truce exposes `value()`
/// through both an f32 and an f64 trait; name the f64 one).
#[inline]
fn plain(p: &FloatParam) -> f64 {
    FloatParamReadF64::value(p)
}

impl SonderParams {
    /// Starts this instance's bridge listener once (ADR 0007). macOS
    /// only: elsewhere (tests, CI) the bridge is driven directly. Called
    /// from `reset`, off the audio thread.
    pub fn start_bridge(&self) {
        // The bridge reads the live snapshot slot (ADR 0009).
        if self.snapshots.bridge.set(self.bridge.0.clone()).is_ok()
            && let Some(b) = self.snapshots.get()
        {
            self.bridge.set_snapshot(b.active);
        }
        #[cfg(target_os = "macos")]
        {
            let mut slot = self.bridge_server.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                if let Some(dir) = crate::bridge::bridge_root() {
                    *slot = crate::bridge::Server::start(&dir, &self.bridge.0).ok();
                }
            }
        }
    }

    /// Finish loading a state written by an older protocol version.
    ///
    /// truce restores only the ids present in a saved state; the others
    /// keep their *current* value, not their default. A phase 1 project
    /// loaded into an instance whose compressor is on would otherwise
    /// keep it on. When the loaded version is older than this build,
    /// every parameter it did not have goes back to its default, then the
    /// instance is marked current. Returns whether anything was reset.
    ///
    /// Called at the top of every `process`: one atomic load when
    /// nothing is pending. Real-time safe (atomic operations, no
    /// allocation, no lock). The host's state load writes values first
    /// and the version last, so the reset always follows the values it
    /// fixes. The version is claimed with a compare-exchange before the
    /// reset, so a reset runs once per load, and a load that lands during
    /// the reset leaves its own older version for the next block.
    ///
    /// truce applies the parameter events of a sub-block before calling
    /// `process`, so `events` (the sub-block's events) are replayed after
    /// the reset: host automation received in the first block after the
    /// load wins over the defaults, as it would have without a reset.
    /// A state without a version at all (phase 0) is marked current and
    /// not reset.
    pub fn migrate_loaded_state(&self, events: &EventList) -> bool {
        let v = self.schema_version.get();
        if v >= PARAM_SCHEMA_VERSION || !self.schema_version.claim(v) {
            return false;
        }
        if v == 0 {
            // Not a version any build wrote: keep the values as loaded.
            return false;
        }
        for id in ParamId::added_after(v) {
            let spec = id.spec();
            self.set_plain(spec.host_id, spec.kind.default_plain());
        }
        if v < 4 {
            // Schema 3 kept the order in `chain.order`; older versions
            // had no order (EQ then compressor). The retired parameter
            // goes back to its default once read, so a later load of an
            // older project cannot pick up a stale value.
            let legacy = if v >= 3 {
                ChainOrder::from_plain(f64::from(self.chain.order.index()))
            } else {
                ChainOrder::EqThenComp
            };
            for (slot, m) in legacy.slots().iter().enumerate() {
                let host_id = ParamId::chain_slot(slot).spec().host_id;
                self.set_plain(host_id, f64::from(*m as u8));
            }
            self.set_plain(ids::CHAIN_ORDER, 0.0);
        }
        for ev in events.iter() {
            if let EventBody::ParamChange { id, value } = ev.body {
                self.set_plain(id, value);
            }
        }
        true
    }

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
            ParamId::GLOBAL_BYPASS_MATCH,
            f64::from(u8::from(self.tail.bypass_match.value())),
        );
        let t = &self.tail;
        for (m, p) in mastering_protocol::ChainModule::ALL.into_iter().zip([
            &t.trim_eq,
            &t.trim_dyn_eq,
            &t.trim_comp,
            &t.trim_mb,
            &t.trim_imager,
            &t.trim_exciter,
        ]) {
            s.set(ParamId::trim(m), plain(p));
        }
        s.set(ParamId::DITHER, f64::from(t.dither.index()));
        s.set(
            ParamId::COMP_ADAPTIVE_RELEASE,
            f64::from(u8::from(t.comp_adaptive_release.value())),
        );
        s.set(
            ParamId::COMP_AUTO_GAIN,
            f64::from(u8::from(t.comp_auto_gain.value())),
        );
        for (m, p) in mastering_protocol::ChainModule::ALL.into_iter().zip([
            &t.in_chain_eq,
            &t.in_chain_dyn_eq,
            &t.in_chain_comp,
            &t.in_chain_mb,
            &t.in_chain_imager,
            &t.in_chain_exciter,
        ]) {
            s.set(ParamId::in_chain(m), f64::from(u8::from(p.value())));
        }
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
                    (EqField::Channel, f64::from(b.channel.index())),
                ] {
                    s.set(ParamId::eq($index, field), value);
                }
            })*};
        }
        read_band!(
            0 => band1, 1 => band2, 2 => band3, 3 => band4,
            4 => band5, 5 => band6, 6 => band7, 7 => band8,
        );
        let c = &self.comp;
        for (field, value) in [
            (CompField::Bypass, f64::from(u8::from(c.bypass.value()))),
            (CompField::Threshold, plain(&c.threshold)),
            (CompField::Ratio, plain(&c.ratio)),
            (CompField::Attack, plain(&c.attack)),
            (CompField::Release, plain(&c.release)),
            (CompField::Knee, plain(&c.knee)),
            (CompField::Makeup, plain(&c.makeup)),
            (CompField::Detection, f64::from(c.detection.index())),
            (CompField::StereoLink, plain(&c.stereo_link)),
            (CompField::ScHpfOn, f64::from(u8::from(c.sc_hpf_on.value()))),
            (CompField::ScHpfFreq, plain(&c.sc_hpf_freq)),
            (CompField::Mix, plain(&c.mix)),
        ] {
            s.set(ParamId::comp(field), value);
        }
        let l = &self.limiter;
        for (field, value) in [
            (LimiterField::Bypass, f64::from(u8::from(l.bypass.value()))),
            (LimiterField::Input, plain(&l.input)),
            (LimiterField::Ceiling, plain(&l.ceiling)),
            (LimiterField::Release, plain(&l.release)),
            (
                LimiterField::AutoRelease,
                f64::from(u8::from(l.auto_release.value())),
            ),
            (
                LimiterField::TpOversampling,
                f64::from(l.tp_oversampling.index()),
            ),
        ] {
            s.set(ParamId::limiter(field), value);
        }
        let c = &self.slots;
        for (slot, p) in [&c.slot1, &c.slot2, &c.slot3, &c.slot4, &c.slot5, &c.slot6]
            .into_iter()
            .enumerate()
        {
            s.set(ParamId::chain_slot(slot), f64::from(p.index()));
        }
        s.set(
            ParamId::DYN_EQ_BYPASS,
            f64::from(u8::from(self.dyn_eq.bypass.value())),
        );
        macro_rules! read_dyn_band {
            ($($index:literal => $field:ident),* $(,)?) => {$({
                let b = &self.$field;
                for (field, value) in [
                    (DynEqField::Enabled, f64::from(u8::from(b.enabled.value()))),
                    (DynEqField::Type, f64::from(b.kind.index())),
                    (DynEqField::Freq, plain(&b.freq)),
                    (DynEqField::Q, plain(&b.q)),
                    (DynEqField::Threshold, plain(&b.threshold)),
                    (DynEqField::Ratio, plain(&b.ratio)),
                    (DynEqField::Range, plain(&b.range)),
                    (DynEqField::Mode, f64::from(b.mode.index())),
                    (DynEqField::Attack, plain(&b.attack)),
                    (DynEqField::Release, plain(&b.release)),
                    (DynEqField::Channel, f64::from(b.channel.index())),
                ] {
                    s.set(ParamId::dyn_eq($index, field), value);
                }
            })*};
        }
        read_dyn_band!(0 => dyn_band1, 1 => dyn_band2, 2 => dyn_band3, 3 => dyn_band4);
        let m = &self.mb;
        for (field, value) in [
            (MbField::Bypass, f64::from(u8::from(m.bypass.value()))),
            (MbField::BandCount, f64::from(m.band_count.index())),
            (MbField::Xover1, plain(&m.xover1)),
            (MbField::Xover2, plain(&m.xover2)),
            (MbField::Xover3, plain(&m.xover3)),
            (MbField::Detection, f64::from(m.detection.index())),
        ] {
            s.set(ParamId::mb(field), value);
        }
        macro_rules! read_mb_band {
            ($($index:literal => $field:ident),* $(,)?) => {$({
                let b = &self.$field;
                for (field, value) in [
                    (MbBandField::Threshold, plain(&b.threshold)),
                    (MbBandField::Ratio, plain(&b.ratio)),
                    (MbBandField::Attack, plain(&b.attack)),
                    (MbBandField::Release, plain(&b.release)),
                    (MbBandField::Makeup, plain(&b.makeup)),
                    (MbBandField::Bypass, f64::from(u8::from(b.bypass.value()))),
                    (MbBandField::Solo, f64::from(u8::from(b.solo.value()))),
                ] {
                    s.set(ParamId::mb_band($index, field), value);
                }
            })*};
        }
        read_mb_band!(0 => mb_band1, 1 => mb_band2, 2 => mb_band3, 3 => mb_band4);
        let im = &self.imager;
        for (field, value) in [
            (ImagerField::Bypass, f64::from(u8::from(im.bypass.value()))),
            (ImagerField::Xover1, plain(&im.xover1)),
            (ImagerField::Xover2, plain(&im.xover2)),
            (ImagerField::Xover3, plain(&im.xover3)),
            (ImagerField::Width1, plain(&im.width1)),
            (ImagerField::Width2, plain(&im.width2)),
            (ImagerField::Width3, plain(&im.width3)),
            (ImagerField::Width4, plain(&im.width4)),
            (
                ImagerField::MonoBass,
                f64::from(u8::from(im.mono_bass.value())),
            ),
            (ImagerField::MonoFreq, plain(&im.mono_freq)),
        ] {
            s.set(ParamId::imager(field), value);
        }
        let ex = &self.exciter;
        for (field, value) in [
            (ExciterField::Bypass, f64::from(u8::from(ex.bypass.value()))),
            (ExciterField::Character, f64::from(ex.character.index())),
            (ExciterField::Drive, plain(&ex.drive)),
            (ExciterField::Mix, plain(&ex.mix)),
            (ExciterField::Tone, plain(&ex.tone)),
            (ExciterField::Output, plain(&ex.output)),
            (
                ExciterField::Oversampling,
                f64::from(ex.oversampling.index()),
            ),
        ] {
            s.set(ParamId::exciter(field), value);
        }
        s
    }
}
