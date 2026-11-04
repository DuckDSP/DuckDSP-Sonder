//! Feed-forward compressor (ADR 0004 §3.4).
//!
//! Per sample, in f64:
//! 1. sidechain: the input, optionally through a 12 dB/oct high-pass;
//! 2. level in dB per channel: peak (|x|) or RMS over a fixed 10 ms
//!    window, crossfaded when the detector changes;
//! 3. stereo link: each channel's level moves toward the louder one;
//! 4. gain computer: threshold, ratio, quadratic soft knee;
//! 5. gain reduction smoothed in dB with attack / release branching
//!    (Giannoulis, Massberg and Reiss, JAES 2012, "smooth branching");
//! 6. makeup gain, parallel mix with the dry input, bypass crossfade.
//!
//! Latency is zero, so the parallel mix needs no alignment. Bypassed and
//! settled, the input passes untouched (bit for bit) and nothing runs;
//! the detector restarts from rest when the compressor comes back.

use crate::det::Det;
use std::f64::consts::FRAC_1_SQRT_2;

use mastering_protocol::{CompField, CompressorSettings, Detection, FilterType, ParamId, Slope};

use crate::StereoProcessor;
use crate::biquad::{Biquad, design};
use crate::smoother::LinearSmoother;

/// Length of the RMS window.
pub const RMS_WINDOW_MS: f64 = 10.0;

/// Level of silence, dB: keeps the arithmetic finite.
const FLOOR_DB: f64 = -200.0;

/// Below this, envelope and window values are set to zero: decaying
/// toward zero they would otherwise reach subnormal numbers, several
/// times slower to compute when the host does not flush them.
const FLUSH: f64 = 1e-30;

/// Highest sample rate the RMS buffer is sized for without reallocating
/// in `prepare` (larger rates allocate there, never in `process`).
const MAX_RMS_RATE: f64 = 192_000.0;

/// Gain computer: output level for input level `x` (dB), with threshold
/// `t`, ratio `r` and knee width `w` (dB). Quadratic knee centred on the
/// threshold (Giannoulis et al. eq. 4).
#[must_use]
pub fn static_curve_db(x: f64, t: f64, r: f64, w: f64) -> f64 {
    let over = x - t;
    if 2.0 * over < -w {
        x
    } else if 2.0 * over.abs() <= w && w > 0.0 {
        let k = over + w / 2.0;
        x + (1.0 / r - 1.0) * k * k / (2.0 * w)
    } else {
        t + over / r
    }
}

/// Steady-state output level (dB) for a steady detected input level
/// `x` (dB): static curve, makeup and parallel mix, as `tick` applies
/// them once the envelope has settled. Bypass is ignored (the curve of
/// the module when on). Drawn by the editor's transfer curve.
#[must_use]
pub fn transfer_db(x: f64, p: &CompressorSettings) -> f64 {
    let gr = x - static_curve_db(x, p.threshold_db, p.ratio, p.knee_db);
    let gain = 10f64.dpowf((makeup_db(p) - gr) / 20.0);
    x + 20.0 * (1.0 - p.mix + p.mix * gain).max(1e-12).dlog10()
}

/// Automatic makeup (ADR 0010): half the static gain reduction of a
/// 0 dBFS level. A function of threshold, ratio and knee only, so it
/// never moves with the signal.
#[must_use]
pub fn auto_makeup_db(p: &CompressorSettings) -> f64 {
    0.5 * -static_curve_db(0.0, p.threshold_db, p.ratio, p.knee_db)
}

/// Makeup applied: the makeup gain, plus the automatic one when on.
#[must_use]
pub fn makeup_db(p: &CompressorSettings) -> f64 {
    if p.auto_gain {
        p.makeup_db + auto_makeup_db(p)
    } else {
        p.makeup_db
    }
}

/// Adaptive release: time constant of the sustained reduction tracker,
/// the slowest release (as a multiple of the release time) and the
/// sustained reduction (dB) at which it is reached.
const SUSTAIN_MS: f64 = 300.0;
const SLOW_RELEASE: f64 = 4.0;
const SUSTAIN_FULL_DB: f64 = 6.0;

