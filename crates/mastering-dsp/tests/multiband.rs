//! Multiband compressor (ADR 0006, É4): flat recombination, all-pass
//! impulse response, gain reduction per band, moving crossovers, band
//! count, solo, bypass, block size, sample rates.

use std::f64::consts::PI;

use mastering_dsp::compressor::static_curve_db;
use mastering_dsp::multiband::MB_KNEE_DB;
use mastering_dsp::{MultibandDynamics, StereoProcessor};
use mastering_protocol::{Detection, EngineState, MB_BANDS, MbBandCount, MultibandSettings};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

/// On, every band bypassed (inactive).
fn inactive(count: MbBandCount) -> MultibandSettings {
    let mut s = MultibandSettings::from_state(&EngineState::default());
    s.bypass = false;
    s.band_count = count;
    for b in &mut s.bands {
        b.bypass = true;
    }
    s
}

fn module(sr: f64, s: &MultibandSettings) -> MultibandDynamics {
    let mut m = MultibandDynamics::new();
    m.prepare(sr, 512);
    m.snap(s);
    m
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

fn run(m: &mut MultibandDynamics, l: &[f32], r: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        m.process(a, b);
    }
    (l, r)
}

/// Magnitude (dB) of a real impulse response at `freq`.
fn response_db(h: &[f32], sr: f64, freq: f64) -> f64 {
    let w = 2.0 * PI * freq / sr;
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &v) in h.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let p = w * n as f64;
        re += f64::from(v) * p.cos();
        im -= f64::from(v) * p.sin();
    }
    10.0 * (re * re + im * im).log10()
}

#[test]
fn inactive_bands_recombine_flat_at_every_rate() {
    for count in MbBandCount::ALL {
        for sr in RATES {
            let mut m = module(sr, &inactive(count));
            let mut x = vec![0.0f32; 1 << 15];
            x[0] = 1.0;
            let (h, _) = run(&mut m, &x, &x, 512);
            let mut f = 20.0;
            while f <= 20_000.0 {
                let db = response_db(&h, sr, f);
                assert!(db.abs() < 0.01, "{count:?} {sr} Hz at {f}: {db} dB");
                f *= 1.25;
            }
        }
    }
}

#[test]
fn impulse_response_is_an_all_pass() {
    // Energy kept, but spread in time: not the input, a phase change.
    let sr = 48_000.0;
    let mut m = module(sr, &inactive(MbBandCount::Four));
    let mut x = vec![0.0f32; 1 << 15];
    x[0] = 1.0;
    let (h, _) = run(&mut m, &x, &x, 256);
    let energy: f64 = h.iter().map(|&v| f64::from(v).powi(2)).sum();
    assert!((energy - 1.0).abs() < 1e-4, "{energy}");
    assert!(h[0] < 0.99, "not a plain pass-through: {}", h[0]);
}

#[test]
fn each_band_compresses_a_sine_in_its_band_only() {
    let sr = 48_000.0;
    let centres = [50.0, 350.0, 2_200.0, 11_000.0];
    for (band, &f) in centres.iter().enumerate() {
        let mut s = inactive(MbBandCount::Four);
        s.detection = Detection::Peak;
        for (b, p) in s.bands.iter_mut().enumerate() {
            p.bypass = false;
            p.threshold_db = if b == band { -30.0 } else { 0.0 };
            p.ratio = 4.0;
            p.attack_ms = 1.0;
            p.release_ms = 50.0;
        }
        let mut m = module(sr, &s);
        let x = sine(48_000, sr, f, 0.5);
        let (y, _) = run(&mut m, &x, &x, 512);
        let gr = m.gain_reduction_db();
        // A steady sine reads its peak: -6 dBFS through the band.
        let want = -6.02 - static_curve_db(-6.02, -30.0, 4.0, MB_KNEE_DB);
        assert!(
            // The crossover slopes take a little off the tone: within 1 dB.
            (f64::from(gr[band]) - want).abs() < 1.0,
            "band {band}: {} vs {want}",
            gr[band]
        );
        for (b, g) in gr.iter().enumerate() {
            if b != band {
                assert!(*g < 0.5, "band {b} reacts to a sine in band {band}: {g}");
            }
        }
        let level = rms_db(&y[24_000..]) - rms_db(&x[24_000..]);
        // What the crossovers leave of the tone in the neighbour bands
        // passes uncompressed and weighs more once the band is 18 dB
        // down: the output still drops by well over 10 dB.
        assert!(level < -10.0, "band {band}: output {level} dB");
    }
}

fn max_step(v: &[f32]) -> f64 {
    v.windows(2)
        .map(|w| (f64::from(w[1]) - f64::from(w[0])).abs())
        .fold(0.0, f64::max)
}

