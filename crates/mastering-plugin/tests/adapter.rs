//! Adapter tests: protocol conformance, host-facing invariants and
//! numerical equivalence with the framework-free offline path.

use std::time::Duration;

use mastering_plugin::{Plugin, SCRATCH_FRAMES, STATE_SCHEMA_VERSION, mirrored_specs};
use mastering_protocol::{
    ALL_PARAMS, EngineState, EqField, FilterType, PARAM_COUNT, PARAM_SCHEMA_VERSION, ParamId,
    ParamKind, Slope, Taper,
};
use mastering_renderer::{AutomationPoint, RenderOptions, StereoAudio, render};
use truce_core::events::{Event, EventBody, EventList};
use truce_core::export::PluginExport;
use truce_core::plugin::PluginRuntime;
use truce_params::{ParamFlags, ParamRange, Params};
use truce_test::{InputSource, driver};

const SR: f64 = 48_000.0;

#[test]
fn host_params_match_protocol() {
    let plugin = Plugin::create();
    let all = plugin.params().param_infos();
    // The retired schema 3 order stays declared, hidden, for migration
    // only (ADR 0006 §3.1).
    let legacy = &mastering_protocol::LEGACY_CHAIN_ORDER;
    let old = all
        .iter()
        .find(|i| i.id == legacy.host_id)
        .expect("chain.order declared");
    assert!(old.flags.contains(ParamFlags::HIDDEN));
    assert!(!old.flags.contains(ParamFlags::AUTOMATABLE));
    assert_eq!(old.name, legacy.name);
    let infos: Vec<_> = all.iter().filter(|i| i.id != legacy.host_id).collect();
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
        assert_eq!(
            info.flags.contains(ParamFlags::AUTOMATABLE),
            spec.automatable,
            "{}",
            spec.key
        );
        // Non-automatable parameters are set by Sonder's own UI only.
        assert_eq!(
            info.flags.contains(ParamFlags::HIDDEN),
            !spec.automatable,
            "{}",
            spec.key
        );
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
        Plugin::create().params().schema_version.get(),
        PARAM_SCHEMA_VERSION,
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

/// Host-side state of a phase 1 project: the 51 phase 1 ids and the
/// persisted schema version 2, exactly as phase 1 wrote it.
fn phase1_state(output_gain: f64) -> Vec<u8> {
    let ids: Vec<u32> = ParamId::all()
        .map(|id| id.spec())
        .filter(|s| s.since <= 2)
        .map(|s| s.host_id)
        .collect();
    assert_eq!(ids.len(), 51);
    let values: Vec<f64> = ids
        .iter()
        .map(|&id| {
            if id == mastering_protocol::OUTPUT_GAIN.host_id {
                output_gain
            } else {
                mastering_protocol::find_by_host_id(id)
                    .unwrap()
                    .kind
                    .default_plain()
            }
        })
        .collect();
    // Persist blob: entry count, then key / length / value (phase 1
    // wrote `schema_version` as a u32).
    let mut persist = Vec::new();
    persist.extend_from_slice(&1u32.to_le_bytes());
    let key = b"schema_version";
    persist.extend_from_slice(&(key.len() as u32).to_le_bytes());
    persist.extend_from_slice(key);
    persist.extend_from_slice(&4u32.to_le_bytes());
    persist.extend_from_slice(&2u32.to_le_bytes());
    truce_core::state::serialize_state(
        truce_core::state::hash_plugin_id(Plugin::info().clap_id),
        &ids,
        &values,
        &[],
        &persist,
    )
}

/// A state as a schema 3 build wrote it: every v3 parameter at its
/// default except the compressor (on) and `chain.order`.
fn phase3_state_without_order() -> Vec<u8> {
    phase3_state_with(None)
}

fn phase3_state(chain_order: f64) -> Vec<u8> {
    phase3_state_with(Some(chain_order))
}

fn phase3_state_with(chain_order: Option<f64>) -> Vec<u8> {
    use mastering_protocol::CompField;
    let mut ids: Vec<u32> = ParamId::all()
        .map(|id| id.spec())
        .filter(|s| s.since <= 3)
        .map(|s| s.host_id)
        .collect();
    if chain_order.is_some() {
        ids.push(mastering_protocol::LEGACY_CHAIN_ORDER.host_id);
    }
    let comp = ParamId::comp(CompField::Bypass).spec().host_id;
    let values: Vec<f64> = ids
        .iter()
        .map(|&id| {
            if id == mastering_protocol::LEGACY_CHAIN_ORDER.host_id {
                chain_order.unwrap()
            } else if id == comp {
                0.0
            } else {
                mastering_protocol::find_by_host_id(id)
                    .unwrap()
                    .kind
                    .default_plain()
            }
        })
        .collect();
    let mut persist = Vec::new();
    persist.extend_from_slice(&1u32.to_le_bytes());
    let key = b"schema_version";
    persist.extend_from_slice(&(key.len() as u32).to_le_bytes());
    persist.extend_from_slice(key);
    persist.extend_from_slice(&8u32.to_le_bytes());
    persist.extend_from_slice(&3u32.to_le_bytes());
    persist.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
    truce_core::state::serialize_state(
        truce_core::state::hash_plugin_id(Plugin::info().clap_id),
        &ids,
        &values,
        &[],
        &persist,
    )
}

/// ADR 0006 §3.1: a schema 3 project's `chain.order` becomes the slots,
/// whatever the instance held before the load; the retired parameter
/// goes back to 0 once read, so an older project loaded next does not
/// pick it up.
#[test]
fn phase3_chain_order_migrates_to_slots() {
    use mastering_protocol::{ChainModule, ChainOrder, CompField, chain_order};

    for (legacy, want) in [(1.0, ChainOrder::CompThenEq), (0.0, ChainOrder::EqThenComp)] {
        let mut plugin = Plugin::create();
        let params = plugin.params();
        // The instance had another order before the load.
        params.set_plain(
            ParamId::chain_slot(0).spec().host_id,
            ChainModule::Imager as u8 as f64,
        );
        params.set_plain(ParamId::chain_slot(4).spec().host_id, 0.0);
        truce_core::state::restore_plugin(&mut plugin, &phase3_state(legacy))
            .expect("phase 3 state loads");
        let params = plugin.params();
        assert_eq!(params.schema_version.get(), 3);
        assert!(params.migrate_loaded_state(&EventList::default()));
        let state = params.to_state();
        assert_eq!(chain_order(&state), want.slots(), "chain.order {legacy}");
        assert!(mastering_protocol::slots_are_unique(&state));
        assert_eq!(
            state.get(ParamId::comp(CompField::Bypass)),
            0.0,
            "v3 values kept"
        );
        assert_eq!(
            params.get_plain(mastering_protocol::LEGACY_CHAIN_ORDER.host_id),
            Some(0.0),
            "back to its default once read"
        );
        // A schema 3 state without id 3, loaded next, gets the default
        // order rather than the value the previous load left.
        truce_core::state::restore_plugin(&mut plugin, &phase3_state_without_order()).unwrap();
        assert!(plugin.params().migrate_loaded_state(&EventList::default()));
        assert_eq!(
            chain_order(&plugin.params().to_state()),
            ChainModule::CANONICAL
        );
        // A phase 1 project loaded next gets the default order.
        truce_core::state::restore_plugin(&mut plugin, &phase1_state(0.0)).unwrap();
        assert!(plugin.params().migrate_loaded_state(&EventList::default()));
        assert_eq!(
            chain_order(&plugin.params().to_state()),
            ChainModule::CANONICAL
        );
    }
}

/// ADR 0004 §3.1 (B1): truce leaves ids absent from a loaded state at
/// their current value. A phase 1 project loaded into an instance whose
/// compressor and limiter are on must turn them off, and every other
/// phase 2 parameter must go back to its default.
#[test]
fn phase1_state_turns_new_modules_off() {
    use mastering_protocol::{CompField, LimiterField};

    let mut plugin = Plugin::create();
    let params = plugin.params();
    // A user setting on the instance before the load.
    for (id, v) in [
        (ParamId::comp(CompField::Bypass), 0.0),
        (ParamId::comp(CompField::Ratio), 6.0),
        (ParamId::limiter(LimiterField::Bypass), 0.0),
        (ParamId::limiter(LimiterField::Ceiling), -3.0),
        (ParamId::chain_slot(0), 4.0),
        (ParamId::chain_slot(4), 0.0),
    ] {
        params.set_plain(id.spec().host_id, v);
    }

    truce_core::state::restore_plugin(&mut plugin, &phase1_state(-4.0))
        .expect("phase 1 state loads");
    let params = plugin.params();
    // Values are restored, the version is the one phase 1 wrote, and the
    // reset is still pending (it runs on the next audio block).
    assert_eq!(params.schema_version.get(), 2);
    assert!((params.to_state().get(ParamId::OUTPUT_GAIN) + 4.0).abs() < 1e-6);

    assert!(params.migrate_loaded_state(&EventList::default()));
    assert_eq!(params.schema_version.get(), PARAM_SCHEMA_VERSION);
    let state = params.to_state();
    for id in ParamId::added_after(2) {
        assert_eq!(
            state.get(id),
            id.spec().kind.default_plain(),
            "{}",
            id.spec().key
        );
    }
    assert!((state.get(ParamId::OUTPUT_GAIN) + 4.0).abs() < 1e-6);
    // Only once.
    assert!(!params.migrate_loaded_state(&EventList::default()));

    // A current-version state keeps its phase 2 values.
    params.set_plain(ParamId::comp(CompField::Bypass).spec().host_id, 0.0);
    let saved = truce_core::state::snapshot_plugin(&plugin);
    let mut other = Plugin::create();
    truce_core::state::restore_plugin(&mut other, &saved).unwrap();
    assert!(!other.params().migrate_loaded_state(&EventList::default()));
    assert_eq!(
        other
            .params()
            .to_state()
            .get(ParamId::comp(CompField::Bypass)),
        0.0
    );
}

/// The reset happens in `process`, before the block is rendered: a
/// phase 1 project sounds like phase 1 from its first block.
#[test]
fn process_applies_the_pending_reset() {
    use mastering_protocol::LimiterField;

    let input = test_signal(8192);
    let limiter = ParamId::limiter(LimiterField::Bypass).spec().host_id;
    let result = driver!(Plugin)
        .sample_rate(SR)
        .channels(2)
        .block_size(512)
        .duration(Duration::from_secs_f64(8192.0 / SR))
        .input(InputSource::Buffer(input.clone()))
        .state_blob(phase1_state(-6.0))
        // Runs after the load, before the first block: the limiter is on
        // and the loaded version (2) is still pending.
        .setup(move |p, _| p.params().set_plain(limiter, 0.0))
        .run();
    let params = result.plugin.params();
    assert_eq!(params.schema_version.get(), PARAM_SCHEMA_VERSION);
    assert_eq!(
        params
            .to_state()
            .get(ParamId::limiter(LimiterField::Bypass)),
        1.0
    );
    let want = offline(&input, &[(0, ParamId::OUTPUT_GAIN, -6.0)]);
    let got: Vec<Vec<f32>> = result.output.iter().map(|c| c[..8192].to_vec()).collect();
    assert!(max_error(&got, &want) < 1e-6);
}

/// Host automation delivered in the first block after the load wins
/// over the reset: truce applies a sub-block's events before `process`,
/// so the reset replays them (coordinator review of É2, condition b).
#[test]
fn automation_in_the_first_block_survives_the_reset() {
    use mastering_protocol::{CompField, LimiterField};

    let comp = ParamId::comp(CompField::Bypass).spec().host_id;
    let ratio = ParamId::comp(CompField::Ratio).spec().host_id;
    let result = driver!(Plugin)
        .sample_rate(SR)
        .channels(2)
        .block_size(512)
        .duration(Duration::from_secs_f64(2048.0 / SR))
        .input(InputSource::Buffer(test_signal(2048)))
        .state_blob(phase1_state(0.0))
        .script(|s| {
            // Offsets 0 and 10: both land in the first sub-block
            // (min_subblock_samples = 32), applied before the reset runs.
            s.set_param(comp, 0.0);
            s.wait_samples(10);
            s.set_param(ratio, 8.0);
        })
        .run();
    let state = result.plugin.params().to_state();
    assert_eq!(state.get(ParamId::comp(CompField::Bypass)), 0.0);
    assert_eq!(state.get(ParamId::comp(CompField::Ratio)), 8.0);
    // Parameters without automation were reset.
    assert_eq!(state.get(ParamId::limiter(LimiterField::Bypass)), 1.0);
    assert_eq!(
        result.plugin.params().schema_version.get(),
        PARAM_SCHEMA_VERSION
    );
}

/// The reset replays the events it is given, in order, after the
/// defaults; and runs once per load (compare-exchange on the version).
#[test]
fn reset_replays_events_and_runs_once() {
    use mastering_protocol::CompField;

    let plugin = Plugin::create();
    let params = plugin.params();
    let ratio = ParamId::comp(CompField::Ratio).spec().host_id;
    let mut events = EventList::with_capacity(4);
    events.push(Event::new(
        0,
        EventBody::ParamChange {
            id: ratio,
            value: 4.0,
        },
    ));
    events.push(Event::new(
        3,
        EventBody::ParamChange {
            id: ratio,
            value: 5.0,
        },
    ));

    params.schema_version.set(2);
    params.set_plain(ratio, 9.0);
    assert!(params.migrate_loaded_state(&events));
    assert_eq!(params.to_state().get(ParamId::comp(CompField::Ratio)), 5.0);
    // Claimed: the next block does nothing, even with events.
    params.set_plain(ratio, 7.0);
    assert!(!params.migrate_loaded_state(&events));
    assert_eq!(params.to_state().get(ParamId::comp(CompField::Ratio)), 7.0);
    // A new load of an old project resets again.
    params.schema_version.set(1);
    assert!(params.migrate_loaded_state(&EventList::default()));
    assert_eq!(
        params.to_state().get(ParamId::comp(CompField::Ratio)),
        ParamId::comp(CompField::Ratio).spec().kind.default_plain()
    );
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
    offline_at(input, changes, SR)
}

fn offline_at(input: &[Vec<f32>], changes: &[(usize, ParamId, f64)], sr: f64) -> StereoAudio {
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
        sr,
        &state,
        &RenderOptions {
            block_size: 4096,
            automation,
            // The plugin's output is late by the latency it reports: the
            // test host does not compensate.
            compensate_latency: false,
        },
    )
}