fn smoothing_ms(f: CompField) -> f64 {
    ParamId::comp(f).spec().smoothing_ms
}

/// Fixed-window mean square of one channel. The running sum is
/// recomputed exactly once per window so rounding never accumulates.
#[derive(Debug, Clone, Default)]
struct MeanSquare {
    buf: Vec<f64>,
    len: usize,
    pos: usize,
    sum: f64,
}

impl MeanSquare {
    fn prepare(&mut self, sample_rate: f64) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let samples = |rate: f64| ((RMS_WINDOW_MS / 1000.0 * rate).round() as usize).max(1);
        let len = samples(sample_rate);
        let cap = len.max(samples(MAX_RMS_RATE));
        if self.buf.len() < cap {
            self.buf = vec![0.0; cap];
        }
        self.len = len;
        self.reset();
    }

    fn reset(&mut self) {
        self.buf[..self.len].fill(0.0);
        self.pos = 0;
        self.sum = 0.0;
    }

    #[inline]
    fn push(&mut self, x: f64) -> f64 {
        let sq = if x * x < FLUSH { 0.0 } else { x * x };
        self.sum += sq - self.buf[self.pos];
        self.buf[self.pos] = sq;
        self.pos += 1;
        if self.pos == self.len {
            self.pos = 0;
            self.sum = self.buf[..self.len].iter().sum();
        }
        #[allow(clippy::cast_precision_loss)]
        let ms = self.sum.max(0.0) / self.len as f64;
        ms
    }
}

#[inline]
fn amp_db(a: f64) -> f64 {
    if a > 0.0 {
        (20.0 * a.dlog10()).max(FLOOR_DB)
    } else {
        FLOOR_DB
    }
}

#[inline]
fn power_db(p: f64) -> f64 {
    if p > 0.0 {
        (10.0 * p.dlog10()).max(FLOOR_DB)
    } else {
        FLOOR_DB
    }
}

/// One-pole coefficient for a time constant (`exp(-1 / (tau * fs))`).
fn coef(ms: f64, sample_rate: f64) -> f64 {
    (-1.0 / (ms / 1000.0 * sample_rate)).dexp()
}

/// The compressor module.
#[derive(Debug, Clone)]
pub struct Compressor {
    sample_rate: f64,
    settings: CompressorSettings,
    threshold: LinearSmoother,
    ratio: LinearSmoother,
    knee: LinearSmoother,
    makeup: LinearSmoother,
    link: LinearSmoother,
    mix: LinearSmoother,
    /// 0 = peak, 1 = RMS.
    detector: LinearSmoother,
    /// 0 = sidechain filter off, 1 = on.
    sc_on: LinearSmoother,
    log_sc_freq: LinearSmoother,
    /// 1 = processed, 0 = bypassed.
    wet: LinearSmoother,
    attack: f64,
    release: f64,
    /// Adaptive release: slowest release coefficient and the tracker's.
    release_slow: f64,
    sustain: f64,
    /// Sustained gain reduction per channel, dB (adaptive release).
    held: [f64; 2],
    sc_filter: Biquad,
    rms: [MeanSquare; 2],
    /// Smoothed gain reduction per channel, dB (>= 0).
    gr: [f64; 2],
    /// Largest gain reduction of the last `process` call, dB.
    gr_max: f64,
    /// Bypassed and settled at the end of the last block: the detector
    /// state is stale and restarts from rest.
    asleep: bool,
    /// Sidechain of the last sample (after its filter), for listening.
    last_sc: [f64; 2],
}

impl Default for Compressor {
    fn default() -> Self {
        Self::new()
    }
}

