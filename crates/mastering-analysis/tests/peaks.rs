//! Band peaks and peak events (analysis version 3) on signals whose
//! answer is known.

use mastering_analysis::peaks::peaks;
use std::f64::consts::TAU;

const SR: f64 = 48_000.0;

fn sine(f: f64, amp: f64, i: usize) -> f64 {
    amp * (TAU * f * i as f64 / SR).sin()
}

/// 4 s of a 125 Hz sine at 0.3, with a 3.5 kHz burst at 0.6 between 2.0
/// and 2.1 s and a smaller one (0.3) at 3.0 s.
fn signal() -> Vec<f32> {
    (0..4 * 48_000)
        .map(|i| {
            let t = i as f64 / SR;
            let mut x = sine(125.0, 0.3, i);
            if (2.0..2.1).contains(&t) {
                x += sine(3_500.0, 0.6, i);
            }
            if (3.0..3.1).contains(&t) {
                x += sine(3_500.0, 0.3, i);
            }
            x as f32
        })
        .collect()
}

#[test]
fn band_peaks_find_the_band_level_and_its_moments() {
    let x = signal();
    let p = peaks(&x, &x, SR);
    let band = |name: &str| p.bands.iter().find(|b| b.name == name).unwrap();
    let low = band("low");
    let peak = low.peak_dbfs.unwrap();
    assert!(
        (peak - 20.0 * 0.3f64.log10()).abs() < 1.5,
        "low peak {peak}"
    );
    // A sine: crest of 3 dB.
    assert!(
        (low.crest_db.unwrap() - 3.01).abs() < 0.5,
        "{:?}",
        low.crest_db
    );
    let hm = band("high_mid");
    assert!(
        (hm.peak_dbfs.unwrap() - 20.0 * 0.6f64.log10()).abs() < 1.5,
        "{:?}",
        hm.peak_dbfs
    );
    let times: Vec<f64> = hm.loudest.iter().map(|m| m.time_s).collect();
    assert!(times.len() >= 2, "{times:?}");
    assert!(
        (times[0] - 2.0).abs() < 0.11 && (times[1] - 3.0).abs() < 0.11,
        "{times:?}"
    );
    // A transient band has a high crest factor.
    assert!(hm.crest_db.unwrap() > 10.0);
    assert!(band("high").peak_dbfs.is_none_or(|p| p < -15.0));
}

#[test]
fn peak_events_point_at_the_burst_and_its_band() {
    let x = signal();
    let p = peaks(&x, &x, SR);
    let first = &p.events[0];
    assert!((first.time_s - 2.0).abs() < 0.11, "{}", first.time_s);
    assert_eq!(first.dominant_band, "high_mid");
    assert!(first.true_peak_dbtp > -1.5 && first.true_peak_dbtp < 0.5);
    assert_eq!(first.band_peaks_dbfs.len(), 5);
    // Spaced at least 0.5 s apart, loudest first.
    for w in p.events.windows(2) {
        assert!(w[0].true_peak_dbtp >= w[1].true_peak_dbtp);
    }
    for (i, a) in p.events.iter().enumerate() {
        for b in &p.events[i + 1..] {
            assert!((a.time_s - b.time_s).abs() >= 0.5 - 1e-9);
        }
    }
    assert!(p.events.len() <= 10);
}

#[test]
fn silence_has_no_peaks() {
    let x = vec![0.0f32; 48_000];
    let p = peaks(&x, &x, SR);
    assert!(p.events.is_empty());
    assert!(
        p.bands
            .iter()
            .all(|b| b.peak_dbfs.is_none() && b.loudest.is_empty())
    );
}
