//! Exciter (ADR 0006, É6): harmonic content per character against the
//! static curve, aliasing per oversampling factor, the mix's dry path in
//! phase with the saturated one, phase shift, smooth changes, bypass,
//! block size.

use std::f64::consts::PI;

use mastering_dsp::exciter::{compensation, curve};
use mastering_dsp::{Exciter, StereoProcessor, db_to_gain};
use mastering_protocol::{EngineState, ExciterCharacter, ExciterOversampling, ExciterSettings};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

fn on() -> ExciterSettings {
    let mut s = ExciterSettings::from_state(&EngineState::default());
    s.bypass = false;
    s
}

fn module(sr: f64, s: &ExciterSettings) -> Exciter {
    let mut m = Exciter::new();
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

fn run(m: &mut Exciter, l: &[f32], r: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        m.process(a, b);
    }
    (l, r)
}

/// Complex DFT of `x` at bin `k` (of `x.len()`).
fn bin(x: &[f64], k: usize) -> (f64, f64) {
    #[allow(clippy::cast_precision_loss)]
    let w = 2.0 * PI * k as f64 / x.len() as f64;
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &v) in x.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let p = w * n as f64;
        re += v * p.cos();
        im -= v * p.sin();
    }
    (re, im)
}

fn mag_db(c: (f64, f64)) -> f64 {
    10.0 * (c.0 * c.0 + c.1 * c.1).log10()
}

/// Response (dB, radians) of an impulse response at `freq`.
fn response(h: &[f32], sr: f64, freq: f64) -> (f64, f64) {
    let w = 2.0 * PI * freq / sr;
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &v) in h.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let p = w * n as f64;
        re += f64::from(v) * p.cos();
        im -= f64::from(v) * p.sin();
    }
    (10.0 * (re * re + im * im).log10(), im.atan2(re))
}

#[test]
fn harmonics_follow_the_static_curve_of_each_character() {
    let sr = 48_000.0;
    let (n, f0, amp, drive) = (48_000, 1_000.0, 0.25, 12.0);
    for c in ExciterCharacter::ALL {
        let mut s = on();
        (s.character, s.drive_db, s.mix, s.tone_hz) = (c, drive, 1.0, 20.0);
        s.oversampling = ExciterOversampling::X4;
        let x = sine(2 * n, sr, f0, amp);
        let (y, _) = run(&mut module(sr, &s), &x, &x, 512);
        let y: Vec<f64> = y[n..].iter().map(|&v| f64::from(v)).collect();
        // The curve on the exact sine, no band limit needed: harmonics
        // below 24 kHz only are compared.
        let g = db_to_gain(drive);
        let k = compensation(c, g);
        #[allow(clippy::cast_precision_loss)]
        let want: Vec<f64> = (0..n)
            .map(|i| k * curve(c, g * amp * (2.0 * PI * f0 * i as f64 / sr).sin()))
            .collect();
        let fund = mag_db(bin(&want, 1_000));
        for h in 1..=20 {
            let w = mag_db(bin(&want, 1_000 * h)) - fund;
            let got = mag_db(bin(&y, 1_000 * h)) - fund;
            if w > -80.0 {
                assert!((got - w).abs() < 0.3, "{c:?} H{h}: {got:.2} vs {w:.2} dBc");
            } else {
                assert!(got < -75.0, "{c:?} H{h}: {got:.2} dBc for {w:.2}");
            }
        }
    }
}

/// Largest spectral line of a steady 5 kHz tone through the exciter that
/// is not a harmonic, dB relative to the fundamental, up to `top_hz`.
fn worst_alias_db(
    c: ExciterCharacter,
    os: ExciterOversampling,
    drive_db: f64,
    top_hz: usize,
) -> f64 {
    let sr = 48_000.0;
    let n = 48_000;
    let mut s = on();
    (s.character, s.drive_db, s.mix, s.tone_hz, s.oversampling) = (c, drive_db, 1.0, 20.0, os);
    let x = sine(2 * n, sr, 5_000.0, 0.25);
    let (y, _) = run(&mut module(sr, &s), &x, &x, 512);
    let y: Vec<f64> = y[n..].iter().map(|&v| f64::from(v)).collect();
    let fund = mag_db(bin(&y, 5_000));
    // With 48 000 samples every alias of a harmonic of 5 kHz falls on a
    // multiple of 1 kHz.
    (1..24)
        .map(|k| k * 1_000)
        .filter(|&b| b <= top_hz)
        .filter(|b| b % 5_000 != 0)
        .map(|b| mag_db(bin(&y, b)) - fund)
        .fold(f64::NEG_INFINITY, f64::max)
}

#[test]
fn aliasing_is_below_its_limits() {
    for (c, drive) in ExciterCharacter::ALL
        .into_iter()
        .flat_map(|c| [(c, 12.0), (c, 24.0)])
    {
        let a: Vec<f64> = ExciterOversampling::ALL
            .iter()
            .map(|&os| worst_alias_db(c, os, drive, 24_000))
            .collect();
        let audible: Vec<f64> = ExciterOversampling::ALL
            .iter()
            .map(|&os| worst_alias_db(c, os, drive, 20_000))
            .collect();
        println!(
            "aliasing, 5 kHz at -12 dBFS, drive {drive} dB, {c:?}: 1x {:.1} dB, 2x {:.1} dB, 4x {:.1} dB \
             (up to 20 kHz: {:.1}, {:.1}, {:.1})",
            a[0], a[1], a[2], audible[0], audible[1], audible[2]
        );
        if drive == 12.0 && matches!(c, ExciterCharacter::Tape | ExciterCharacter::Tube) {
            assert!(a[2] < -90.0, "{c:?} 4x: {} dB", a[2]);
            assert!(a[1] < -70.0, "{c:?} 2x: {} dB", a[1]);
        }
    }
}

