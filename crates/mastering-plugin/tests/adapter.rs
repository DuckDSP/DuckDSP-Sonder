//! Adapter tests: protocol conformance, host-facing invariants and
//! numerical equivalence with the framework-free DSP path.

use std::time::Duration;

use mastering_dsp::{GainStage, StereoProcessor};
use mastering_plugin::{MIRRORED_SPECS, Plugin, SCRATCH_FRAMES};
use mastering_protocol::{ParamKind, Taper};
use truce_core::export::PluginExport;
use truce_params::{ParamFlags, ParamRange, Params};
use truce_test::{InputSource, driver};

const SR: f64 = 48_000.0;

#[test]
fn host_params_match_protocol() {
    let plugin = Plugin::create();
    let infos = plugin.params().param_infos();
    // Until step 6 of ADR 0002 the adapter only exposes the phase 0
    // parameters; they must stay first, with unchanged ids.
    assert_eq!(infos.len(), MIRRORED_SPECS.len());
    for (spec, proto) in MIRRORED_SPECS.iter().zip(mastering_protocol::ALL_PARAMS) {
        assert_eq!(*spec, proto);
    }
    for (info, spec) in infos.iter().zip(MIRRORED_SPECS) {
        assert_eq!(info.id, spec.host_id, "{}", spec.key);
        assert_eq!(info.name, spec.name, "{}", spec.key);
        assert!(
            (info.default_plain - spec.kind.default_plain()).abs() < 1e-12,
            "{}",
            spec.key
        );
        match spec.kind {
            ParamKind::Float {
                min,
                max,
                taper: Taper::Linear,
                ..
            } => match info.range {
                ParamRange::Linear { min: a, max: b } => {
                    assert_eq!((a, b), (min, max), "{}", spec.key);
                }
                ref other => panic!("{}: unexpected range {other:?}", spec.key),
            },
            ParamKind::Bool { .. } => {}
            ref other => panic!("{}: kind {other:?} not mirrored yet", spec.key),
        }
        assert!(info.flags.contains(ParamFlags::AUTOMATABLE), "{}", spec.key);
    }
    let bypass = infos
        .iter()
        .find(|i| i.id == mastering_protocol::GLOBAL_BYPASS.host_id)
        .unwrap();
    assert!(
        bypass.flags.contains(ParamFlags::IS_BYPASS),
        "host bypass maps to our crossfade"
    );
}

#[test]
fn framework_invariants() {
    truce_test::assert_valid_info::<Plugin>();
    truce_test::assert_bus_config_effect::<Plugin>();
    truce_test::assert_param_defaults_match::<Plugin>();
    truce_test::assert_param_normalized_clamped::<Plugin>();
    truce_test::assert_param_normalized_roundtrip::<Plugin>();
    truce_test::assert_no_duplicate_param_ids::<Plugin>();
    truce_test::assert_au_type_codes_ascii::<Plugin>();
    truce_test::assert_fourcc_roundtrip::<Plugin>();
}

#[test]
fn state_save_restore() {
    truce_test::assert_state_round_trip::<Plugin>();
    truce_test::assert_corrupt_state_no_crash::<Plugin>();
    truce_test::assert_empty_state_no_crash::<Plugin>();
}

#[test]
fn editor_open_close_repeatedly() {
    truce_test::assert_has_editor::<Plugin>();
    for _ in 0..20 {
        truce_test::assert_editor_lifecycle::<Plugin>();
    }
    truce_test::assert_editor_size_consistent::<Plugin>();
}

fn test_signal(n: usize) -> Vec<Vec<f32>> {
    let l = (0..n)
        .map(|i| (0.6 * (std::f64::consts::TAU * 997.0 * i as f64 / SR).sin()) as f32)
        .collect();
    let r = (0..n)
        .map(|i| (0.3 * (std::f64::consts::TAU * 3001.0 * i as f64 / SR).sin()) as f32)
        .collect();
    vec![l, r]
}

