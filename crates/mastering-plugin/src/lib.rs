//! Plugin adapter (ADR 0002 §3.5).
//!
//! Responsibilities, and nothing else:
//! - declare host parameters mirroring `mastering-protocol` (see
//!   `params`, checked by tests);
//! - push changed host values into `Engine` through `set_param`;
//! - copy host buffers into preallocated stereo scratch, hand them to
//!   the engine, copy back;
//! - forward lifecycle (sample rate, block size, latency).
//!
//! No DSP and no parameter smoothing live here: both belong to the
//! engine, so the plugin and the offline renderer produce the same
//! numbers.

use std::sync::Arc;

use mastering_engine::Engine;
use mastering_protocol::{EngineState, PARAM_SCHEMA_VERSION, ParamId};
use truce::prelude::*;

mod editor;
pub mod params;

pub(crate) use params::P;
pub use params::{FilterTypeParam, SlopeParam, SonderParams};

/// Fixed scratch size. Host blocks larger than this are processed in
/// several passes, so no allocation is ever needed in `process`.
pub const SCRATCH_FRAMES: usize = 1024;

/// Audio-thread state: the engine, scratch buffers, and the last values
/// pushed to the engine (a fixed array, compared field by field so only
/// changed parameters cross over). No locks, no allocation.
pub struct SonderDsp {
    engine: Engine,
    pushed: EngineState,
    /// Set until the first `process` after a `reset`, so the first block
    /// adopts the host values without a ramp.
    needs_snap: bool,
    left: Box<[f32; SCRATCH_FRAMES]>,
    right: Box<[f32; SCRATCH_FRAMES]>,
}

impl Default for SonderDsp {
    fn default() -> Self {
        Self {
            engine: Engine::new(),
            pushed: EngineState::default(),
            needs_snap: true,
            left: Box::new([0.0; SCRATCH_FRAMES]),
            right: Box::new([0.0; SCRATCH_FRAMES]),
        }
    }
}

impl SonderDsp {
    /// Forward to the engine only the values that changed since the last
    /// call. Real-time safe: a fixed walk over `PARAM_COUNT` f64 slots.
    #[inline]
    fn push_changes(&mut self, target: &EngineState) {
        for id in ParamId::all() {
            let v = target.get(id);
            if v != self.pushed.get(id) {
                self.engine.set_param(id, v);
                self.pushed.set(id, v);
            }
        }
    }
}

pub struct Sonder;

impl PluginLogic for Sonder {
    type Params = SonderParams;
    type DspState = SonderDsp;

    fn reset(state: &mut SonderDsp, params: &SonderParams, config: &AudioConfig) {
        state
            .engine
            .prepare(config.sample_rate, config.max_block_size.max(1));
        state.needs_snap = true;
        let _ = params;
    }

    fn process(
        state: &mut SonderDsp,
        params: &SonderParams,
        buffer: &mut AudioBuffer,
        events: &EventList,
        context: &mut ProcessContext,
    ) -> ProcessStatus {
        // Read the host values once per (sub-)block: truce splits blocks
        // at sample-accurate parameter events where the format provides
        // them, and the engine ramps per sample from here.
        // A project from an older version may have just been loaded.
        params.migrate_loaded_state(events);
        let target = params.to_state();
        if state.needs_snap {
            state.engine.apply_state(&target, true);
            state.pushed = target;
            state.needs_snap = false;
        } else {
            state.push_changes(&target);
        }

        // Declared layouts are mono and stereo (truce's default), but
        // read and write by side rather than by `channels()` so any
        // in/out width the host hands over gets a full output: mono in
        // feeds both sides, and the second output is always written.
        let (ins, outs) = (buffer.num_input_channels(), buffer.num_output_channels());
        if ins == 0 || outs == 0 {
            return ProcessStatus::Normal;
        }
        let total = buffer.num_samples();
        let (mut in_l, mut in_r) = (0.0f32, 0.0f32);
        let mut offset = 0;
        while offset < total {
            let n = (total - offset).min(SCRATCH_FRAMES);
            let (l, r) = (&mut state.left[..n], &mut state.right[..n]);
            l.copy_from_slice(&buffer.input(0)[offset..offset + n]);
            if ins > 1 {
                r.copy_from_slice(&buffer.input(1)[offset..offset + n]);
            } else {
                r.copy_from_slice(l);
            }
            in_l = l.iter().fold(in_l, |m, x| m.max(x.abs()));
            in_r = r.iter().fold(in_r, |m, x| m.max(x.abs()));
            state.engine.process(l, r);
            buffer.output(0)[offset..offset + n].copy_from_slice(l);
            if outs > 1 {
                buffer.output(1)[offset..offset + n].copy_from_slice(r);
            }
            offset += n;
        }

        context.set_meter(P::MeterInLeft, in_l);
        context.set_meter(P::MeterInRight, in_r);
        context.set_meter(P::MeterLeft, buffer.output_peak(0));
        context.set_meter(P::MeterRight, buffer.output_peak(outs.min(2) - 1));
        ProcessStatus::Normal
    }

    fn latency(state: &SonderDsp) -> u32 {
        state.engine.latency_samples()
    }

    fn editor(params: Arc<SonderParams>) -> Box<dyn Editor> {
        editor::build(params)
    }
}

truce::plugin! {
    logic: Sonder,
    params: SonderParams,
}

truce::enable_rt_paranoid!();

/// Protocol specs mirrored by this adapter, in host order: the three
/// globals, then each band's six fields.
#[must_use]
pub fn mirrored_specs() -> Vec<&'static mastering_protocol::ParamSpec> {
    ParamId::all().map(ParamId::spec).collect()
}

/// Schema version written into the host state.
pub const STATE_SCHEMA_VERSION: u32 = PARAM_SCHEMA_VERSION;
