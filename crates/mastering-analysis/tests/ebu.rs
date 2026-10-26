//! Conformance with EBU Tech 3341 (loudness) and Tech 3342 (loudness
//! range): the synthetic test cases (stereo 1 kHz sines), regenerated
//! here at the six sample rates of the cahier des charges. The
//! programme-material cases need the EBU files and are not included.

use mastering_analysis::{LoudnessMeter, PeakMeter, measure, measure_mono};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

/// Feed a phase-continuous stereo 1 kHz sine, segment by segment
/// (`(dBFS peak, seconds)`), in blocks of `block` frames.
fn feed(meter: &mut LoudnessMeter, segments: &[(f64, f64)], block: usize) {
    let sr = meter.sample_rate();
    let mut l = vec![0.0f32; block];
    let mut t = 0u64;
    for &(db, secs) in segments {
        let amp = 10f64.powf(db / 20.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut left = (secs * sr).round() as usize;
        while left > 0 {
            let n = left.min(block);
            for x in &mut l[..n] {
                #[allow(clippy::cast_precision_loss)]
                let ph = std::f64::consts::TAU * 1_000.0 * t as f64 / sr;
                *x = (amp * ph.sin()) as f32;
                t += 1;
            }
            meter.process(&l[..n], &l[..n]);
            left -= n;
        }
    }
}

fn assert_near(got: f64, want: f64, tol: f64, what: &str) {
    assert!(
        (got - want).abs() <= tol,
        "{what}: {got:.3} vs {want} ±{tol}"
    );
}

#[test]
fn tech3341_cases_1_and_2_constant_sine() {
    for sr in RATES {
        for level in [-23.0, -33.0] {
            let mut m = LoudnessMeter::new(sr);
            feed(&mut m, &[(level, 20.0)], 4096);
            let what = format!("{sr} Hz, {level} dBFS");
            assert_near(m.momentary_lufs(), level, 0.1, &format!("{what} M"));
            assert_near(m.short_term_lufs(), level, 0.1, &format!("{what} S"));
            assert_near(m.integrated_lufs(), level, 0.1, &format!("{what} I"));
        }
    }
}

#[test]
fn tech3341_cases_3_to_5_gating() {
    let cases: [&[(f64, f64)]; 3] = [
        &[(-36.0, 10.0), (-23.0, 60.0), (-36.0, 10.0)],
        &[
            (-72.0, 10.0),
            (-36.0, 10.0),
            (-23.0, 60.0),
            (-36.0, 10.0),
            (-72.0, 10.0),
        ],
        &[(-26.0, 20.0), (-20.0, 20.1), (-26.0, 20.0)],
    ];
    for sr in RATES {
        for (i, case) in cases.iter().enumerate() {
            let mut m = LoudnessMeter::new(sr);
            feed(&mut m, case, 4096);
            assert_near(
                m.integrated_lufs(),
                -23.0,
                0.1,
                &format!("{sr} Hz, case {}", i + 3),
            );
        }
    }
}

#[test]
fn tech3342_cases_1_to_4_loudness_range() {
    let cases: [(&[(f64, f64)], f64); 4] = [
        (&[(-20.0, 20.0), (-30.0, 20.0)], 10.0),
        (&[(-20.0, 20.0), (-15.0, 20.0)], 5.0),
        (&[(-40.0, 20.0), (-20.0, 20.0)], 20.0),
        (
            &[
                (-50.0, 20.0),
                (-35.0, 20.0),
                (-20.0, 20.0),
                (-35.0, 20.0),
                (-50.0, 20.0),
            ],
            15.0,
        ),
    ];
    for sr in RATES {
        for (i, (case, lra)) in cases.iter().enumerate() {
            let mut m = LoudnessMeter::new(sr);
            feed(&mut m, case, 4096);
            assert_near(
                m.loudness_range_lu(),
                *lra,
                1.0,
                &format!("{sr} Hz, LRA case {}", i + 1),
            );
        }
    }
}

/// Same audio, any block size: identical values, bit for bit.
#[test]
fn block_size_does_not_change_anything() {
    let segments = [(-30.0, 4.0), (-18.0, 3.3), (-40.0, 2.0)];
    let mut reference = LoudnessMeter::new(48_000.0);
    feed(&mut reference, &segments, 4096);
    for block in [1, 64, 127, 4801] {
        let mut m = LoudnessMeter::new(48_000.0);
        feed(&mut m, &segments, block);
        assert_eq!(m.momentary_lufs(), reference.momentary_lufs());
        assert_eq!(m.short_term_lufs(), reference.short_term_lufs());
        assert_eq!(m.integrated_lufs(), reference.integrated_lufs());
        assert_eq!(m.loudness_range_lu(), reference.loudness_range_lu());
        assert_eq!(m.max_momentary_lufs(), reference.max_momentary_lufs());
    }
}

#[test]
fn silence_start_and_resets() {
    let mut m = LoudnessMeter::new(48_000.0);
    assert_eq!(m.momentary_lufs(), f64::NEG_INFINITY);
    assert_eq!(m.integrated_lufs(), f64::NEG_INFINITY);
    assert_eq!(m.loudness_range_lu(), 0.0);
    // Below the absolute gate: no integrated value.
    feed(&mut m, &[(-80.0, 2.0)], 4096);
    assert!(m.momentary_lufs() < -70.0);
    assert_eq!(m.integrated_lufs(), f64::NEG_INFINITY);

    // The three gating blocks that straddle the silence/tone edge pass
    // both gates (BS.1770 counts them) and pull the result down: long
    // enough a tone keeps that under 0.05 LU.
    feed(&mut m, &[(-23.0, 20.0)], 4096);
    let integrated = m.integrated_lufs();
    assert_near(integrated, -23.0, 0.1, "integrated");
    // Transport stop: windows restart, integrated is kept.
    m.reset_windows();
    assert_eq!(m.momentary_lufs(), f64::NEG_INFINITY);
    assert_eq!(m.short_term_lufs(), f64::NEG_INFINITY);
    assert_eq!(m.integrated_lufs(), integrated);
    // User reset: everything goes.
    m.reset();
    assert_eq!(m.integrated_lufs(), f64::NEG_INFINITY);
    assert_eq!(m.max_momentary_lufs(), f64::NEG_INFINITY);
    // Non-finite input counts as silence.
    m.process(&[f32::NAN; 48_000], &[f32::INFINITY; 48_000]);
    assert!(m.momentary_lufs() < -70.0);
}

#[test]
fn peak_meter_reads_sample_and_true_peak() {
    // Quarter-rate sine at 45°: samples at ±A/√2, true peak A.
    let sr = 48_000.0;
    let amp = 0.9f64;
    let x: Vec<f32> = (0..48_000)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let ph = std::f64::consts::FRAC_PI_2 * i as f64 + std::f64::consts::FRAC_PI_4;
            (amp * ph.sin()) as f32
        })
        .collect();
    let mut p = PeakMeter::new();
    p.process(&x, &x);
    let sp = 20.0 * f64::from(p.sample_peak()[0]).log10();
    let tp = 20.0 * f64::from(p.true_peak()[0]).log10();
    assert_near(sp, 20.0 * amp.log10() - 3.01, 0.01, "sample peak");
    assert_near(tp, 20.0 * amp.log10(), 0.2, "true peak");
    assert_eq!(p.clipped_samples(), 0);
    let r = measure(&x, &x, sr);
    assert_near(
        r.max_true_peak_dbtp.unwrap(),
        20.0 * amp.log10(),
        0.2,
        "report TP",
    );

    // Full-scale samples are counted as clipped, per channel.
    let mut p = PeakMeter::new();
    p.process(&[1.0, 0.5, -1.0], &[0.0, 1.2, 0.0]);
    assert_eq!(p.clipped_samples(), 3);
}

