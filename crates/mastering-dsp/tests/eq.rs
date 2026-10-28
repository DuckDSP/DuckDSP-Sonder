//! Parametric EQ tests (ADR 0002, step 3).

use std::f64::consts::{FRAC_1_SQRT_2, TAU};

use mastering_dsp::biquad::design;
use mastering_dsp::{ParametricEq, StereoProcessor, eq_magnitude_db};
use mastering_protocol::{EQ_BAND_COUNT, EngineState, EqBand, EqChannel, FilterType, Slope};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

fn default_bands() -> [EqBand; EQ_BAND_COUNT] {
    let s = EngineState::default();
    std::array::from_fn(|i| EqBand::from_state(&s, i))
}

fn band(kind: FilterType, freq_hz: f64, gain_db: f64, q: f64, slope: Slope) -> EqBand {
    EqBand {
        enabled: true,
        kind,
        freq_hz,
        gain_db,
        q,
        slope,
        channel: EqChannel::Stereo,
    }
}

fn sine(n: usize, freq: f64, sr: f64, amp: f64) -> Vec<f32> {
    (0..n)
        .map(|i| (amp * (TAU * freq * i as f64 / sr).sin()) as f32)
        .collect()
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

/// Deterministic white noise in [-amp, amp].
fn noise(n: usize, amp: f64, seed: u64) -> Vec<f32> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s as f64 / u64::MAX as f64 * 2.0 - 1.0) * amp) as f32
        })
        .collect()
}

fn eq_with(sr: f64, bands: &[EqBand; EQ_BAND_COUNT]) -> ParametricEq {
    let mut eq = ParametricEq::new();
    eq.prepare(sr, 4096);
    eq.snap(bands, false);
    eq
}

/// Steady-state gain in dB of `eq` at `freq`, measured on a sine.
fn measure_db(eq: &mut ParametricEq, sr: f64, freq: f64) -> f64 {
    eq.reset();
    let settle = (sr * 0.3) as usize;
    let cycles = (freq * 0.5).ceil().max(50.0);
    let len = (cycles * sr / freq).round() as usize;
    let mut l = sine(settle + len, freq, sr, 0.25);
    let mut r = l.clone();
    let input = rms(&l[settle..]);
    eq.process(&mut l, &mut r);
    assert_eq!(l, r, "channels identical");
    20.0 * (rms(&l[settle..]) / input).log10()
}

#[test]
fn default_eq_is_bit_exact_pass_through() {
    let mut eq = ParametricEq::new();
    eq.prepare(48_000.0, 512);
    let mut l = noise(4800, 0.9, 1);
    let mut r = noise(4800, 0.9, 2);
    let (l0, r0) = (l.clone(), r.clone());
    eq.process(&mut l, &mut r);
    assert_eq!(l, l0);
    assert_eq!(r, r0);
}

#[test]
fn processing_matches_analytic_response_at_all_rates() {
    let configs = [
        band(FilterType::Bell, 1000.0, 6.0, 1.4, Slope::Db12),
        band(FilterType::Bell, 250.0, -12.0, 4.0, Slope::Db12),
        band(FilterType::LowShelf, 120.0, 4.5, FRAC_1_SQRT_2, Slope::Db12),
        band(FilterType::HighShelf, 8000.0, -6.0, 0.5, Slope::Db12),
        band(FilterType::LowPass, 2000.0, 0.0, FRAC_1_SQRT_2, Slope::Db6),
        band(FilterType::LowPass, 2000.0, 0.0, FRAC_1_SQRT_2, Slope::Db18),
        band(FilterType::HighPass, 300.0, 0.0, FRAC_1_SQRT_2, Slope::Db36),
        band(FilterType::HighPass, 300.0, 0.0, 2.0, Slope::Db48),
    ];
    for sr in RATES {
        for cfg in configs {
            let mut bands = default_bands();
            bands[2] = cfg;
            let mut eq = eq_with(sr, &bands);
            for freq in [60.0, 300.0, 1000.0, 2000.0, 5000.0, 12_000.0] {
                let expected = eq_magnitude_db(&bands, sr, freq);
                if expected < -60.0 {
                    continue; // below the f32 measurement floor
                }
                let got = measure_db(&mut eq, sr, freq);
                assert!(
                    (got - expected).abs() < 0.01,
                    "sr {sr} {cfg:?} at {freq} Hz: measured {got:.4} dB, expected {expected:.4} dB"
                );
            }
        }
    }
}

