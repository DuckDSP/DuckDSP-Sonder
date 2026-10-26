//! Plugin adapter for the phase 0 prototype.
//!
//! Responsibilities, and nothing else:
//! - declare host parameters (must match `mastering-protocol`, checked
//!   by tests);
//! - copy host buffers into preallocated stereo scratch, hand them to
//!   `mastering-dsp`, copy back;
//! - forward lifecycle (sample rate, block size, latency).
//!
//! Smoothing is owned by the DSP crate (`smooth = "none"` here), so the
//! offline renderer and the plugin produce the same numbers.

use std::sync::Arc;

use mastering_dsp::{GainStage, StereoProcessor};
use mastering_protocol::{GLOBAL_BYPASS, OUTPUT_GAIN, ids};
use truce::prelude::*;
use truce_gui::IntoLayoutEditor;
use truce_gui_types::layout::{GridLayout, knob, meter, toggle, widgets};

#[derive(Params)]
pub struct ProtoParams {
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

    #[meter]
    pub meter_left: MeterSlot,

    #[meter]
    pub meter_right: MeterSlot,
}

// Host ids are declared as literals above (the derive needs literals);
// fail the build if they drift from the protocol.
const _: () = assert!(ids::OUTPUT_GAIN == 1 && ids::GLOBAL_BYPASS == 2);

use ProtoParamsParamId as P;

/// Fixed scratch size. Host blocks larger than this are processed in
/// several passes, so no allocation is ever needed in `process`.
pub const SCRATCH_FRAMES: usize = 1024;

pub struct ProtoDsp {
    stage: GainStage,
    left: Box<[f32; SCRATCH_FRAMES]>,
    right: Box<[f32; SCRATCH_FRAMES]>,
}

impl Default for ProtoDsp {
    fn default() -> Self {
        Self {
            stage: GainStage::new(),
            left: Box::new([0.0; SCRATCH_FRAMES]),
            right: Box::new([0.0; SCRATCH_FRAMES]),
        }
    }
}

pub struct MasteringProto;

impl PluginLogic for MasteringProto {
    type Params = ProtoParams;
    type DspState = ProtoDsp;

    fn reset(state: &mut ProtoDsp, params: &ProtoParams, config: &AudioConfig) {
        state
            .stage
            .prepare(config.sample_rate, config.max_block_size);
        // Start from the current host values, without a ramp.
        state
            .stage
            .snap(f64::from(params.gain.value()), params.bypass.value());
        state.stage.reset();
    }

    fn process(
        state: &mut ProtoDsp,
        params: &ProtoParams,
        buffer: &mut AudioBuffer,
        _events: &EventList,
        context: &mut ProcessContext,
    ) -> ProcessStatus {
        // Read targets once per (sub-)block: truce splits blocks at
        // sample-accurate parameter events where the format provides
        // them, and the DSP ramps per sample from here.
        state.stage.set_gain_db(f64::from(params.gain.value()));
        state.stage.set_bypass(params.bypass.value());

        let channels = buffer.channels();
        let total = buffer.num_samples();
        let mut offset = 0;
        while offset < total {
            let n = (total - offset).min(SCRATCH_FRAMES);
            let (l, r) = (&mut state.left[..n], &mut state.right[..n]);
            match channels {
                0 => return ProcessStatus::Normal,
                1 => {
                    l.copy_from_slice(&buffer.input(0)[offset..offset + n]);
                    r.copy_from_slice(l);
                }
                _ => {
                    l.copy_from_slice(&buffer.input(0)[offset..offset + n]);
                    r.copy_from_slice(&buffer.input(1)[offset..offset + n]);
                }
            }
            state.stage.process(l, r);
            buffer.output(0)[offset..offset + n].copy_from_slice(l);
            if channels > 1 {
                buffer.output(1)[offset..offset + n].copy_from_slice(r);
            }
            offset += n;
        }

        if buffer.num_output_channels() >= 1 {
            context.set_meter(P::MeterLeft, buffer.output_peak(0));
        }
        if buffer.num_output_channels() >= 2 {
            context.set_meter(P::MeterRight, buffer.output_peak(1));
        }
        ProcessStatus::Normal
    }

    fn latency(state: &ProtoDsp) -> u32 {
        state.stage.latency_samples()
    }

    fn editor(params: Arc<ProtoParams>) -> Box<dyn Editor> {
        GridLayout::build(vec![widgets(vec![
            knob(P::Gain, "Gain").at(0, 0),
            toggle(P::Bypass, "Bypass").at(1, 0),
            meter(&[P::MeterLeft, P::MeterRight], "Out")
                .at(2, 0)
                .rows(2),
        ])])
        .with_title("MASTERING PROTO")
        .with_cols(3)
        .resizable(true)
        .into_editor(&params)
    }
}

truce::plugin! {
    logic: MasteringProto,
    params: ProtoParams,
}

truce::enable_rt_paranoid!();

/// Protocol specs mirrored by this adapter, in host order.
pub const MIRRORED_SPECS: [&mastering_protocol::ParamSpec; 2] = [&OUTPUT_GAIN, &GLOBAL_BYPASS];
