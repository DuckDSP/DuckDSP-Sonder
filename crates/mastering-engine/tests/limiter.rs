//! The limiter in the chain (ADR 0004 É7): constant latency, output gain
//! capped while it runs (option B), the ceiling on the engine's own
//! true-peak meter, gain reduction in the meters.

use mastering_dsp::limiter::latency_for;
use mastering_dsp::{db_to_gain, gain_to_db};
use mastering_engine::Engine;
use mastering_protocol::{EngineState, LimiterField, ParamId};

fn hot(sr: f64, n: usize) -> (Vec<f32>, Vec<f32>) {
    let mut seed = 0x9e37_79b9u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        f64::from(seed) / f64::from(u32::MAX) - 0.5
    };
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / sr;
        let a = 0.9 * (std::f64::consts::TAU * 55.0 * t).sin();
        let b = 0.7 * (std::f64::consts::TAU * 0.249 * sr * t + 0.7).sin();
        l.push((a + b + 2.0 * noise()) as f32);
        r.push((a - b + 2.0 * noise()) as f32);
    }
    (l, r)
}

fn limited(ceiling: f64) -> EngineState {
    let mut s = EngineState::default();
    s.set(ParamId::limiter(LimiterField::Bypass), 0.0);
    s.set(ParamId::limiter(LimiterField::Ceiling), ceiling);
    s
}

fn engine(sr: f64, s: &EngineState) -> Engine {
    let mut e = Engine::new();
    e.prepare(sr, 512);
    e.apply_state(s, true);
    e
}

fn run(e: &mut Engine, x: &(Vec<f32>, Vec<f32>), block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = x.clone();
    for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        e.process(a, b);
    }
    (l, r)
}

#[test]
fn latency_is_the_lookahead_at_every_rate_and_setting() {
    for sr in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
        let d = latency_for(sr) as u32;
        for s in [EngineState::default(), limited(-1.0)] {
            let mut e = engine(sr, &s);
            assert_eq!(e.latency_samples(), d);
            e.set_param(ParamId::GLOBAL_BYPASS, 1.0);
            e.set_param(ParamId::limiter(LimiterField::Bypass), 1.0);
            assert_eq!(e.latency_samples(), d);
        }
    }
}

/// The ceiling holds on the engine's output true-peak meter (the É3
/// meter), with the output gain pushed up: it is capped at 0 dB.
#[test]
fn ceiling_holds_at_the_output_meter_with_output_gain_up() {
    for sr in [44_100.0, 96_000.0] {
        for ceiling in [-1.0, -0.1] {
            let mut s = limited(ceiling);
            s.set(ParamId::OUTPUT_GAIN, 6.0);
            s.set(ParamId::limiter(LimiterField::Input), 6.0);
            let mut e = engine(sr, &s);
            let _ = run(&mut e, &hot(sr, sr as usize), 512);
            let _ = run(&mut e, &(vec![0.0; 1024], vec![0.0; 1024]), 512);
            let m = e.take_meters();
            let tp = gain_to_db(f64::from(m.out_true_peak[0].max(m.out_true_peak[1])));
            assert!(tp <= ceiling, "{sr} Hz ceiling {ceiling}: {tp} dBTP");
            assert!(tp > ceiling - 0.1, "{sr} Hz ceiling {ceiling}: {tp} dBTP");
            assert!(m.limiter_gr_db > 6.0, "{}", m.limiter_gr_db);
        }
    }
}

/// Option B: with the limiter on, a positive output gain is 0 dB; with
/// it bypassed, the gain applies again.
#[test]
fn output_gain_is_capped_only_while_the_limiter_runs() {
    let sr = 48_000.0;
    let quiet = (vec![0.01f32; 9_600], vec![0.01f32; 9_600]);
    let d = latency_for(sr);
    let level = |s: &EngineState| {
        let (l, _) = run(&mut engine(sr, s), &quiet, 512);
        gain_to_db(f64::from(*l.last().unwrap()) / 0.01)
    };
    let mut s = limited(-1.0);
    s.set(ParamId::OUTPUT_GAIN, 6.0);
    assert!(level(&s).abs() < 1e-5, "{}", level(&s));
    s.set(ParamId::OUTPUT_GAIN, -4.0);
    assert!((level(&s) + 4.0).abs() < 1e-5);
    s.set(ParamId::limiter(LimiterField::Bypass), 1.0);
    s.set(ParamId::OUTPUT_GAIN, 6.0);
    assert!((level(&s) - 6.0).abs() < 1e-5);

    // Switching the limiter on while running ramps the gain down to 0 dB.
    let mut e = engine(sr, &s);
    let _ = run(&mut e, &quiet, 512);
    e.set_param(ParamId::limiter(LimiterField::Bypass), 0.0);
    let (l, _) = run(&mut e, &quiet, 512);
    let last = gain_to_db(f64::from(*l.last().unwrap()) / 0.01);
    assert!(last.abs() < 1e-5, "{last}");
    assert!(l[d..].windows(2).all(|w| w[1] <= w[0]), "monotonic ramp");
    assert!(f64::from(l[0]) > 0.01 * db_to_gain(5.9));
}

#[test]
fn limiter_gain_reduction_reaches_the_meters() {
    let sr = 48_000.0;
    let mut e = engine(sr, &limited(-1.0));
    let _ = run(&mut e, &hot(sr, 9_600), 512);
    assert!(e.take_meters().limiter_gr_db > 3.0);
    assert_eq!(e.take_meters().limiter_gr_db, 0.0, "maximum restarts");
    let mut idle = engine(sr, &EngineState::default());
    let _ = run(&mut idle, &hot(sr, 9_600), 512);
    assert_eq!(idle.take_meters().limiter_gr_db, 0.0);
}

/// The global bypass's dry path is delayed like the chain: toggling it
/// with every module transparent changes nothing, bit for bit.
#[test]
fn global_bypass_dry_path_is_aligned_with_the_chain() {
    let sr = 48_000.0;
    let x = hot(sr, 20_000);
    let mut e = engine(sr, &EngineState::default());
    let (mut l, mut r) = x.clone();
    for (k, (a, b)) in l.chunks_mut(500).zip(r.chunks_mut(500)).enumerate() {
        e.set_param(ParamId::GLOBAL_BYPASS, (k % 2) as f64);
        e.process(a, b);
    }
    let d = latency_for(sr);
    assert!(l[..d].iter().all(|&v| v == 0.0));
    assert!(l[d..] == x.0[..x.0.len() - d]);
    assert!(r[d..] == x.1[..x.1.len() - d]);
}
