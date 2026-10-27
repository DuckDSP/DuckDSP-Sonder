//! Spectrum analyzer for the editor (ADR 0004 §3.3). Runs on the UI
//! thread, from frames read out of the audio → UI rings; never on the
//! audio thread. Allocates in `new` only.
//!
//! Each update takes the latest `fft_size` frames, averages the channels
//! ((L + R) / 2), applies a Hann window and a real FFT, then reads the
//! power in a 1/6-octave band around each display point. Two choices make
//! the picture read like FabFilter's or iZotope's:
//!
//! - **Level**: the band power is divided by the window's noise
//!   bandwidth (1.5 bins), so a sine of amplitude `A` reads `20·log10(A)`
//!   dB wherever it falls between bins (no scalloping), as long as its
//!   main lobe fits the band: each band is at least ±2 bins wide.
//! - **Slope**: the display tilt is given as on a spectral density
//!   (default 4.5 dB/octave, pivot 1 kHz, the usual value). Band power
//!   over constant-ratio bands already rises 3 dB/octave over density,
//!   so the curve gets the remaining 1.5 dB/octave. Pink noise then rises
//!   4.5 − 3 = 1.5 dB/octave on screen, typical music is roughly flat.
//!
//! Ballistics: a value rises at once and falls at `release_db_per_s`.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// Lowest and highest display frequencies.
pub const MIN_FREQ: f64 = 20.0;
pub const MAX_FREQ: f64 = 20_000.0;
/// Display points per octave.
const POINTS_PER_OCTAVE: f64 = 24.0;
/// Band width around each point: 1/6 octave.
const BAND_OCTAVES: f64 = 1.0 / 6.0;
/// Hann main lobe half width, in bins.
const MAIN_LOBE_BINS: usize = 2;
/// Equivalent noise bandwidth of the Hann window, in bins.
const HANN_ENBW: f64 = 1.5;
/// Values below this read as this (dB).
pub const FLOOR_DB: f32 = -200.0;
/// Tilt pivot.
const PIVOT_HZ: f64 = 1_000.0;

/// FFT size for a sample rate: 8192 points up to 48 kHz, scaled with the
/// rate beyond (same frequency resolution), at most 32 768.
#[must_use]
pub fn fft_size_for(sample_rate: f64) -> usize {
    let mut n = 8192;
    while n < 32_768 && (n as f64) * 48_000.0 < 8192.0 * sample_rate * 0.99 {
        n *= 2;
    }
    n
}

pub struct SpectrumAnalyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// Bin powers, scaled so that a bin-centred sine of amplitude `A`
    /// reads `A²`.
    power: Vec<f64>,
    sample_rate: f64,
    freqs: Vec<f32>,
    /// Bin range `[lo, hi]` of each point's band.
    bands: Vec<(usize, usize)>,
    /// Tilt of each point, dB.
    tilt: Vec<f32>,
    tilt_db_per_oct: f64,
    display: Vec<f32>,
    release_db_per_s: f32,
    fresh: bool,
}

impl std::fmt::Debug for SpectrumAnalyzer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpectrumAnalyzer")
            .field("fft_size", &self.fft_size())
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

impl SpectrumAnalyzer {
    /// Allocates the FFT plan, buffers and display points.
    #[must_use]
    pub fn new(fft_size: usize, sample_rate: f64) -> Self {
        let n = fft_size.max(16);
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(n);
        // Periodic Hann.
        let window = (0..n)
            .map(|i| {
                #[allow(clippy::cast_precision_loss)]
                let x = std::f64::consts::TAU * i as f64 / n as f64;
                #[allow(clippy::cast_possible_truncation)]
                let w = (0.5 - 0.5 * x.cos()) as f32;
                w
            })
            .collect();
        let input = fft.make_input_vec();
        let output = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        let bins = output.len();
        let mut a = Self {
            fft,
            window,
            input,
            output,
            scratch,
            power: vec![0.0; bins],
            sample_rate,
            freqs: Vec::new(),
            bands: Vec::new(),
            tilt: Vec::new(),
            tilt_db_per_oct: 4.5,
            display: Vec::new(),
            release_db_per_s: 30.0,
            fresh: true,
        };
        a.layout();
        a
    }