impl Compressor {
    /// At protocol defaults (bypassed), prepared for 48 kHz.
    #[must_use]
    pub fn new() -> Self {
        let s = CompressorSettings::from_state(&mastering_protocol::EngineState::default());
        let mut c = Self {
            sample_rate: 48_000.0,
            settings: s,
            threshold: LinearSmoother::new(s.threshold_db),
            ratio: LinearSmoother::new(s.ratio),
            knee: LinearSmoother::new(s.knee_db),
            makeup: LinearSmoother::new(s.makeup_db),
            link: LinearSmoother::new(s.stereo_link),
            mix: LinearSmoother::new(s.mix),
            detector: LinearSmoother::new(detector_value(s.detection)),
            sc_on: LinearSmoother::new(bool_value(s.sc_hpf_on)),
            log_sc_freq: LinearSmoother::new(s.sc_hpf_hz.dln()),
            wet: LinearSmoother::new(bool_value(!s.bypass)),
            attack: 0.0,
            release: 0.0,
            release_slow: 0.0,
            sustain: 0.0,
            held: [0.0; 2],
            sc_filter: Biquad::default(),
            rms: [MeanSquare::default(), MeanSquare::default()],
            gr: [0.0; 2],
            gr_max: 0.0,
            asleep: s.bypass,
            last_sc: [0.0; 2],
        };
        c.prepare(48_000.0, 0);
        c
    }

    /// New targets. Continuous values are smoothed; attack and release
    /// apply at once (the envelope itself is continuous). Real-time safe.
    pub fn set_params(&mut self, p: &CompressorSettings) {
        let p = sanitized(p);
        self.threshold.set_target(p.threshold_db);
        self.ratio.set_target(p.ratio);
        self.knee.set_target(p.knee_db);
        self.makeup.set_target(makeup_db(&p));
        self.link.set_target(p.stereo_link);
        self.mix.set_target(p.mix);
        self.detector.set_target(detector_value(p.detection));
        self.sc_on.set_target(bool_value(p.sc_hpf_on));
        self.log_sc_freq.set_target(p.sc_hpf_hz.dln());
        self.wet.set_target(bool_value(!p.bypass));
        if p.attack_ms != self.settings.attack_ms || p.release_ms != self.settings.release_ms {
            self.attack = coef(p.attack_ms, self.sample_rate);
            self.release = coef(p.release_ms, self.sample_rate);
            self.release_slow = coef(SLOW_RELEASE * p.release_ms, self.sample_rate);
        }
        if !p.adaptive_release {
            self.held = [0.0; 2];
        }
        self.settings = p;
    }

    /// Jump to `p` without ramps (state restore before playback).
    pub fn snap(&mut self, p: &CompressorSettings) {
        let p = sanitized(p);
        self.settings = p;
        self.threshold.snap(p.threshold_db);
        self.ratio.snap(p.ratio);
        self.knee.snap(p.knee_db);
        self.makeup.snap(makeup_db(&p));
        self.link.snap(p.stereo_link);
        self.mix.snap(p.mix);
        self.detector.snap(detector_value(p.detection));
        self.sc_on.snap(bool_value(p.sc_hpf_on));
        self.log_sc_freq.snap(p.sc_hpf_hz.dln());
        self.wet.snap(bool_value(!p.bypass));
        self.attack = coef(p.attack_ms, self.sample_rate);
        self.release = coef(p.release_ms, self.sample_rate);
        self.release_slow = coef(SLOW_RELEASE * p.release_ms, self.sample_rate);
        self.update_sc_filter();
    }

    /// Largest gain reduction during the last `process` call, positive
    /// dB (0 when bypassed).
    #[must_use]
    pub fn gain_reduction_db(&self) -> f32 {
        self.gr_db()
    }

    /// Static gain of the compressor with no reduction (makeup, through
    /// the parallel mix and the bypass fade), for a delta that plays only
    /// what the compression removes (ADR 0008). Current value of the ramps.
    #[must_use]
    pub fn static_gain(&self) -> f64 {
        let k = self.wet.current() * self.mix.current();
        let makeup = 10f64.dpowf(self.makeup.current() / 20.0);
        1.0 + k * (makeup - 1.0)
    }