#[test]
fn zero_mix_is_the_flat_resampling_path() {
    for sr in RATES {
        for os in ExciterOversampling::ALL {
            let mut s = on();
            (s.mix, s.drive_db, s.oversampling) = (0.0, 24.0, os);
            let mut x = vec![0.0f32; 1 << 15];
            x[0] = 1.0;
            let (h, _) = run(&mut module(sr, &s), &x, &x, 512);
            let mut f = 20.0;
            while f <= 20_000.0 {
                let (db, _) = response(&h, sr, f);
                assert!(db.abs() < 0.01, "{sr} {os:?} at {f}: {db} dB");
                f *= 1.25;
            }
        }
    }
}

#[test]
fn dry_and_saturated_paths_stay_in_phase_at_any_mix() {
    // At a low level the curve is linear (the compensation is a small
    // gain): any mix must give a smooth response between the dry one and
    // the compensated one, no comb.
    let sr = 48_000.0;
    let k_db = 20.0 * compensation(ExciterCharacter::Tape, 1.0).log10();
    for os in ExciterOversampling::ALL {
        let mut s = on();
        (s.mix, s.drive_db, s.tone_hz, s.oversampling) = (0.5, 0.0, 20.0, os);
        let mut x = vec![0.0f32; 1 << 15];
        x[0] = 1e-3;
        let (h, _) = run(&mut module(sr, &s), &x, &x, 512);
        let mut f = 100.0;
        while f <= 20_000.0 {
            let db = response(&h, sr, f).0 + 60.0;
            assert!(db > -0.01 && db < k_db + 0.01, "{os:?} at {f}: {db} dB");
            f *= 1.25;
        }
    }
}

#[test]
fn phase_shift_is_measured() {
    for sr in [44_100.0, 48_000.0, 96_000.0] {
        for os in [ExciterOversampling::X2, ExciterOversampling::X4] {
            let mut s = on();
            (s.mix, s.oversampling) = (0.0, os);
            let mut x = vec![0.0f32; 1 << 15];
            x[0] = 1.0;
            let (h, _) = run(&mut module(sr, &s), &x, &x, 512);
            let deg: Vec<String> = [1_000.0, 5_000.0, 10_000.0, 20_000.0]
                .iter()
                .map(|&f| format!("{:.1}°", response(&h, sr, f).1.to_degrees()))
                .collect();
            println!("phase at {sr} Hz, {os:?}: 1/5/10/20 kHz {}", deg.join(" "));
            // A minimum-phase lag: at 1 kHz, a phase delay under 0.15 ms.
            let p1k = response(&h, sr, 1_000.0).1;
            let delay_ms = -p1k / (2.0 * PI * 1_000.0) * 1_000.0;
            assert!(
                delay_ms > 0.0 && delay_ms < 0.15,
                "{sr} {os:?}: {delay_ms} ms"
            );
        }
    }
}

fn max_step(v: &[f32]) -> f64 {
    v.windows(2)
        .map(|w| (f64::from(w[1]) - f64::from(w[0])).abs())
        .fold(0.0, f64::max)
}

#[test]
fn changes_do_not_click() {
    let sr = 48_000.0;
    let x = sine(96_000, sr, 700.0, 0.3);
    let mut s = on();
    s.mix = 1.0;
    let mut m = module(sr, &s);
    let mut y = x.clone();
    for (i, a) in y.chunks_mut(64).enumerate() {
        let mut t = s;
        #[allow(clippy::cast_precision_loss)]
        let k = (i as f64 / 700.0 * 2.0 * PI).sin();
        t.drive_db = 12.0 + 12.0 * k;
        t.tone_hz = 1_000.0 * 4f64.powf(k);
        t.mix = 0.5 + 0.5 * k;
        t.character = ExciterCharacter::ALL[(i / 100) % 4];
        t.oversampling = ExciterOversampling::ALL[(i / 70) % 3];
        m.set_params(&t);
        let mut r = a.to_vec();
        m.process(a, &mut r);
    }
    // Saturation adds harmonics (steeper slopes); a click would jump
    // well past that.
    assert!(
        max_step(&y) < 4.0 * max_step(&x),
        "{} vs {}",
        max_step(&y),
        max_step(&x)
    );
}

#[test]
fn bypassed_is_bit_exact() {
    let l = noise(20_000, 5);
    let r = noise(20_000, 6);
    let mut s = on();
    s.bypass = true;
    let mut m = module(48_000.0, &s);
    assert!(run(&mut m, &l, &r, 256) == (l.clone(), r.clone()));
    s.bypass = false;
    s.drive_db = 18.0;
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
        let mut s = on();
        let mut m = module(sr, &s);
        let (mut ol, mut or) = (l.clone(), r.clone());
        let mut pos = 0;
        let mut step = 0usize;
        while pos < l.len() {
            if pos % 3000 == 0 {
                step += 1;
                #[allow(clippy::cast_precision_loss)]
                {
                    s.drive_db = 3.0 * (step % 8) as f64;
                    s.tone_hz = 200.0 * (1 + step % 5) as f64;
                    s.mix = (step % 4) as f64 / 3.0;
                    s.output_db = -3.0 + (step % 3) as f64;
                }
                s.character = ExciterCharacter::ALL[step % 4];
                s.oversampling = ExciterOversampling::ALL[(step / 2) % 3];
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