#[test]
fn low_and_high_pass_slopes() {
    let sr = 96_000.0;
    // Low enough that bilinear frequency warping stays negligible 3 octaves up.
    let fc = 500.0;
    for slope in Slope::ALL {
        let lp = design(FilterType::LowPass, sr, fc, 0.0, FRAC_1_SQRT_2, slope);
        let hp = design(FilterType::HighPass, sr, fc, 0.0, FRAC_1_SQRT_2, slope);
        let db = |d: &mastering_dsp::biquad::BandDesign, f: f64| 20.0 * d.magnitude(sr, f).log10();
        // Butterworth: -3.01 dB at the cutoff, whatever the order.
        assert!(
            (db(&lp, fc) + 3.0103).abs() < 0.01,
            "{slope:?} LP at fc: {}",
            db(&lp, fc)
        );
        assert!(
            (db(&hp, fc) + 3.0103).abs() < 0.01,
            "{slope:?} HP at fc: {}",
            db(&hp, fc)
        );
        // Flat in the pass band (5+ octaves from the cutoff).
        assert!(db(&lp, fc / 40.0).abs() < 0.01, "{slope:?}");
        assert!(db(&hp, 40_000.0).abs() < 0.01, "{slope:?}");
        // Slope over the octave two octaves away from the cutoff.
        let lp_slope = db(&lp, 4.0 * fc) - db(&lp, 8.0 * fc);
        let hp_slope = db(&hp, fc / 4.0) - db(&hp, fc / 8.0);
        let want = slope.db_per_octave();
        assert!(
            (lp_slope - want).abs() < 0.5,
            "{slope:?} LP {lp_slope} dB/oct"
        );
        assert!(
            (hp_slope - want).abs() < 0.5,
            "{slope:?} HP {hp_slope} dB/oct"
        );
    }
}

#[test]
fn q_sets_low_pass_resonance_except_at_6db() {
    let sr = 48_000.0;
    let peak = |slope, q| {
        let d = design(FilterType::LowPass, sr, 1000.0, 0.0, q, slope);
        (1..400)
            .map(|i| 20.0 * d.magnitude(sr, 500.0 + 2.5 * f64::from(i)).log10())
            .fold(f64::MIN, f64::max)
    };
    assert!(peak(Slope::Db12, 4.0) > 10.0);
    assert!(peak(Slope::Db24, 4.0) > 6.0);
    assert!(peak(Slope::Db12, FRAC_1_SQRT_2) < 0.01);
    assert_eq!(peak(Slope::Db6, 4.0), peak(Slope::Db6, FRAC_1_SQRT_2));
}

#[test]
fn stable_and_finite_at_parameter_extremes() {
    let input = noise(20_000, 1.0, 7);
    for sr in RATES {
        for kind in FilterType::ALL {
            for slope in Slope::ALL {
                for (freq, q, gain) in [
                    (20.0, 0.1, 18.0),
                    (20_000.0, 18.0, -18.0),
                    (20.0, 18.0, 18.0),
                    (20_000.0, 0.1, 18.0),
                ] {
                    let mut bands = default_bands();
                    bands[0] = band(kind, freq, gain, q, slope);
                    let mut eq = eq_with(sr, &bands);
                    let (mut l, mut r) = (input.clone(), input.clone());
                    eq.process(&mut l, &mut r);
                    let peak = l.iter().chain(&r).fold(0.0f32, |m, &x| m.max(x.abs()));
                    // +18 dB on a full-scale input, or a Q 18 resonance
                    // (×Q/0.707 on the steepest slopes), stays far below this.
                    assert!(
                        peak.is_finite() && peak < 1e3,
                        "sr {sr} {kind:?} {slope:?} f {freq} q {q} g {gain}: peak {peak}"
                    );
                }
            }
        }
    }
}

