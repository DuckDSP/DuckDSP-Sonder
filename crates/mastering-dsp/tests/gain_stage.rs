//! DSP unit tests for the phase 0 gain stage.

use mastering_dsp::denormal::ScopedFlushToZero;
use mastering_dsp::{GainStage, StereoProcessor, db_to_gain, gain_to_db};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

fn sine(n: usize, freq: f64, sr: f64, amp: f64) -> Vec<f32> {
    (0..n)
        .map(|i| (amp * (std::f64::consts::TAU * freq * i as f64 / sr).sin()) as f32)
        .collect()
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / x.len() as f64).sqrt()
}

fn prepared(sr: f64) -> GainStage {
    let mut g = GainStage::new();
    g.prepare(sr, 4096);
    g
}

#[test]
fn unity_by_default_is_bit_exact() {
    let mut g = prepared(48_000.0);
    let mut l = sine(4800, 997.0, 48_000.0, 0.5);
    let mut r = sine(4800, 1499.0, 48_000.0, 0.25);
    let (l0, r0) = (l.clone(), r.clone());
    g.process(&mut l, &mut r);
    assert_eq!(l, l0);
    assert_eq!(r, r0);
}

#[test]
fn steady_state_gain_matches_db_at_all_rates() {
    for sr in RATES {
        for db in [-24.0, -6.0, 0.0, 3.0, 12.0, 24.0] {
            let mut g = prepared(sr);
            g.snap(db, false);
            let mut l = sine(sr as usize / 10, 1000.0, sr, 0.25);
            let mut r = l.clone();
            let in_rms = rms(&l);
            g.process(&mut l, &mut r);
            let measured = gain_to_db(rms(&l) / in_rms);
            assert!(
                (measured - db).abs() < 1e-4,
                "sr={sr} db={db} measured={measured}"
            );
            assert_eq!(l, r, "channels processed identically");
        }
    }
}

#[test]
fn ramp_duration_follows_sample_rate() {
    for sr in RATES {
        let mut g = prepared(sr);
        g.set_gain_db(-6.0);
        let n = (sr * 0.020).round() as usize; // OUTPUT_GAIN.smoothing_ms
        let mut l = vec![1.0f32; n + 16];
        let mut r = l.clone();
        g.process(&mut l, &mut r);
        let target = db_to_gain(-6.0) as f32;
        assert!(l[n - 2] > target, "sr={sr}: still ramping before the end");
        assert!(
            (l[n - 1] - target).abs() < 1e-6,
            "sr={sr}: on target at ramp end"
        );
        assert!(
            l[n..].iter().all(|&s| s == l[n - 1]),
            "sr={sr}: flat after the ramp"
        );
    }
}

#[test]
fn parameter_change_has_no_discontinuity() {
    // Worst case: full-scale DC, -24 -> +24 dB jump. The per-sample step
    // must stay a small fraction of the total change.
    let sr = 44_100.0;
    let mut g = prepared(sr);
    g.snap(-24.0, false);
    let mut l = vec![1.0f32; 4096];
    let mut r = l.clone();
    g.set_gain_db(24.0);
    g.process(&mut l, &mut r);
    let total = db_to_gain(24.0) - db_to_gain(-24.0);
    let ramp = (sr * 0.020).round();
    let max_step = l
        .windows(2)
        .map(|w| f64::from((w[1] - w[0]).abs()))
        .fold(0.0, f64::max);
    assert!(
        max_step <= total / ramp * 1.001 + 1e-6,
        "max step {max_step}"
    );
}

