//! Engine meters (ADR 0004 §3.3, §3.5): what the plugin shows is what
//! the offline report measures, the host's reset keeps the integrated
//! loudness, only the user's reset clears it.

use mastering_analysis::{amp_to_db, measure};
use mastering_engine::Engine;
use mastering_protocol::ParamId;

const SR: f64 = 48_000.0;

/// A stereo tone with 50 ms raised-cosine fades, so the true peak of
/// the file is the tone's (a hard cut reads up to +0.5 dB above it).
fn faded_tone(freq: f64, amp: f64, phase: f64, seconds: f64) -> (Vec<f32>, Vec<f32>) {
    let n = (seconds * SR) as usize;
    let fade = (0.05 * SR) as usize;
    let s: Vec<f32> = (0..n)
        .map(|i| {
            let edge = i.min(n - 1 - i);
            let g = if edge < fade {
                0.5 - 0.5 * (std::f64::consts::PI * edge as f64 / fade as f64).cos()
            } else {
                1.0
            };
            (g * amp * (std::f64::consts::TAU * freq * i as f64 / SR + phase).sin()) as f32
        })
        .collect();
    (s.clone(), s)
}

fn run(e: &mut Engine, l: &[f32], r: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    for (cl, cr) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        e.process(cl, cr);
    }
    (l, r)
}

#[test]
fn peaks_are_maxima_since_the_last_reading() {
    let mut e = Engine::new();
    e.set_param(ParamId::OUTPUT_GAIN, -6.0);
    let (l, r) = faded_tone(997.0, 0.5, 0.0, 1.0);
    let (ol, _) = run(&mut e, &l, &r, 512);
    let m = e.take_meters();
    let out_max = ol.iter().fold(0.0f32, |a, x| a.max(x.abs()));
    assert!((m.in_peak[0] - 0.5).abs() < 1e-3, "{:?}", m.in_peak);
    assert_eq!(m.out_peak[0], out_max);
    assert!((amp_to_db(f64::from(m.out_peak[1])) + 12.02).abs() < 0.05);
    assert!(m.out_true_peak[0] >= m.out_peak[0]);
    assert_eq!(m.clipped_samples, 0);
    // Restart from zero.
    let m = e.take_meters();
    assert_eq!(
        (m.in_peak, m.out_peak, m.out_true_peak),
        ([0.0; 2], [0.0; 2], [0.0; 2])
    );
}

#[test]
fn true_peak_between_samples() {
    // fs/4 at 45°: every sample is at ±0.707 of the crest.
    let mut e = Engine::new();
    let (l, r) = faded_tone(SR / 4.0, 0.9, std::f64::consts::FRAC_PI_4, 1.0);
    run(&mut e, &l, &r, 256);
    let m = e.take_meters();
    let sp = amp_to_db(f64::from(m.out_peak[0]));
    let tp = amp_to_db(f64::from(m.out_true_peak[0]));
    let crest = amp_to_db(0.9);
    assert!((sp - (crest - 3.01)).abs() < 0.05, "sample peak {sp}");
    // EBU Tech 3341 tolerance at 48 kHz: +0.2 / −0.4 dB.
    assert!(
        tp - crest <= 0.2 && tp - crest >= -0.4,
        "true peak {tp}, crest {crest}"
    );
}

#[test]
fn clipped_output_samples_are_counted() {
    let mut e = Engine::new();
    e.set_param(ParamId::OUTPUT_GAIN, 6.0);
    let (l, r) = faded_tone(997.0, 0.9, 0.0, 0.5);
    let (ol, or) = run(&mut e, &l, &r, 300);
    let want = ol.iter().chain(&or).filter(|x| x.abs() >= 1.0).count();
    assert!(want > 0);
    assert_eq!(e.take_meters().clipped_samples as usize, want);
    assert_eq!(e.take_meters().clipped_samples, 0);
}