/// Largest jump between consecutive output samples.
fn max_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

#[test]
fn parameter_changes_do_not_click() {
    let sr = 48_000.0;
    let n = 48_000;
    let block = 256;
    // Each scenario: initial band 0, then a change at 0.25 s. The third
    // setting is the loudest state the ramp passes through (the sweep
    // crosses the 200 Hz test tone), which bounds the legitimate slope.
    let sweep_peak = band(FilterType::Bell, 200.0, 12.0, 1.0, Slope::Db12);
    let scenarios = [
        (
            "type bell->high pass",
            band(FilterType::Bell, 800.0, 9.0, 1.0, Slope::Db12),
            band(FilterType::HighPass, 800.0, 9.0, 1.0, Slope::Db48),
            None,
        ),
        (
            "slope 6->48",
            band(FilterType::LowPass, 800.0, 0.0, FRAC_1_SQRT_2, Slope::Db6),
            band(FilterType::LowPass, 800.0, 0.0, FRAC_1_SQRT_2, Slope::Db48),
            None,
        ),
        (
            "gain -18->+18",
            band(FilterType::Bell, 400.0, -18.0, 2.0, Slope::Db12),
            band(FilterType::Bell, 400.0, 18.0, 2.0, Slope::Db12),
            None,
        ),
        (
            "freq 20->20k",
            band(FilterType::Bell, 20.0, 12.0, 1.0, Slope::Db12),
            band(FilterType::Bell, 20_000.0, 12.0, 1.0, Slope::Db12),
            Some(sweep_peak),
        ),
        (
            "enable",
            EqBand {
                enabled: false,
                ..band(FilterType::LowShelf, 300.0, 18.0, 1.0, Slope::Db12)
            },
            band(FilterType::LowShelf, 300.0, 18.0, 1.0, Slope::Db12),
            None,
        ),
    ];
    for (name, from, to, via) in scenarios {
        let mut bands = default_bands();
        bands[0] = from;
        let mut eq = eq_with(sr, &bands);
        let mut l = sine(n, 200.0, sr, 0.1);
        let mut r = l.clone();
        // Reference: worst step of the steady output of either setting.
        let steady = |b: EqBand| {
            let mut bs = default_bands();
            bs[0] = b;
            let mut e = eq_with(sr, &bs);
            let (mut a, mut c) = (l.clone(), l.clone());
            e.process(&mut a, &mut c);
            max_step(&a[n / 4..])
        };
        let reference = steady(from).max(steady(to)).max(via.map_or(0.0, steady));
        for (i, (cl, cr)) in l.chunks_mut(block).zip(r.chunks_mut(block)).enumerate() {
            if i * block == n / 4 - n / 4 % block {
                eq.set_band(0, &to);
            }
            eq.process(cl, cr);
        }
        let step = max_step(&l[1000..]);
        assert!(
            step <= reference * 1.5,
            "{name}: max step {step} vs steady {reference}"
        );
    }
}

#[test]
fn bypass_crossfades_and_returns_exact_input() {
    let sr = 48_000.0;
    let mut bands = default_bands();
    bands[1] = band(FilterType::Bell, 200.0, 18.0, 1.0, Slope::Db12);
    let mut eq = eq_with(sr, &bands);
    eq.set_bypass(true);
    let input = sine(9600, 200.0, sr, 0.1);
    let (mut l, mut r) = (input.clone(), input.clone());
    eq.process(&mut l, &mut r);
    let fade = (sr * 0.010) as usize; // EQ_BYPASS.smoothing_ms
    assert_eq!(
        &l[fade + 1..],
        &input[fade + 1..],
        "bypassed = dry, bit exact"
    );
    assert!(max_step(&l) < 0.1, "no click");
}

