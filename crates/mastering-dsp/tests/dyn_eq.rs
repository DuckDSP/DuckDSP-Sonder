//! Dynamic EQ (ADR 0006, É3): static shape, gain curve, timing,
//! expansion, mid/side, continuity, block size, sample rates.

use std::f64::consts::PI;

use mastering_dsp::biquad::design;
use mastering_dsp::dynamic_eq::gain_change_db;
use mastering_dsp::{DynamicEq, StereoProcessor};
use mastering_protocol::{DYN_EQ_BAND_COUNT, DynEqBand, DynEqMode, DynEqType, EqChannel, Slope};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

fn off() -> DynEqBand {
    DynEqBand {
        enabled: false,
        kind: DynEqType::Bell,
        freq_hz: 1000.0,
        q: 1.0,
        threshold_db: -20.0,
        ratio: 4.0,
        range_db: -6.0,
        mode: DynEqMode::Above,
        attack_ms: 5.0,
        release_ms: 100.0,
        channel: EqChannel::Stereo,
    }
}

fn on(p: DynEqBand) -> [DynEqBand; DYN_EQ_BAND_COUNT] {
    [DynEqBand { enabled: true, ..p }, off(), off(), off()]
}

fn dyn_eq(sr: f64, bands: &[DynEqBand; DYN_EQ_BAND_COUNT]) -> DynamicEq {
    let mut d = DynamicEq::new();
    d.prepare(sr, 512);
    d.snap(bands, false);
    d
}

fn sine(n: usize, sr: f64, freq: f64, amp: f64) -> Vec<f32> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    (0..n)
        .map(|i| (amp * (2.0 * PI * freq * i as f64 / sr).sin()) as f32)
        .collect()
}

fn rms_db(x: &[f32]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let ms = x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64;
    10.0 * ms.log10()
}

fn run(d: &mut DynamicEq, l: &[f32], r: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        d.process(a, b);
    }
    (l, r)
}

/// Steady gain (dB) of the module on a sine, measured over the last
/// half of 1 s.
fn steady_gain_db(sr: f64, bands: &[DynEqBand; DYN_EQ_BAND_COUNT], freq: f64, amp: f64) -> f64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = sr as usize;
    let x = sine(n, sr, freq, amp);
    let mut d = dyn_eq(sr, bands);
    let (y, _) = run(&mut d, &x, &x, 512);
    rms_db(&y[n / 2..]) - rms_db(&x[n / 2..])
}

#[test]
fn saturated_band_is_the_static_eq_band() {
    // Threshold far below the signal: the gain sits at the full range
    // over the whole band, and the module is the static EQ band.
    for kind in DynEqType::ALL {
        for range in [-6.0, 9.0] {
            let p = DynEqBand {
                kind,
                threshold_db: -60.0,
                ratio: 10.0,
                range_db: range,
                attack_ms: 1.0,
                ..off()
            };
            let d = design(
                kind.filter_type(),
                48_000.0,
                1000.0,
                range,
                1.0,
                Slope::Db12,
            );
            let freqs: &[f64] = match kind {
                DynEqType::Bell => &[250.0, 500.0, 1000.0, 2000.0, 4000.0],
                DynEqType::LowShelf => &[100.0, 300.0, 700.0, 1000.0],
                DynEqType::HighShelf => &[1000.0, 1500.0, 3000.0, 10_000.0],
            };
            for &f in freqs {
                let got = steady_gain_db(48_000.0, &on(p), f, 0.5);
                let want = 20.0 * d.magnitude(48_000.0, f).log10();
                assert!(
                    (got - want).abs() < 0.1,
                    "{kind:?} range {range} at {f} Hz: {got} vs {want}"
                );
            }
        }
    }
}

#[test]
fn gain_follows_the_curve_on_stepped_sines_at_every_rate() {
    let p = DynEqBand {
        threshold_db: -30.0,
        ratio: 3.0,
        range_db: -9.0,
        ..off()
    };
    for sr in RATES {
        for level_db in [-40.0, -30.0, -24.0, -18.0, -6.0] {
            // A sine of RMS `level_db` at the centre: the band sees it whole.
            let amp = 10f64.powf(level_db / 20.0) * 2f64.sqrt();
            let got = steady_gain_db(sr, &on(p), 1000.0, amp);
            let want = -gain_change_db(level_db, &p);
            assert!(
                (got - want).abs() < 0.1,
                "{sr} Hz, level {level_db}: {got} vs {want}"
            );
        }
    }
}

/// Samples for the gain change to cover 63.2 % of a step, one-sample
/// blocks so the band's gain is read at every sample.
fn time_to_63(d: &mut DynamicEq, x: &[f32], from: f64, to: f64) -> usize {
    let mark = from + (to - from) * (1.0 - (-1.0f64).exp());
    for (i, &v) in x.iter().enumerate() {
        let (mut l, mut r) = ([v], [v]);
        d.process(&mut l, &mut r);
        let g = f64::from(d.gain_db()[0]);
        if (to > from && g >= mark) || (to < from && g <= mark) {
            return i;
        }
    }
    panic!("never reached {mark} dB");
}

