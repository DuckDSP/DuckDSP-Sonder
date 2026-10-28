//! Mid/side bands of the EQ (ADR 0006, É2).

use std::f64::consts::{FRAC_1_SQRT_2, TAU};

use mastering_dsp::{ParametricEq, StereoProcessor, eq_channel_magnitude_db, eq_magnitude_db};
use mastering_protocol::{EQ_BAND_COUNT, EngineState, EqBand, EqChannel, FilterType, Slope};

const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

fn off() -> [EqBand; EQ_BAND_COUNT] {
    let s = EngineState::default();
    std::array::from_fn(|i| EqBand::from_state(&s, i))
}

fn band(kind: FilterType, freq_hz: f64, gain_db: f64, channel: EqChannel) -> EqBand {
    EqBand {
        enabled: true,
        kind,
        freq_hz,
        gain_db,
        q: FRAC_1_SQRT_2,
        slope: Slope::Db24,
        channel,
    }
}

/// A busy setting: several shapes, every band on.
fn busy(channel: EqChannel) -> [EqBand; EQ_BAND_COUNT] {
    let mut b = off();
    let shapes = [
        (FilterType::HighPass, 40.0, 0.0),
        (FilterType::LowShelf, 120.0, 4.0),
        (FilterType::Bell, 400.0, -6.0),
        (FilterType::Bell, 2_500.0, 9.0),
        (FilterType::HighShelf, 8_000.0, -3.0),
        (FilterType::LowPass, 18_000.0, 0.0),
    ];
    for (i, (k, f, g)) in shapes.into_iter().enumerate() {
        b[i] = band(k, f, g, channel);
    }
    b
}

fn eq(sr: f64, bands: &[EqBand; EQ_BAND_COUNT]) -> ParametricEq {
    let mut e = ParametricEq::new();
    e.prepare(sr, 4096);
    e.snap(bands, false);
    e
}

/// Pseudo-random noise in [-0.5, 0.5).
fn noise(n: usize, mut seed: u64) -> Vec<f32> {
    (0..n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 40) as f32 / (1u64 << 24) as f32) - 0.5
        })
        .collect()
}

fn run(e: &mut ParametricEq, l: &[f32], r: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut l, mut r) = (l.to_vec(), r.to_vec());
    for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        e.process(a, b);
    }
    (l, r)
}

/// On a mono signal (L = R), mid bands are the stereo bands to the bit
/// and side bands do nothing to the bit.
#[test]
fn mono_signal_mid_is_stereo_and_side_is_transparent() {
    for sr in RATES {
        let x = noise(8_192, 7);
        let (sl, sr_) = run(&mut eq(sr, &busy(EqChannel::Stereo)), &x, &x, 512);
        let (ml, mr) = run(&mut eq(sr, &busy(EqChannel::Mid)), &x, &x, 512);
        assert!(ml == sl && mr == sr_, "{sr} Hz: mid on L=R");
        let (xl, xr) = run(&mut eq(sr, &busy(EqChannel::Side)), &x, &x, 512);
        assert!(xl == x && xr == x, "{sr} Hz: side on L=R");
    }
}

/// On a pure side signal (L = −R), side bands are the stereo bands to the
/// bit and mid bands do nothing to the bit.
#[test]
fn side_signal_side_is_stereo_and_mid_is_transparent() {
    for sr in RATES {
        let x = noise(8_192, 11);
        let y: Vec<f32> = x.iter().map(|v| -v).collect();
        let (sl, sr_) = run(&mut eq(sr, &busy(EqChannel::Stereo)), &x, &y, 512);
        let (xl, xr) = run(&mut eq(sr, &busy(EqChannel::Side)), &x, &y, 512);
        assert!(xl == sl && xr == sr_, "{sr} Hz: side on L=-R");
        let (ml, mr) = run(&mut eq(sr, &busy(EqChannel::Mid)), &x, &y, 512);
        assert!(ml == x && mr == y, "{sr} Hz: mid on L=-R");
    }
}