#[test]
fn output_does_not_depend_on_block_size() {
    let sr = 44_100.0;
    let input = noise(30_000, 0.5, 3);
    let changes: [(usize, usize, EqBand); 4] = [
        (0, 0, band(FilterType::Bell, 500.0, 6.0, 2.0, Slope::Db12)),
        (
            5_000,
            1,
            band(FilterType::HighPass, 80.0, 0.0, FRAC_1_SQRT_2, Slope::Db24),
        ),
        (
            12_345,
            0,
            band(FilterType::LowPass, 3000.0, 0.0, 1.5, Slope::Db18),
        ),
        (
            20_000,
            1,
            EqBand {
                enabled: false,
                ..band(FilterType::HighPass, 80.0, 0.0, FRAC_1_SQRT_2, Slope::Db24)
            },
        ),
    ];
    let run = |block: usize| {
        let mut eq = ParametricEq::new();
        eq.prepare(sr, 4096);
        let (mut l, mut r) = (input.clone(), input.clone());
        let mut pos = 0;
        let mut next = 0;
        while pos < l.len() {
            while next < changes.len() && changes[next].0 == pos {
                eq.set_band(changes[next].1, &changes[next].2);
                next += 1;
            }
            let limit = changes.get(next).map_or(l.len(), |c| c.0);
            let end = (pos + block).min(limit).min(l.len());
            eq.process(&mut l[pos..end], &mut r[pos..end]);
            pos = end;
        }
        l
    };
    let reference = run(4096);
    for block in [1, 64, 127, 512] {
        assert_eq!(run(block), reference, "block {block}");
    }
}

#[test]
fn non_finite_input_and_parameters_are_contained() {
    let mut bands = default_bands();
    bands[0] = band(
        FilterType::Bell,
        f64::NAN,
        f64::INFINITY,
        f64::NAN,
        Slope::Db12,
    );
    let mut eq = eq_with(48_000.0, &bands);
    eq.set_band(1, &band(FilterType::LowPass, -5.0, 0.0, 0.0, Slope::Db48));
    let mut l = sine(4800, 440.0, 48_000.0, 0.5);
    let mut r = l.clone();
    l[100] = f32::NAN;
    r[200] = f32::INFINITY;
    l[300] = f32::NEG_INFINITY;
    eq.process(&mut l, &mut r);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    assert_eq!(eq.non_finite_samples(), 3);
}

#[test]
fn magnitude_function_sums_enabled_bands() {
    let sr = 48_000.0;
    let mut bands = default_bands();
    assert_eq!(eq_magnitude_db(&bands, sr, 1000.0), 0.0);
    bands[0] = band(FilterType::Bell, 1000.0, 3.0, 1.0, Slope::Db12);
    bands[5] = band(FilterType::Bell, 1000.0, 2.0, 1.0, Slope::Db12);
    assert!((eq_magnitude_db(&bands, sr, 1000.0) - 5.0).abs() < 1e-9);
    bands[5].enabled = false;
    assert!((eq_magnitude_db(&bands, sr, 1000.0) - 3.0).abs() < 1e-9);
}

#[test]
fn out_of_range_band_index_is_ignored() {
    let sr = 48_000.0;
    let mut eq = eq_with(sr, &default_bands());
    let loud = band(FilterType::Bell, 1000.0, 18.0, 1.0, Slope::Db12);
    eq.set_band(EQ_BAND_COUNT, &loud);
    eq.set_band(usize::MAX, &loud);
    let x = noise(4096, 0.5, 7);
    let (mut l, mut r) = (x.clone(), x.clone());
    eq.process(&mut l, &mut r);
    assert_eq!(l, x);
    assert_eq!(r, x);
}
