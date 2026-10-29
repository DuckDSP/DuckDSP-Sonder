//! Whole-file analysis (ADR 0005 É3): spectrum level and slope, band
//! energies, stereo statistics and sections on signals whose answer is
//! known.

use mastering_analysis::full::{BANDS, SECTION_S, analyze, fft_size};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

struct Rng(u64);

impl Rng {
    /// Uniform in [-1, 1).
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

fn white(seed: u64, n: usize, amp: f64) -> Vec<f32> {
    let mut r = Rng(seed);
    (0..n).map(|_| (r.next() * amp) as f32).collect()
}

/// Paul Kellet's refined pink filter (±0.05 dB above 9.2 Hz at 44.1 kHz).
fn pink(seed: u64, n: usize) -> Vec<f32> {
    let mut r = Rng(seed);
    let mut b = [0.0f64; 7];
    (0..n)
        .map(|_| {
            let w = r.next();
            b[0] = 0.99886 * b[0] + w * 0.0555179;
            b[1] = 0.99332 * b[1] + w * 0.0750759;
            b[2] = 0.96900 * b[2] + w * 0.1538520;
            b[3] = 0.86650 * b[3] + w * 0.3104856;
            b[4] = 0.55000 * b[4] + w * 0.5329522;
            b[5] = -0.7616 * b[5] - w * 0.0168980;
            let y = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
            b[6] = w * 0.115926;
            (y * 0.05) as f32
        })
        .collect()
}

fn sine(freq: f64, sr: f64, n: usize, amp: f64) -> Vec<f32> {
    (0..n)
        .map(|i| (amp * (std::f64::consts::TAU * freq * i as f64 / sr).sin()) as f32)
        .collect()
}

#[test]
fn fft_size_keeps_the_resolution() {
    assert_eq!(fft_size(48_000.0), 32_768);
    assert_eq!(fft_size(44_100.0), 32_768);
    assert_eq!(fft_size(96_000.0), 65_536);
    assert_eq!(fft_size(192_000.0), 131_072);
}

#[test]
fn pink_noise_is_flat_and_white_noise_rises_3_db_per_octave() {
    let sr = 44_100.0;
    let n = (30.0 * sr) as usize;
    let p = pink(1, n);
    let a = analyze(&p, &pink(2, n), sr);
    let slope = a.spectrum.slope_db_per_oct.unwrap();
    assert!(slope.abs() < 0.5, "pink slope {slope}");

    let w = white(3, n, 0.5);
    let a = analyze(&w, &white(4, n, 0.5), sr);
    let slope = a.spectrum.slope_db_per_oct.unwrap();
    assert!((slope - 3.0).abs() < 0.5, "white slope {slope}");
    // Bands are 1/6 octave apart from 20 Hz, up to 0.45 fs here.
    let f = &a.spectrum.freqs_hz;
    assert!((f[0] - 20.0).abs() < 1e-9 && (f[6] - 40.0).abs() < 1e-9);
    assert!(
        *f.last().unwrap() <= 0.45 * sr && *f.last().unwrap() > 0.45 * sr / 2f64.powf(1.0 / 6.0)
    );
}

#[test]
fn a_sine_reads_its_rms_level_in_its_band_at_every_rate() {
    for sr in RATES {
        let n = (5.0 * sr) as usize;
        let s = sine(1_000.0, sr, n, 0.5);
        let a = analyze(&s, &s, sr);
        let expect = 20.0 * 0.5f64.log10() - 3.0103;
        let low_mid = a.bands.iter().find(|b| b.name == "low_mid").unwrap();
        let level = low_mid.level_db.unwrap();
        assert!(
            (level - expect).abs() < 0.1,
            "{sr}: band {level} vs {expect}"
        );
        assert!(
            low_mid.share_db.unwrap().abs() < 0.01,
            "{sr}: share {:?}",
            low_mid.share_db
        );
        // The 1/6-octave band that holds 1 kHz.
        let half = 2f64.powf(1.0 / 12.0);
        let k = a
            .spectrum
            .freqs_hz
            .iter()
            .position(|f| f / half <= 1_000.0 && 1_000.0 < f * half)
            .unwrap();
        let level = a.spectrum.level_db[k].unwrap();
        assert!((level - expect).abs() < 0.1, "{sr}: spectrum {level}");
        // Other bands hold almost nothing of it (the file starts and
        // stops abruptly: a little broadband energy).
        let sub = a.bands.iter().find(|b| b.name == "sub").unwrap();
        assert!(
            sub.share_db.unwrap() < -50.0,
            "{sr}: sub {:?}",
            sub.share_db
        );
    }
}

#[test]
fn band_edges_follow_the_table_and_the_nyquist_frequency() {
    let s = sine(1_000.0, 44_100.0, 44_100, 0.5);
    let a = analyze(&s, &s, 44_100.0);
    assert_eq!(a.bands.len(), BANDS.len());
    assert_eq!(a.bands.last().unwrap().to_hz, 20_000.0);
    assert!(a.levels.integrated_lufs.is_some());
}

#[test]
fn mono_content_correlates_fully_and_loses_nothing_in_mono() {
    let sr = 48_000.0;
    let x = pink(5, (10.0 * sr) as usize);
    let a = analyze(&x, &x, sr);
    let st = &a.stereo;
    assert!((st.correlation.unwrap() - 1.0).abs() < 1e-9);
    assert_eq!(st.side_rms_dbfs, None);
    assert_eq!(st.side_to_mid_db, None);
    assert!(
        st.mono_loss_lu.unwrap().abs() < 1e-6,
        "{:?}",
        st.mono_loss_lu
    );
    for b in &st.band_correlation {
        assert!((b.correlation.unwrap() - 1.0).abs() < 1e-6, "{b:?}");
    }
}

#[test]
fn opposite_channels_cancel_in_mono() {
    let sr = 48_000.0;
    let x = pink(6, (10.0 * sr) as usize);
    let y: Vec<f32> = x.iter().map(|v| -v).collect();
    let a = analyze(&x, &y, sr);
    let st = &a.stereo;
    assert!((st.correlation.unwrap() + 1.0).abs() < 1e-9);
    assert_eq!(st.mid_rms_dbfs, None);
    assert_eq!(st.mono_loss_lu, None, "the mono sum is silent");
}

#[test]
fn unrelated_channels_read_zero_correlation_and_3_lu_mono_loss() {
    let sr = 48_000.0;
    let n = (20.0 * sr) as usize;
    let a = analyze(&pink(7, n), &pink(8, n), sr);
    let st = &a.stereo;
    assert!(st.correlation.unwrap().abs() < 0.02, "{:?}", st.correlation);
    assert!(
        st.side_to_mid_db.unwrap().abs() < 0.2,
        "{:?}",
        st.side_to_mid_db
    );
    assert!(
        (st.mono_loss_lu.unwrap() - 3.01).abs() < 0.2,
        "{:?}",
        st.mono_loss_lu
    );
}

#[test]
fn correlation_is_read_per_band() {
    // In phase at 100 Hz, opposite at 8 kHz.
    let sr = 48_000.0;
    let n = (5.0 * sr) as usize;
    let (lo, hi) = (sine(100.0, sr, n, 0.3), sine(8_000.0, sr, n, 0.3));
    let l: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| a + b).collect();
    let r: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| a - b).collect();
    let a = analyze(&l, &r, sr);
    let band = |name| {
        a.stereo
            .band_correlation
            .iter()
            .find(|b| b.name == name)
            .unwrap()
            .correlation
            .unwrap()
    };
    assert!((band("low") - 1.0).abs() < 0.01, "{}", band("low"));
    assert!((band("high") + 1.0).abs() < 0.01, "{}", band("high"));
    // Equal levels in and out of phase: the whole file reads 0.
    assert!(a.stereo.correlation.unwrap().abs() < 0.01);
}

