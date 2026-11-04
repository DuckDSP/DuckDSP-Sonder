//! Compressor (ADR 0004 É6): static curve, measured time constants,
//! stereo link, sidechain filter, mix, bypass and block-size invariance.

use mastering_dsp::compressor::static_curve_db;
use mastering_dsp::{Compressor, StereoProcessor, db_to_gain, gain_to_db};
use mastering_protocol::{CompressorSettings, Detection};

const SR: f64 = 48_000.0;

fn settings() -> CompressorSettings {
    CompressorSettings {
        bypass: false,
        threshold_db: -20.0,
        ratio: 4.0,
        attack_ms: 0.1,
        release_ms: 10.0,
        knee_db: 0.0,
        makeup_db: 0.0,
        detection: Detection::Peak,
        stereo_link: 1.0,
        sc_hpf_on: false,
        sc_hpf_hz: 100.0,
        mix: 1.0,
        adaptive_release: false,
        auto_gain: false,
    }
}

fn comp(s: &CompressorSettings) -> Compressor {
    let mut c = Compressor::new();
    c.prepare(SR, 512);
    c.snap(s);
    c
}

fn run(c: &mut Compressor, l: &[f32], r: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    for (bl, br) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        c.process(bl, br);
    }
    (l, r)
}

fn dc(db: f64, n: usize) -> Vec<f32> {
    vec![db_to_gain(db) as f32; n]
}

fn sine(freq: f64, db: f64, n: usize) -> Vec<f32> {
    let a = db_to_gain(db);
    (0..n)
        .map(|i| (a * (std::f64::consts::TAU * freq * i as f64 / SR).sin()) as f32)
        .collect()
}

/// Gain (dB) applied to the last sample of a DC input.
fn settled_gain_db(s: &CompressorSettings, level_db: f64) -> f64 {
    let x = dc(level_db, 48_000);
    let (y, _) = run(&mut comp(s), &x, &x, 512);
    gain_to_db(f64::from(*y.last().unwrap()) / f64::from(x[0]))
}

#[test]
fn static_curve_end_to_end_within_0_05_db() {
    for detection in [Detection::Peak, Detection::Rms] {
        for (t, r, w, makeup) in [
            (-20.0, 4.0, 0.0, 0.0),
            (-30.0, 2.0, 6.0, 3.0),
            (-10.0, 20.0, 12.0, 0.0),
            (-40.0, 1.5, 24.0, 6.0),
        ] {
            let s = CompressorSettings {
                threshold_db: t,
                ratio: r,
                knee_db: w,
                makeup_db: makeup,
                detection,
                ..settings()
            };
            for x in [-60.0, -45.0, -32.0, -25.0, -21.0, -20.0, -15.0, -8.0, -1.0] {
                let expected = static_curve_db(x, t, r, w) - x + makeup;
                let got = settled_gain_db(&s, x);
                assert!(
                    (got - expected).abs() <= 0.05,
                    "{detection:?} T {t} R {r} W {w}: at {x} dB, gain {got:.3} dB, expected {expected:.3}"
                );
            }
        }
    }
}

/// Time for the gain reduction to cover 1 - 1/e of a step, in ms.
fn time_constant_ms(attack: bool, attack_ms: f64, release_ms: f64) -> f64 {
    let s = CompressorSettings {
        threshold_db: -40.0,
        ratio: 20.0,
        attack_ms,
        release_ms,
        ..settings()
    };
    let (lo, hi) = (-60.0, -10.0);
    let settle = 48_000 * 12; // > 5 x the longest release
    let step = 48_000 * 12;
    let (first, second) = if attack { (lo, hi) } else { (hi, lo) };
    let mut x = dc(first, settle);
    x.extend(dc(second, step));
    let (y, _) = run(&mut comp(&s), &x, &x, 512);
    let gr = |i: usize| -gain_to_db(f64::from(y[i]) / f64::from(x[i]));
    let (start, end) = (gr(settle - 1), gr(settle + step - 1));
    let target = start + (end - start) * (1.0 - (-1.0f64).exp());
    let crossed = (settle..settle + step)
        .find(|&i| {
            if attack {
                gr(i) >= target
            } else {
                gr(i) <= target
            }
        })
        .unwrap();
    (crossed - settle + 1) as f64 / SR * 1000.0
}

#[test]
fn attack_and_release_constants_within_5_percent() {
    for attack_ms in [1.0, 10.0, 100.0] {
        let t = time_constant_ms(true, attack_ms, 150.0);
        assert!(
            (t / attack_ms - 1.0).abs() <= 0.05,
            "attack {attack_ms} ms measured {t:.3} ms"
        );
    }
    for release_ms in [10.0, 150.0, 2000.0] {
        let t = time_constant_ms(false, 1.0, release_ms);
        assert!(
            (t / release_ms - 1.0).abs() <= 0.05,
            "release {release_ms} ms measured {t:.3} ms"
        );
    }
}