    fn layout(&mut self) {
        let n = self.fft_size();
        #[allow(clippy::cast_precision_loss)]
        let bin_hz = self.sample_rate / n as f64;
        let top = MAX_FREQ.min(0.49 * self.sample_rate);
        let last_bin = self.power.len() - 1;
        let octaves = (top / MIN_FREQ).log2();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let count = (octaves * POINTS_PER_OCTAVE).floor() as usize + 1;
        self.freqs.clear();
        self.bands.clear();
        for i in 0..count {
            #[allow(clippy::cast_precision_loss)]
            let f = MIN_FREQ * 2f64.powf(i as f64 / POINTS_PER_OCTAVE);
            let half = 2f64.powf(BAND_OCTAVES / 2.0);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (centre, lo, hi) = (
                (f / bin_hz).round() as usize,
                (f / half / bin_hz).floor() as usize,
                (f * half / bin_hz).ceil() as usize,
            );
            let lo = lo.min(centre.saturating_sub(MAIN_LOBE_BINS)).max(1);
            let hi = hi.max(centre + MAIN_LOBE_BINS).min(last_bin);
            #[allow(clippy::cast_possible_truncation)]
            self.freqs.push(f as f32);
            self.bands.push((lo, hi));
        }
        self.display = vec![FLOOR_DB; count];
        self.set_tilt(self.tilt_db_per_oct);
        self.fresh = true;
    }

    /// Display slope, in dB per octave on a spectral density (see the
    /// module notes). 0 shows raw band power.
    pub fn set_tilt(&mut self, db_per_oct_density: f64) {
        self.tilt_db_per_oct = db_per_oct_density;
        let slope = db_per_oct_density - 3.0;
        self.tilt = self
            .freqs
            .iter()
            .map(|&f| {
                #[allow(clippy::cast_possible_truncation)]
                let t = (slope * (f64::from(f) / PIVOT_HZ).log2()) as f32;
                t
            })
            .collect();
    }

    /// How fast a value falls, in dB per second.
    pub fn set_release(&mut self, db_per_s: f32) {
        self.release_db_per_s = db_per_s.max(0.0);
    }

    #[must_use]
    pub fn fft_size(&self) -> usize {
        self.window.len()
    }