#[test]
fn report_of_a_known_signal() {
    // 10 s of -23 dBFS stereo 1 kHz sine.
    let sr = 48_000.0;
    let amp = 10f64.powf(-23.0 / 20.0);
    let x: Vec<f32> = (0..480_000)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let ph = std::f64::consts::TAU * 1_000.0 * i as f64 / sr;
            (amp * ph.sin()) as f32
        })
        .collect();
    let r = measure(&x, &x, sr);
    assert_eq!(r.frames, 480_000);
    assert!((r.duration_s - 10.0).abs() < 1e-12);
    assert_near(r.integrated_lufs.unwrap(), -23.0, 0.1, "I");
    assert!(r.loudness_range_lu < 0.1);
    assert_near(r.max_sample_peak_dbfs.unwrap(), -23.0, 0.01, "sample peak");
    assert_near(r.rms_dbfs.unwrap(), -26.01, 0.01, "RMS");
    assert_near(r.crest_factor_db.unwrap(), 3.01, 0.02, "crest");
    assert_near(r.plr_db.unwrap(), 0.0, 0.2, "PLR");
    assert_eq!(r.clipped_samples, 0);
    // One short-term point per second from 3 s.
    let times: Vec<f64> = r.short_term_series.iter().map(|p| p.time_s).collect();
    assert_eq!(times, [3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
    for p in &r.short_term_series {
        assert_near(p.short_term_lufs.unwrap(), -23.0, 0.1, "series");
    }

    // Silence: levels are absent, not -inf.
    let r = measure(&[0.0; 48_000], &[0.0; 48_000], sr);
    assert_eq!(r.integrated_lufs, None);
    assert_eq!(r.max_true_peak_dbtp, None);
    assert_eq!(r.crest_factor_db, None);
}

#[cfg(feature = "serde")]
#[test]
fn report_serializes_to_valid_json() {
    let r = measure(&[0.0; 4800], &[0.25; 4800], 48_000.0);
    let json = serde_json::to_string(&r).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(v["integrated_lufs"].is_null());
    assert!(v["sample_peak_dbfs"][0].is_null());
    assert!((v["sample_peak_dbfs"][1].as_f64().unwrap() - 20.0 * 0.25f64.log10()).abs() < 1e-6);
}

/// BS.1770: a mono signal is one channel of weight 1, 3.01 LU under the
/// same samples on both channels of a stereo bus. Peaks are the same,
/// clipped samples are counted once.
#[test]
fn mono_is_one_channel() {
    let sr = 48_000.0;
    let amp = 10f64.powf(-23.0 / 20.0);
    let mut x: Vec<f32> = (0..10 * 48_000)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let t = f64::from(i) / sr;
            (amp * (std::f64::consts::TAU * 1_000.0 * t).sin()) as f32
        })
        .collect();
    x[100] = 1.0;
    let mono = measure_mono(&x, sr);
    let dual = measure(&x, &x, sr);
    assert_eq!((mono.channels, dual.channels), (1, 2));
    let shift = 10.0 * 2f64.log10();
    assert_near(
        mono.integrated_lufs.unwrap(),
        dual.integrated_lufs.unwrap() - shift,
        1e-6,
        "integrated",
    );
    assert_near(
        mono.integrated_lufs.unwrap(),
        -23.0 - shift,
        0.1,
        "mono -23 dBFS sine",
    );
    assert_near(
        mono.max_short_term_lufs.unwrap(),
        dual.max_short_term_lufs.unwrap() - shift,
        1e-6,
        "short-term",
    );
    assert_eq!(mono.loudness_range_lu, dual.loudness_range_lu);
    assert_eq!(mono.true_peak_dbtp, dual.true_peak_dbtp);
    assert_eq!(mono.sample_peak_dbfs, dual.sample_peak_dbfs);
    assert_eq!(mono.rms_dbfs, dual.rms_dbfs);
    assert_eq!((mono.clipped_samples, dual.clipped_samples), (1, 2));
}