/// Reference: the same DSP driven directly, parameters set at the same
/// sample positions as the plugin run.
fn reference(input: &[Vec<f32>], changes: &[(usize, f64)]) -> Vec<Vec<f32>> {
    let mut g = GainStage::new();
    g.prepare(SR, 4096);
    let (mut l, mut r) = (input[0].clone(), input[1].clone());
    let mut bounds: Vec<usize> = changes.iter().map(|c| c.0).collect();
    bounds.push(l.len());
    for (i, &(at, db)) in changes.iter().enumerate() {
        g.set_gain_db(db);
        let end = bounds[i + 1];
        g.process(&mut l[at..end], &mut r[at..end]);
    }
    vec![l, r]
}

#[test]
#[allow(clippy::needless_range_loop)]
fn plugin_output_equals_offline_dsp() {
    let spec = &mastering_protocol::OUTPUT_GAIN;
    // Changes on block boundaries of every tested size, so the
    // comparison isolates the adapter from host event timing.
    let changes = [(0usize, 0.0), (8192, -6.0), (16384, 9.5), (24576, -24.0)];
    let frames = 32768;
    let input = test_signal(frames);
    let expected = reference(&input, &changes);

    for block in [64usize, 256, 512, SCRATCH_FRAMES, 2048, 4096] {
        let result = driver!(Plugin)
            .sample_rate(SR)
            .channels(2)
            .block_size(block)
            .duration(Duration::from_secs_f64(frames as f64 / SR))
            .input(InputSource::Buffer(input.clone()))
            .script(|s| {
                let mut pos = 0;
                for &(at, db) in &changes {
                    s.wait_samples(at - pos);
                    pos = at;
                    // truce-driver 6.3.0 documents `set_param` as
                    // normalized, but the value is applied with
                    // `set_plain` (see chunked_process.rs). Pass plain.
                    s.set_param(spec.host_id, db);
                }
            })
            .run();
        assert_eq!(result.output.len(), 2);
        for ch in 0..2 {
            let got = &result.output[ch][..frames];
            let max_err = got
                .iter()
                .zip(&expected[ch])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            // Normalized <-> plain conversion is the only extra step.
            assert!(
                max_err <= 1e-6,
                "block {block} ch {ch}: max error {max_err}"
            );
        }
    }
}

#[cfg(feature = "rt-paranoid")]
mod realtime {
    use super::*;

    #[test]
    fn process_allocates_nothing() {
        truce_test::assert_realtime_clean(|| {
            driver!(Plugin)
                .duration(Duration::from_millis(200))
                .block_size(4096)
                .input(InputSource::Constant(0.25))
                .script(|s| {
                    s.set_param(1u32, 0.9);
                    s.wait_ms(50);
                    s.set_param(2u32, 1.0);
                    s.wait_ms(50);
                    s.set_param(2u32, 0.0);
                    s.set_param(1u32, 0.1);
                    s.wait_ms(50);
                })
                .run()
        });
    }

    fn glue(smoke: impl FnOnce() -> u32) -> u32 {
        let prev = truce::rt::check_dealloc();
        truce::rt::set_check_dealloc(true);
        let n = smoke();
        truce::rt::set_check_dealloc(prev);
        n
    }

    #[cfg(feature = "clap")]
    #[test]
    fn clap_wrapper_glue_allocates_nothing() {
        assert_eq!(glue(truce_clap::rt_paranoid_smoke::<Plugin>), 0);
    }

    #[cfg(feature = "vst3")]
    #[test]
    fn vst3_wrapper_glue_allocates_nothing() {
        assert_eq!(glue(truce_vst3::rt_paranoid_smoke::<Plugin>), 0);
    }

    #[cfg(feature = "au")]
    #[test]
    fn au_wrapper_glue_allocates_nothing() {
        assert_eq!(glue(truce_au::rt_paranoid_smoke::<Plugin>), 0);
    }
}
