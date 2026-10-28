//! The compressor in the chain (ADR 0004 É6): same output as the module
//! on its own, both orders of the pair, click-free order change, gain
//! reduction in the meters.

use mastering_dsp::limiter::latency_for;
use mastering_dsp::{Compressor, ParametricEq, StereoProcessor};
use mastering_engine::{Engine, ORDER_FADE_MS};
use mastering_protocol::{
    CHAIN_SLOTS, ChainModule, ChainOrder, CompField, CompressorSettings, EQ_BAND_COUNT,
    EngineState, EqBand, EqField, FilterType, ParamId, chain_order, set_chain_order,
};

const SR: f64 = 48_000.0;

fn signal(n: usize) -> (Vec<f32>, Vec<f32>) {
    let l = (0..n)
        .map(|i| {
            let t = i as f64 / SR;
            (0.5 * (std::f64::consts::TAU * 110.0 * t).sin()
                + 0.2 * (std::f64::consts::TAU * 2_500.0 * t).sin()) as f32
        })
        .collect();
    let r = (0..n)
        .map(|i| (0.4 * (std::f64::consts::TAU * 220.0 * i as f64 / SR).cos()) as f32)
        .collect();
    (l, r)
}

/// Compressor on and working hard, a strong EQ boost.
fn state(order: ChainOrder) -> EngineState {
    let mut s = EngineState::default();
    for (f, v) in [
        (CompField::Bypass, 0.0),
        (CompField::Threshold, -24.0),
        (CompField::Ratio, 6.0),
        (CompField::Attack, 2.0),
        (CompField::Release, 80.0),
        (CompField::Makeup, 6.0),
    ] {
        s.set(ParamId::comp(f), v);
    }
    s.set(ParamId::eq(2, EqField::Enabled), 1.0);
    s.set(
        ParamId::eq(2, EqField::Type),
        FilterType::Bell as u32 as f64,
    );
    s.set(ParamId::eq(2, EqField::Freq), 2_500.0);
    s.set(ParamId::eq(2, EqField::Gain), 12.0);
    set_chain_order(&mut s, &order.slots());
    s
}

/// Events that move the section to `order` at frame `at`: every slot,
/// one call each, as a host restoring a state would.
fn order_events(at: usize, order: ChainOrder) -> Events {
    order
        .slots()
        .iter()
        .enumerate()
        .map(|(i, m)| (at, ParamId::chain_slot(i), f64::from(*m as u8)))
        .collect()
}

fn engine(s: &EngineState) -> Engine {
    let mut e = Engine::new();
    e.prepare(SR, 4096);
    e.apply_state(s, true);
    e
}

type Events = Vec<(usize, ParamId, f64)>;

fn render(e: &mut Engine, input: &(Vec<f32>, Vec<f32>), block: usize, events: &Events) -> Vec<f32> {
    let (mut l, mut r) = input.clone();
    let n = l.len();
    let (mut pos, mut k) = (0, 0);
    while pos < n {
        while k < events.len() && events[k].0 <= pos {
            e.set_param(events[k].1, events[k].2);
            k += 1;
        }
        let stop = events.get(k).map_or(n, |ev| ev.0);
        let end = (pos + block).min(n).min(stop);
        e.process(&mut l[pos..end], &mut r[pos..end]);
        pos = end;
    }
    l.into_iter().chain(r).collect()
}

/// `x` delayed by `d` samples (same length).
fn delayed(x: Vec<f32>, d: usize) -> Vec<f32> {
    let n = x.len();
    std::iter::repeat_n(0.0, d).chain(x).take(n).collect()
}

/// The pair run by hand, module by module, then the (bypassed)
/// limiter's delay.
fn by_hand(s: &EngineState, input: &(Vec<f32>, Vec<f32>)) -> Vec<f32> {
    let mut eq = ParametricEq::new();
    eq.prepare(SR, 4096);
    let bands: [EqBand; EQ_BAND_COUNT] = std::array::from_fn(|b| EqBand::from_state(s, b));
    eq.snap(&bands, false);
    let mut c = Compressor::new();
    c.prepare(SR, 4096);
    c.snap(&CompressorSettings::from_state(s));
    let (mut l, mut r) = input.clone();
    for m in chain_order(s) {
        match m {
            ChainModule::Eq => eq.process(&mut l, &mut r),
            ChainModule::Compressor => c.process(&mut l, &mut r),
            _ => {}
        }
    }
    let d = latency_for(SR);
    delayed(l, d).into_iter().chain(delayed(r, d)).collect()
}

#[test]
fn both_orders_are_the_modules_in_that_order() {
    let input = signal(24_000);
    let mut outs = Vec::new();
    for order in ChainOrder::ALL {
        let s = state(order);
        let got = render(&mut engine(&s), &input, 512, &vec![]);
        assert!(got == by_hand(&s, &input), "{order:?}");
        outs.push(got);
    }
    assert!(outs[0] != outs[1], "the order matters with these settings");
}