    fn gr_db(&self) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let g = self.gr_max as f32;
        g
    }

    /// Current gain reduction of each channel, dB, unrounded. For tests.
    #[doc(hidden)]
    #[must_use]
    pub fn envelope_db(&self) -> [f64; 2] {
        self.gr
    }

    fn update_sc_filter(&mut self) {
        let d = design(
            FilterType::HighPass,
            self.sample_rate,
            self.log_sc_freq.current().dexp(),
            0.0,
            FRAC_1_SQRT_2,
            Slope::Db12,
        );
        self.sc_filter.set_coefs(d.sections[0]);
    }

    fn clear_signal_state(&mut self) {
        self.sc_filter.reset();
        for m in &mut self.rms {
            m.reset();
        }
        self.gr = [0.0; 2];
        self.held = [0.0; 2];
    }

    /// The bypass crossfade just ended: finish every ramp now (inaudible)
    /// so the state does not depend on how long the sleep lasts or on
    /// where it starts in a block.
    fn fall_asleep(&mut self) {
        for s in [
            &mut self.threshold,
            &mut self.ratio,
            &mut self.knee,
            &mut self.makeup,
            &mut self.link,
            &mut self.mix,
            &mut self.detector,
            &mut self.sc_on,
            &mut self.log_sc_freq,
        ] {
            let t = s.target();
            s.snap(t);
        }
        self.update_sc_filter();
        self.asleep = true;
    }

    fn is_asleep(&self) -> bool {
        self.wet.current() == 0.0 && !self.wet.is_ramping()
    }

    /// One frame. Returns the output and records the gain reduction.
    #[inline]
    fn tick(&mut self, l: f64, r: f64) -> (f64, f64) {
        let wet = self.wet.next_value();
        let t = self.threshold.next_value();
        let ratio = self.ratio.next_value();
        let knee = self.knee.next_value();
        let makeup = self.makeup.next_value();
        let link = self.link.next_value();
        let mix = self.mix.next_value();
        let det = self.detector.next_value();
        let sc_on = self.sc_on.next_value();
        if self.log_sc_freq.is_ramping() {
            self.log_sc_freq.next_value();
            self.update_sc_filter();
        }

        // Sidechain: the filter always runs, so switching it on is clean.
        let (fl, fr) = self.sc_filter.process_sample(l, r);
        let sc = [l + sc_on * (fl - l), r + sc_on * (fr - r)];
        self.last_sc = sc;

        let mut level = [0.0; 2];
        for ch in 0..2 {
            let ms = self.rms[ch].push(sc[ch]);
            let peak_db = amp_db(sc[ch].abs());
            level[ch] = if det == 0.0 {
                peak_db
            } else {
                let rms_db = power_db(ms);
                peak_db + det * (rms_db - peak_db)
            };
        }
        let loud = level[0].max(level[1]);

        let mut gain = [1.0; 2];
        for ch in 0..2 {
            let x = level[ch] + link * (loud - level[ch]);
            let target = x - static_curve_db(x, t, ratio, knee);
            let prev = self.gr[ch];
            let a = if target > prev {
                self.attack
            } else if self.settings.adaptive_release {
                // The longer the reduction has lasted, the slower it lets go.
                let k = (self.held[ch] / SUSTAIN_FULL_DB).min(1.0);
                self.release + k * (self.release_slow - self.release)
            } else {
                self.release
            };
            let y = a * prev + (1.0 - a) * target;
            let y = if y < FLUSH { 0.0 } else { y };
            self.gr[ch] = y;
            if self.settings.adaptive_release {
                let h = self.sustain * self.held[ch] + (1.0 - self.sustain) * y;
                self.held[ch] = if h < FLUSH { 0.0 } else { h };
            }
            self.gr_max = self.gr_max.max(y);
            gain[ch] = 10f64.dpowf((makeup - y) / 20.0);
        }
        // Parallel mix and bypass, both crossfades with the dry input.
        let k = wet * mix;
        (l + k * (l * gain[0] - l), r + k * (r * gain[1] - r))
    }
}