/// Run the plugin through the truce driver with `changes` scripted at
/// their sample positions, one host block of `block` frames at a time.
fn run_plugin(
    input: &[Vec<f32>],
    block: usize,
    changes: &[(usize, ParamId, f64)],
) -> Vec<Vec<f32>> {
    run_plugin_at(input, block, changes, SR)
}

fn run_plugin_at(
    input: &[Vec<f32>],
    block: usize,
    changes: &[(usize, ParamId, f64)],
    sr: f64,
) -> Vec<Vec<f32>> {
    let frames = input[0].len();
    let result = driver!(Plugin)
        .sample_rate(sr)
        .channels(2)
        .block_size(block)
        .duration(Duration::from_secs_f64(frames as f64 / sr))
        .input(InputSource::Buffer(input.to_vec()))
        .script(|s| {
            let mut pos = 0;
            for &(at, id, plain) in changes {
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
    result
        .output
        .into_iter()
        .map(|ch| ch[..frames].to_vec())
        .collect()
}

fn max_error(got: &[Vec<f32>], want: &StereoAudio) -> f32 {
    [&want.left, &want.right]
        .into_iter()
        .zip(got)
        .flat_map(|(w, g)| g.iter().zip(w.iter()).map(|(a, b)| (a - b).abs()))
        .fold(0.0f32, f32::max)
}

/// Where truce actually applies each change. Its chunker splits a host
/// block at a parameter event, except when the event lies less than
/// `min_subblock_samples` after the start of the current sub-block:
/// then it is applied at that sub-block's start, up to
/// `min_subblock_samples - 1` frames early (truce-core 6.3.0,
/// `chunked_process.rs`). ADR 0002 §3.5 documents this.
fn as_applied(
    changes: &[(usize, ParamId, f64)],
    block: usize,
    min_sub: usize,
) -> Vec<(usize, ParamId, f64)> {
    let mut out = Vec::with_capacity(changes.len());
    let mut sub_start = 0;
    for &(at, id, plain) in changes {
        let host_block = at - at % block;
        if host_block > sub_start {
            sub_start = host_block;
        }
        if at >= sub_start + min_sub {
            sub_start = at;
        }
        out.push((sub_start, id, plain));
    }
    out
}

#[test]
fn plugin_output_equals_offline_render() {
    // Changes on multiples of every block size: no coalescing, so the
    // plugin must match the offline render exactly.
    let changes = busy_changes();
    let input = test_signal(32_768);
    let expected = offline(&input, &changes);
    for block in [64usize, 256, 512, SCRATCH_FRAMES, 2048, 4096] {
        let err = max_error(&run_plugin(&input, block, &changes), &expected);
        // Normalized <-> plain conversion is the only extra step.
        assert!(err <= 1e-6, "block {block}: max error {err}");
    }
}

/// Every phase 2 module running: EQ, compressor and limiter (hot input,
/// so it limits), with changes on the 4096 grid to their bypasses, the
/// order of the pair, the 8x detection, the ceiling and an output gain
/// above 0 dB (capped while the limiter runs, option B).
fn busy_changes_v3() -> Vec<(usize, ParamId, f64)> {
    use mastering_protocol::{CompField, LimiterField};
    let mut c = busy_changes();
    c.retain(|&(at, ..)| at == 0);
    c.extend([
        (0, ParamId::comp(CompField::Bypass), 0.0),
        (0, ParamId::comp(CompField::Threshold), -24.0),
        (0, ParamId::comp(CompField::Ratio), 4.0),
        (0, ParamId::comp(CompField::Makeup), 6.0),
        (0, ParamId::limiter(LimiterField::Bypass), 0.0),
        (0, ParamId::limiter(LimiterField::Input), 9.0),
        (4096, ParamId::OUTPUT_GAIN, 4.0),
        (8192, ParamId::limiter(LimiterField::TpOversampling), 1.0),
        (12_288, ParamId::chain_slot(0), 2.0),
        (12_288, ParamId::chain_slot(2), 0.0),
        (16_384, ParamId::limiter(LimiterField::Ceiling), -3.0),
        (20_480, ParamId::comp(CompField::Bypass), 1.0),
        (24_576, ParamId::limiter(LimiterField::Bypass), 1.0),
        (28_672, ParamId::limiter(LimiterField::Bypass), 0.0),
        (32_768, ParamId::GLOBAL_BYPASS, 1.0),
        (36_864, ParamId::GLOBAL_BYPASS, 0.0),
    ]);
    c
}

/// ADR 0004 É8: with the real phase 2 modules running, the plugin still
/// equals the offline render (latency included: neither compensates), at
/// 44.1 and 96 kHz.
#[test]
fn plugin_with_every_module_equals_offline_render() {
    let changes = busy_changes_v3();
    let input = test_signal(40_960);
    for sr in [44_100.0, 96_000.0] {
        let expected = offline_at(&input, &changes, sr);
        // The limiter does limit: the reference is not the dry input.
        let peak = expected.left[..20_000]
            .iter()
            .fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak < 0.95, "{sr} Hz: peak {peak}");
        for block in [64usize, 512, SCRATCH_FRAMES, 4096] {
            let err = max_error(&run_plugin_at(&input, block, &changes, sr), &expected);
            assert!(err <= 1e-6, "{sr} Hz block {block}: max error {err}");
        }
    }
}

/// The same with the changes off the block grid: each one applies where
/// truce's chunker puts it (`as_applied`), modules running or not.
#[test]
fn every_module_follows_the_documented_schedule_off_grid() {
    let changes: Vec<(usize, ParamId, f64)> = busy_changes_v3()
        .into_iter()
        .map(|(at, id, v)| (if at == 0 { 0 } else { at - 4096 + 1_234 }, id, v))
        .collect();
    let min_sub = Plugin::info().automation.min_subblock_samples as usize;
    let input = test_signal(40_960);
    for sr in [44_100.0, 96_000.0] {
        for block in [64usize, 512, 4096] {
            let got = run_plugin_at(&input, block, &changes, sr);
            let schedule = as_applied(&changes, block, min_sub);
            let err = max_error(&got, &offline_at(&input, &schedule, sr));
            assert!(err <= 1e-6, "{sr} Hz block {block}: max error {err}");
        }
    }
}

/// Changes off the block grid. The plugin applies each one where
/// truce's chunker puts it (`as_applied`), and matches the offline
/// render of that schedule; against the exact schedule it differs.
#[test]
fn unaligned_changes_follow_the_documented_schedule() {
    let changes: Vec<(usize, ParamId, f64)> = busy_changes()
        .into_iter()
        .map(|(at, id, v)| match at {
            0 => (0, id, v),
            8192 => (5001, id, v),
            16384 => (9999, id, v),
            _ => (13_333, id, v),
        })
        .collect();
    let min_sub = Plugin::info().automation.min_subblock_samples as usize;
    assert_eq!(min_sub, 32, "ADR 0002 §3.5 documents truce's default");
    let input = test_signal(24_576);
    let exact = offline(&input, &changes);
    let mut some_block_moved = false;
    for block in [64usize, 256, 512, SCRATCH_FRAMES, 2048, 4096] {
        let got = run_plugin(&input, block, &changes);
        let schedule = as_applied(&changes, block, min_sub);
        let err = max_error(&got, &offline(&input, &schedule));
        assert!(err <= 1e-6, "block {block}: max error {err}");
        for (&(at, ..), &(applied, ..)) in changes.iter().zip(&schedule) {
            assert!(applied <= at && at - applied < min_sub, "block {block}");
        }
        some_block_moved |= schedule != changes && max_error(&got, &exact) > 1e-4;
    }
    assert!(some_block_moved, "the test must exercise coalescing");
}

/// Mono in, stereo out is not a declared layout, but if a host hands
/// it over, both outputs carry the processed mono signal, and every
/// output is written for the other widths too.
#[test]
fn every_output_channel_is_written() {
    use mastering_plugin::{Sonder, SonderDsp, SonderParams};
    use truce::prelude::{AudioConfig, EventList, PluginLogic, ProcessContext, TransportInfo};
    use truce_core::buffer::AudioBuffer;

    let n = 3_000; // more than one scratch pass
    let mono: Vec<f32> = test_signal(n).swap_remove(0);
    for (ins, outs) in [(1usize, 1usize), (1, 2), (2, 2), (2, 1)] {
        let params = SonderParams::default();
        params.set_plain(ParamId::OUTPUT_GAIN.spec().host_id, -6.0);
        let mut dsp = SonderDsp::default();
        Sonder::reset(&mut dsp, &params, &AudioConfig::new(SR, 512));

        let inputs: Vec<&[f32]> = (0..ins).map(|_| mono.as_slice()).collect();
        let mut out_store = vec![vec![f32::NAN; n]; outs];
        let mut outputs: Vec<&mut [f32]> = out_store.iter_mut().map(Vec::as_mut_slice).collect();
        let mut buffer = AudioBuffer::from_slices_checked(&inputs, &mut outputs, n);
        let transport = TransportInfo::default();
        let mut out_events = EventList::default();
        let mut ctx = ProcessContext::new(&transport, SR, n, &mut out_events);
        Sonder::process(
            &mut dsp,
            &params,
            &mut buffer,
            &EventList::default(),
            &mut ctx,
        );

        let gain = 10f32.powf(-6.0 / 20.0);
        // Late by the reported latency (the limiter's lookahead).
        let d = mastering_dsp::limiter::latency_for(SR);
        let late: Vec<f32> = std::iter::repeat_n(0.0, d)
            .chain(mono.iter().copied())
            .take(n)
            .collect();
        for (ch, out) in out_store.iter().enumerate() {
            for (i, (&y, &x)) in out.iter().zip(&late).enumerate() {
                assert!(
                    (y - x * gain).abs() < 1e-5,
                    "{ins} in / {outs} out, ch {ch}, frame {i}: {y} vs {}",
                    x * gain
                );
            }
        }
    }
}

/// Gain in dB of a steady sine at `freq` through the plugin, with the
/// first band set by the host. `normalized` picks the host path: the
/// normalized value (CLAP/VST3 style, `set_normalized`) or the plain
/// value in a timed event (AU style, `set_plain`).
fn band1_gain_db(kind: FilterType, slope: Slope, cutoff: f64, freq: f64, normalized: bool) -> f64 {
    let n = 24_000;
    let sig: Vec<f32> = (0..n)
        .map(|i| (0.5 * (std::f64::consts::TAU * freq * i as f64 / SR).sin()) as f32)
        .collect();
    let settings = [
        (ParamId::eq(0, EqField::Enabled), 1.0),
        (ParamId::eq(0, EqField::Type), kind as u32 as f64),
        (ParamId::eq(0, EqField::Freq), cutoff),
        (ParamId::eq(0, EqField::Slope), slope as u32 as f64),
    ];
    let mut d = driver!(Plugin)
        .sample_rate(SR)
        .channels(2)
        .block_size(512)
        .duration(Duration::from_secs_f64(n as f64 / SR))
        .input(InputSource::Buffer(vec![sig.clone(), sig]));
    if normalized {
        for (id, plain) in settings {
            d = d.set_param(id.spec().host_id, id.spec().kind.normalize(plain));
        }
    } else {
        d = d.script(|s| {
            for (id, plain) in settings {
                s.set_param(id.spec().host_id, plain);
            }
        });
    }
    let out = &d.run().output[0][n / 2..n];
    let rms = (out.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / out.len() as f64).sqrt();
    20.0 * (rms * std::f64::consts::SQRT_2 / 0.5).log10()
}

/// End to end, from the host value to the output: a cut filter set by
/// the host is -3 dB at the frequency the host shows, on both host
/// paths, and passes / stops an octave away as its slope says.
#[test]
fn host_cutoff_is_the_audible_cutoff() {
    for normalized in [true, false] {
        for cutoff in [100.0, 1_000.0, 3_000.0, 8_000.0] {
            for (kind, pass, stop) in [
                (FilterType::HighPass, cutoff * 4.0, cutoff / 2.0),
                (FilterType::LowPass, cutoff / 4.0, cutoff * 2.0),
            ] {
                let at = band1_gain_db(kind, Slope::Db24, cutoff, cutoff, normalized);
                assert!(
                    (at + 3.01).abs() < 0.1,
                    "{kind:?} {cutoff} Hz (normalized: {normalized}): {at:.2} dB at cutoff"
                );
                let passed = band1_gain_db(kind, Slope::Db24, cutoff, pass, normalized);
                assert!(
                    passed > -0.2,
                    "{kind:?} {cutoff} Hz: {passed:.2} dB in the passband"
                );
                if cutoff > 3_000.0 {
                    // Near Nyquist the bilinear transform steepens the
                    // stopband; the cutoff check above still holds.
                    continue;
                }
                let stopped = band1_gain_db(kind, Slope::Db24, cutoff, stop, normalized);
                assert!(
                    (-26.0..-22.0).contains(&stopped),
                    "{kind:?} {cutoff} Hz: {stopped:.2} dB an octave into the stopband"
                );
            }
        }
    }
}

/// Audio → editor (ADR 0004 §3.3): meters are published and the
/// sample rate is known whether or not an editor is open; the sample
/// rings are written only while one draws.
#[test]
fn rings_are_written_only_while_an_editor_draws() {
    let run = |editor: bool| {
        driver!(Plugin)
            .sample_rate(SR)
            .channels(2)
            .block_size(512)
            .duration(Duration::from_millis(500))
            .input(InputSource::Buffer(test_signal(24_000)))
            .setup(move |p, _| {
                if editor {
                    // One frame drawn: the rings stay fed for a second.
                    p.params().analysis.heartbeat();
                }
            })
            .run()
    };
    let closed = run(false);
    let a = &closed.plugin.params().analysis;
    assert_eq!((a.pre.written(), a.post.written()), (0, 0));
    assert_eq!(a.sample_rate.load(), SR);
    let m = a.meters.take();
    assert!((m.in_peak[0] - 0.6).abs() < 1e-3, "{:?}", m.in_peak);
    assert!(m.out_peak[0] > 0.0 && m.out_true_peak[0] >= m.out_peak[0]);
    assert!(m.momentary_lufs.is_finite());

    let open = run(true);
    let a = &open.plugin.params().analysis;
    assert_eq!(a.pre.written(), 24_000);
    assert_eq!(a.post.written(), 24_000);
    // The "after" ring holds the output.
    let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
    assert!(matches!(
        a.post.read_latest(&mut l, &mut r),
        mastering_analysis::share::ReadResult::Ok { end: 24_000 }
    ));
    assert_eq!(l[..], open.output[0][24_000 - 512..24_000]);
}

/// A full state queued by the bridge (ADR 0007, É3): every parameter set
/// to a value away from its default, as `(host id, plain)`.
fn bridge_full_state() -> Vec<(u32, f64)> {
    ParamId::all()
        .enumerate()
        .map(|(i, id)| {
            let spec = id.spec();
            let (lo, hi) = spec.kind.bounds();
            let t = ((i * 53) % 100) as f64 / 99.0;
            (spec.host_id, spec.kind.sanitize(lo + (hi - lo) * t))
        })
        .collect()
}

/// Changes queued by the bridge reach the parameters within a few
/// blocks (64 per block), and the bridge then reads them back.
#[test]
fn bridge_changes_reach_the_parameters() {
    let changes = bridge_full_state();
    let queued = changes.clone();
    let result = driver!(Plugin)
        .sample_rate(SR)
        .channels(2)
        .block_size(512)
        .duration(Duration::from_secs_f64(8192.0 / SR))
        .input(InputSource::Constant(0.25))
        .setup(move |p, _| {
            p.params().bridge.queue(&queued).unwrap();
        })
        .run();
    let params = result.plugin.params();
    let state = params.to_state();
    let seen = params.bridge.current_state();
    for (host_id, v) in changes {
        let id = ParamId::from_host_id(host_id).unwrap();
        assert!(
            (state.get(id) - v).abs() < 1e-6,
            "{}: {} != {v}",
            id.spec().key,
            state.get(id)
        );
        assert_eq!(seen.get(id), state.get(id), "{}", id.spec().key);
    }
}

/// Once an agent said hello, the bridge records the chain's input and
/// output (É4): the rings hold exactly what the plugin read and wrote.
#[test]
fn bridge_capture_records_input_and_output() {
    use mastering_analysis::share::ReadResult;

    let n = 8192;
    let input = test_signal(n);
    let result = driver!(Plugin)
        .sample_rate(SR)
        .channels(2)
        .block_size(512)
        .duration(Duration::from_secs_f64(n as f64 / SR))
        .input(InputSource::Buffer(input.clone()))
        .setup(|p, _| {
            p.params().bridge.enable_capture();
        })
        .run();
    let rings = result.plugin.params().bridge.capture().unwrap();
    let k = 4096;
    let (mut l, mut r) = (vec![0f32; k], vec![0f32; k]);
    assert!(matches!(
        rings.output.read_latest(&mut l, &mut r),
        ReadResult::Ok { .. }
    ));
    assert_eq!(l[..], result.output[0][n - k..n]);
    assert_eq!(r[..], result.output[1][n - k..n]);
    assert!(matches!(
        rings.input.read_latest(&mut l, &mut r),
        ReadResult::Ok { .. }
    ));
    assert_eq!(l[..], input[0][n - k..n]);
    assert_eq!(r[..], input[1][n - k..n]);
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

    /// The bridge's drain (ADR 0007, É3): a full state queued, handed
    /// to the parameters and emitted to the host over several blocks,
    /// without allocating or locking.
    #[test]
    fn bridge_drain_allocates_nothing() {
        let queued = bridge_full_state();
        truce_test::assert_realtime_clean(|| {
            driver!(Plugin)
                .sample_rate(SR)
                .channels(2)
                .block_size(256)
                .duration(Duration::from_secs_f64(4096.0 / SR))
                .input(InputSource::Constant(0.25))
                .setup(move |p, _| {
                    // Capture on too: both rings written each block.
                    p.params().bridge.enable_capture();
                    p.params().bridge.queue(&queued).unwrap();
                })
                .run()
        });
    }

    /// The reference player (É8): a track handed over and listened to,
    /// crossfaded in, all on the audio thread without allocating.
    #[test]
    fn reference_listening_allocates_nothing() {
        let path = std::env::temp_dir().join(format!("sonder-rt-ref-{}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..88_200i32 {
            w.write_sample(((i % 200) * 100 - 10_000) as i16).unwrap();
        }
        w.finalize().unwrap();
        truce_test::assert_realtime_clean(|| {
            driver!(Plugin)
                .sample_rate(SR)
                .channels(2)
                .block_size(256)
                .duration(Duration::from_secs_f64(8192.0 / SR))
                .input(InputSource::Constant(0.25))
                .setup(move |p, _| {
                    let r = &p.params().bridge.reference;
                    r.load_now(&path, SR).unwrap();
                    r.set_listening(true);
                })
                .run()
        });
    }

    /// The migration path (ADR 0004 §3.1, amendment É2): a phase 1
    /// state loaded, its reset and the replay of automation received in
    /// the first block all run on the audio thread without allocating
    /// or locking.
    #[test]
    fn migration_with_first_block_automation_allocates_nothing() {
        use mastering_protocol::CompField;

        let comp = ParamId::comp(CompField::Bypass).spec().host_id;
        let ratio = ParamId::comp(CompField::Ratio).spec().host_id;
        let result = truce_test::assert_realtime_clean(|| {
            driver!(Plugin)
                .sample_rate(SR)
                .channels(2)
                .block_size(512)
                .duration(Duration::from_secs_f64(2048.0 / SR))
                .input(InputSource::Constant(0.25))
                .state_blob(phase1_state(-3.0))
                .script(|s| {
                    s.set_param(comp, 0.0);
                    s.wait_samples(10);
                    s.set_param(ratio, 8.0);
                })
                .run()
        });
        // The path under audit did run: reset done, automation kept.
        let params = result.plugin.params();
        assert_eq!(params.schema_version.get(), PARAM_SCHEMA_VERSION);
        assert_eq!(params.to_state().get(ParamId::comp(CompField::Ratio)), 8.0);
    }

    /// With an editor drawing: both rings written, meters published, the
    /// integrated-loudness reset handled, all on the audio thread
    /// without allocating or locking.
    #[test]
    fn analysis_feed_with_the_editor_open_allocates_nothing() {
        let result = truce_test::assert_realtime_clean(|| {
            driver!(Plugin)
                .sample_rate(SR)
                .channels(2)
                .block_size(4096)
                .duration(Duration::from_millis(600))
                .input(InputSource::Constant(0.25))
                .setup(|p, _| {
                    let a = &p.params().analysis;
                    a.heartbeat();
                    a.commands.request_reset_integrated();
                })
                .run()
        });
        let a = &result.plugin.params().analysis;
        assert!(a.pre.written() > 0 && a.post.written() > 0);
        assert!(a.meters.take().in_peak[0] > 0.0);
    }

    /// UI-thread access for the editor stand-in below: plain values
    /// straight from the parameters, edits written like the host would.
    struct Direct(std::sync::Arc<mastering_plugin::SonderParams>);

    impl mastering_ui::ParamAccess for Direct {
        fn get_plain(&self, id: ParamId) -> f64 {
            self.0.to_state().get(id)
        }
        fn begin_edit(&self, _: ParamId) {}
        fn set_plain(&self, id: ParamId, plain: f64) {
            self.0.set_plain(id.spec().host_id, plain);
        }
        fn end_edit(&self, _: ParamId) {}
        fn request_resize(&self, _: u32, _: u32) -> bool {
            false
        }
    }

    /// É10: the real editor drawing frames on its own thread (reading
    /// the rings and meters, writing parameters, changing pages) while
    /// the audio thread processes: the audio side still allocates and
    /// locks nothing.
    #[test]
    fn audio_with_the_editor_drawing_allocates_nothing() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let frames = std::sync::Arc::new(AtomicU32::new(0));
        let (stop_ui, frames_ui, frames_wait) = (stop.clone(), frames.clone(), frames.clone());
        // Frames drawn when audio starts and when it ends.
        let at_start = std::sync::Arc::new(AtomicU32::new(0));
        let at_end = std::sync::Arc::new(AtomicU32::new(0));
        let (start_w, end_w, frames_end) = (at_start.clone(), at_end.clone(), frames.clone());
        let ui = std::sync::Arc::new(std::sync::Mutex::new(None));
        let ui_slot = ui.clone();
        let result = truce_test::assert_realtime_clean(move || {
            let r = driver!(Plugin)
                .sample_rate(SR)
                .channels(2)
                .block_size(512)
                .duration(Duration::from_secs(60))
                .input(InputSource::Constant(0.5))
                .setup(move |p, _| {
                    let params = truce_core::export::PluginExport::params_arc(p);
                    let handle = std::thread::spawn(move || {
                        let ctx = egui::Context::default();
                        // The editor's fonts (Inter Medium titles): without
                        // them the first title panics this thread.
                        mastering_ui::theme::apply(&ctx, truce_font::JETBRAINS_MONO);
                        let mut st = mastering_ui::UiState::default();
                        let mut reader = mastering_ui::AnalysisReader::new(params.analysis.clone());
                        let host = Direct(params.clone());
                        let mut t = 0.0;
                        while !stop_ui.load(Ordering::Relaxed) {
                            t += 1.0 / 60.0;
                            let n = frames_ui.fetch_add(1, Ordering::Relaxed);
                            st.page = mastering_ui::Page::ALL
                                [(n as usize / 10) % mastering_ui::Page::ALL.len()];
                            mastering_ui::ParamAccess::set_plain(
                                &host,
                                ParamId::OUTPUT_GAIN,
                                f64::from(n % 7) - 3.0,
                            );
                            let view = reader.frame(t);
                            let input = egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(1100.0, 660.0),
                                )),
                                time: Some(t),
                                ..Default::default()
                            };
                            let _ = ctx
                                .run_ui(input, |ui| mastering_ui::draw(ui, &host, &view, &mut st));
                            if st.take_meter_reset() {
                                reader.reset();
                            }
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                    });
                    *ui_slot.lock().unwrap() = Some(handle);
                    // Audio starts once the editor is drawing, and runs
                    // long enough (offline, faster than real time) for
                    // frames to land in the middle of it.
                    // Bounded: an editor thread that died or never got
                    // scheduled fails the test instead of hanging CI.
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                    while frames_wait.load(Ordering::Relaxed) < 5 {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "the editor thread drew {} frames in 30 s",
                            frames_wait.load(Ordering::Relaxed)
                        );
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    start_w.store(frames_wait.load(Ordering::Relaxed), Ordering::Relaxed);
                })
                .run();
            end_w.store(frames_end.load(Ordering::Relaxed), Ordering::Relaxed);
            r
        });
        stop.store(true, Ordering::Relaxed);
        if let Some(h) = ui.lock().unwrap().take() {
            h.join().expect("editor thread");
        }
        // Frames drawn while audio was processing, not before or after.
        let during = at_end.load(Ordering::Relaxed) - at_start.load(Ordering::Relaxed);
        assert!(
            during >= 20,
            "the editor drew {during} frames during the audio"
        );
        let a = &result.plugin.params().analysis;
        assert!(
            a.pre.written() > 0,
            "the rings were fed: the editor's heartbeat reached the audio side"
        );
    }

    /// The compressor and the limiter running and limiting (8x detection
    /// switched on and off, the limiter bypassed and woken up, which
    /// replays its delay line) at 96 kHz: nothing allocates or locks.
    #[test]
    fn dynamics_running_allocate_nothing() {
        use mastering_protocol::{CompField, LimiterField};

        let id = |p: ParamId| p.spec().host_id;
        truce_test::assert_realtime_clean(|| {
            driver!(Plugin)
                .sample_rate(96_000.0)
                .channels(2)
                .block_size(512)
                .duration(Duration::from_millis(400))
                .input(InputSource::Constant(0.9))
                .script(|s| {
                    s.set_param(id(ParamId::comp(CompField::Bypass)), 0.0);
                    s.set_param(id(ParamId::limiter(LimiterField::Bypass)), 0.0);
                    s.set_param(id(ParamId::limiter(LimiterField::Input)), 12.0);
                    s.wait_ms(50);
                    s.set_param(id(ParamId::limiter(LimiterField::TpOversampling)), 1.0);
                    s.wait_ms(50);
                    s.set_param(id(ParamId::limiter(LimiterField::Bypass)), 1.0);
                    s.wait_ms(50);
                    s.set_param(id(ParamId::limiter(LimiterField::Bypass)), 0.0);
                    s.wait_ms(50);
                    s.set_param(id(ParamId::chain_slot(0)), 2.0);
                    s.set_param(id(ParamId::chain_slot(2)), 0.0);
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

/// The latency reported to the host is the limiter's lookahead at the
/// host's rate, whatever the parameters (ADR 0004 É7).
#[test]
fn reported_latency_is_the_lookahead() {
    use mastering_plugin::{Sonder, SonderDsp, SonderParams};
    use mastering_protocol::LimiterField;
    use truce::prelude::{AudioConfig, PluginLogic};

    let d = |sr: f64| mastering_dsp::limiter::latency_for(sr) as u32;
    for sr in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let params = SonderParams::default();
        let mut dsp = SonderDsp::default();
        Sonder::reset(&mut dsp, &params, &AudioConfig::new(sr, 512));
        // At the first prepare, before any process: what the AU wrapper
        // caches for the host when it initializes (truce-au `cb_reset`).
        assert_eq!(Sonder::latency(&dsp), d(sr), "{sr} Hz");
        params.set_plain(ParamId::limiter(LimiterField::Bypass).spec().host_id, 0.0);
        Sonder::reset(&mut dsp, &params, &AudioConfig::new(sr, 512));
        assert_eq!(Sonder::latency(&dsp), d(sr), "{sr} Hz, limiter on");
    }

    // Before any prepare (the AU wrapper's `cb_create` seed): the engine
    // starts prepared for 48 kHz.
    assert_eq!(Sonder::latency(&SonderDsp::default()), d(48_000.0));

    // One instance moved between rates, as a host does: the latency
    // follows each prepare.
    let params = SonderParams::default();
    let mut dsp = SonderDsp::default();
    for sr in [44_100.0, 96_000.0, 44_100.0, 192_000.0] {
        Sonder::reset(&mut dsp, &params, &AudioConfig::new(sr, 256));
        assert_eq!(Sonder::latency(&dsp), d(sr), "{sr} Hz");
    }
}

/// Through the host driver at 44.1 and 96 kHz: the output is late by
/// exactly the latency the plugin reports, limiter running or not.
#[test]
fn output_is_late_by_the_reported_latency() {
    use mastering_protocol::LimiterField;

    for sr in [44_100.0, 96_000.0] {
        for limiter_on in [false, true] {
            let mut x = vec![0.0f32; 4096];
            x[1000] = 0.5;
            let changes = if limiter_on {
                vec![(0, ParamId::limiter(LimiterField::Bypass), 0.0)]
            } else {
                vec![]
            };
            let out = run_plugin_at(&[x.clone(), x], 512, &changes, sr);
            let at = out[0]
                .iter()
                .position(|&v| v != 0.0)
                .expect("impulse comes out");
            let d = mastering_dsp::limiter::latency_for(sr);
            assert_eq!(at, 1000 + d, "{sr} Hz, limiter {limiter_on}");
            assert_eq!(out[0][at], 0.5);
        }
    }
}

/// É10: the editor zoom is saved with the project, and a project
/// written before it (version only) opens at 100 %, whatever the
/// instance had.
#[test]
fn editor_zoom_is_saved_with_the_state() {
    let plugin = Plugin::create();
    assert_eq!(plugin.params().schema_version.ui_scale(), 1.0);
    plugin.params().schema_version.set_ui_scale(1.5);
    let saved = truce_core::state::snapshot_plugin(&plugin);

    let mut other = Plugin::create();
    truce_core::state::restore_plugin(&mut other, &saved).expect("state loads");
    assert_eq!(other.params().schema_version.ui_scale(), 1.5);

    // Into an instance at 150 %: the old state brings it back to 100 %.
    truce_core::state::restore_plugin(&mut other, &phase1_state(0.0)).expect("phase 1 state loads");
    assert_eq!(other.params().schema_version.ui_scale(), 1.0);

    // A corrupt zoom reads as 100 %.
    other.params().schema_version.set_ui_scale(f32::NAN);
    assert_eq!(other.params().schema_version.ui_scale(), 1.0);
    other.params().schema_version.set_ui_scale(-2.0);
    assert_eq!(other.params().schema_version.ui_scale(), 1.0);
}

/// Phase 5 É7: the user's agent control switch is saved with the
/// project; a new instance and a project written before É7 have it off.
#[test]
fn agent_control_is_saved_with_the_state() {
    let plugin = Plugin::create();
    assert!(!plugin.params().bridge.agent_control(), "off by default");
    plugin.params().bridge.set_agent_control(true);
    let saved = truce_core::state::snapshot_plugin(&plugin);

    let mut other = Plugin::create();
    truce_core::state::restore_plugin(&mut other, &saved).expect("state loads");
    assert!(other.params().bridge.agent_control());

    let mut old = Plugin::create();
    truce_core::state::restore_plugin(&mut old, &phase1_state(0.0)).expect("phase 1 state loads");
    assert!(!old.params().bridge.agent_control());
}

/// Snapshots A–D (ADR 0009) are saved with the session state; a project
/// written before them has none.
#[test]
fn snapshots_are_saved_with_the_state() {
    use mastering_protocol::SnapshotBank;
    let plugin = Plugin::create();
    assert!(plugin.params().snapshots.get().is_none());
    let mut b = EngineState::default();
    b.set(ParamId::OUTPUT_GAIN, -3.0);
    let bank = SnapshotBank {
        active: 1,
        slots: [Some(EngineState::default()), Some(b), None, Some(b)],
    };
    plugin.params().snapshots.set(bank);
    let saved = truce_core::state::snapshot_plugin(&plugin);

    let mut other = Plugin::create();
    truce_core::state::restore_plugin(&mut other, &saved).expect("state loads");
    assert_eq!(other.params().snapshots.get(), Some(bank));
    other.params().start_bridge();
    assert_eq!(other.params().bridge.snapshot(), 1, "the agent reads B");

    let mut old = Plugin::create();
    truce_core::state::restore_plugin(&mut old, &phase1_state(0.0)).expect("phase 1 state loads");
    assert!(old.params().snapshots.get().is_none());
}