#[test]
fn sections_cover_the_file_and_match_the_short_term_series() {
    let sr = 48_000.0;
    let n = (10.5 * sr) as usize;
    // Quiet first section, loud after: the sections show it.
    let mut x = white(9, n, 0.5);
    for v in &mut x[..(SECTION_S * sr) as usize] {
        *v *= 0.1;
    }
    let a = analyze(&x, &x, sr);
    let starts: Vec<f64> = a.sections.iter().map(|s| s.start_s).collect();
    assert_eq!(starts, vec![0.0, 3.0, 6.0], "the last 1.5 s are left out");
    let loud: Vec<f64> = a
        .sections
        .iter()
        .map(|s| s.loudness_lufs.unwrap())
        .collect();
    assert!((loud[1] - loud[0] - 20.0).abs() < 0.1, "{loud:?}");
    let st = &a.levels.short_term_series;
    assert_eq!(
        Some(loud[0]),
        st.iter().find(|p| p.time_s == 3.0).unwrap().short_term_lufs
    );
    for s in &a.sections {
        assert!((s.correlation.unwrap() - 1.0).abs() < 1e-9);
        assert!(s.sample_peak_dbfs.unwrap() <= 20.0 * 0.5f64.log10() + 1e-6);
    }
}

#[test]
fn silence_gives_no_levels_and_no_panics() {
    let z = vec![0.0f32; 48_000];
    let a = analyze(&z, &z, 48_000.0);
    assert!(a.spectrum.level_db.iter().all(Option::is_none));
    assert_eq!(a.spectrum.slope_db_per_oct, None);
    assert_eq!(a.stereo.correlation, None);
    assert!(
        a.bands
            .iter()
            .all(|b| b.level_db.is_none() && b.share_db.is_none())
    );
    // An empty file too.
    let a = analyze(&[], &[], 48_000.0);
    assert!(a.sections.is_empty());
}