#[test]
fn attack_and_release_within_ten_percent() {
    let sr = 48_000.0;
    // The release adds the level detector's own decay (10 ms per 4.3 dB the
    // band falls back to the threshold, about 50 ms here): within 10 % for
    // the long releases mastering uses, not for short ones.
    for (attack, release) in [(20.0, 1000.0), (100.0, 2000.0)] {
        let p = DynEqBand {
            threshold_db: -40.0,
            ratio: 10.0,
            range_db: -12.0,
            attack_ms: attack,
            release_ms: release,
            ..off()
        };
        let mut d = dyn_eq(sr, &on(p));
        // Quiet (no change), then loud (full range), then quiet again.
        let quiet = sine(sr as usize, sr, 1000.0, 0.001);
        let loud = sine(4 * sr as usize, sr, 1000.0, 0.5);
        run(&mut d, &quiet, &quiet, 512);
        let n = time_to_63(&mut d, &loud, 0.0, -12.0);
        let ms = n as f64 / sr * 1000.0;
        assert!(
            (ms - attack).abs() <= 0.1 * attack,
            "attack {attack}: {ms} ms"
        );
        run(&mut d, &loud, &loud, 512);
        let quiet = sine(16 * sr as usize, sr, 1000.0, 0.001);
        let n = time_to_63(&mut d, &quiet, -12.0, 0.0);
        let ms = n as f64 / sr * 1000.0;
        assert!(
            (ms - release).abs() <= 0.1 * release,
            "release {release}: {ms} ms"
        );
    }
}

#[test]
fn below_mode_expands_and_lifts() {
    let base = DynEqBand {
        threshold_db: -30.0,
        ratio: 2.0,
        mode: DynEqMode::Below,
        ..off()
    };
    for range in [-12.0, 6.0] {
        let p = DynEqBand {
            range_db: range,
            ..base
        };
        for level_db in [-50.0, -36.0, -30.0, -20.0] {
            let amp = 10f64.powf(level_db / 20.0) * 2f64.sqrt();
            let got = steady_gain_db(48_000.0, &on(p), 1000.0, amp);
            let want = gain_change_db(level_db, &p).copysign(range);
            assert!(
                (got - want).abs() < 0.1,
                "range {range}, level {level_db}: {got} vs {want}"
            );
        }
    }
}

#[test]
fn mid_and_side_bands_leave_the_other_one_untouched() {
    let sr = 48_000.0;
    // Bands that would act on silence (below mode, positive range).
    let lift = DynEqBand {
        threshold_db: -20.0,
        range_db: 6.0,
        mode: DynEqMode::Below,
        ..off()
    };
    let x = sine(24_000, sr, 900.0, 0.5);
    let neg: Vec<f32> = x.iter().map(|v| -v).collect();
    // Mono signal, side band: the side is silent, output identical.
    let mut d = dyn_eq(
        sr,
        &on(DynEqBand {
            channel: EqChannel::Side,
            ..lift
        }),
    );
    let (l, r) = run(&mut d, &x, &x, 333);
    assert!(l == x && r == x, "side band changed a mono signal");
    // Anti-phase signal, mid band: the mid is silent, output identical.
    let mut d = dyn_eq(
        sr,
        &on(DynEqBand {
            channel: EqChannel::Mid,
            ..lift
        }),
    );
    let (l, r) = run(&mut d, &x, &neg, 333);
    assert!(l == x && r == neg, "mid band changed an anti-phase signal");
    // And a mid band on a mono signal does act on it (lifted: quiet).
    let quiet = sine(48_000, sr, 1000.0, 0.01);
    let mut d = dyn_eq(
        sr,
        &on(DynEqBand {
            channel: EqChannel::Mid,
            ..lift
        }),
    );
    let (l, r) = run(&mut d, &quiet, &quiet, 512);
    assert_eq!(l, r);
    let g = rms_db(&l[24_000..]) - rms_db(&quiet[24_000..]);
    assert!((g - 6.0).abs() < 0.1, "{g}");
}

#[test]
fn threshold_sweep_has_no_discontinuity() {
    let sr = 48_000.0;
    let p = DynEqBand {
        ratio: 10.0,
        range_db: -12.0,
        attack_ms: 0.1,
        release_ms: 5.0,
        ..off()
    };
    let x = sine(96_000, sr, 1000.0, 0.5);
    let mut d = dyn_eq(sr, &on(p));
    let mut y = x.clone();
    for (i, (a, b)) in y.chunks_mut(64).zip(x.chunks(64)).enumerate() {
        // Sweep the threshold from 0 to -60 dB and back.
        let t = (i as f64 / 750.0 * PI).sin().abs() * -60.0;
        let mut q = on(DynEqBand {
            threshold_db: t,
            ..p
        });
        q[0].enabled = true;
        d.set_band(0, &q[0]);
        let mut r = b.to_vec();
        d.process(a, &mut r);
    }
    let step = |v: &[f32]| {
        v.windows(2)
            .map(|w| (f64::from(w[1]) - f64::from(w[0])).abs())
            .fold(0.0, f64::max)
    };
    // The gain only cuts: the output never moves faster than the input.
    assert!(step(&y) <= step(&x) * 1.01, "{} vs {}", step(&y), step(&x));
}

