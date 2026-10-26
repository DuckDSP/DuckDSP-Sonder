//! Adapter tests: protocol conformance, host-facing invariants and
//! numerical equivalence with the framework-free offline path.

use std::time::Duration;

use mastering_plugin::{Plugin, SCRATCH_FRAMES, STATE_SCHEMA_VERSION, mirrored_specs};
use mastering_protocol::{
    ALL_PARAMS, EngineState, EqField, FilterType, PARAM_COUNT, PARAM_SCHEMA_VERSION, ParamId,
    ParamKind, Slope, Taper,
};
use mastering_renderer::{AutomationPoint, RenderOptions, StereoAudio, render};
use truce_core::export::PluginExport;
use truce_core::plugin::PluginRuntime;
use truce_params::{ParamFlags, ParamRange, Params};
use truce_test::{InputSource, driver};

const SR: f64 = 48_000.0;

#[test]
fn host_params_match_protocol() {
    let plugin = Plugin::create();
    let infos = plugin.params().param_infos();
    let specs = mirrored_specs();
    assert_eq!(specs.len(), PARAM_COUNT);
    assert_eq!(
        infos.len(),
        PARAM_COUNT,
        "every protocol parameter is exposed"
    );
    for (spec, proto) in specs.iter().zip(ALL_PARAMS) {
        assert_eq!(**spec, *proto);
    }

    for (info, spec) in infos.iter().zip(&specs) {
        assert_eq!(info.id, spec.host_id, "{}", spec.key);
        assert_eq!(info.name, spec.name, "{}", spec.key);
        assert!(
            (info.default_plain - spec.kind.default_plain()).abs() < 1e-12,
            "{}: default {} vs {}",
            spec.key,
            info.default_plain,
            spec.kind.default_plain()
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
                ref other => panic!("{}: expected linear, got {other:?}", spec.key),
            },
            ParamKind::Float {
                min,
                max,
                taper: Taper::Log,
                ..
            } => match info.range {
                ParamRange::Logarithmic { min: a, max: b } => {
                    assert_eq!((a, b), (min, max), "{}", spec.key);
                }
                ref other => panic!("{}: expected log, got {other:?}", spec.key),
            },
            ParamKind::Bool { .. } => {}
            ParamKind::Enum { variants, .. } => match info.range {
                ParamRange::Enum { count } => {
                    assert_eq!(count, variants.len(), "{}", spec.key);
                }
                ref other => panic!("{}: expected enum, got {other:?}", spec.key),
            },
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
fn normalized_conversion_matches_protocol() {
    // The host speaks normalized; the protocol owns the mapping. Check
    // both ends agree, taper included.
    let plugin = Plugin::create();
    let params = plugin.params();
    for id in ParamId::all() {
        let spec = id.spec();
        for n in [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
            params.set_normalized(spec.host_id, n);
            let got = params.get_normalized(spec.host_id).unwrap();
            let expected = spec.kind.normalize(spec.kind.denormalize(n));
            assert!(
                (got - expected).abs() < 1e-9,
                "{} at {n}: {got} vs {expected}",
                spec.key
            );
        }
        params.set_normalized(spec.host_id, spec.kind.normalize(spec.kind.default_plain()));
    }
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
    assert_eq!(STATE_SCHEMA_VERSION, PARAM_SCHEMA_VERSION);
    assert_eq!(
        *Plugin::create().params().schema_version.read().unwrap(),
        mastering_plugin::params::SchemaVersion::default(),
        "a new instance carries the current schema version"
    );
}

#[test]
fn editor_open_close_repeatedly() {
    truce_test::assert_has_editor::<Plugin>();
    for _ in 0..20 {
        truce_test::assert_editor_lifecycle::<Plugin>();
    }
    truce_test::assert_editor_size_consistent::<Plugin>();
}

/// A phase 0 project only knew ids 1 and 2: its blob carries those two
/// values and no persisted schema version. Loading it must keep them and
/// leave every EQ parameter at its default (EQ inactive), so the project
/// sounds as it did.
#[test]
fn phase0_project_reopens_unchanged() {
    let phase0 = truce_core::state::serialize_state(
        truce_core::state::hash_plugin_id(Plugin::info().clap_id),
        &[
            mastering_protocol::OUTPUT_GAIN.host_id,
            mastering_protocol::GLOBAL_BYPASS.host_id,
        ],
        &[-7.5, 0.0],
        &[],
        &[],
    );

    let mut restored = Plugin::create();
    truce_core::state::restore_plugin(&mut restored, &phase0).expect("phase 0 state loads");
    let state = restored.params().to_state();
    assert!((state.get(ParamId::OUTPUT_GAIN) + 7.5).abs() < 1e-6);
    assert_eq!(state.get(ParamId::GLOBAL_BYPASS), 0.0);
    let defaults = EngineState::default();
    for id in ParamId::all().filter(|id| id.spec().module == mastering_protocol::ModuleId::Eq) {
        assert_eq!(state.get(id), defaults.get(id), "{}", id.spec().key);
    }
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

/// A setting that exercises every module, as plain values.
fn busy_changes() -> Vec<(usize, ParamId, f64)> {
    vec![
        (0, ParamId::eq(0, EqField::Enabled), 1.0),
        (
            0,
            ParamId::eq(0, EqField::Type),
            FilterType::HighPass as u32 as f64,
        ),
        (0, ParamId::eq(0, EqField::Freq), 45.0),
        (0, ParamId::eq(0, EqField::Slope), Slope::Db24 as u32 as f64),
        (0, ParamId::eq(4, EqField::Enabled), 1.0),
        (0, ParamId::eq(4, EqField::Gain), 5.0),
        (0, ParamId::eq(4, EqField::Q), 3.0),
        (8192, ParamId::OUTPUT_GAIN, -6.0),
        (8192, ParamId::eq(4, EqField::Freq), 2_500.0),
        (16384, ParamId::EQ_BYPASS, 1.0),
        (24576, ParamId::GLOBAL_BYPASS, 1.0),
    ]
}

/// Reference: the offline renderer, with the same changes at the same
/// sample positions.
fn offline(input: &[Vec<f32>], changes: &[(usize, ParamId, f64)]) -> StereoAudio {
    let audio = StereoAudio {
        left: input[0].clone(),
        right: input[1].clone(),
    };
    let mut state = EngineState::default();
    let mut automation = Vec::new();
    for &(at, id, plain) in changes {
        if at == 0 {
            state.set(id, plain);
        } else {
            automation.push(AutomationPoint {
                frame: at as u64,
                id,
                plain,
            });
        }
    }
    render(
        &audio,
        SR,
        &state,
        &RenderOptions {
            block_size: 4096,
            automation,
        },
    )
}

#[test]
fn plugin_output_equals_offline_render() {
    let changes = busy_changes();
    let frames = 32_768;
    let input = test_signal(frames);
    let expected = offline(&input, &changes);

    for block in [64usize, 256, 512, SCRATCH_FRAMES, 2048, 4096] {
        let result = driver!(Plugin)
            .sample_rate(SR)
            .channels(2)
            .block_size(block)
            .duration(Duration::from_secs_f64(frames as f64 / SR))
            .input(InputSource::Buffer(input.clone()))
            .script(|s| {
                let mut pos = 0;
                for &(at, id, plain) in &changes {
                    s.wait_samples(at - pos);
                    pos = at;
                    // truce-driver 6.3.0 documents `set_param` as
                    // normalized, but the value is applied with
                    // `set_plain` (see chunked_process.rs). Pass plain.
                    s.set_param(id.spec().host_id, plain);
                }
            })
            .run();
        assert_eq!(result.output.len(), 2);
        for (ch, want) in [&expected.left, &expected.right].into_iter().enumerate() {
            let got = &result.output[ch][..frames];
            let max_err = got
                .iter()
                .zip(want)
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

    /// Every parameter driven on the audio thread, across sub-blocks:
    /// the host -> engine transport must not allocate or lock.
    #[test]
    fn process_and_param_transport_allocate_nothing() {
        truce_test::assert_realtime_clean(|| {
            driver!(Plugin)
                .sample_rate(SR)
                .channels(2)
                .block_size(4096)
                .duration(Duration::from_millis(600))
                .input(InputSource::Constant(0.25))
                .script(|s| {
                    for (i, id) in ParamId::all().enumerate() {
                        let spec = id.spec();
                        let (lo, hi) = spec.kind.bounds();
                        let t = ((i * 37) % 100) as f64 / 99.0;
                        s.set_param(spec.host_id, lo + (hi - lo) * t);
                        s.wait_ms(5);
                    }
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
