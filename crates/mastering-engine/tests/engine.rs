//! Engine behaviour: defaults, global bypass, block-size independence,
//! state application, sanitizing.

use mastering_dsp::db_to_gain;
use mastering_dsp::limiter::latency_for;
use mastering_engine::Engine;
use mastering_protocol::{EngineState, EqField, FilterType, ParamId, Slope};

const SR: f64 = 48_000.0;

/// Deterministic test signal (two sines plus a little noise).
fn signal(n: usize) -> (Vec<f32>, Vec<f32>) {
    let mut seed = 0x1234_5678u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        f64::from(seed) / f64::from(u32::MAX) - 0.5
    };
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / SR;
        let a = 0.3 * (2.0 * std::f64::consts::PI * 110.0 * t).sin();
        let b = 0.2 * (2.0 * std::f64::consts::PI * 3_000.0 * t).sin();
        l.push((a + b + 0.01 * noise()) as f32);
        r.push((a - b + 0.01 * noise()) as f32);
    }
    (l, r)
}

/// A setting that touches every module.
fn busy_state() -> EngineState {
    let mut s = EngineState::default();
    let set = |s: &mut EngineState, b, f, v: f64| s.set(ParamId::eq(b, f), v);
    set(&mut s, 0, EqField::Enabled, 1.0);
    set(&mut s, 0, EqField::Type, FilterType::HighPass as u32 as f64);
    set(&mut s, 0, EqField::Freq, 40.0);
    set(&mut s, 0, EqField::Slope, Slope::Db24 as u32 as f64);
    set(&mut s, 3, EqField::Enabled, 1.0);
    set(&mut s, 3, EqField::Gain, 4.5);
    set(&mut s, 3, EqField::Q, 2.0);
    set(&mut s, 7, EqField::Enabled, 1.0);
    set(
        &mut s,
        7,
        EqField::Type,
        FilterType::HighShelf as u32 as f64,
    );
    set(&mut s, 7, EqField::Gain, -3.0);
    s.set(ParamId::OUTPUT_GAIN, -2.0);
    s
}

/// Parameter changes at fixed sample positions.
type Events = Vec<(usize, ParamId, f64)>;

fn automation() -> Events {
    vec![
        (1_000, ParamId::eq(3, EqField::Freq), 2_500.0),
        (
            5_000,
            ParamId::eq(0, EqField::Slope),
            Slope::Db48 as u32 as f64,
        ),
        (9_000, ParamId::EQ_BYPASS, 1.0),
        (12_000, ParamId::OUTPUT_GAIN, 3.0),
        (15_000, ParamId::GLOBAL_BYPASS, 1.0),
        (17_000, ParamId::EQ_BYPASS, 0.0),
        (20_000, ParamId::GLOBAL_BYPASS, 0.0),
        (23_000, ParamId::eq(5, EqField::Enabled), 1.0),
    ]
}

/// `input` as one vector (left then right), each channel delayed by the
/// chain latency: what a chain that does nothing outputs.
fn delayed(input: &(Vec<f32>, Vec<f32>)) -> Vec<f32> {
    let d = latency_for(SR);
    let ch = |x: &Vec<f32>| -> Vec<f32> {
        std::iter::repeat_n(0.0, d)
            .chain(x.iter().copied())
            .take(x.len())
            .collect()
    };
    ch(&input.0).into_iter().chain(ch(&input.1)).collect()
}

/// Render `input` with blocks of `block`, splitting at event positions
/// as the plugin adapter and renderer do.
fn render(e: &mut Engine, input: &(Vec<f32>, Vec<f32>), block: usize, events: &Events) -> Vec<f32> {
    let (mut l, mut r) = input.clone();
    let n = l.len();
    let mut pos = 0;
    let mut ev = events.iter().peekable();
    while pos < n {
        while let Some(&&(at, id, v)) = ev.peek() {
            if at > pos {
                break;
            }
            e.set_param(id, v);
            ev.next();
        }
        let next_event = ev.peek().map_or(n, |&&(at, _, _)| at);
        let end = (pos + block).min(n).min(next_event);
        e.process(&mut l[pos..end], &mut r[pos..end]);
        pos = end;
    }
    l.into_iter().chain(r).collect()
}

fn engine_with(state: &EngineState, max_block: usize) -> Engine {
    let mut e = Engine::new();
    e.prepare(SR, max_block);
    e.apply_state(state, true);
    e
}