#[test]
fn stereo_link_shares_the_louder_level() {
    let n = 48_000;
    let (l, r) = (dc(-6.0, n), dc(-40.0, n));
    // Gain of the last sample (f32 output: ~1e-6 dB of rounding).
    let gain = |y: &[f32], x: &[f32]| gain_to_db(f64::from(y[n - 1]) / f64::from(x[n - 1]));
    let free = CompressorSettings {
        stereo_link: 0.0,
        ..settings()
    };
    let (yl, yr) = run(&mut comp(&free), &l, &r, 512);
    assert!(
        gain(&yr, &r).abs() < 1e-4,
        "unlinked quiet channel untouched"
    );
    let loud = gain(&yl, &l);
    assert!((loud - (static_curve_db(-6.0, -20.0, 4.0, 0.0) + 6.0)).abs() < 0.05);

    let (yl, yr) = run(&mut comp(&settings()), &l, &r, 512);
    assert!((gain(&yr, &r) - gain(&yl, &l)).abs() < 1e-4, "linked");

    let half = CompressorSettings {
        stereo_link: 0.5,
        ..settings()
    };
    let (_, yr) = run(&mut comp(&half), &l, &r, 512);
    // Level seen by R: halfway between -40 and -6 dB, i.e. -23 dB.
    let expected = static_curve_db(-23.0, -20.0, 4.0, 0.0) + 23.0;
    assert!((gain(&yr, &r) - expected).abs() < 0.05);
}

#[test]
fn sidechain_high_pass_ignores_the_low_end() {
    let x = sine(40.0, -6.0, 96_000);
    let gr = |s: &CompressorSettings| {
        let mut c = comp(s);
        let (y, _) = run(&mut c, &x, &x, 512);
        let tail = 48_000..96_000;
        let p = |v: &[f32]| v[tail.clone()].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        gain_to_db(f64::from(p(&x)) / f64::from(p(&y)))
    };
    let plain = gr(&settings());
    let filtered = gr(&CompressorSettings {
        sc_hpf_on: true,
        sc_hpf_hz: 500.0,
        ..settings()
    });
    assert!(plain > 8.0, "40 Hz at -6 dB is compressed: {plain:.2} dB");
    assert!(
        filtered < 0.5,
        "500 Hz sidechain filter lets it through: {filtered:.2} dB"
    );
}

#[test]
fn mix_zero_and_bypass_return_the_input_exactly() {
    let x = sine(997.0, -3.0, 48_000);
    let y = sine(331.0, -9.0, 48_000);
    let dry = CompressorSettings {
        mix: 0.0,
        makeup_db: 12.0,
        ..settings()
    };
    assert_eq!(run(&mut comp(&dry), &x, &y, 512), (x.clone(), y.clone()));
    let bypassed = CompressorSettings {
        bypass: true,
        ..settings()
    };
    let mut c = comp(&bypassed);
    assert_eq!(run(&mut c, &x, &y, 512), (x.clone(), y.clone()));
    assert_eq!(c.gain_reduction_db(), 0.0);
    // Defaults: bypassed.
    let mut c = Compressor::new();
    c.prepare(SR, 512);
    assert_eq!(run(&mut c, &x, &y, 512), (x, y));
}

#[test]
fn parallel_mix_is_the_crossfade_of_dry_and_compressed() {
    let x = sine(997.0, -3.0, 24_000);
    let wet = run(&mut comp(&settings()), &x, &x, 512).0;
    let half = CompressorSettings {
        mix: 0.5,
        ..settings()
    };
    let mixed = run(&mut comp(&half), &x, &x, 512).0;
    for i in 0..x.len() {
        let expected = 0.5 * (x[i] + wet[i]);
        assert!((mixed[i] - expected).abs() < 1e-6, "sample {i}");
    }
}

