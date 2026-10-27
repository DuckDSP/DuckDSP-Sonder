//! True-peak limiter (ADR 0004 É7): ceiling on tricky signals measured
//! with the É3 meter (4×), latency, bypass, block-size invariance.

use mastering_dsp::limiter::latency_for;
use mastering_dsp::{StereoProcessor, TruePeakDetector, TruePeakLimiter, db_to_gain, gain_to_db};
use mastering_protocol::{LimiterSettings, TpOversampling};
use std::f64::consts::{PI, TAU};

const RATES: [f64; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];

fn settings() -> LimiterSettings {
    LimiterSettings {
        bypass: false,
        input_db: 0.0,
        ceiling_db: -1.0,
        release_ms: 100.0,
        auto_release: true,
        tp_oversampling: TpOversampling::X4,
    }
}

fn limiter(sr: f64, s: &LimiterSettings) -> TruePeakLimiter {
    let mut l = TruePeakLimiter::new();
    l.snap(s);
    l.prepare(sr, 4096);
    l
}

fn run(l: &mut TruePeakLimiter, x: &[f32], y: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut a, mut b) = (x.to_vec(), y.to_vec());
    for (ba, bb) in a.chunks_mut(block).zip(b.chunks_mut(block)) {
        l.process(ba, bb);
    }
    (a, b)
}

/// True peak (dBTP) as the É3 meter measures it: 4× detector and the
/// samples themselves, the detector flushed at the end.
fn true_peak_db(x: &[f32]) -> f64 {
    let mut d = TruePeakDetector::new(TpOversampling::X4);
    let mut peak = 0.0f64;
    for &s in x.iter().chain([0.0f32; 16].iter()) {
        peak = peak
            .max(f64::from(d.process_sample(s)))
            .max(f64::from(s.abs()));
    }
    gain_to_db(peak)
}

fn sample_peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

/// Peak of the band-limited reconstruction at 16× (Kaiser sinc,
/// 64 taps per phase): close to the analog peak.
fn peak_16x_db(x: &[f32]) -> f64 {
    const L: usize = 16;
    const T: usize = 64;
    let bessel_i0 = |v: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..50 {
            term *= (v / 2.0 / k as f64).powi(2);
            sum += term;
        }
        sum
    };
    let beta = 10.0;
    let n = L * T;
    let h: Vec<f64> = (0..n)
        .map(|i| {
            let t = i as f64 - (n - 1) as f64 / 2.0;
            let sinc = if t == 0.0 {
                1.0
            } else {
                (PI * t / L as f64).sin() / (PI * t / L as f64)
            };
            let r = 2.0 * i as f64 / (n - 1) as f64 - 1.0;
            sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    let mut peak = 0.0f64;
    let pad = T;
    let xs: Vec<f64> = std::iter::repeat_n(0.0, pad)
        .chain(x.iter().map(|&s| f64::from(s)))
        .chain(std::iter::repeat_n(0.0, pad))
        .collect();
    for m in 0..xs.len() - T {
        for p in 0..L {
            let mut acc = 0.0;
            for k in 0..T {
                acc += h[p + k * L] * xs[m + T - 1 - k];
            }
            peak = peak.max(acc.abs());
        }
    }
    gain_to_db(peak)
}

fn to_f32(v: Vec<f64>) -> Vec<f32> {
    v.into_iter().map(|s| s as f32).collect()
}

fn sine(sr: f64, f: f64, db: f64, phase: f64, n: usize) -> Vec<f32> {
    let a = db_to_gain(db);
    to_f32(
        (0..n)
            .map(|i| a * (TAU * f * i as f64 / sr + phase).sin())
            .collect(),
    )
}

fn noise(seed: u64, n: usize) -> Vec<f64> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        })
        .collect()
}

