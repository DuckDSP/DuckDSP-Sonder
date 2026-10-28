//! Stereo imager (ADR 0006, É5): flat at 100 %, mono at 0 %, mono
//! content untouched, per-band width, mono bass, smooth changes, bypass,
//! block size, sample rates; correlation meter against the offline one.

use std::f64::consts::PI;

use mastering_dsp::correlation::MONO_LOSS_MAX_DB;
use mastering_dsp::{CorrelationMeter, StereoImager, StereoProcessor};
use mastering_protocol::{EngineState, ImagerSettings};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

/// On, 100 % everywhere, mono bass off.
fn neutral() -> ImagerSettings {
    let mut s = ImagerSettings::from_state(&EngineState::default());
    s.bypass = false;
    s
}

fn module(sr: f64, s: &ImagerSettings) -> StereoImager {
    let mut m = StereoImager::new();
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

fn rms_db(x: &[f32]) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let ms = x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64;
    10.0 * ms.log10()
}

fn run(m: &mut StereoImager, l: &[f32], r: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        m.process(a, b);
    }
    (l, r)
}

fn side(l: &[f32], r: &[f32]) -> Vec<f32> {
    l.iter().zip(r).map(|(a, b)| 0.5 * (a - b)).collect()
}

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
fn full_width_is_flat_at_every_rate() {
    for sr in RATES {
        let mut m = module(sr, &neutral());
        let mut x = vec![0.0f32; 1 << 15];
        x[0] = 1.0;
        // Left only: the left output is the all-pass, the right stays 0.
        let (hl, hr) = run(&mut m, &x, &vec![0.0; x.len()], 512);
        let mut f = 20.0;
        while f <= 20_000.0 {
            let db = response_db(&hl, sr, f);
            assert!(db.abs() < 0.01, "{sr} Hz at {f}: {db} dB");
            f *= 1.25;
        }
        assert!(hr.iter().all(|v| v.abs() < 1e-6), "{sr}: right leaks");
    }
}

#[test]
fn zero_width_is_mono() {
    let sr = 48_000.0;
    let mut s = neutral();
    s.width = [0.0; 4];
    let mut m = module(sr, &s);
    let (l, r) = run(&mut m, &noise(20_000, 1), &noise(20_000, 2), 256);
    for (a, b) in l.iter().zip(&r) {
        assert!((a - b).abs() < 1e-6, "{a} {b}");
    }
}

#[test]
fn mono_content_is_untouched_at_any_width() {
    let sr = 48_000.0;
    let x = noise(20_000, 3);
    let reference = run(&mut module(sr, &neutral()), &x, &x, 256);
    for (w, mono) in [
        ([0.0; 4], false),
        ([2.0; 4], true),
        ([0.3, 1.7, 2.0, 0.0], true),
    ] {
        let mut s = neutral();
        s.width = w;
        s.mono_bass = mono;
        let (l, r) = run(&mut module(sr, &s), &x, &x, 256);
        for i in 0..x.len() {
            assert!((l[i] - r[i]).abs() < 1e-6);
            assert!((l[i] - reference.0[i]).abs() < 1e-6, "{w:?} at {i}");
        }
    }
}

#[test]
fn width_scales_the_side_of_its_band_only() {
    let sr = 48_000.0;
    // Pure side (l = −r) tones in bands 1 to 4, about 1.5 octaves from
    // the crossovers.
    let xover = [100.0, 1_000.0, 8_000.0];
    for (band, f) in [25.0, 316.0, 2_828.0, 19_000.0].into_iter().enumerate() {
        let x = sine(48_000, sr, f, 0.25);
        let nx: Vec<f32> = x.iter().map(|v| -v).collect();
        let mut s = neutral();
        s.xover_hz = xover;
        s.width[band] = 2.0;
        let (l, r) = run(&mut module(sr, &s), &x, &nx, 512);
        let gain = rms_db(&side(&l, &r)[24_000..]) - rms_db(&x[24_000..]);
        // The crossover skirts keep a little of the tone in the
        // neighbour bands, at 100 %.
        assert!((gain - 6.02).abs() < 0.3, "band {band}: {gain} dB");
        let mut s = neutral();
        s.xover_hz = xover;
        s.width[(band + 2) % 4] = 0.0;
        let (l, r) = run(&mut module(sr, &s), &x, &nx, 512);
        let gain = rms_db(&side(&l, &r)[24_000..]) - rms_db(&x[24_000..]);
        assert!(gain.abs() < 0.1, "band {band}, other band muted: {gain} dB");
    }
}

#[test]
fn mono_bass_removes_the_side_below_its_frequency() {
    for sr in RATES {
        let mut s = neutral();
        s.mono_bass = true;
        s.mono_freq_hz = 120.0;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (sr * 2.0) as usize;
        // 20 Hz, 2.6 octaves below: under −100 dB.
        let x = sine(n, sr, 20.0, 0.5);
        let nx: Vec<f32> = x.iter().map(|v| -v).collect();
        let (l, r) = run(&mut module(sr, &s), &x, &nx, 512);
        let db = rms_db(&side(&l, &r)[n / 2..]) - rms_db(&x[n / 2..]);
        assert!(db < -100.0, "{sr}: side at 20 Hz {db} dB");
        // Two octaves above, the side passes (within 0.1 dB).
        let x = sine(n, sr, 480.0, 0.5);
        let nx: Vec<f32> = x.iter().map(|v| -v).collect();
        let (l, r) = run(&mut module(sr, &s), &x, &nx, 512);
        let db = rms_db(&side(&l, &r)[n / 2..]) - rms_db(&x[n / 2..]);
        assert!(db.abs() < 0.1, "{sr}: side at 480 Hz {db} dB");
    }
}

