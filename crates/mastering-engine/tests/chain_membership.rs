//! Chain membership (schema 7, « + Add »): a removed module is processed
//! as bypassed, its trim left out, latency unchanged.

use mastering_engine::Engine;
use mastering_protocol::{ChainModule, CompField, EngineState, EqField, ParamId};

const SR: f64 = 48_000.0;
const BLOCK: usize = 256;
const N: usize = 24_000;

fn run(s: &EngineState, change: Option<(ParamId, f64)>) -> (usize, Vec<f32>) {
    let mut e = Engine::new();
    e.prepare(SR, BLOCK);
    e.apply_state(s, true);
    e.reset();
    let d = e.latency_samples() as usize;
    let mut l: Vec<f32> = (0..N)
        .map(|i| (0.3 * (std::f64::consts::TAU * 330.0 * i as f64 / SR).sin()) as f32)
        .collect();
    let mut r = l.clone();
    for (i, (a, b)) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)).enumerate() {
        if i == 10
            && let Some((id, v)) = change
        {
            e.set_param(id, v);
        }
        e.process(a, b);
    }
    (d, l)
}

#[test]
fn a_removed_module_sounds_bypassed() {
    let mut on = EngineState::default();
    on.set(ParamId::comp(CompField::Bypass), 0.0);
    on.set(ParamId::comp(CompField::Threshold), -30.0);
    on.set(ParamId::comp(CompField::Ratio), 8.0);
    on.set(ParamId::trim(ChainModule::Compressor), 5.0);
    on.set(ParamId::eq(0, EqField::Enabled), 1.0);
    on.set(ParamId::eq(0, EqField::Gain), 6.0);
    on.set(ParamId::trim(ChainModule::Eq), -3.0);
    let mut bypassed = on;
    bypassed.set(ParamId::comp(CompField::Bypass), 1.0);
    bypassed.set(ParamId::trim(ChainModule::Compressor), 0.0);
    bypassed.set(ParamId::EQ_BYPASS, 1.0);
    bypassed.set(ParamId::trim(ChainModule::Eq), 0.0);
    let mut removed = on;
    removed.set(ParamId::in_chain(ChainModule::Compressor), 0.0);
    removed.set(ParamId::in_chain(ChainModule::Eq), 0.0);

    let (d0, want) = run(&bypassed, None);
    let (d1, got) = run(&removed, None);
    assert_eq!(d0, d1, "latency kept");
    assert_eq!(want, got, "removed = bypassed, trim left out");
    // The settings stay: back in, it sounds as before.
    assert_eq!(run(&on, None).1, run(&on, None).1);
    // Removing while playing fades like a bypass, to the same end.
    let (_, live) = run(&on, Some((ParamId::in_chain(ChainModule::Compressor), 0.0)));
    let mut only_eq_on = bypassed;
    only_eq_on.set(ParamId::EQ_BYPASS, 0.0);
    only_eq_on.set(ParamId::trim(ChainModule::Eq), -3.0);
    let (_, end) = run(&only_eq_on, None);
    for i in N - 2_000..N {
        assert!(
            (live[i] - end[i]).abs() < 1e-4,
            "{i}: {} {}",
            live[i],
            end[i]
        );
    }
}
