//! Module trims and the plugin dither (schema 6, lot 3).

use mastering_engine::Engine;
use mastering_protocol::{ChainModule, EngineState, Listen, ListenTap, ParamId};

const SR: f64 = 48_000.0;
const BLOCK: usize = 256;
const N: usize = 48_000;

fn signal() -> (Vec<f32>, Vec<f32>) {
    let l = (0..N)
        .map(|i| (0.25 * (std::f64::consts::TAU * 220.0 * i as f64 / SR).sin()) as f32)
        .collect();
    let r = (0..N)
        .map(|i| (0.2 * (std::f64::consts::TAU * 470.0 * i as f64 / SR).cos()) as f32)
        .collect();
    (l, r)
}

fn run(s: &EngineState, listen: Listen) -> (Engine, Vec<f32>, Vec<f32>) {
    let mut e = Engine::new();
    e.prepare(SR, BLOCK);
    e.apply_state(s, true);
    e.set_listen(listen);
    e.reset();
    let (mut l, mut r) = signal();
    for (a, b) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)) {
        e.process(a, b);
    }
    (e, l, r)
}

#[test]
fn a_trim_scales_the_module_output() {
    let mut s = EngineState::default();
    s.set(ParamId::trim(ChainModule::Eq), 6.0);
    let (e, l, _) = run(&s, Listen::Off);
    let (x, _) = signal();
    let d = e.latency_samples() as usize;
    let g = 10f32.powf(6.0 / 20.0);
    for i in N / 2..N {
        assert!((l[i] - g * x[i - d]).abs() < 1e-5, "{i}");
    }
    // At 0 dB the output is the default one, bit for bit.
    let (_, a, _) = run(&EngineState::default(), Listen::Off);
    let mut z = EngineState::default();
    z.set(ParamId::trim(ChainModule::Exciter), 0.0);
    let (_, b, _) = run(&z, Listen::Off);
    assert_eq!(a, b);
}

#[test]
fn a_trim_alone_leaves_the_delta_silent() {
    for m in [
        ChainModule::Eq,
        ChainModule::Multiband,
        ChainModule::Compressor,
    ] {
        let mut s = EngineState::default();
        s.set(ParamId::trim(m), -4.5);
        if m == ChainModule::Multiband {
            // On, with nothing to compress: only its crossovers work.
            s.set(ParamId::mb(mastering_protocol::MbField::Bypass), 0.0);
            for b in 0..4 {
                s.set(
                    ParamId::mb_band(b, mastering_protocol::MbBandField::Threshold),
                    0.0,
                );
            }
        }
        let (_, l, r) = run(&s, Listen::Delta(ListenTap::Module(m)));
        let peak = l[N / 2..]
            .iter()
            .chain(&r[N / 2..])
            .fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(peak < 3.2e-5, "{m:?}: {peak}");
    }
}

#[test]
fn solo_includes_the_trim() {
    let mut s = EngineState::default();
    s.set(ParamId::trim(ChainModule::Imager), -6.0);
    s.set(ParamId::trim(ChainModule::Eq), 6.0);
    let (e, l, _) = run(&s, Listen::Solo(ChainModule::Imager));
    let (x, _) = signal();
    let d = e.latency_samples() as usize;
    let g = 10f32.powf(-6.0 / 20.0);
    for i in N / 2..N {
        assert!((l[i] - g * x[i - d]).abs() < 1e-5, "{i}");
    }
}

#[test]
fn dither_quantizes_the_master_and_skips_the_bypass() {
    let mut s = EngineState::default();
    s.set(ParamId::DITHER, 1.0); // 16 bits
    let (_, l, r) = run(&s, Listen::Off);
    let (_, clean, _) = run(&EngineState::default(), Listen::Off);
    for v in l.iter().chain(&r) {
        let q = f64::from(*v) * 32_768.0;
        assert_eq!(q, q.round(), "on the 16-bit grid");
    }
    // TPDF plus rounding: 1/6 + 1/12 LSB² of noise, 0.5 LSB RMS.
    let err: f64 = l
        .iter()
        .zip(&clean)
        .map(|(a, b)| (f64::from(*a) - f64::from(*b)) * 32_768.0)
        .map(|e| e * e)
        .sum::<f64>()
        / N as f64;
    let rms = err.sqrt();
    assert!((rms - 0.5).abs() < 0.03, "{rms}");
    // Reproducible.
    let (_, again, _) = run(&s, Listen::Off);
    assert_eq!(l, again);
    // Bypassed: the input, untouched.
    s.set(ParamId::GLOBAL_BYPASS, 1.0);
    let (e, l, _) = run(&s, Listen::Off);
    let (x, _) = signal();
    let d = e.latency_samples() as usize;
    assert_eq!(l[d..], x[..N - d]);
}