#[test]
fn defaults_pass_through_bit_exact() {
    let input = signal(10_000);
    let mut e = engine_with(&EngineState::default(), 512);
    let out = render(&mut e, &input, 512, &vec![]);
    assert_eq!(out, delayed(&input));
    assert_eq!(e.latency_samples() as usize, latency_for(SR));
}

#[test]
fn bypass_plays_the_input_level_by_default() {
    assert_eq!(
        EngineState::default().get(ParamId::GLOBAL_BYPASS_MATCH),
        0.0
    );
}

#[test]
fn global_bypass_outputs_exact_input() {
    let input = signal(20_000);
    let mut s = busy_state();
    s.set(ParamId::GLOBAL_BYPASS, 1.0);
    s.set(ParamId::GLOBAL_BYPASS_MATCH, 0.0);
    let mut e = engine_with(&s, 256);
    let out = render(&mut e, &input, 256, &vec![]);
    assert_eq!(out, delayed(&input));
}

/// Mean square over the second half of a rendered channel.
fn tail_ms(x: &[f32]) -> f64 {
    let t = &x[x.len() / 2..];
    t.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / t.len() as f64
}

#[test]
fn level_match_brings_the_chain_down_to_the_input_loudness() {
    // Chain at +9 dB with the match on: the chain comes out at the input
    // level (within 0.5 dB); bypassed, the input exactly.
    let n = 4 * 48_000;
    let input = signal(n);
    let mut s = EngineState::default();
    s.set(ParamId::OUTPUT_GAIN, 9.0);
    s.set(ParamId::GLOBAL_BYPASS_MATCH, 1.0);
    let mut e = engine_with(&s, 512);
    let matched = render(&mut e, &input, 512, &vec![]);
    let diff_db = 10.0 * (tail_ms(&matched[..n]) / tail_ms(&input.0)).log10();
    assert!(diff_db.abs() < 0.5, "matched level off by {diff_db} dB");
    assert!(
        (e.bypass_match_db() + 9.0).abs() < 0.5,
        "{}",
        e.bypass_match_db()
    );
    assert!((f64::from(e.take_meters().bypass_match_db) + 9.0).abs() < 0.5);
    s.set(ParamId::GLOBAL_BYPASS, 1.0);
    let bypassed = render(&mut engine_with(&s, 512), &input, 512, &vec![]);
    assert_eq!(bypassed, delayed(&input));
    // Off: the chain at its own level.
    e.set_param(ParamId::GLOBAL_BYPASS_MATCH, 0.0);
    assert_eq!(e.bypass_match_db(), 0.0);
}