    #[must_use]
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Frequencies of the display points (log spaced, 20 Hz up to
    /// 20 kHz or just under Nyquist).
    #[must_use]
    pub fn freqs(&self) -> &[f32] {
        &self.freqs
    }

    /// Display values (dB, tilt included), one per [`freqs`](Self::freqs).
    #[must_use]
    pub fn bins_db(&self) -> &[f32] {
        &self.display
    }

    /// Display tilt at point `i`, dB.
    #[must_use]
    pub fn tilt_db(&self, i: usize) -> f32 {
        self.tilt[i]
    }

    /// Forget the displayed curve; the next update shows its own values.
    pub fn clear(&mut self) {
        self.display.fill(FLOOR_DB);
        self.fresh = true;
    }

    /// Analyze the latest window: `left` and `right` hold `fft_size`
    /// frames, oldest first. `dt_s` is the time since the previous
    /// update, for the release. No allocation.
    pub fn update(&mut self, left: &[f32], right: &[f32], dt_s: f32) {
        let n = self.fft_size();
        assert!(
            left.len() >= n && right.len() >= n,
            "spectrum update needs {n} frames"
        );
        for (i, x) in self.input.iter_mut().enumerate() {
            let s = 0.5 * (left[i] + right[i]);
            *x = if s.is_finite() {
                s * self.window[i]
            } else {
                0.0
            };
        }
        if self
            .fft
            .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
            .is_err()
        {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let scale = (4.0 / n as f64).powi(2);
        for (p, c) in self.power.iter_mut().zip(&self.output) {
            *p = (f64::from(c.re).powi(2) + f64::from(c.im).powi(2)) * scale;
        }
        let fall = self.release_db_per_s * dt_s.max(0.0);
        for (i, &(lo, hi)) in self.bands.iter().enumerate() {
            let sum: f64 = self.power[lo..=hi].iter().sum();
            #[allow(clippy::cast_possible_truncation)]
            let db = (10.0 * (sum / HANN_ENBW).log10()) as f32 + self.tilt[i];
            let db = if db.is_finite() {
                db.max(FLOOR_DB)
            } else {
                FLOOR_DB
            };
            let d = &mut self.display[i];
            *d = if self.fresh { db } else { db.max(*d - fall) };
        }
        self.fresh = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(n: usize, sr: f64, f: f64, amp: f64) -> Vec<f32> {
        (0..n)
            .map(|i| {
                #[allow(clippy::cast_precision_loss)]
                let t = i as f64 / sr;
                #[allow(clippy::cast_possible_truncation)]
                let s = (amp * (std::f64::consts::TAU * f * t + 0.3).sin()) as f32;
                s
            })
            .collect()
    }

    #[test]
    fn fft_size_follows_the_rate() {
        assert_eq!(fft_size_for(44_100.0), 8192);
        assert_eq!(fft_size_for(48_000.0), 8192);
        assert_eq!(fft_size_for(88_200.0), 16_384);
        assert_eq!(fft_size_for(96_000.0), 16_384);
        assert_eq!(fft_size_for(176_400.0), 32_768);
        assert_eq!(fft_size_for(192_000.0), 32_768);
    }

    /// ADR 0004 É4: a sine reads at its frequency and its level, within
    /// 0.5 dB, at every rate and wherever it falls between bins.
    #[test]
    fn sine_reads_its_frequency_and_level() {
        for sr in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0] {
            let n = fft_size_for(sr);
            let mut a = SpectrumAnalyzer::new(n, sr);
            for (f0, amp) in [
                (100.7, 0.5),
                (1_003.3, 0.25),
                (9_871.0, 0.9),
                (15_000.0, 0.1),
            ] {
                let x = sine(n, sr, f0, amp);
                a.clear();
                a.update(&x, &x, 0.0);
                let want = 20.0 * amp.log10();
                // The point nearest the sine.
                let (i, _) = a
                    .freqs()
                    .iter()
                    .enumerate()
                    .min_by(|p, q| {
                        let d = |f: &f32| (f64::from(*f) / f0).log2().abs();
                        d(p.1).total_cmp(&d(q.1))
                    })
                    .unwrap();
                let got = f64::from(a.bins_db()[i] - a.tilt_db(i));
                assert!(
                    (got - want).abs() < 0.5,
                    "{sr} Hz, sine {f0} Hz: {got:.2} dB vs {want:.2}"
                );
                // And the peak of the (untilted) curve is within the band.
                let (peak, _) = (0..a.freqs().len())
                    .map(|j| (j, a.bins_db()[j] - a.tilt_db(j)))
                    .max_by(|p, q| p.1.total_cmp(&q.1))
                    .unwrap();
                let off = (f64::from(a.freqs()[peak]) / f0).log2().abs();
                assert!(off <= BAND_OCTAVES / 2.0 + 1e-9, "{sr}: peak {off} oct off");
            }
        }
    }

    #[test]
    fn silence_reads_the_floor_and_release_falls() {
        let sr = 48_000.0;
        let n = fft_size_for(sr);
        let mut a = SpectrumAnalyzer::new(n, sr);
        let zero = vec![0.0; n];
        a.update(&zero, &zero, 0.0);
        assert!(a.bins_db().iter().all(|&d| d == FLOOR_DB));
        let x = sine(n, sr, 1_000.0, 1.0);
        a.update(&x, &x, 0.0);
        let i = a.freqs().iter().position(|&f| f >= 1_000.0).unwrap();
        let top = a.bins_db()[i];
        a.set_release(30.0);
        a.update(&zero, &zero, 0.1);
        assert!((a.bins_db()[i] - (top - 3.0)).abs() < 1e-4);
    }

    #[test]
    fn tilt_is_relative_to_density() {
        let a = SpectrumAnalyzer::new(8192, 48_000.0);
        let i = a.freqs().iter().position(|&f| f >= 2_000.0).unwrap();
        // 4.5 dB/oct on density = 1.5 dB/oct on band power, pivot 1 kHz.
        let want = 1.5 * (f64::from(a.freqs()[i]) / 1_000.0).log2();
        assert!(
            (f64::from(a.tilt_db(i)) - want).abs() < 1e-4,
            "{}",
            a.tilt_db(i)
        );
    }
}