#[test]
fn loudness_matches_the_offline_report() {
    let mut e = Engine::new();
    e.set_param(ParamId::OUTPUT_GAIN, -3.0);
    let (l, r) = faded_tone(1000.0, 0.3, 0.0, 12.0);
    let (ol, or) = run(&mut e, &l, &r, 441);
    let m = e.take_meters();
    let report = measure(&ol, &or, SR);
    let i = report.integrated_lufs.unwrap();
    assert!(
        (f64::from(m.integrated_lufs) - i).abs() < 1e-4,
        "{} vs {i}",
        m.integrated_lufs
    );
    assert!((f64::from(m.loudness_range_lu) - report.loudness_range_lu).abs() < 1e-4);
    let tp = report.max_true_peak_dbtp.unwrap();
    let got = amp_to_db(f64::from(m.out_true_peak[0].max(m.out_true_peak[1])));
    assert!((got - tp).abs() < 1e-4, "{got} vs {tp}");
    assert!(m.momentary_lufs.is_finite() && m.short_term_lufs.is_finite());
}

/// Coordinator's end-to-end test (É4): the host's reset (stop, relocate)
/// restarts the sliding windows and keeps integrated loudness and
/// range; only `reset_integrated` (the UI button) clears them.
#[test]
fn host_reset_keeps_integrated_and_the_button_clears_it() {
    let mut e = Engine::new();
    let (l, r) = faded_tone(1000.0, 0.3, 0.0, 8.0);
    run(&mut e, &l, &r, 512);
    let before = e.take_meters();
    assert!(before.integrated_lufs.is_finite());

    e.reset();
    let after = e.take_meters();
    assert_eq!(after.integrated_lufs, before.integrated_lufs);
    assert_eq!(after.loudness_range_lu, before.loudness_range_lu);
    assert_eq!(after.momentary_lufs, f32::NEG_INFINITY);
    assert_eq!(after.short_term_lufs, f32::NEG_INFINITY);

    // Listening on: the second pass accumulates into the same integrated.
    let (ql, qr) = faded_tone(1000.0, 0.15, 0.0, 8.0);
    run(&mut e, &ql, &qr, 512);
    let both = e.take_meters();
    assert!(both.integrated_lufs < before.integrated_lufs);
    let mut cat_l = run(&mut Engine::new(), &l, &r, 512).0;
    cat_l.extend(run(&mut Engine::new(), &ql, &qr, 512).0);
    // Same as one programme measured offline, up to the 400 ms windows
    // around the cut (restarted by the reset, not by the file).
    let offline = measure(&cat_l, &cat_l, SR).integrated_lufs.unwrap();
    assert!((f64::from(both.integrated_lufs) - offline).abs() < 0.1);

    e.reset_integrated();
    let cleared = e.take_meters();
    assert_eq!(cleared.integrated_lufs, f32::NEG_INFINITY);
    assert_eq!(cleared.loudness_range_lu, 0.0);
}

#[test]
fn meters_do_not_change_the_output() {
    // Taking readings and resetting the integrated loudness in between
    // blocks leaves the output bit for bit as without.
    let (l, r) = faded_tone(440.0, 0.7, 0.3, 2.0);
    let mut a = Engine::new();
    a.set_param(ParamId::OUTPUT_GAIN, 2.0);
    let mut b = a.clone();
    let want = run(&mut a, &l, &r, 512);
    let (mut gl, mut gr) = (l.clone(), r.clone());
    for (k, (cl, cr)) in gl.chunks_mut(512).zip(gr.chunks_mut(512)).enumerate() {
        b.process(cl, cr);
        let _ = b.take_meters();
        if k % 7 == 3 {
            b.reset_integrated();
        }
    }
    assert!(
        want.0
            .iter()
            .zip(&gl)
            .all(|(x, y)| x.to_bits() == y.to_bits())
    );
    assert!(
        want.1
            .iter()
            .zip(&gr)
            .all(|(x, y)| x.to_bits() == y.to_bits())
    );
}