#[test]
fn meters_and_master_ignore_the_level_match_and_the_bypass() {
    // Chain at -9 dB: whatever the user hears (bypassed, or matched), the
    // meters and the master copy describe the processed master.
    let input = signal(48_000);
    let mut s = EngineState::default();
    s.set(ParamId::OUTPUT_GAIN, -9.0);
    let mut plain = engine_with(&s, 512);
    let processed = render(&mut plain, &input, 512, &vec![]);
    let want = plain.take_meters().out_peak;
    for (bypass, matched) in [(1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
        s.set(ParamId::GLOBAL_BYPASS, bypass);
        s.set(ParamId::GLOBAL_BYPASS_MATCH, matched);
        let mut e = engine_with(&s, 512);
        let (mut l, mut r) = input.clone();
        let (mut ml, mut mr) = (vec![0.0; l.len()], vec![0.0; l.len()]);
        e.process_with_master(&mut l, &mut r, &mut ml, &mut mr);
        assert_eq!(e.take_meters().out_peak, want, "{bypass} {matched}");
        let n = ml.len();
        assert!(
            ml == processed[..n] && mr == processed[n..],
            "{bypass} {matched}"
        );
    }
}

#[test]
fn level_match_never_raises_a_quieter_chain() {
    let input = signal(2 * 48_000);
    let mut s = EngineState::default();
    s.set(ParamId::OUTPUT_GAIN, -6.0);
    let plain = render(&mut engine_with(&s, 512), &input, 512, &vec![]);
    s.set(ParamId::GLOBAL_BYPASS_MATCH, 1.0);
    let mut e = engine_with(&s, 512);
    let matched = render(&mut e, &input, 512, &vec![]);
    assert_eq!(matched, plain);
    assert_eq!(e.bypass_match_db(), 0.0);
}

#[test]
fn level_match_is_independent_of_block_size() {
    let input = signal(30_000);
    let mut s = busy_state();
    s.set(ParamId::GLOBAL_BYPASS, 1.0);
    s.set(ParamId::GLOBAL_BYPASS_MATCH, 1.0);
    let events = vec![
        (9_000, ParamId::GLOBAL_BYPASS_MATCH, 0.0),
        (15_000, ParamId::GLOBAL_BYPASS_MATCH, 1.0),
        (21_000, ParamId::GLOBAL_BYPASS, 0.0),
    ];
    let reference = render(&mut engine_with(&s, 4096), &input, 4096, &events);
    for block in [1, 64, 127, 1000] {
        let out = render(&mut engine_with(&s, 4096), &input, block, &events);
        assert!(out == reference, "block {block} differs");
    }
}

#[test]
fn level_match_holds_its_gain_through_silence() {
    let n = 2 * 48_000;
    let (mut l, mut r) = signal(n);
    for x in l[n / 2..].iter_mut().chain(r[n / 2..].iter_mut()) {
        *x = 0.0;
    }
    let mut s = EngineState::default();
    s.set(ParamId::OUTPUT_GAIN, 6.0);
    s.set(ParamId::GLOBAL_BYPASS_MATCH, 1.0);
    let mut e = engine_with(&s, 512);
    let out = render(&mut e, &(l, r), 512, &vec![]);
    assert!(out.iter().all(|x| x.is_finite()));
    assert!(
        (e.bypass_match_db() + 6.0).abs() < 0.5,
        "{}",
        e.bypass_match_db()
    );
}

#[test]
fn output_is_independent_of_block_size() {
    let input = signal(30_000);
    let events = automation();
    let reference = render(&mut engine_with(&busy_state(), 4096), &input, 4096, &events);
    for block in [1, 2, 64, 127, 512, 1000] {
        let out = render(
            &mut engine_with(&busy_state(), 4096),
            &input,
            block,
            &events,
        );
        assert!(out == reference, "block {block} differs");
    }
    // Blocks longer than max_block_size are chunked, not refused.
    let out = render(&mut engine_with(&busy_state(), 64), &input, 4096, &events);
    assert!(out == reference, "chunked processing differs");
}

#[test]
fn global_bypass_toggle_is_click_free() {
    // Steady 1 kHz sine, chain at +12 dB: toggling global bypass must
    // ramp, never jump by more than the signal slope plus the ramp step.
    let n = 20_000;
    let x: Vec<f32> = (0..n)
        .map(|i| (0.25 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / SR).sin()) as f32)
        .collect();
    let mut s = EngineState::default();
    s.set(ParamId::OUTPUT_GAIN, 12.0);
    let mut e = engine_with(&s, 512);
    let events = vec![
        (8_000, ParamId::GLOBAL_BYPASS, 1.0),
        (14_000, ParamId::GLOBAL_BYPASS, 0.0),
    ];
    let out = render(&mut e, &(x.clone(), x), 512, &events);
    let left = &out[..n];
    let k = db_to_gain(12.0);
    // Largest sample-to-sample step of the sine at the highest gain.
    let max_step = 0.25 * k * 2.0 * std::f64::consts::PI * 1000.0 / SR;
    for w in left.windows(2) {
        let d = f64::from((w[1] - w[0]).abs());
        assert!(d <= max_step * 1.05, "jump {d} > {max_step}");
    }
}

#[test]
fn set_param_and_apply_state_agree() {
    let input = signal(12_000);
    let target = busy_state();

    let mut a = engine_with(&EngineState::default(), 512);
    for id in ParamId::all() {
        let v = target.get(id);
        if v != EngineState::default().get(id) {
            a.set_param(id, v);
        }
    }
    let mut b = engine_with(&EngineState::default(), 512);
    b.apply_state(&target, false);

    assert_eq!(a.state(), b.state());
    assert_eq!(b.state(), &target);
    assert!(render(&mut a, &input, 512, &vec![]) == render(&mut b, &input, 512, &vec![]));
}

#[test]
fn snapped_state_has_no_ramp() {
    // Gain only: after a snap, the very first sample is already scaled.
    let mut s = EngineState::default();
    s.set(ParamId::OUTPUT_GAIN, 6.0);
    let mut e = engine_with(&EngineState::default(), 64);
    e.apply_state(&s, true);
    // The first input sample comes out after the chain latency.
    let d = latency_for(SR);
    let (mut l, mut r) = (vec![0.5f32; d + 4], vec![-0.5f32; d + 4]);
    e.process(&mut l, &mut r);
    let k = db_to_gain(6.0) as f32;
    assert_eq!(l[d..], vec![0.5 * k; 4]);
    assert_eq!(r[d..], vec![-0.5 * k; 4]);
}