#[test]
fn moving_crossovers_do_not_click() {
    let sr = 48_000.0;
    let s = inactive(MbBandCount::Four);
    let x = sine(96_000, sr, 900.0, 0.5);
    let mut m = module(sr, &s);
    let mut y = x.clone();
    for (i, (a, b)) in y.chunks_mut(64).zip(x.chunks(64)).enumerate() {
        let mut t = s;
        // Crossover 2 sweeps across the tone and back.
        let k = (i as f64 / 1500.0 * 2.0 * PI).sin();
        t.xover_hz[1] = 900.0 * 4f64.powf(k);
        m.set_params(&t);
        let mut r = b.to_vec();
        m.process(a, &mut r);
    }
    // An all-pass moving under a steady tone: the level stays, the
    // sample-to-sample step stays near the tone's own.
    assert!(
        max_step(&y) < max_step(&x) * 1.2,
        "{} vs {}",
        max_step(&y),
        max_step(&x)
    );
    assert!((rms_db(&y[1000..]) - rms_db(&x[1000..])).abs() < 0.1);
}

#[test]
fn band_count_switch_is_click_free_and_lands() {
    let sr = 48_000.0;
    let mut s = inactive(MbBandCount::Three);
    for b in &mut s.bands {
        b.bypass = false;
        b.threshold_db = -40.0;
        b.ratio = 4.0;
    }
    let x = sine(48_000, sr, 6_000.0, 0.5);
    let mut m = module(sr, &s);
    run(&mut m, &x, &x, 512);
    s.band_count = MbBandCount::Four;
    m.set_params(&s);
    let (y, _) = run(&mut m, &x, &x, 100);
    assert_eq!(m.band_count(), MbBandCount::Four);
    assert!(
        max_step(&y) < max_step(&x) * 1.05,
        "{} vs {}",
        max_step(&y),
        max_step(&x)
    );
    // 4-band mode: the fourth compressor works.
    let (_, _) = run(&mut m, &x, &x, 512);
    assert!(m.gain_reduction_db()[3] > 1.0);
}

#[test]
fn solo_keeps_only_the_soloed_band() {
    let sr = 48_000.0;
    let mut s = inactive(MbBandCount::Four);
    s.bands[1].solo = true;
    let mut m = module(sr, &s);
    let low = sine(48_000, sr, 11_000.0, 0.5); // band 4
    let (y, _) = run(&mut m, &low, &low, 512);
    assert!(rms_db(&y[24_000..]) < -60.0, "{}", rms_db(&y[24_000..]));
    let mid = sine(48_000, sr, 350.0, 0.5); // band 2
    let (y, _) = run(&mut m, &mid, &mid, 512);
    // Band 2 alone keeps the tone but for its skirts (0.2 dB at 350 Hz).
    assert!((rms_db(&y[24_000..]) - rms_db(&mid[24_000..])).abs() < 0.3);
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
fn bypassed_is_bit_exact() {
    let l = noise(20_000, 5);
    let r = noise(20_000, 6);
    let mut s = inactive(MbBandCount::Four);
    s.bypass = true;
    let mut m = module(48_000.0, &s);
    assert!(run(&mut m, &l, &r, 256) == (l.clone(), r.clone()));
    // Switched off while running: exact once the fade is over.
    s.bypass = false;
    let mut m = module(48_000.0, &s);
    run(&mut m, &l, &r, 256);
    s.bypass = true;
    m.set_params(&s);
    run(&mut m, &l[..4800], &r[..4800], 256);
    assert!(run(&mut m, &l, &r, 256) == (l.clone(), r.clone()));
}

#[test]
fn output_does_not_depend_on_block_size() {
    let sr = 44_100.0;
    let l = noise(40_000, 7);
    let r = noise(40_000, 8);
    let render = |block: usize| {
        let mut s = inactive(MbBandCount::Three);
        for b in &mut s.bands {
            b.bypass = false;
            b.threshold_db = -30.0;
        }
        let mut m = module(sr, &s);
        let (mut ol, mut or) = (l.clone(), r.clone());
        let mut pos = 0;
        let mut step = 0usize;
        while pos < l.len() {
            if pos % 3000 == 0 {
                step += 1;
                s.band_count = MbBandCount::ALL[(step / 3) % 2];
                s.xover_hz[step % 3] = 100.0 * (1 + step % 7) as f64;
                s.bands[step % MB_BANDS].bypass = step.is_multiple_of(5);
                s.bands[step % MB_BANDS].solo = step.is_multiple_of(6);
                s.detection = Detection::ALL[step % 2];
                s.bypass = step == 9;
                m.set_params(&s);
            }
            let end = (pos + block).min(l.len()).min((pos / 3000 + 1) * 3000);
            m.process(&mut ol[pos..end], &mut or[pos..end]);
            pos = end;
        }
        (ol, or)
    };
    let a = render(1);
    assert!(render(64) == a);
    assert!(render(1000) == a);
}