fn noise(n: usize, mut seed: u64) -> Vec<f32> {
    (0..n)
        .map(|_| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            #[allow(clippy::cast_precision_loss)]
            let v = (seed >> 40) as f32 / (1u64 << 24) as f32;
            v - 0.5
        })
        .collect()
}

#[test]
fn output_does_not_depend_on_block_size() {
    let sr = 44_100.0;
    let l = noise(30_000, 1);
    let r = noise(30_000, 2);
    let render = |block: usize| {
        let mut d = dyn_eq(sr, &on(off()));
        let (mut ol, mut or) = (l.clone(), r.clone());
        let mut pos = 0;
        let mut step = 0;
        while pos < l.len() {
            // Parameter changes at fixed sample positions.
            if pos % 3000 == 0 {
                step += 1;
                let b = DynEqBand {
                    enabled: step % 4 != 0,
                    kind: DynEqType::ALL[step % 3],
                    freq_hz: 200.0 * step as f64,
                    threshold_db: -10.0 * (step % 5) as f64,
                    range_db: if step % 2 == 0 { -8.0 } else { 5.0 },
                    mode: DynEqMode::ALL[step % 2],
                    channel: EqChannel::ALL[step % 3],
                    ..off()
                };
                d.set_band(step % DYN_EQ_BAND_COUNT, &b);
                d.set_bypass(step == 7);
            }
            let end = (pos + block).min(l.len()).min((pos / 3000 + 1) * 3000);
            d.process(&mut ol[pos..end], &mut or[pos..end]);
            pos = end;
        }
        (ol, or)
    };
    let a = render(1);
    assert!(render(64) == a);
    assert!(render(1000) == a);
}

#[test]
fn off_and_bypassed_are_bit_exact() {
    let sr = 48_000.0;
    let l = noise(20_000, 3);
    let r = noise(20_000, 4);
    // Every band off.
    let mut d = dyn_eq(sr, &[off(); DYN_EQ_BAND_COUNT]);
    assert!(run(&mut d, &l, &r, 256) == (l.clone(), r.clone()));
    // Bypassed with a band on.
    let mut d = DynamicEq::new();
    d.prepare(sr, 512);
    d.snap(&on(off()), true);
    assert!(run(&mut d, &l, &r, 256) == (l.clone(), r.clone()));
    // A band switched off: exact again once its fade is over.
    let mut d = dyn_eq(sr, &on(off()));
    run(&mut d, &l, &r, 256);
    d.set_band(0, &off());
    run(&mut d, &l[..4800], &r[..4800], 256);
    assert!(run(&mut d, &l, &r, 256) == (l.clone(), r.clone()));
}

#[test]
fn gain_never_exceeds_the_current_range() {
    // Range automated down, up past its maximum change, and across zero:
    // the gain stays within the (smoothed) range and never jumps.
    let sr = 48_000.0;
    let x = sine(4 * 48_000, sr, 1000.0, 0.5);
    for (mode, from, to) in [
        (DynEqMode::Above, -18.0, -3.0),
        (DynEqMode::Above, 18.0, 3.0),
        (DynEqMode::Above, -12.0, 12.0),
        (DynEqMode::Below, 12.0, -12.0),
    ] {
        let p = DynEqBand {
            threshold_db: if mode == DynEqMode::Above { -60.0 } else { 0.0 },
            ratio: 10.0,
            range_db: from,
            mode,
            attack_ms: 1.0,
            release_ms: 2000.0,
            ..off()
        };
        let mut d = dyn_eq(sr, &on(p));
        let quiet = sine(48_000, sr, 1000.0, 1e-4);
        let warm = if mode == DynEqMode::Above { &x } else { &quiet };
        run(&mut d, warm, warm, 512);
        assert!((f64::from(d.gain_db()[0]) - from).abs() < 0.1, "{from}");
        d.set_band(
            0,
            &DynEqBand {
                enabled: true,
                range_db: to,
                ..p
            },
        );
        // The range ramps over its smoothing time (20 ms): read the gain
        // and the range bound at every sample.
        let ramp = 960.0;
        let mut prev = f64::from(d.gain_db()[0]);
        for (i, &v) in warm.iter().take(96_000).enumerate() {
            let (mut l, mut r) = ([v], [v]);
            d.process(&mut l, &mut r);
            let g = f64::from(d.gain_db()[0]);
            let t = (i as f64 + 1.0).min(ramp) / ramp;
            let bound = (from + t * (to - from)).abs();
            assert!(
                g.abs() <= bound + 1e-3,
                "{from} -> {to} at {i}: {g} vs {bound}"
            );
            assert!(
                (g - prev).abs() < 0.1,
                "{from} -> {to} jumps at {i}: {prev} -> {g}"
            );
            prev = g;
        }
    }
}