#[test]
fn invalid_values_are_sanitized() {
    let mut e = Engine::new();
    e.set_param(ParamId::OUTPUT_GAIN, f64::NAN);
    assert_eq!(e.state().get(ParamId::OUTPUT_GAIN), 0.0);
    e.set_param(ParamId::OUTPUT_GAIN, 1e9);
    let (_, max) = ParamId::OUTPUT_GAIN.spec().kind.bounds();
    assert_eq!(e.state().get(ParamId::OUTPUT_GAIN), max);
    e.set_param(ParamId::eq(2, EqField::Freq), f64::INFINITY);
    assert!(e.state().get(ParamId::eq(2, EqField::Freq)).is_finite());
}

#[test]
fn non_finite_input_never_reaches_output() {
    let mut e = engine_with(&busy_state(), 128);
    let mut l = vec![0.1f32; 1000];
    let mut r = vec![0.1f32; 1000];
    l[10] = f32::NAN;
    r[20] = f32::INFINITY;
    l[500] = f32::NEG_INFINITY;
    e.process(&mut l, &mut r);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    assert_eq!(e.non_finite_samples(), 3);
}

#[test]
fn reset_keeps_parameters() {
    let mut e = engine_with(&busy_state(), 128);
    e.reset();
    assert_eq!(e.state(), &busy_state());
    // A fresh engine with the same state gives the same output after reset.
    let input = signal(4_000);
    let mut f = engine_with(&busy_state(), 128);
    let _ = render(&mut e, &signal(500), 128, &vec![]);
    e.reset();
    assert!(render(&mut e, &input, 128, &vec![]) == render(&mut f, &input, 128, &vec![]));
}

/// ADR 0004 É2, É6 and É7: with the compressor and the limiter bypassed
/// (their defaults), phase 2 settings leave the phase 1 output untouched
/// but for the constant latency, bit for bit, whatever their values (set
/// at once or changed while running).
#[test]
fn inactive_phase2_modules_leave_the_phase1_output_untouched() {
    use mastering_protocol::{CompField, LimiterField};

    let input = signal(20_000);
    let phase1 = busy_state();
    let mut phase2 = phase1;
    for (id, v) in [
        (ParamId::comp(CompField::Bypass), 1.0),
        (ParamId::comp(CompField::Threshold), -40.0),
        (ParamId::comp(CompField::Ratio), 10.0),
        (ParamId::comp(CompField::Makeup), 12.0),
        (ParamId::limiter(LimiterField::Input), 18.0),
        (ParamId::limiter(LimiterField::Ceiling), -6.0),
    ] {
        phase2.set(id, v);
    }
    let events = automation();
    let want = render(&mut engine_with(&phase1, 512), &input, 512, &events);
    let mut moving = events.clone();
    moving.push((7_000, ParamId::comp(CompField::Ratio), 2.0));
    moving.push((9_000, ParamId::limiter(LimiterField::Release), 3.0));
    moving.push((11_000, ParamId::limiter(LimiterField::TpOversampling), 1.0));
    moving.sort_by_key(|e| e.0);
    let mut e = engine_with(&phase2, 512);
    assert_eq!(render(&mut e, &input, 512, &moving), want);
    assert_eq!(e.latency_samples() as usize, latency_for(SR));
    assert_eq!(e.state().get(ParamId::comp(CompField::Ratio)), 2.0);
}