/// The tricky signals of the É7 acceptance, at `sr`: (name, left, right).
fn tricky(sr: f64) -> Vec<(String, Vec<f32>, Vec<f32>)> {
    let n = (sr * 0.5) as usize;
    let mut out = Vec::new();
    // Inter-sample peaks: fs/4 at 45°, sample peak 0 dBFS, true peak +3.
    let isp: Vec<f32> = (0..n)
        .map(|i| (std::f64::consts::SQRT_2 * (PI / 2.0 * (i % 4) as f64 + PI / 4.0).sin()) as f32)
        .collect();
    out.push(("isp".into(), isp.clone(), isp));
    // Near-Nyquist sines.
    for f in [
        0.45 * sr,
        0.49 * sr,
        0.499 * sr,
        0.25 * sr + 7.0,
        18_000.0f64.min(0.45 * sr),
    ] {
        let s = sine(sr, f, 0.0, 0.3, n);
        let r = sine(sr, f, 0.0, 1.9, n);
        out.push((format!("sine-{f:.0}"), s, r));
    }
    // Bursts of loud 1 kHz and 10 kHz with instant onset.
    let bursts = |f: f64| -> Vec<f32> {
        let period = (0.05 * sr) as usize;
        to_f32(
            (0..n)
                .map(|i| {
                    let on = (i / period).is_multiple_of(2) && (i / period) % 6 != 4;
                    if on {
                        2.0 * (TAU * f * i as f64 / sr).sin()
                    } else {
                        0.05 * (TAU * f * i as f64 / sr).sin()
                    }
                })
                .collect(),
        )
    };
    out.push(("bursts-1k".into(), bursts(1000.0), bursts(1000.0)));
    out.push(("bursts-10k".into(), bursts(10_000.0), bursts(1000.0)));
    // Clicks: single-sample impulses, alternating sign pairs.
    let mut clicks = vec![0.0f32; n];
    for k in (100..n).step_by((0.0137 * sr) as usize) {
        clicks[k] = 4.0;
        if k + 1 < n {
            clicks[k + 1] = -4.0;
        }
    }
    out.push(("clicks".into(), clicks.clone(), vec![0.0; n]));
    // Naive square at 3 kHz (aliased edges), +6 dB.
    let sq: Vec<f32> = (0..n)
        .map(|i| {
            if (i as f64 * 3000.0 / sr).fract() < 0.5 {
                2.0
            } else {
                -2.0
            }
        })
        .collect();
    out.push(("square".into(), sq.clone(), sq));
    // Hot white noise and a hot saturated master.
    let w = noise(7, n);
    out.push((
        "white+12".into(),
        to_f32(w.iter().map(|v| 4.0 * v).collect()),
        to_f32(noise(9, n).iter().map(|v| 4.0 * v).collect()),
    ));
    let m: Vec<f64> = w
        .iter()
        .enumerate()
        .map(|(i, v)| 2.0 * (4.0 * (0.6 * v + 0.4 * (TAU * 55.0 * i as f64 / sr).sin())).tanh())
        .collect();
    out.push((
        "master".into(),
        to_f32(m.clone()),
        to_f32(m.iter().map(|v| -v).collect()),
    ));
    out
}

/// Settings the ceiling must hold under: default release, and the
/// fastest release with no auto mode (the gain moves most under the
/// interpolator), with and without input gain.
fn hard_settings(os: TpOversampling, ceiling_db: f64) -> [LimiterSettings; 3] {
    let s = LimiterSettings {
        tp_oversampling: os,
        ceiling_db,
        ..settings()
    };
    [
        s,
        LimiterSettings {
            release_ms: 1.0,
            auto_release: false,
            ..s
        },
        LimiterSettings {
            input_db: 12.0,
            release_ms: 1000.0,
            ..s
        },
    ]
}

/// Input followed by silence, so the delayed output is complete.
fn with_tail(sr: f64, x: &[f32]) -> Vec<f32> {
    let mut v = x.to_vec();
    v.extend(vec![0.0; latency_for(sr) + 64]);
    v
}

