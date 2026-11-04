//! Delta references (ADR 0008): the multiband, the imager and the
//! exciter give the neutral counterpart of their output (same phase, same
//! static gains). The output with a reference is bit-identical to plain
//! `process`, and a neutral module's reference equals its output.

use mastering_dsp::{Exciter, MultibandDynamics, StereoImager, StereoProcessor};
use mastering_protocol::{
    EngineState, ExciterOversampling, ExciterSettings, ImagerSettings, MbBandCount,
    MultibandSettings,
};

const SR: f64 = 48_000.0;
const N: usize = 24_000;

/// Left and right.
type Stereo = [Vec<f32>; 2];

fn noise(n: usize, mut seed: u64) -> Vec<f32> {
    (0..n)
        .map(|_| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let v = ((seed >> 40) as f64 / (1u64 << 24) as f64 - 0.5) as f32;
            0.8 * v
        })
        .collect()
}

/// Runs `plain` with `process` and `with_ref` with the reference, in
/// irregular blocks, calling `change` on both at frame `N / 2`. Returns
/// the outputs of both and the reference.
fn run<M: StereoProcessor + Clone>(
    m: &M,
    process_ref: impl Fn(&mut M, &mut [f32], &mut [f32], &mut [f32], &mut [f32]),
    change: impl Fn(&mut M),
) -> (Stereo, Stereo, Stereo) {
    let (mut plain, mut with_ref) = (m.clone(), m.clone());
    let (mut al, mut ar) = (noise(N, 1), noise(N, 2));
    let (mut bl, mut br) = (al.clone(), ar.clone());
    let (mut rl, mut rr) = (vec![0.0; N], vec![0.0; N]);
    let sizes = [1, 64, 511, 7, 256, 512, 33];
    let (mut pos, mut k, mut changed) = (0, 0, false);
    while pos < N {
        if !changed && pos >= N / 2 {
            change(&mut plain);
            change(&mut with_ref);
            changed = true;
        }
        let end = (pos + sizes[k % sizes.len()]).min(N);
        k += 1;
        plain.process(&mut al[pos..end], &mut ar[pos..end]);
        process_ref(
            &mut with_ref,
            &mut bl[pos..end],
            &mut br[pos..end],
            &mut rl[pos..end],
            &mut rr[pos..end],
        );
        pos = end;
    }
    ([al, ar], [bl, br], [rl, rr])
}

fn max_diff(a: &[Vec<f32>; 2], b: &[Vec<f32>; 2]) -> f32 {
    a.iter()
        .zip(b)
        .flat_map(|(x, y)| x.iter().zip(y).map(|(p, q)| (p - q).abs()))
        .fold(0.0, f32::max)
}

fn assert_bit_identical(a: &[Vec<f32>; 2], b: &[Vec<f32>; 2], what: &str) {
    for (x, y) in a.iter().zip(b) {
        assert!(
            x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits()),
            "{what}: output changed by the reference"
        );
    }
}

fn mb(s: &MultibandSettings) -> MultibandDynamics {
    let mut m = MultibandDynamics::new();
    m.prepare(SR, 512);
    m.snap(s);
    m
}

fn mb_ref(m: &mut MultibandDynamics, l: &mut [f32], r: &mut [f32], rl: &mut [f32], rr: &mut [f32]) {
    m.process_with_reference(l, r, rl, rr);
}

#[test]
fn multiband_reference() {
    let mut s = MultibandSettings::from_state(&EngineState::default());
    s.bypass = false;
    for (i, b) in s.bands.iter_mut().enumerate() {
        b.threshold_db = 0.0;
        b.makeup_db = 1.5 * i as f64;
    }
    // Neutral compression, makeup on every band: reference = output.
    let (_, out, reference) = run(&mb(&s), mb_ref, |_| {});
    let d = max_diff(&out, &reference);
    assert!(d < 1e-6, "neutral: {d}");

    // Working, with a change of band count, a solo and the bypass.
    let mut w = s;
    for b in &mut w.bands {
        b.threshold_db = -30.0;
        b.ratio = 6.0;
    }
    let mut later = w;
    later.band_count = MbBandCount::Three;
    later.bands[1].solo = true;
    let (plain, out, reference) = run(&mb(&w), mb_ref, |m| m.set_params(&later));
    assert_bit_identical(&plain, &out, "multiband");
    assert!(max_diff(&out, &reference) > 0.01, "the compression shows");
    let mut off = w;
    off.bypass = true;
    let (plain, out, reference) = run(&mb(&w), mb_ref, |m| m.set_params(&off));
    assert_bit_identical(&plain, &out, "multiband to bypass");
    let tail = |x: &[Vec<f32>; 2]| [x[0][N - 100..].to_vec(), x[1][N - 100..].to_vec()];
    assert_eq!(max_diff(&tail(&out), &tail(&reference)), 0.0);
}

fn imager(s: &ImagerSettings) -> StereoImager {
    let mut m = StereoImager::new();
    m.prepare(SR, 512);
    m.snap(s);
    m
}

fn imager_ref(m: &mut StereoImager, l: &mut [f32], r: &mut [f32], rl: &mut [f32], rr: &mut [f32]) {
    m.process_with_reference(l, r, rl, rr);
}

#[test]
fn imager_reference() {
    let mut s = ImagerSettings::from_state(&EngineState::default());
    s.bypass = false;
    s.mono_freq_hz = 150.0;
    // 100 % everywhere, mono bass off: reference = output, exactly.
    let mut m = imager(&s);
    m.start_reference();
    let (_, out, reference) = run(&m, imager_ref, |_| {});
    assert_eq!(max_diff(&out, &reference), 0.0);

    let mut w = s;
    w.width = [0.5, 1.0, 1.4, 1.8];
    let mut later = w;
    later.mono_bass = true;
    let mut m = imager(&w);
    m.start_reference();
    let (plain, out, reference) = run(&m, imager_ref, |m| m.set_params(&later));
    assert_bit_identical(&plain, &out, "imager");
    assert!(max_diff(&out, &reference) > 0.01, "the width shows");
}

fn exciter(s: &ExciterSettings) -> Exciter {
    let mut m = Exciter::new();
    m.prepare(SR, 512);
    m.snap(s);
    m
}

fn exciter_ref(m: &mut Exciter, l: &mut [f32], r: &mut [f32], rl: &mut [f32], rr: &mut [f32]) {
    m.process_with_reference(l, r, rl, rr);
}

#[test]
fn exciter_reference() {
    for os in ExciterOversampling::ALL {
        let mut s = ExciterSettings::from_state(&EngineState::default());
        s.bypass = false;
        s.oversampling = os;
        s.drive_db = 12.0;
        s.mix = 0.0;
        s.output_db = 3.0;
        // Mix at 0, output gain: reference = output.
        let mut m = exciter(&s);
        m.start_reference();
        let (_, out, reference) = run(&m, exciter_ref, |_| {});
        let d = max_diff(&out, &reference);
        assert!(d < 1e-6, "{os:?} neutral: {d}");

        let mut w = s;
        w.mix = 1.0;
        let mut later = w;
        later.oversampling = ExciterOversampling::ALL[(os as usize + 1) % 3];
        later.output_db = -2.0;
        let mut m = exciter(&w);
        m.start_reference();
        let (plain, out, reference) = run(&m, exciter_ref, |m| m.set_params(&later));
        assert_bit_identical(&plain, &out, "exciter");
        assert!(
            max_diff(&out, &reference) > 0.01,
            "{os:?}: the saturation shows"
        );
    }
}