#[test]
fn output_is_independent_of_block_size() {
    // Same automation at the same sample positions, different host
    // block sizes: the output must be bit-identical.
    let sr = 48_000.0;
    let input = sine(20_000, 440.0, sr, 0.8);
    let changes: [(usize, f64, bool); 4] = [
        (0, -3.0, false),
        (5_000, 6.0, false),
        (9_001, 6.0, true),
        (15_123, -12.0, false),
    ];

    let render = |block: usize| {
        let mut g = prepared(sr);
        let (mut l, mut r) = (input.clone(), input.clone());
        let mut pos = 0;
        while pos < input.len() {
            for &(at, db, byp) in &changes {
                if at == pos {
                    g.set_gain_db(db);
                    g.set_bypass(byp);
                }
            }
            // Split at the next change so it lands on its exact sample.
            let next_change = changes
                .iter()
                .map(|c| c.0)
                .find(|&at| at > pos)
                .unwrap_or(usize::MAX);
            let end = (pos + block).min(input.len()).min(next_change);
            g.process(&mut l[pos..end], &mut r[pos..end]);
            pos = end;
        }
        (l, r)
    };

    let reference = render(input.len());
    for block in [1, 7, 32, 64, 441, 512, 1024, 4096] {
        assert_eq!(render(block), reference, "block size {block}");
    }
}

#[test]
fn bypass_is_transparent_and_click_free() {
    let sr = 48_000.0;
    let mut g = prepared(sr);
    g.snap(12.0, true);
    let input = sine(4800, 1000.0, sr, 0.5);
    let (mut l, mut r) = (input.clone(), input.clone());
    g.process(&mut l, &mut r);
    assert_eq!(l, input, "bypassed output equals input");

    // Toggle bypass on DC: the envelope must move by bounded steps.
    let mut g = prepared(sr);
    g.snap(12.0, false);
    let mut l = vec![0.5f32; 2048];
    let mut r = l.clone();
    g.set_bypass(true);
    g.process(&mut l, &mut r);
    let max_step = l
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    let total = (0.5 * db_to_gain(12.0) - 0.5) as f32;
    assert!(max_step < total / 100.0, "max step {max_step}");
    assert!((l[2047] - 0.5).abs() < 1e-7);
}

#[test]
fn non_finite_input_never_reaches_output() {
    let mut g = prepared(48_000.0);
    g.snap(6.0, false);
    let mut l = vec![0.1, f32::NAN, f32::INFINITY, -0.1, f32::NEG_INFINITY];
    let mut r = vec![f32::NAN; 5];
    g.process(&mut l, &mut r);
    assert!(l.iter().chain(&r).all(|s| s.is_finite()));
    assert_eq!(l[1], 0.0);
    assert_eq!(g.non_finite_samples(), 3 + 5);
}

#[test]
fn invalid_parameter_values_are_sanitized() {
    let mut g = prepared(48_000.0);
    g.snap(f64::NAN, false);
    let mut l = vec![0.5f32; 16];
    let mut r = l.clone();
    g.process(&mut l, &mut r);
    assert!(
        l.iter().all(|&s| s == 0.5),
        "NaN gain falls back to default 0 dB"
    );

    g.snap(1000.0, false);
    let mut l = vec![0.5f32; 16];
    let mut r = l.clone();
    g.process(&mut l, &mut r);
    let expected = (0.5 * db_to_gain(24.0)) as f32;
    assert!((l[0] - expected).abs() < 1e-6, "clamped to +24 dB");
}

#[test]
fn impulse_and_silence() {
    let mut g = prepared(48_000.0);
    g.snap(-6.0, false);
    let mut l = vec![0.0f32; 64];
    l[0] = 1.0;
    let mut r = vec![0.0f32; 64];
    g.process(&mut l, &mut r);
    assert!((f64::from(l[0]) - db_to_gain(-6.0)).abs() < 1e-7);
    assert!(l[1..].iter().all(|&s| s == 0.0), "no ringing, no latency");
    assert!(r.iter().all(|&s| s == 0.0), "silence in, silence out");
    assert_eq!(g.latency_samples(), 0);
}

#[test]
fn denormal_input_is_flushed_under_guard() {
    let _ftz = ScopedFlushToZero::new();
    let mut g = prepared(48_000.0);
    g.snap(-24.0, false);
    let mut l = vec![f32::MIN_POSITIVE * 4.0; 64];
    let mut r = l.clone();
    g.process(&mut l, &mut r);
    assert!(l.iter().all(|&s| s == 0.0 || s.is_normal()));
}