fn max_step(y: &[f32]) -> f32 {
    y.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

#[test]
fn order_change_dips_for_10_ms_without_a_click() {
    let n = 48_000;
    let input = signal(n);
    let at = 20_011;
    let s = state(ChainOrder::EqThenComp);
    let change = order_events(at, ChainOrder::CompThenEq);
    let got = render(&mut engine(&s), &input, 512, &change);
    let before = render(&mut engine(&s), &input, 512, &vec![]);
    let after = render(
        &mut engine(&state(ChainOrder::CompThenEq)),
        &input,
        512,
        &vec![],
    );

    // Left channel only: the halves of the output vector. The output is
    // late by the limiter's lookahead.
    let (g, b, a) = (&got[..n], &before[..n], &after[..n]);
    let out = at + latency_for(SR);
    assert_eq!(&g[..out], &b[..out], "untouched before the change");
    let fade = (ORDER_FADE_MS / 1000.0 * SR).round() as usize;
    let bottom = out + fade - 1;
    assert_eq!(g[bottom], 0.0, "silent at the swap");
    let limit = max_step(b).max(max_step(a)) * 1.05;
    let step = max_step(&g[out - 1..out + 2 * fade + 1]);
    assert!(step <= limit, "step {step} > {limit}");
    // Half a second later (envelopes settled), the new order is running.
    let tail = n - 2_400..n;
    let dist = |x: &[f32], y: &[f32]| tail.clone().fold(0.0f32, |m, i| m.max((x[i] - y[i]).abs()));
    let (to_new, to_old) = (dist(g, a), dist(g, b));
    assert!(
        to_new < to_old * 0.05,
        "new order: {to_new} vs old {to_old}"
    );
}

#[test]
fn order_change_does_not_depend_on_block_size() {
    let input = signal(30_000);
    let s = state(ChainOrder::EqThenComp);
    use ChainOrder::{CompThenEq, EqThenComp};
    let mut events: Events = Vec::new();
    for (at, order) in [
        (3_001, CompThenEq),
        // Back again during the fade out: the swap is cancelled.
        (9_000, EqThenComp),
        (9_100, CompThenEq),
        (9_150, EqThenComp),
    ] {
        events.extend(order_events(at, order));
    }
    events.push((15_000, ParamId::comp(CompField::Bypass), 1.0));
    events.push((20_000, ParamId::comp(CompField::Bypass), 0.0));
    events.extend(order_events(25_000, CompThenEq));
    let reference = render(&mut engine(&s), &input, 1, &events);
    for block in [2, 37, 512, 4096] {
        assert!(
            render(&mut engine(&s), &input, block, &events) == reference,
            "block {block}"
        );
    }
}

#[test]
fn reset_completes_a_pending_order_change() {
    let input = signal(4_800);
    let mut e = engine(&state(ChainOrder::EqThenComp));
    for (_, id, v) in order_events(0, ChainOrder::CompThenEq) {
        e.set_param(id, v);
    }
    let _ = render(&mut e, &signal(48), 48, &vec![]);
    e.reset();
    let got = render(&mut e, &input, 512, &vec![]);
    let mut fresh = engine(&state(ChainOrder::CompThenEq));
    assert!(got == render(&mut fresh, &input, 512, &vec![]));
}

#[test]
fn gain_reduction_reaches_the_meters() {
    let input = signal(24_000);
    let mut e = engine(&state(ChainOrder::EqThenComp));
    let _ = render(&mut e, &input, 512, &vec![]);
    let gr = e.take_meters().comp_gr_db;
    assert!(gr > 3.0, "gain reduction {gr} dB");
    assert_eq!(e.take_meters().comp_gr_db, 0.0, "maximum restarts");
    let mut idle = engine(&EngineState::default());
    let _ = render(&mut idle, &input, 512, &vec![]);
    assert_eq!(idle.take_meters().comp_gr_db, 0.0);
}

/// A host may hand over slots one at a time, with duplicates on the way:
/// the engine runs the normalized order, and only the final one counts.
#[test]
fn slots_set_one_by_one_reach_the_final_order() {
    let input = signal(24_000);
    let s = state(ChainOrder::EqThenComp);
    // Compressor into slot 1 first (EQ twice nowhere, Compressor twice),
    // then EQ into slot 3: Comp, DynEQ, EQ, ...
    let mut target = s;
    target.set(ParamId::chain_slot(0), ChainModule::Compressor as u8 as f64);
    let mid = chain_order(&target);
    assert_eq!(
        &mid[..2],
        &[ChainModule::Compressor, ChainModule::DynamicEq]
    );
    target.set(ParamId::chain_slot(2), ChainModule::Eq as u8 as f64);
    let events: Events = vec![
        (
            4_000,
            ParamId::chain_slot(0),
            ChainModule::Compressor as u8 as f64,
        ),
        (4_000, ParamId::chain_slot(2), ChainModule::Eq as u8 as f64),
    ];
    let mut e = engine(&s);
    let _ = render(&mut e, &input, 512, &events);
    assert_eq!(chain_order(e.state()), chain_order(&target));
    // Long after, the output is the new order's.
    let tail = signal(9_600);
    let mut fresh = engine(&target);
    let _ = render(&mut fresh, &input, 512, &vec![]);
    assert!(render(&mut e, &tail, 512, &vec![]) == render(&mut fresh, &tail, 512, &vec![]));
    assert_eq!(CHAIN_SLOTS, 6);
}