#[test]
fn sample_rate_change_starts_the_meters_over() {
    let mut e = Engine::new();
    let (l, r) = faded_tone(1000.0, 0.3, 0.0, 2.0);
    run(&mut e, &l, &r, 512);
    assert!(e.take_meters().integrated_lufs.is_finite());
    e.prepare(48_000.0, 512);
    assert!(
        e.take_meters().integrated_lufs.is_finite(),
        "same rate: kept"
    );
    e.prepare(96_000.0, 512);
    assert_eq!(e.take_meters().integrated_lufs, f32::NEG_INFINITY);
}

/// ADR 0006 É5: the output correlation equals the offline analysis to
/// 0.01 on a steady signal; band correlations follow the imager's
/// crossovers; mono loss reads 0 for mono and climbs high for opposite
/// polarity (the 300 ms average still holds a trace of the mono part).
#[test]
fn correlation_and_mono_loss_follow_the_output() {
    use mastering_protocol::ImagerField;

    let n = (3.0 * SR) as usize;
    let tone = |f: f64, a: f64| -> Vec<f32> {
        (0..n)
            .map(|i| (a * (std::f64::consts::TAU * f * i as f64 / SR).sin()) as f32)
            .collect()
    };
    // Low band mono (60 Hz), high band opposite polarity (9 kHz).
    let lo = tone(60.0, 0.3);
    let hi = tone(9_000.0, 0.2);
    let l: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| a + b).collect();
    let r: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| a - b).collect();
    let mut e = Engine::new();
    e.prepare(SR, 512);
    e.set_param(ParamId::imager(ImagerField::Xover1), 200.0);
    e.set_param(ParamId::imager(ImagerField::Xover3), 6_000.0);
    let (ol, or) = run(&mut e, &l, &r, 512);
    let f = e.take_meters();
    let tail = n / 2;
    let offline = mastering_analysis::analyze(&ol[tail..], &or[tail..], SR)
        .stereo
        .correlation
        .unwrap();
    assert!(
        (f64::from(f.correlation) - offline).abs() < 0.01,
        "{} vs {offline}",
        f.correlation
    );
    assert!(f.band_correlation[0] > 0.99, "{:?}", f.band_correlation);
    assert!(f.band_correlation[3] < -0.99, "{:?}", f.band_correlation);

    let mut e = Engine::new();
    e.prepare(SR, 512);
    run(&mut e, &lo, &lo, 512);
    let f = e.take_meters();
    assert!(
        f.mono_loss_db.abs() < 1e-3 && f.correlation > 0.999,
        "{f:?}"
    );
    let neg: Vec<f32> = lo.iter().map(|v| -v).collect();
    run(&mut e, &lo, &neg, 512);
    let f = e.take_meters();
    assert!(f.correlation < -0.999 && f.mono_loss_db > 40.0, "{f:?}");
}

#[test]
fn input_is_measured_like_the_output() {
    // Neutral chain except the output gain (−6 dB): the input reads the
    // output's loudness and true peak, 6 dB higher.
    let mut e = Engine::new();
    e.set_param(ParamId::OUTPUT_GAIN, -6.0);
    let (l, r) = faded_tone(997.0, 0.5, 0.3, 5.0);
    run(&mut e, &l, &r, 512);
    let m = e.take_meters();
    let d = |a: f32, b: f32| (a - b - 6.0).abs();
    assert!(d(m.in_integrated_lufs, m.integrated_lufs) < 0.05);
    assert!(d(m.in_short_term_lufs, m.short_term_lufs) < 0.05);
    assert!(d(m.in_momentary_lufs, m.momentary_lufs) < 0.05);
    let tp = |x: [f32; 2]| amp_to_db(f64::from(x[0].max(x[1]))) as f32;
    assert!(d(tp(m.in_true_peak), tp(m.out_true_peak)) < 0.05);
    assert!(m.in_true_peak[0] >= m.in_peak[0]);
    // The user's reset clears both integrated loudnesses.
    e.reset_integrated();
    run(&mut e, &l[..4800], &r[..4800], 512);
    let m = e.take_meters();
    // Less than one 400 ms block since: no integrated loudness on
    // either side.
    assert!(!m.in_integrated_lufs.is_finite() && !m.integrated_lufs.is_finite());
}