#[test]
fn steady_noise_barely_moves_and_a_gated_band_does() {
    let sr = 48_000.0;
    let n = (sr * 20.0) as usize;
    let steady = pink(7, n);
    let r = analyze(&steady, &steady, sr);
    assert_eq!(r.band_dynamics.len(), BANDS.len());
    for b in &r.band_dynamics {
        let rel = b.relative_range_db.unwrap();
        // A few dB of estimation noise (fewest bins in the sub band).
        assert!(rel < 4.5, "{}: {rel}", b.name);
    }

    // A 4 kHz tone 12 dB above the noise's high-mid band, on for 1 s
    // every 4 s: only the high mids move on their own.
    let mut gated = steady.clone();
    let tone = sine(4_000.0, sr, n, 0.3);
    for (i, x) in gated.iter_mut().enumerate() {
        if (i as f64 / sr) % 4.0 < 1.0 {
            *x += tone[i];
        }
    }
    let r = analyze(&gated, &gated, sr);
    let band = |name| r.band_dynamics.iter().find(|b| b.name == name).unwrap();
    let hm = band("high_mid");
    assert!(hm.relative_range_db.unwrap() > 10.0, "{hm:?}");
    assert!(hm.relative_peak_db.unwrap() > 10.0, "{hm:?}");
    assert!(band("sub").relative_range_db.unwrap() < hm.relative_range_db.unwrap());

    // Silence: no blocks, no figures.
    let silent = vec![0.0f32; n];
    let r = analyze(&silent, &silent, sr);
    assert!(r.band_dynamics.iter().all(|b| b.range_db.is_none()));
}

#[test]
fn a_click_track_reads_its_tempo() {
    for &(bpm, sr) in &[(120.0, 48_000.0), (95.0, 44_100.0), (140.0, 96_000.0)] {
        let n = (sr * 20.0) as usize;
        let period = 60.0 / bpm * sr;
        let noise = white(3, n, 0.01);
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = (i as f64 % period) / sr;
                let click = if t < 0.03 {
                    (-t * 120.0).exp() * 0.5
                } else {
                    0.0
                };
                noise[i] + (click * (i as f64 * 0.3).sin()) as f32
            })
            .collect();
        let t = analyze(&x, &x, sr).tempo.expect("a tempo");
        assert!((t.bpm - bpm).abs() < 1.0, "{bpm}: {t:?}");
        assert!(t.confidence > 0.3, "{bpm}: {t:?}");
    }
    let short = white(1, 48_000 * 5, 0.1);
    assert!(analyze(&short, &short, 48_000.0).tempo.is_none());
}