/// Largest jump between consecutive samples.
fn max_step(y: &[f32]) -> f32 {
    y.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

#[test]
fn toggling_bypass_does_not_click() {
    let x = sine(220.0, -3.0, 96_000);
    let heavy = CompressorSettings {
        threshold_db: -40.0,
        ratio: 20.0,
        makeup_db: 12.0,
        ..settings()
    };
    let bypassed = CompressorSettings {
        bypass: true,
        ..heavy
    };
    let steady_on = max_step(&run(&mut comp(&heavy), &x, &x, 512).0);
    let steady_off = max_step(&x);
    let limit = steady_on.max(steady_off) * 1.05;
    let mut c = comp(&bypassed);
    let mut y = x.clone();
    let mut yr = x.clone();
    for (k, (bl, br)) in y.chunks_mut(480).zip(yr.chunks_mut(480)).enumerate() {
        // Toggle every 50 ms, at block starts.
        if k % 5 == 0 {
            let on = (k / 5) % 2 == 0;
            c.set_params(&if on { heavy } else { bypassed });
        }
        c.process(bl, br);
    }
    let got = max_step(&y);
    assert!(got <= limit, "max step {got} > {limit}");
}

#[test]
fn output_does_not_depend_on_block_size() {
    let x = sine(997.0, -3.0, 20_000);
    let y = sine(60.0, -6.0, 20_000);
    let changes = [
        (0usize, settings()),
        (
            3_001,
            CompressorSettings {
                ratio: 8.0,
                detection: Detection::Rms,
                sc_hpf_on: true,
                ..settings()
            },
        ),
        (
            9_999,
            CompressorSettings {
                stereo_link: 0.3,
                mix: 0.7,
                makeup_db: 4.0,
                ..settings()
            },
        ),
        (
            14_000,
            CompressorSettings {
                bypass: true,
                ..settings()
            },
        ),
        (17_500, settings()),
    ];
    let render = |block: usize| {
        let mut c = comp(&changes[0].1);
        let (mut l, mut r) = (x.clone(), y.clone());
        let mut pos = 0;
        let mut next = 1;
        while pos < l.len() {
            if next < changes.len() && changes[next].0 == pos {
                c.set_params(&changes[next].1);
                next += 1;
            }
            let stop = changes.get(next).map_or(l.len(), |c| c.0);
            let end = (pos + block).min(l.len()).min(stop);
            c.process(&mut l[pos..end], &mut r[pos..end]);
            pos = end;
        }
        (l, r)
    };
    let reference = render(1);
    for block in [2, 37, 512, 4096] {
        assert!(render(block) == reference, "block {block}");
    }
}

#[test]
fn reports_its_gain_reduction() {
    let x = dc(-6.0, 4800);
    let mut c = comp(&settings());
    let (mut l, mut r) = (x.clone(), x);
    c.process(&mut l, &mut r);
    let expected = -6.0 - static_curve_db(-6.0, -20.0, 4.0, 0.0);
    assert!((f64::from(c.gain_reduction_db()) - expected).abs() < 0.01);
}

#[test]
fn non_finite_input_never_comes_out() {
    let mut c = comp(&settings());
    let mut l = vec![0.5, f32::NAN, f32::INFINITY, 0.25];
    let mut r = vec![0.5, 0.5, f32::NEG_INFINITY, 0.25];
    c.process(&mut l, &mut r);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
}

/// Without the host flushing subnormals, a decaying envelope would sit
/// on the smallest subnormal forever (and run several times slower):
/// it must reach exactly zero.
#[test]
fn envelope_decays_to_exact_zero() {
    let mut c = comp(&CompressorSettings {
        detection: Detection::Rms,
        ..settings()
    });
    let loud = dc(-3.0, 4800);
    let _ = run(&mut c, &loud, &loud, 512);
    assert!(c.gain_reduction_db() > 1.0);
    let silence = vec![0.0f32; 48_000 * 3];
    let _ = run(&mut c, &silence, &silence, 512);
    assert_eq!(c.envelope_db(), [0.0; 2]);
}

/// Auto gain (ADR 0010): half the static reduction at 0 dBFS, added to
/// the makeup, independent of the signal.
#[test]
fn auto_gain_adds_half_the_reduction_at_0_dbfs() {
    let s = CompressorSettings {
        threshold_db: -20.0,
        ratio: 4.0,
        makeup_db: 1.0,
        auto_gain: true,
        ..settings()
    };
    let auto = mastering_dsp::compressor::auto_makeup_db(&s);
    assert!((auto - 7.5).abs() < 1e-12, "{auto}");
    // Below the threshold only the makeup shows.
    let g = settled_gain_db(&s, -40.0);
    assert!((g - 8.5).abs() < 0.05, "{g}");
    let off = settled_gain_db(
        &CompressorSettings {
            auto_gain: false,
            ..s
        },
        -40.0,
    );
    assert!((off - 1.0).abs() < 0.05, "{off}");
}

/// Adaptive release: after a long reduction the recovery is slower than
/// after a short one; off, both recover alike.
#[test]
fn adaptive_release_slows_after_sustained_reduction() {
    let recovered_after = |adaptive: bool, burst: usize| {
        let s = CompressorSettings {
            release_ms: 50.0,
            adaptive_release: adaptive,
            ..settings()
        };
        let mut c = comp(&s);
        let mut x = dc(-2.0, burst);
        x.extend(dc(-40.0, 4_800));
        let _ = run(&mut c, &x, &x, 256);
        c.envelope_db()[0]
    };
    let (short, long) = (recovered_after(true, 480), recovered_after(true, 96_000));
    assert!(long > 2.0 * short, "short {short} long {long}");
    let (s0, l0) = (recovered_after(false, 480), recovered_after(false, 96_000));
    assert!((s0 - l0).abs() < 1e-6 * l0.max(1e-9) + 1e-9, "{s0} {l0}");
}