#[test]
fn true_peak_never_exceeds_the_ceiling() {
    for sr in RATES {
        for os in [TpOversampling::X4, TpOversampling::X8] {
            for ceiling in [-1.0, 0.0, -0.1, -6.0] {
                for s in hard_settings(os, ceiling) {
                    for (name, l, r) in tricky(sr) {
                        let (yl, yr) = run(
                            &mut limiter(sr, &s),
                            &with_tail(sr, &l),
                            &with_tail(sr, &r),
                            512,
                        );
                        let tp = true_peak_db(&yl).max(true_peak_db(&yr));
                        assert!(
                            tp <= ceiling,
                            "{sr} Hz {os:?} {name} {s:?}: {tp} dBTP > {ceiling}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn sample_peak_never_exceeds_the_ceiling_and_reaches_it() {
    for sr in [44_100.0, 192_000.0] {
        for ceiling in [-1.0, 0.0, -0.3, -12.0] {
            let s = LimiterSettings {
                ceiling_db: ceiling,
                ..settings()
            };
            let c = db_to_gain(ceiling);
            for (name, l, r) in tricky(sr) {
                let (yl, yr) = run(&mut limiter(sr, &s), &l, &r, 512);
                let sp = f64::from(sample_peak(&yl).max(sample_peak(&yr)));
                assert!(sp <= c, "{sr} {name} ceiling {ceiling}: {sp} > {c}");
            }
            // Full-scale DC is limited flat: once the onset is released
            // its samples sit just under the ceiling.
            let dc = vec![1.0f32; sr as usize];
            let (y, _) = run(&mut limiter(sr, &s), &dc, &dc, 512);
            let sp = gain_to_db(f64::from(*y.last().unwrap()));
            // The 4x interpolator reads DC 0.014 dB high (its phases sum
            // a little above 1): the limiter follows the meter.
            assert!(
                sp < ceiling - mastering_dsp::limiter::MARGIN_DB && sp > ceiling - 0.02,
                "{sr} ceiling {ceiling}: square at {sp}"
            );
        }
    }
}

/// The 16× reading of the output (close to the analog peak) is not
/// guaranteed, only published (ADR 0004 É7): print it per signal and
/// detection, and bound it so a regression shows.
#[test]
fn overshoot_at_16x_is_measured() {
    let sr = 48_000.0;
    let ceiling = -1.0;
    println!("16x overshoot above the ceiling, {sr} Hz, input +6 dB:");
    for os in [TpOversampling::X4, TpOversampling::X8] {
        let s = LimiterSettings {
            tp_oversampling: os,
            ceiling_db: ceiling,
            input_db: 6.0,
            ..settings()
        };
        for (name, l, r) in tricky(sr) {
            let (yl, yr) = run(
                &mut limiter(sr, &s),
                &with_tail(sr, &l),
                &with_tail(sr, &r),
                512,
            );
            let over = peak_16x_db(&yl).max(peak_16x_db(&yr)) - ceiling;
            println!("  {os:?} {name:>12}: {over:+.3} dB");
            // Measured 27/10/2026; the sines above 0.45 fs are where the
            // 4x interpolator is blind. The 64-tap 8x filter (É9) brings
            // every signal under +0.16 dB on this meter, but this Kaiser
            // 16x meter itself rolls off near 0.45 fs: the ideal (FFT)
            // reconstruction reads more, see ADR 0004 §3.4.
            let bound = match os {
                TpOversampling::X4 => 2.5,
                TpOversampling::X8 => 0.25,
            };
            assert!(over < bound, "{os:?} {name}: {over:+.3} dB");
        }
    }
}

#[test]
fn latency_is_the_delay_of_an_impulse() {
    for sr in RATES {
        let d = latency_for(sr);
        assert_eq!(d, (0.002 * sr).round() as usize);
        for bypass in [false, true] {
            for amp in [0.25f32, 4.0] {
                let s = LimiterSettings {
                    bypass,
                    ..settings()
                };
                let mut l = limiter(sr, &s);
                assert_eq!(l.latency_samples() as usize, d);
                let mut x = vec![0.0f32; 4 * d];
                x[d / 2] = amp;
                let (y, _) = run(&mut l, &x, &x, 64);
                let at = y
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                    .unwrap()
                    .0;
                assert_eq!(at, d / 2 + d, "{sr} Hz bypass {bypass} amp {amp}");
            }
        }
    }
}

#[test]
fn bypassed_is_a_pure_delay() {
    let sr = 48_000.0;
    let d = latency_for(sr);
    let s = LimiterSettings {
        bypass: true,
        input_db: 12.0,
        ..settings()
    };
    let (l, r) = {
        let t = tricky(sr);
        (t[9].1.clone(), t[9].2.clone())
    };
    let (yl, yr) = run(&mut limiter(sr, &s), &l, &r, 37);
    assert!(yl[..d].iter().chain(&yr[..d]).all(|&v| v == 0.0));
    assert!(yl[d..] == l[..l.len() - d]);
    assert!(yr[d..] == r[..r.len() - d]);
}

/// Largest jump between consecutive samples.
fn max_step(y: &[f32]) -> f32 {
    y.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

#[test]
fn toggling_bypass_does_not_click() {
    let sr = 48_000.0;
    let x = sine(sr, 220.0, 0.0, 0.0, 96_000);
    let on = LimiterSettings {
        input_db: 12.0,
        ..settings()
    };
    let off = LimiterSettings { bypass: true, ..on };
    let limit = max_step(&x) * 1.05;
    let mut l = limiter(sr, &off);
    let (mut y, mut yr) = (x.clone(), x.clone());
    for (k, (bl, br)) in y.chunks_mut(480).zip(yr.chunks_mut(480)).enumerate() {
        if k % 5 == 0 {
            l.set_params(if (k / 5) % 2 == 0 { &on } else { &off });
        }
        l.process(bl, br);
    }
    let got = max_step(&y);
    assert!(got <= limit, "max step {got} > {limit}");
}

/// Waking up, the limiter rebuilds its detection from the delay line:
/// once the crossfade is over, the ceiling holds at once.
#[test]
fn ceiling_holds_right_after_the_bypass_crossfade() {
    let sr = 48_000.0;
    let t = tricky(sr);
    let (l, r) = (&t[11].1, &t[11].2); // white +12 dB
    let on = settings();
    let mut lim = limiter(sr, &LimiterSettings { bypass: true, ..on });
    let (mut a, mut b) = (l.clone(), r.clone());
    let split = 10_007;
    lim.process(&mut a[..split], &mut b[..split]);
    lim.set_params(&on);
    lim.process(&mut a[split..], &mut b[split..]);
    // The 10 ms crossfade acts on the input from the split on, so it
    // reaches the output one lookahead later.
    let settled = split + latency_for(sr) + 480;
    let tp = true_peak_db(&a[settled + 16..]).max(true_peak_db(&b[settled + 16..]));
    assert!(tp <= on.ceiling_db, "{tp}");
    // Input frames before the change come out bypassed (delayed dry).
    let d = latency_for(sr);
    assert!(a[d..split + d] == l[..split]);
}

#[test]
fn output_does_not_depend_on_block_size() {
    let sr = 48_000.0;
    let t = tricky(sr);
    let (x, y) = (t[10].1.clone(), t[10].2.clone()); // square
    let changes = [
        (0usize, settings()),
        (
            3_001,
            LimiterSettings {
                input_db: 6.0,
                ceiling_db: -3.0,
                ..settings()
            },
        ),
        (
            6_000,
            LimiterSettings {
                tp_oversampling: TpOversampling::X8,
                release_ms: 5.0,
                auto_release: false,
                ..settings()
            },
        ),
        (
            9_999,
            LimiterSettings {
                bypass: true,
                ..settings()
            },
        ),
        (14_000, settings()),
        (
            17_500,
            LimiterSettings {
                input_db: 18.0,
                ..settings()
            },
        ),
    ];
    let render = |block: usize| {
        let mut c = limiter(sr, &changes[0].1);
        let (mut l, mut r) = (x[..20_000].to_vec(), y[..20_000].to_vec());
        let mut pos = 0;
        let mut next = 1;
        while pos < l.len() {
            if next < changes.len() && changes[next].0 == pos {
                c.set_params(&changes[next].1);
                next += 1;
            }
            let stop = changes.get(next).map_or(l.len(), |c| c.0);
            let end = (pos + block).min(l.len()).min(stop);
            c.process(&mut l[pos..end], &mut r[pos..end]);
            pos = end;
        }
        (l, r)
    };
    let reference = render(1);
    for block in [2, 37, 512, 4096] {
        assert!(render(block) == reference, "block {block}");
    }
}

/// THD+N (dB) of `y` against a sine at `f`: least-squares fit of the
/// sine, residual over total.
fn thd_n_db(y: &[f32], sr: f64, f: f64) -> f64 {
    let w = TAU * f / sr;
    let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &v) in y.iter().enumerate() {
        let (s, c) = (w * i as f64).sin_cos();
        let v = f64::from(v);
        ss += s * s;
        sc += s * c;
        cc += c * c;
        ys += v * s;
        yc += v * c;
    }
    let det = ss * cc - sc * sc;
    let a = (ys * cc - yc * sc) / det;
    let b = (yc * ss - ys * sc) / det;
    let (mut res, mut tot) = (0.0, 0.0);
    for (i, &v) in y.iter().enumerate() {
        let (s, c) = (w * i as f64).sin_cos();
        let v = f64::from(v);
        res += (v - a * s - b * c).powi(2);
        tot += v * v;
    }
    10.0 * (res / tot).log10()
}

/// Frozen non-regression values (ADR 0004 É7, measured 27/10/2026),
/// within 0.5 dB: a sine limited by 6.5 dB, no auto release. At 997 Hz
/// the hold spans two periods and the gain is nearly flat; at 50 Hz the
/// gain follows each half period (the hold is 2 ms), less with a slow
/// release.
#[test]
fn thd_n_is_frozen() {
    let sr = 48_000.0;
    for (f, release, frozen) in [
        (997.0, 100.0, -113.2),
        (50.0, 100.0, -41.9),
        (50.0, 1000.0, -60.8),
    ] {
        let s = LimiterSettings {
            input_db: 6.0,
            release_ms: release,
            auto_release: false,
            ..settings()
        };
        let x = sine(sr, f, -0.5, 0.0, 48_000);
        let (y, _) = run(&mut limiter(sr, &s), &x, &x, 512);
        let got = thd_n_db(&y[24_000..], sr, f);
        println!("THD+N {f} Hz release {release} ms: {got:.2} dB");
        assert!(
            (got - frozen).abs() < 0.5,
            "{f} Hz {release} ms: {got:.2} dB"
        );
    }
}

#[test]
fn reports_its_gain_reduction() {
    let sr = 48_000.0;
    let x = sine(sr, 997.0, 0.0, 0.0, 9600);
    let mut l = limiter(sr, &settings());
    let (mut a, mut b) = (x.clone(), x.clone());
    l.process(&mut a, &mut b);
    // The 997 Hz sine at 0 dBFS reads about 0 dBTP: about 1 dB of
    // reduction, plus the margin.
    assert!(
        (f64::from(l.gain_reduction_db()) - 1.005).abs() < 0.01,
        "{}",
        l.gain_reduction_db()
    );
    let mut bypassed = limiter(
        sr,
        &LimiterSettings {
            bypass: true,
            ..settings()
        },
    );
    let (mut a, mut b) = (x.clone(), x);
    bypassed.process(&mut a, &mut b);
    assert_eq!(bypassed.gain_reduction_db(), 0.0);
}

#[test]
fn non_finite_input_never_comes_out() {
    let sr = 48_000.0;
    for bypass in [false, true] {
        let mut l = limiter(
            sr,
            &LimiterSettings {
                bypass,
                ..settings()
            },
        );
        let mut a = vec![0.5f32; 400];
        let mut b = vec![0.5f32; 400];
        a[10] = f32::NAN;
        a[11] = f32::INFINITY;
        b[12] = f32::NEG_INFINITY;
        l.process(&mut a, &mut b);
        assert!(a.iter().chain(&b).all(|x| x.is_finite()));
    }
}

/// After the release the gain is exactly 1 again, not creeping toward
/// it forever.
#[test]
fn release_returns_to_exact_unity() {
    let sr = 48_000.0;
    let mut l = limiter(sr, &settings());
    let mut a = sine(sr, 997.0, 6.0, 0.0, 4800);
    let mut b = a.clone();
    l.process(&mut a, &mut b);
    assert!(l.gain_reduction_db() > 6.0);
    // 100 ms release: within 1e-12 of unity after about 28 time constants.
    let mut a = vec![0.0f32; 3 * 48_000];
    let mut b = a.clone();
    l.process(&mut a, &mut b);
    let mut a = vec![0.1f32; 512];
    let mut b = a.clone();
    l.process(&mut a, &mut b);
    assert_eq!(l.gain_reduction_db(), 0.0);
}