fn max_step(v: &[f32]) -> f64 {
    v.windows(2)
        .map(|w| (f64::from(w[1]) - f64::from(w[0])).abs())
        .fold(0.0, f64::max)
}

#[test]
fn moving_settings_do_not_click() {
    let sr = 48_000.0;
    let s = neutral();
    let l = sine(96_000, sr, 900.0, 0.5);
    let r = sine(96_000, sr, 1_300.0, 0.3);
    let mut m = module(sr, &s);
    let (mut yl, mut yr) = (l.clone(), r.clone());
    for (i, (a, b)) in yl.chunks_mut(64).zip(yr.chunks_mut(64)).enumerate() {
        let mut t = s;
        #[allow(clippy::cast_precision_loss)]
        let k = (i as f64 / 1500.0 * 2.0 * PI).sin();
        t.xover_hz[1] = 1_000.0 * 4f64.powf(k);
        t.width = [1.0 + k; 4];
        t.mono_bass = i % 300 < 150;
        t.mono_freq_hz = 120.0 * 2f64.powf(k);
        m.set_params(&t);
        m.process(a, b);
    }
    // Widths up to 200 % double the side: the step can grow by that,
    // not jump.
    let bound = 2.0 * (max_step(&l) + max_step(&r));
    assert!(max_step(&yl) < bound, "{} vs {bound}", max_step(&yl));
    assert!(max_step(&yr) < bound, "{} vs {bound}", max_step(&yr));
}

#[test]
fn bypassed_is_bit_exact() {
    let l = noise(20_000, 5);
    let r = noise(20_000, 6);
    let mut s = neutral();
    s.bypass = true;
    let mut m = module(48_000.0, &s);
    assert!(run(&mut m, &l, &r, 256) == (l.clone(), r.clone()));
    s.bypass = false;
    s.width = [0.5; 4];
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
        let mut s = neutral();
        let mut m = module(sr, &s);
        let (mut ol, mut or) = (l.clone(), r.clone());
        let mut pos = 0;
        let mut step = 0usize;
        while pos < l.len() {
            if pos % 3000 == 0 {
                step += 1;
                #[allow(clippy::cast_precision_loss)]
                {
                    s.xover_hz[step % 3] = 100.0 * (1 + step % 7) as f64;
                    s.width[step % 4] = (step % 5) as f64 / 2.0;
                    s.mono_freq_hz = 30.0 * (1 + step % 4) as f64;
                }
                s.mono_bass = step.is_multiple_of(3);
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

/// The offline correlation (no mean removal), as `mastering_analysis`.
fn offline_correlation(l: &[f32], r: &[f32]) -> f64 {
    let (mut lr, mut ll, mut rr) = (0.0, 0.0, 0.0);
    for (&a, &b) in l.iter().zip(r) {
        let (a, b) = (f64::from(a), f64::from(b));
        lr += a * b;
        ll += a * a;
        rr += b * b;
    }
    lr / (ll * rr).sqrt()
}

#[test]
fn correlation_meter_matches_the_offline_value() {
    let sr = 48_000.0;
    let n = 96_000;
    let a = sine(n, sr, 440.0, 0.5);
    let b = sine(n, sr, 1_234.5, 0.5);
    for mix in [1.0f32, 0.6, 0.0, -0.4, -1.0] {
        let l: Vec<f32> = a.iter().zip(&b).map(|(x, y)| x + 0.3 * y).collect();
        let r: Vec<f32> = a.iter().zip(&b).map(|(x, y)| mix * x + 0.3 * y).collect();
        let mut m = CorrelationMeter::new(sr);
        for (&x, &y) in l.iter().zip(&r) {
            m.push(f64::from(x), f64::from(y));
        }
        let want = offline_correlation(&l[n / 2..], &r[n / 2..]);
        assert!(
            (m.correlation() - want).abs() < 0.01,
            "{mix}: {} vs {want}",
            m.correlation()
        );
    }
    // Mono loss: 0 for mono, 3 dB for unrelated, the cap for opposite.
    let mut m = CorrelationMeter::new(sr);
    for &x in &a {
        m.push(f64::from(x), f64::from(x));
    }
    assert!(m.mono_loss_db().abs() < 1e-9);
    let mut m = CorrelationMeter::new(sr);
    for (&x, &y) in a.iter().zip(&b) {
        m.push(f64::from(x), f64::from(y));
    }
    assert!(
        (m.mono_loss_db() - 3.01).abs() < 0.05,
        "{}",
        m.mono_loss_db()
    );
    let mut m = CorrelationMeter::new(sr);
    for &x in &a {
        m.push(f64::from(x), -f64::from(x));
    }
    assert_eq!(m.mono_loss_db(), MONO_LOSS_MAX_DB);
    // Silence.
    let m = CorrelationMeter::new(sr);
    assert_eq!((m.correlation(), m.mono_loss_db()), (1.0, 0.0));
}
