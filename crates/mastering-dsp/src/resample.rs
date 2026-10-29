//! Offline sample-rate conversion (phase 5, É8): a reference track
//! loaded in the editor is converted once, off the audio thread, to the
//! host's rate. Windowed sinc (Blackman), 24 zero crossings at the lower
//! of the two rates, cutoff just under its Nyquist frequency. Allocates.

use crate::det::Det;

/// Zero crossings of the kernel on each side, at the lower rate.
const ZEROS: f64 = 24.0;
/// Cutoff, as a fraction of the lower rate's Nyquist frequency.
const CUTOFF: f64 = 0.95;

/// `input` at `from` Hz, converted to `to` Hz. Same length in time
/// (rounded to a whole sample); a copy when the rates are equal.
#[must_use]
pub fn resample(input: &[f32], from: f64, to: f64) -> Vec<f32> {
    if !(from > 0.0 && to > 0.0) || input.is_empty() {
        return Vec::new();
    }
    if (from - to).abs() < 1e-9 {
        return input.to_vec();
    }
    let ratio = from / to;
    // Cutoff in cycles per input sample (input Nyquist = 0.5).
    let fc = 0.5 * CUTOFF * (to / from).min(1.0);
    // Kernel half width, in input samples.
    let half = ZEROS / (2.0 * fc);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_len = (input.len() as f64 / ratio).round() as usize;
    let n = input.len() as isize;
    (0..out_len)
        .map(|j| {
            #[allow(clippy::cast_precision_loss)]
            let t = j as f64 * ratio;
            #[allow(clippy::cast_possible_truncation)]
            let (lo, hi) = ((t - half).ceil() as isize, (t + half).floor() as isize);
            let mut acc = 0.0;
            for k in lo.max(0)..=hi.min(n - 1) {
                #[allow(clippy::cast_precision_loss)]
                let x = k as f64 - t;
                let arg = 2.0 * fc * x;
                let sinc = if arg.abs() < 1e-12 {
                    1.0
                } else {
                    (std::f64::consts::PI * arg).dsin() / (std::f64::consts::PI * arg)
                };
                // Blackman over [-half, half].
                let p = std::f64::consts::PI * (x / half + 1.0);
                let w = 0.42 - 0.5 * p.dcos() + 0.08 * (2.0 * p).dcos();
                #[allow(clippy::cast_sign_loss)]
                let s = f64::from(input[k as usize]);
                acc += s * 2.0 * fc * sinc * w;
            }
            #[allow(clippy::cast_possible_truncation)]
            let y = acc as f32;
            y
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(n: usize, sr: f64, f: f64) -> Vec<f32> {
        (0..n)
            .map(|i| {
                #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
                let s = (0.5 * (std::f64::consts::TAU * f * i as f64 / sr).sin()) as f32;
                s
            })
            .collect()
    }

    /// Amplitude and phase error of the converted sine against the ideal
    /// one, away from the edges.
    fn worst_error(from: f64, to: f64, f: f64) -> f64 {
        let x = sine(from as usize, from, f);
        let y = resample(&x, from, to);
        assert_eq!(y.len(), to as usize);
        let ideal = sine(to as usize, to, f);
        y.iter()
            .zip(&ideal)
            .skip(200)
            .take(y.len() - 400)
            .map(|(a, b)| f64::from((a - b).abs()))
            .fold(0.0, f64::max)
    }

    #[test]
    fn sines_survive_both_ways() {
        for (from, to) in [
            (44_100.0, 48_000.0),
            (48_000.0, 44_100.0),
            (96_000.0, 48_000.0),
        ] {
            for f in [100.0, 1_000.0, 10_000.0] {
                let e = worst_error(from, to, f);
                assert!(e < 2e-3, "{from} -> {to}, {f} Hz: {e}");
            }
        }
    }

    #[test]
    fn content_above_the_new_nyquist_is_removed() {
        // 30 kHz at 96 kHz, to 48 kHz: must not fold down to 18 kHz.
        let x = sine(96_000, 96_000.0, 30_000.0);
        let y = resample(&x, 96_000.0, 48_000.0);
        let rms = (y[1000..47_000]
            .iter()
            .map(|v| f64::from(*v).powi(2))
            .sum::<f64>()
            / 46_000.0)
            .sqrt();
        assert!(rms < 1e-3, "{rms}");
    }

    #[test]
    fn same_rate_is_a_copy() {
        let x = sine(1000, 48_000.0, 440.0);
        assert_eq!(resample(&x, 48_000.0, 48_000.0), x);
        assert!(resample(&[], 44_100.0, 48_000.0).is_empty());
    }
}
