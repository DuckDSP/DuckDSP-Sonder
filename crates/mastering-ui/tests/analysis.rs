//! The editor's side of the audio transport: meter ballistics and held
//! values, the spectrum read from the rings, the reset command.

use std::sync::Arc;

use mastering_analysis::{AnalysisShared, MeterFrame};
use mastering_ui::{AnalysisReader, MeterDisplay};

fn sine(freq: f64, sr: f64, amp: f64, start: usize, n: usize) -> Vec<f32> {
    (start..start + n)
        .map(|i| (amp * (std::f64::consts::TAU * freq * i as f64 / sr).sin()) as f32)
        .collect()
}

#[test]
fn bars_fall_and_maxima_are_held() {
    let mut d = MeterDisplay::default();
    d.update(
        &MeterFrame {
            out_peak: [1.0, 0.5],
            out_true_peak: [1.12, 0.5],
            clipped_samples: 3,
            ..MeterFrame::default()
        },
        0.0,
    );
    assert!(d.out_db[0].abs() < 1e-6);
    assert!((d.out_db[1] + 6.02).abs() < 0.01);
    assert!((d.true_peak_max_db - 0.98).abs() < 0.01);
    // Half a second of silence: bars fall 10 dB, maxima stay.
    d.update(&MeterFrame::default(), 0.5);
    assert!((d.out_db[0] + 10.0).abs() < 1e-4);
    assert!((d.true_peak_max_db - 0.98).abs() < 0.01);
    assert_eq!(d.clipped, 3);
    // Below the floor: empty bar.
    d.update(&MeterFrame::default(), 3.0);
    assert_eq!(d.out_db[0], f32::NEG_INFINITY);
    d.reset_held();
    assert_eq!(d.true_peak_max_db, f32::NEG_INFINITY);
    assert_eq!(d.clipped, 0);
}

#[test]
fn spectrum_shows_the_tone_before_and_after() {
    let sr = 44_100.0;
    let shared = Arc::new(AnalysisShared::default());
    let mut r = AnalysisReader::new(shared.clone());
    assert!(r.frame(0.0).spectrum.is_none(), "sample rate unknown");
    shared.sample_rate.store(sr);
    assert!(r.frame(0.01).spectrum.is_none(), "not enough samples");
    let mut k = 0;
    for _ in 0..16 {
        shared.pre.push(
            &sine(1_000.0, sr, 0.5, k, 1024),
            &sine(1_000.0, sr, 0.5, k, 1024),
        );
        shared.post.push(
            &sine(250.0, sr, 0.5, k, 1024),
            &sine(250.0, sr, 0.5, k, 1024),
        );
        k += 1024;
    }
    let v = r.frame(0.02);
    assert_eq!(v.sample_rate, Some(sr));
    let s = v.spectrum.expect("spectrum");
    let peak = |db: &[f32]| {
        let i = (0..db.len())
            .max_by(|&a, &b| db[a].total_cmp(&db[b]))
            .unwrap();
        f64::from(s.freqs[i])
    };
    assert!((peak(s.pre_db) / 1_000.0).log2().abs() < 1.0 / 12.0);
    assert!((peak(s.post_db) / 250.0).log2().abs() < 1.0 / 12.0);
}

#[test]
fn reset_asks_the_audio_thread_and_clears_held_values() {
    let shared = Arc::new(AnalysisShared::default());
    let mut r = AnalysisReader::new(shared.clone());
    shared.meters.publish(&MeterFrame {
        out_true_peak: [0.9; 2],
        integrated_lufs: -9.0,
        ..MeterFrame::default()
    });
    assert!(r.frame(0.0).meters.true_peak_max_db.is_finite());
    let mut seen = 0;
    assert!(!shared.commands.take_reset_integrated(&mut seen));
    r.reset();
    assert!(shared.commands.take_reset_integrated(&mut seen));
    let m = r.frame(0.1).meters;
    assert_eq!(m.true_peak_max_db, f32::NEG_INFINITY);
    // Loudness values come from the audio thread, which resets them.
    assert_eq!(m.integrated_lufs, -9.0);
}