fn detector_value(d: Detection) -> f64 {
    match d {
        Detection::Peak => 0.0,
        Detection::Rms => 1.0,
    }
}

fn bool_value(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

/// Settings clamped to the protocol ranges (non-finite → default).
fn sanitized(p: &CompressorSettings) -> CompressorSettings {
    let s = |f: CompField, v: f64| ParamId::comp(f).spec().kind.sanitize(v);
    CompressorSettings {
        threshold_db: s(CompField::Threshold, p.threshold_db),
        ratio: s(CompField::Ratio, p.ratio),
        attack_ms: s(CompField::Attack, p.attack_ms),
        release_ms: s(CompField::Release, p.release_ms),
        knee_db: s(CompField::Knee, p.knee_db),
        makeup_db: s(CompField::Makeup, p.makeup_db),
        stereo_link: s(CompField::StereoLink, p.stereo_link * 100.0) / 100.0,
        sc_hpf_hz: s(CompField::ScHpfFreq, p.sc_hpf_hz),
        mix: s(CompField::Mix, p.mix * 100.0) / 100.0,
        ..*p
    }
}

impl StereoProcessor for Compressor {
    /// Allocates the RMS windows (once, for rates up to 192 kHz).
    fn prepare(&mut self, sample_rate: f64, _max_block_size: usize) {
        self.sample_rate = sample_rate;
        for (s, f) in [
            (&mut self.threshold, CompField::Threshold),
            (&mut self.ratio, CompField::Ratio),
            (&mut self.knee, CompField::Knee),
            (&mut self.makeup, CompField::Makeup),
            (&mut self.link, CompField::StereoLink),
            (&mut self.mix, CompField::Mix),
            (&mut self.detector, CompField::Detection),
            (&mut self.sc_on, CompField::ScHpfOn),
            (&mut self.log_sc_freq, CompField::ScHpfFreq),
            (&mut self.wet, CompField::Bypass),
        ] {
            s.set_ramp(sample_rate, smoothing_ms(f));
        }
        self.attack = coef(self.settings.attack_ms, sample_rate);
        self.release = coef(self.settings.release_ms, sample_rate);
        self.release_slow = coef(SLOW_RELEASE * self.settings.release_ms, sample_rate);
        self.sustain = coef(SUSTAIN_MS, sample_rate);
        for m in &mut self.rms {
            m.prepare(sample_rate);
        }
        self.update_sc_filter();
        self.reset();
    }

    fn reset(&mut self) {
        for s in [
            &mut self.threshold,
            &mut self.ratio,
            &mut self.knee,
            &mut self.makeup,
            &mut self.link,
            &mut self.mix,
            &mut self.detector,
            &mut self.sc_on,
            &mut self.log_sc_freq,
            &mut self.wet,
        ] {
            let t = s.target();
            s.snap(t);
        }
        self.update_sc_filter();
        self.clear_signal_state();
        self.gr_max = 0.0;
        self.asleep = self.is_asleep();
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.run(left, right, None);
    }
}

impl Compressor {
    /// [`process`](StereoProcessor::process), also writing the sidechain
    /// the detector hears (the input, through the sidechain filter when it
    /// is on) into `sc_l` / `sc_r`, for listening (ADR 0008). Bypassed,
    /// the sidechain is the input. Real-time safe.
    pub fn process_with_sidechain(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        sc_l: &mut [f32],
        sc_r: &mut [f32],
    ) {
        self.run(left, right, Some((sc_l, sc_r)));
    }

    fn run(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        mut sc: Option<(&mut [f32], &mut [f32])>,
    ) {
        debug_assert_eq!(left.len(), right.len());
        if let Some((sl, sr)) = sc.as_mut() {
            // Default (asleep, or a non-finite sample): the input.
            sl[..left.len()].copy_from_slice(left);
            sr[..right.len()].copy_from_slice(right);
        }
        self.gr_max = 0.0;
        if self.is_asleep() {
            if !self.asleep {
                self.fall_asleep();
            }
            return; // Input untouched, bit for bit.
        }
        if self.asleep {
            // Waking up: no stale envelope or window from the last use.
            self.clear_signal_state();
            self.asleep = false;
        }
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            if self.asleep {
                continue; // Fell asleep earlier in this block.
            }
            let (dl, dr) = (f64::from(*l), f64::from(*r));
            let (yl, yr) = if dl.is_finite() && dr.is_finite() {
                self.tick(dl, dr)
            } else {
                // The engine sanitizes its input; never let it in anyway.
                self.clear_signal_state();
                (0.0, 0.0)
            };
            #[allow(clippy::cast_possible_truncation)]
            {
                *l = yl as f32;
                *r = yr as f32;
                if let Some((sl, sr)) = sc.as_mut() {
                    sl[i] = self.last_sc[0] as f32;
                    sr[i] = self.last_sc[1] as f32;
                }
            }
            if self.is_asleep() {
                self.fall_asleep();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_curve_matches_the_formula() {
        // Hard knee.
        assert_eq!(static_curve_db(-30.0, -20.0, 4.0, 0.0), -30.0);
        assert!((static_curve_db(-10.0, -20.0, 4.0, 0.0) - -17.5).abs() < 1e-12);
        // Soft knee: continuous at both edges, halfway at the threshold.
        let (t, r, w) = (-20.0, 4.0, 10.0);
        for x in [t - w / 2.0, t + w / 2.0] {
            let inside = static_curve_db(x, t, r, w);
            let below = x;
            let above = t + (x - t) / r;
            let edge = if x < t { below } else { above };
            assert!((inside - edge).abs() < 1e-12, "x = {x}");
        }
        let at_t = static_curve_db(t, t, r, w);
        assert!((at_t - (t + (1.0 / r - 1.0) * w / 8.0)).abs() < 1e-12);
        // Ratio 1: no compression.
        assert_eq!(static_curve_db(0.0, -20.0, 1.0, 6.0), 0.0);
    }

    /// The editor's curve is what the module does: a settled DC level
    /// through the compressor (peak detection) comes out at `transfer_db`.
    #[test]
    fn transfer_curve_matches_the_processed_level() {
        for (mix, makeup, knee) in [(1.0, 0.0, 6.0), (0.5, 4.0, 0.0), (0.8, 2.0, 12.0)] {
            let p = CompressorSettings {
                bypass: false,
                threshold_db: -20.0,
                ratio: 4.0,
                attack_ms: 1.0,
                release_ms: 20.0,
                knee_db: knee,
                makeup_db: makeup,
                detection: Detection::Peak,
                stereo_link: 1.0,
                sc_hpf_on: false,
                sc_hpf_hz: 100.0,
                mix,
                adaptive_release: false,
                auto_gain: false,
            };
            for x in [-40.0, -22.0, -20.0, -15.0, -6.0, 0.0] {
                let mut c = Compressor::new();
                c.prepare(48_000.0, 512);
                c.snap(&p);
                let a = 10f32.powf(x as f32 / 20.0);
                let (mut l, mut r) = (vec![a; 512], vec![a; 512]);
                for _ in 0..200 {
                    l.fill(a);
                    r.fill(a);
                    c.process(&mut l, &mut r);
                }
                let out = 20.0 * f64::from(l[511]).log10();
                let want = transfer_db(x, &p);
                assert!(
                    (out - want).abs() < 0.01,
                    "mix {mix} makeup {makeup} knee {knee} x {x}: {out} vs {want}"
                );
            }
        }
    }

    #[test]
    fn mean_square_window_is_exact_and_does_not_drift() {
        let mut m = MeanSquare::default();
        m.prepare(1000.0); // 10 samples
        let mut ms = 0.0;
        for i in 0..1_000_000 {
            ms = m.push(if i % 2 == 0 { 0.5 } else { -0.5 });
        }
        assert_eq!(ms, 0.25);
        for _ in 0..10 {
            ms = m.push(0.0);
        }
        assert_eq!(ms, 0.0, "silence after a window is exactly silent");
    }
}