/// ADR 0006 É3: with every band off (the default), dynamic EQ settings
/// leave the output untouched, bit for bit; with bands on, the module
/// runs in its slot, and the output does not depend on block size.
#[test]
fn dynamic_eq_is_neutral_off_and_runs_in_its_slot() {
    use mastering_protocol::{ChainModule, DynEqField};

    let input = signal(20_000);
    let base = busy_state();
    let mut off = base;
    for b in 0..mastering_protocol::DYN_EQ_BAND_COUNT {
        off.set(ParamId::dyn_eq(b, DynEqField::Threshold), -60.0);
        off.set(ParamId::dyn_eq(b, DynEqField::Range), 12.0);
    }
    let events = automation();
    let want = render(&mut engine_with(&base, 512), &input, 512, &events);
    let mut moving = events.clone();
    moving.push((5_000, ParamId::dyn_eq(1, DynEqField::Ratio), 8.0));
    moving.push((6_000, ParamId::DYN_EQ_BYPASS, 1.0));
    moving.sort_by_key(|e| e.0);
    assert_eq!(
        render(&mut engine_with(&off, 512), &input, 512, &moving),
        want
    );

    // Band 1 cuts the 3 kHz tone when it is loud.
    let mut on = base;
    for (f, v) in [
        (DynEqField::Enabled, 1.0),
        (DynEqField::Freq, 3_000.0),
        (DynEqField::Threshold, -40.0),
        (DynEqField::Ratio, 10.0),
        (DynEqField::Range, -9.0),
    ] {
        on.set(ParamId::dyn_eq(0, f), v);
    }
    let a = render(&mut engine_with(&on, 512), &input, 1, &events);
    assert_ne!(a, want);
    assert_eq!(render(&mut engine_with(&on, 512), &input, 333, &events), a);
    // With the compressor on, moving the dynamic EQ after it (swapped
    // with the imager, last) changes the output.
    on.set(ParamId::comp(mastering_protocol::CompField::Bypass), 0.0);
    on.set(
        ParamId::comp(mastering_protocol::CompField::Threshold),
        -30.0,
    );
    let a = render(&mut engine_with(&on, 512), &input, 512, &events);
    let mut moved = on;
    moved.set(ParamId::chain_slot(1), ChainModule::Imager as u8 as f64);
    moved.set(ParamId::chain_slot(5), ChainModule::DynamicEq as u8 as f64);
    let b = render(&mut engine_with(&moved, 512), &input, 512, &events);
    assert_ne!(b, a);
}

/// ADR 0006 É4: bypassed (the default), multiband settings leave the
/// output untouched, bit for bit; switched on, the module runs in its
/// slot, and the output does not depend on block size.
#[test]
fn multiband_is_neutral_bypassed_and_runs_in_its_slot() {
    use mastering_protocol::{ChainModule, MbBandField, MbField};

    let input = signal(20_000);
    let base = busy_state();
    let mut off = base;
    off.set(ParamId::mb(MbField::BandCount), 1.0);
    off.set(ParamId::mb(MbField::Xover2), 2_000.0);
    for b in 0..mastering_protocol::MB_BANDS {
        off.set(ParamId::mb_band(b, MbBandField::Threshold), -50.0);
        off.set(ParamId::mb_band(b, MbBandField::Makeup), 6.0);
    }
    let events = automation();
    let want = render(&mut engine_with(&base, 512), &input, 512, &events);
    let mut moving = events.clone();
    moving.push((5_000, ParamId::mb_band(1, MbBandField::Ratio), 8.0));
    moving.push((6_000, ParamId::mb(MbField::Xover1), 300.0));
    moving.sort_by_key(|e| e.0);
    assert_eq!(
        render(&mut engine_with(&off, 512), &input, 512, &moving),
        want
    );

    let mut on = off;
    on.set(ParamId::mb(MbField::Bypass), 0.0);
    let a = render(&mut engine_with(&on, 512), &input, 1, &events);
    assert_ne!(a, want);
    assert_eq!(render(&mut engine_with(&on, 512), &input, 333, &events), a);
    // With the compressor on, swapping it with the multiband changes
    // the output.
    on.set(ParamId::comp(mastering_protocol::CompField::Bypass), 0.0);
    on.set(
        ParamId::comp(mastering_protocol::CompField::Threshold),
        -30.0,
    );
    let a = render(&mut engine_with(&on, 512), &input, 512, &events);
    let slots: Vec<f64> = (0..mastering_protocol::CHAIN_SLOTS)
        .map(|s| on.get(ParamId::chain_slot(s)))
        .collect();
    let mb = slots
        .iter()
        .position(|&v| v == f64::from(ChainModule::Multiband as u8))
        .unwrap();
    let comp = slots
        .iter()
        .position(|&v| v == f64::from(ChainModule::Compressor as u8))
        .unwrap();
    let mut moved = on;
    moved.set(ParamId::chain_slot(mb), slots[comp]);
    moved.set(ParamId::chain_slot(comp), slots[mb]);
    let b = render(&mut engine_with(&moved, 512), &input, 512, &events);
    assert_ne!(b, a);
}