/// A mid band leaves the side of any stereo signal untouched, and the
/// mid gets the band's response (sine through a +9 dB bell at 2.5 kHz).
#[test]
fn a_mid_band_changes_the_mid_only() {
    let sr = 48_000.0;
    let n = 48_000;
    let mut bands = off();
    bands[0] = band(FilterType::Bell, 2_500.0, 9.0, EqChannel::Mid);
    // Mid: sine at 2.5 kHz; side: independent noise.
    let s = noise(n, 3);
    let m: Vec<f32> = (0..n)
        .map(|i| (0.25 * (TAU * 2_500.0 * i as f64 / sr).sin()) as f32)
        .collect();
    let l: Vec<f32> = m.iter().zip(&s).map(|(m, s)| m + s).collect();
    let r: Vec<f32> = m.iter().zip(&s).map(|(m, s)| m - s).collect();
    let (yl, yr) = run(&mut eq(sr, &bands), &l, &r, 512);
    let side_err = yl.iter().zip(&yr).zip(&s).fold(0.0f64, |e, ((a, b), s)| {
        e.max((0.5 * (f64::from(*a) - f64::from(*b)) - f64::from(*s)).abs())
    });
    assert!(side_err < 1e-6, "side changed by {side_err}");
    let tail = n / 2..n;
    let rms = |v: &dyn Fn(usize) -> f64| {
        (tail.clone().map(|i| v(i) * v(i)).sum::<f64>() / tail.len() as f64).sqrt()
    };
    let out = rms(&|i| 0.5 * (f64::from(yl[i]) + f64::from(yr[i])));
    let inp = rms(&|i| f64::from(m[i]));
    let gain = 20.0 * (out / inp).log10();
    let want = eq_channel_magnitude_db(&bands, sr, 2_500.0, EqChannel::Mid);
    assert!((gain - want).abs() < 0.05, "mid gain {gain} vs {want}");
    assert!((want - 9.0).abs() < 0.01);
    assert!(eq_channel_magnitude_db(&bands, sr, 2_500.0, EqChannel::Side).abs() < 1e-12);
    assert!((eq_magnitude_db(&bands, sr, 2_500.0) - want).abs() < 1e-12);
}

/// A 0 dB band in mid or side: encode, filter by unity, decode gives the
/// input back within one f32 step.
#[test]
fn encode_decode_alone_is_transparent() {
    let (l, r) = (noise(4_096, 5), noise(4_096, 6));
    for ch in [EqChannel::Mid, EqChannel::Side] {
        let mut bands = off();
        bands[3] = band(FilterType::Bell, 1_000.0, 0.0, ch);
        let (yl, yr) = run(&mut eq(48_000.0, &bands), &l, &r, 256);
        for (got, want) in yl.iter().chain(&yr).zip(l.iter().chain(&r)) {
            let ulp = f32::EPSILON * want.abs().max(f32::MIN_POSITIVE);
            assert!((got - want).abs() <= ulp, "{ch:?}: {got} vs {want}");
        }
    }
}

fn max_step(y: &[f32]) -> f32 {
    y.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

/// Switching a hard-working band between stereo, mid and side while it
/// runs crossfades: no step larger than the signal's own.
#[test]
fn channel_changes_crossfade_without_a_click() {
    let sr = 48_000.0;
    let n = 24_000;
    let l: Vec<f32> = (0..n)
        .map(|i| (0.4 * (TAU * 100.0 * i as f64 / sr).sin()) as f32)
        .collect();
    let r: Vec<f32> = (0..n)
        .map(|i| (0.4 * (TAU * 100.0 * i as f64 / sr + 1.3).sin()) as f32)
        .collect();
    let mut bands = off();
    bands[0] = band(FilterType::LowShelf, 200.0, 18.0, EqChannel::Stereo);
    let mut e = eq(sr, &bands);
    let (mut yl, mut yr) = (l.clone(), r.clone());
    let mut pos = 0;
    for (at, ch) in [
        (6_000, EqChannel::Mid),
        (12_000, EqChannel::Side),
        (12_100, EqChannel::Stereo),
        (n, EqChannel::Stereo),
    ] {
        e.process(&mut yl[pos..at], &mut yr[pos..at]);
        bands[0].channel = ch;
        e.set_band(0, &bands[0]);
        pos = at;
    }
    // The steady outputs of each setting bound the step.
    let mut limit = 0.0f32;
    for ch in EqChannel::ALL {
        bands[0].channel = ch;
        let (a, b) = run(&mut eq(sr, &bands), &l, &r, 512);
        limit = limit.max(max_step(&a)).max(max_step(&b));
    }
    let step = max_step(&yl).max(max_step(&yr));
    assert!(step <= limit * 1.05, "step {step} > {limit}");
}

/// Same output whatever the block size, channel changes included.
#[test]
fn channel_changes_do_not_depend_on_block_size() {
    let sr = 48_000.0;
    let (l, r) = (noise(20_000, 9), noise(20_000, 10));
    let render = |block: usize| {
        let mut bands = busy(EqChannel::Stereo);
        let mut e = eq(sr, &bands);
        let (mut yl, mut yr) = (l.clone(), r.clone());
        let mut pos = 0;
        for (at, b, ch) in [
            (3_001, 2, EqChannel::Mid),
            (3_050, 2, EqChannel::Side),
            (9_999, 4, EqChannel::Side),
            (15_000, 2, EqChannel::Stereo),
            (20_000, 0, EqChannel::Stereo),
        ] {
            let mut p = pos;
            while p < at {
                let end = (p + block).min(at);
                e.process(&mut yl[p..end], &mut yr[p..end]);
                p = end;
            }
            bands[b].channel = ch;
            e.set_band(b, &bands[b]);
            pos = at;
        }
        (yl, yr)
    };
    let reference = render(1);
    for block in [7, 512, 4096] {
        assert!(render(block) == reference, "block {block}");
    }
}