/// ADR 0006 É5: bypassed (the default), imager settings leave the
/// output untouched, bit for bit; switched on, the module runs in its
/// slot, and the output does not depend on block size.
#[test]
fn imager_is_neutral_bypassed_and_runs_in_its_slot() {
    use mastering_protocol::{ChainModule, ImagerField};

    let input = signal(20_000);
    let base = busy_state();
    let mut off = base;
    off.set(ParamId::imager(ImagerField::Width1), 0.0);
    off.set(ParamId::imager(ImagerField::Width4), 180.0);
    off.set(ParamId::imager(ImagerField::MonoBass), 1.0);
    let events = automation();
    let want = render(&mut engine_with(&base, 512), &input, 512, &events);
    let mut moving = events.clone();
    moving.push((5_000, ParamId::imager(ImagerField::Width2), 30.0));
    moving.push((6_000, ParamId::imager(ImagerField::Xover2), 900.0));
    moving.sort_by_key(|e| e.0);
    assert_eq!(
        render(&mut engine_with(&off, 512), &input, 512, &moving),
        want
    );

    let mut on = off;
    on.set(ParamId::imager(ImagerField::Bypass), 0.0);
    let a = render(&mut engine_with(&on, 512), &input, 1, &events);
    assert_ne!(a, want);
    assert_eq!(render(&mut engine_with(&on, 512), &input, 333, &events), a);
    // With the compressor on, swapping it with the imager changes the
    // output.
    on.set(ParamId::comp(mastering_protocol::CompField::Bypass), 0.0);
    on.set(
        ParamId::comp(mastering_protocol::CompField::Threshold),
        -30.0,
    );
    let a = render(&mut engine_with(&on, 512), &input, 512, &events);
    let slots: Vec<f64> = (0..mastering_protocol::CHAIN_SLOTS)
        .map(|s| on.get(ParamId::chain_slot(s)))
        .collect();
    let pos = |m: ChainModule| slots.iter().position(|&v| v == f64::from(m as u8)).unwrap();
    let (im, comp) = (pos(ChainModule::Imager), pos(ChainModule::Compressor));
    let mut moved = on;
    moved.set(ParamId::chain_slot(im), slots[comp]);
    moved.set(ParamId::chain_slot(comp), slots[im]);
    let b = render(&mut engine_with(&moved, 512), &input, 512, &events);
    assert_ne!(b, a);
}

/// ADR 0006 É6: bypassed (the default), exciter settings leave the
/// output untouched, bit for bit, and the chain latency is unchanged;
/// switched on, the module runs in its slot, and the output does not
/// depend on block size.
#[test]
fn exciter_is_neutral_bypassed_and_runs_in_its_slot() {
    use mastering_protocol::{ChainModule, ExciterField};

    let input = signal(20_000);
    let base = busy_state();
    let mut off = base;
    off.set(ParamId::exciter(ExciterField::Drive), 20.0);
    off.set(ParamId::exciter(ExciterField::Character), 3.0);
    off.set(ParamId::exciter(ExciterField::Mix), 100.0);
    let events = automation();
    let want = render(&mut engine_with(&base, 512), &input, 512, &events);
    let mut moving = events.clone();
    moving.push((5_000, ParamId::exciter(ExciterField::Tone), 500.0));
    moving.push((6_000, ParamId::exciter(ExciterField::Oversampling), 0.0));
    moving.sort_by_key(|e| e.0);
    assert_eq!(
        render(&mut engine_with(&off, 512), &input, 512, &moving),
        want
    );

    let mut on = off;
    on.set(ParamId::exciter(ExciterField::Bypass), 0.0);
    assert_eq!(
        engine_with(&on, 512).latency_samples(),
        engine_with(&base, 512).latency_samples()
    );
    let a = render(&mut engine_with(&on, 512), &input, 1, &events);
    assert_ne!(a, want);
    assert_eq!(render(&mut engine_with(&on, 512), &input, 333, &events), a);
    // With the compressor on, swapping it with the exciter changes the
    // output.
    on.set(ParamId::comp(mastering_protocol::CompField::Bypass), 0.0);
    on.set(
        ParamId::comp(mastering_protocol::CompField::Threshold),
        -30.0,
    );
    let a = render(&mut engine_with(&on, 512), &input, 512, &events);
    let slots: Vec<f64> = (0..mastering_protocol::CHAIN_SLOTS)
        .map(|s| on.get(ParamId::chain_slot(s)))
        .collect();
    let pos = |m: ChainModule| slots.iter().position(|&v| v == f64::from(m as u8)).unwrap();
    let (ex, comp) = (pos(ChainModule::Exciter), pos(ChainModule::Compressor));
    let mut moved = on;
    moved.set(ParamId::chain_slot(ex), slots[comp]);
    moved.set(ParamId::chain_slot(comp), slots[ex]);
    let b = render(&mut engine_with(&moved, 512), &input, 512, &events);
    assert_ne!(b, a);
}
