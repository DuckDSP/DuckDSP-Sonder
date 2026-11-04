//! True-peak limiter (ADR 0004 §3.4).
//!
//! The signal is delayed by a fixed lookahead `D = round(2 ms · fs)`.
//! For each incoming sample the detector (4× or 8×, [`TruePeakDetector`])
//! reports the largest interpolated value near it; the gain that brings
//! that value to the ceiling is the target. The applied gain is
//!
//! 1. the minimum of the target over a sliding window `H`,
//! 2. released toward 1 by a one-pole (instant when it must go down),
//! 3. averaged over a box of `A` samples (a linear attack ramp),
//!
//! with `A` and `H` chosen against `D` so that the gain is already down
//! and flat over every output sample the meter's interpolator combines
//! around a peak (±[`SPAN`] samples). That is what keeps the true peak
//! measured on the output, not only on the input, under the ceiling.
//! A last clamp makes the sample peak exact. Gain is computed and applied
//! at the base rate: only the detection is oversampled.
//!
//! The latency is `D` whether the limiter runs or not; bypassed and
//! settled, the module is a pure delay line (bit for bit).

use crate::det::Det;
use mastering_protocol::{LimiterField, LimiterSettings, ParamId, TpOversampling};

use crate::smoother::LinearSmoother;
use crate::{StereoProcessor, TruePeakDetector, db_to_gain};

/// Lookahead, hence latency, in milliseconds.
pub const LOOKAHEAD_MS: f64 = 2.0;

/// Samples on each side of a point that the true-peak interpolator
/// combines (BS.1770 4×: 12 taps per phase).
pub const SPAN: usize = 6;

/// Detector delay in input samples (rounded up): 4× and 8×.
const DETECTOR_DELAY_X4: usize = 6;
const DETECTOR_DELAY_X8: usize = 32;

/// Detector delay the 4× attack ramp is sized for. Two samples more than
/// the 4× filter needs: the delay of the 16-tap 8× filter it shared its
/// ramp with until the 64-tap one, kept so 4× output is unchanged.
const ATTACK_DELAY_X4: usize = 8;

/// History kept beyond the lookahead, so the detection can be rebuilt
/// from the delay line when the limiter wakes up. It covers the 4×
/// detector; the 8× one needs more than the line keeps, so for the first
/// samples out after a wake its reading is short of a few samples of
/// history. The ceiling does not depend on it: the 4× reading always
/// counts (see `detectors`).
const EXTRA: usize = 16;

/// Overs shorter than this release fast in auto mode.
const AUTO_SHORT_MS: f64 = 20.0;

/// Detection margin, in dB below the ceiling. A gain that varies under
/// the interpolator (attack ramp, release) can lift an interpolated value
/// a little above what the detection saw; without margin the worst
/// measured overshoot was 0.0008 dB (white noise, 1 ms release). The
/// margin also absorbs the final rounding to f32.
pub const MARGIN_DB: f64 = 0.005;

/// The release lands on the held gain once this close (a −240 dB
/// step), so the reduction goes back to exactly 0 dB instead of creeping
/// for tens of time constants. Subnormals cannot appear here: every
/// state is f64, fed by f32 samples and by gains in (0, 1].
const FLUSH: f64 = 1e-12;

/// Latency of the limiter at `sample_rate`, in samples.
#[must_use]
pub fn latency_for(sample_rate: f64) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let d = (LOOKAHEAD_MS / 1000.0 * sample_rate).round() as usize;
    d.max(SPAN + DETECTOR_DELAY_X8)
}

/// One frame of the delay line: the input and the settings it met, so
/// a change acts on the input frame where it happens.
#[derive(Debug, Clone, Copy, Default)]
struct Frame {
    l: f64,
    r: f64,
    input_gain: f64,
    ceiling: f64,
    /// 1 = limited, 0 = bypassed.
    wet: f64,
}

/// Sliding minimum over the last `len` indices (monotonic queue).
#[derive(Debug, Clone, Default)]
struct MinHold {
    idx: Vec<u64>,
    val: Vec<f64>,
    head: usize,
    count: usize,
    len: u64,
}

impl MinHold {
    fn prepare(&mut self, len: usize) {
        if self.idx.len() < len + 1 {
            self.idx = vec![0; len + 1];
            self.val = vec![0.0; len + 1];
        }
        self.len = len as u64;
        self.clear();
    }

    fn clear(&mut self) {
        self.head = 0;
        self.count = 0;
    }

    #[inline]
    fn slot(&self, k: usize) -> usize {
        (self.head + k) % self.idx.len()
    }

    #[inline]
    fn push(&mut self, n: u64, v: f64) -> f64 {
        while self.count > 0 && self.val[self.slot(self.count - 1)] >= v {
            self.count -= 1;
        }
        let s = self.slot(self.count);
        self.idx[s] = n;
        self.val[s] = v;
        self.count += 1;
        while self.idx[self.head] + self.len <= n {
            self.head = (self.head + 1) % self.idx.len();
            self.count -= 1;
        }
        self.val[self.head]
    }
}

/// Moving average over the last `len` values; the sum is recomputed
/// exactly once per window so rounding never accumulates.
#[derive(Debug, Clone, Default)]
struct BoxAverage {
    buf: Vec<f64>,
    len: usize,
    pos: usize,
    sum: f64,
}

impl BoxAverage {
    fn prepare(&mut self, len: usize) {
        if self.buf.len() < len {
            self.buf = vec![0.0; len];
        }
        self.len = len;
        self.fill(1.0);
    }

    fn fill(&mut self, v: f64) {
        self.buf[..self.len].fill(v);
        self.pos = 0;
        #[allow(clippy::cast_precision_loss)]
        let s = v * self.len as f64;
        self.sum = s;
    }

    #[inline]
    fn push(&mut self, v: f64) -> f64 {
        self.sum += v - self.buf[self.pos];
        self.buf[self.pos] = v;
        self.pos += 1;
        if self.pos == self.len {
            self.pos = 0;
            self.sum = self.buf[..self.len].iter().sum();
        }
        #[allow(clippy::cast_precision_loss)]
        let avg = self.sum / self.len as f64;
        avg
    }
}

fn smoothing_ms(f: LimiterField) -> f64 {
    ParamId::limiter(f).spec().smoothing_ms
}

fn bool_value(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

/// Settings clamped to the protocol ranges (non-finite → default).
fn sanitized(p: &LimiterSettings) -> LimiterSettings {
    let s = |f: LimiterField, v: f64| ParamId::limiter(f).spec().kind.sanitize(v);
    LimiterSettings {
        input_db: s(LimiterField::Input, p.input_db),
        ceiling_db: s(LimiterField::Ceiling, p.ceiling_db),
        release_ms: s(LimiterField::Release, p.release_ms),
        ..*p
    }
}

/// Largest f32 not above `c` (the output is rounded to f32 last).
fn f32_floor(c: f64) -> f64 {
    #[allow(clippy::cast_possible_truncation)]
    let f = c as f32;
    let f = if f64::from(f) > c {
        f32::from_bits(f.to_bits() - 1)
    } else {
        f
    };
    f64::from(f)
}

/// The true-peak limiter.
#[derive(Debug, Clone)]
pub struct TruePeakLimiter {
    sample_rate: f64,
    settings: LimiterSettings,
    input_gain: LinearSmoother,
    ceiling: LinearSmoother,
    /// 1 = limited, 0 = bypassed (delayed dry).
    wet: LinearSmoother,
    release_slow: f64,
    release_fast: f64,
    /// Detectors per channel: `[4×, 8×]`. The 4× one always reports, so
    /// the ceiling holds on the 4× meter whatever the setting; the 8×
    /// one adds its finer reading when selected and otherwise only keeps
    /// its history, ready for a switch.
    detectors: [[TruePeakDetector; 2]; 2],
    /// 8× detection on.
    fine: bool,
    /// [`MARGIN_DB`] as a gain.
    margin: f64,
    /// Lookahead `D`.
    delay: usize,
    ring: Vec<Frame>,
    /// Slot of the newest frame.
    pos: usize,
    hold: MinHold,
    /// Attack ramps sized for the 4× and the 8× detector delays; both
    /// run, [`fine`](Self::fine) picks one.
    smooth: [BoxAverage; 2],
    env: f64,
    /// Index of the next input sample.
    n: u64,
    over_run: u64,
    last_over: u64,
    short_over: u64,
    /// Smallest gain applied during the last `process` call.
    gain_min: f64,
    /// Consecutive frames pushed fully bypassed (`wet == 0`).
    dry_run: usize,
    asleep: bool,
}

impl Default for TruePeakLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeakLimiter {
    /// At protocol defaults (bypassed), prepared for 48 kHz.
    #[must_use]
    pub fn new() -> Self {
        let s = LimiterSettings::from_state(&mastering_protocol::EngineState::default());
        let det = || {
            [
                TruePeakDetector::new(TpOversampling::X4),
                TruePeakDetector::new(TpOversampling::X8),
            ]
        };
        let mut l = Self {
            sample_rate: 48_000.0,
            settings: s,
            input_gain: LinearSmoother::new(db_to_gain(s.input_db)),
            ceiling: LinearSmoother::new(db_to_gain(s.ceiling_db)),
            wet: LinearSmoother::new(bool_value(!s.bypass)),
            release_slow: 0.0,
            release_fast: 0.0,
            detectors: [det(), det()],
            fine: s.tp_oversampling == TpOversampling::X8,
            margin: db_to_gain(-MARGIN_DB),
            delay: 0,
            ring: Vec::new(),
            pos: 0,
            hold: MinHold::default(),
            smooth: [BoxAverage::default(), BoxAverage::default()],
            env: 1.0,
            n: 0,
            over_run: 0,
            last_over: 0,
            short_over: 0,
            gain_min: 1.0,
            dry_run: 0,
            asleep: s.bypass,
        };
        l.prepare(48_000.0, 0);
        l
    }

    /// New targets: input gain and ceiling are smoothed, the rest applies
    /// at once. Real-time safe.
    pub fn set_params(&mut self, p: &LimiterSettings) {
        let p = sanitized(p);
        self.input_gain.set_target(db_to_gain(p.input_db));
        self.ceiling.set_target(db_to_gain(p.ceiling_db));
        self.wet.set_target(bool_value(!p.bypass));
        self.fine = p.tp_oversampling == TpOversampling::X8;
        self.settings = p;
        self.update_release();
    }

    /// Static gain the limiter puts on its input before limiting (its
    /// input drive, faded with the bypass), for a delta that plays only
    /// what the limiting removes (ADR 0008). Current value of the ramps.
    #[must_use]
    pub fn static_gain(&self) -> f64 {
        let w = self.wet.current();
        1.0 + w * (self.input_gain.current() - 1.0)
    }

    /// Jump to `p` without ramps (state restore before playback),
    /// frames already in the delay line included. Real-time safe.
    pub fn snap(&mut self, p: &LimiterSettings) {
        let p = sanitized(p);
        self.settings = p;
        self.input_gain.snap(db_to_gain(p.input_db));
        self.ceiling.snap(db_to_gain(p.ceiling_db));
        self.wet.snap(bool_value(!p.bypass));
        for f in &mut self.ring {
            f.input_gain = self.input_gain.current();
            f.ceiling = self.ceiling.current();
            f.wet = self.wet.current();
        }
        if p.bypass {
            self.dry_run = self.ring.len();
            self.asleep = true;
        } else {
            self.dry_run = 0;
        }
        self.fine = p.tp_oversampling == TpOversampling::X8;
        self.update_release();
    }

    /// Largest gain reduction during the last `process` call, positive
    /// dB (0 when bypassed).
    #[must_use]
    pub fn gain_reduction_db(&self) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let g = (-20.0 * self.gain_min.dlog10()).max(0.0) as f32;
        g
    }

    fn update_release(&mut self) {
        let coef = |ms: f64| (-1.0 / (ms / 1000.0 * self.sample_rate)).dexp();
        let ms = self.settings.release_ms;
        self.release_slow = coef(ms);
        self.release_fast = if self.settings.auto_release {
            coef((ms / 4.0).max(1.0))
        } else {
            self.release_slow
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            self.short_over = (AUTO_SHORT_MS / 1000.0 * self.sample_rate) as u64;
        }
    }

    /// Bypassed and settled: every frame from the output to the newest
    /// is fully bypassed, and so will the next ones be.
    fn is_asleep(&self) -> bool {
        self.dry_run > self.delay && self.wet.current() == 0.0 && !self.wet.is_ramping()
    }

    /// Frame `back` samples before the newest one (0 = newest).
    #[inline]
    fn frame(&self, back: usize) -> Frame {
        let len = self.ring.len();
        self.ring[(self.pos + len - back) % len]
    }

    #[inline]
    fn push_frame(&mut self, f: Frame) {
        self.pos = (self.pos + 1) % self.ring.len();
        self.ring[self.pos] = f;
    }

    /// Detection, hold, release and attack for the newest frame; returns
    /// the gain for the frame `delay` samples back.
    #[inline]
    fn envelope(&mut self) -> f64 {
        let f = self.frame(0);
        let (xl, xr) = (f.l * f.input_gain, f.r * f.input_gain);
        let limit = f.ceiling * self.margin;
        let mut peak = 0.0f64;
        for (ch, x) in [xl, xr].into_iter().enumerate() {
            let [x4, x8] = &mut self.detectors[ch];
            peak = peak.max(x4.process_f64(x));
            if self.fine {
                // Only `peak > limit` matters below: the 8x convolution
                // runs only when its bound reaches the limit (ADR 0005 É2).
                peak = peak.max(x8.process_f64_above(x, limit));
            } else {
                x8.push_f64(x);
            }
        }
        // The sample itself, at the detector's delay: the interpolation
        // does not pass through the samples exactly.
        let s = self.frame(DETECTOR_DELAY_X4);
        peak = peak
            .max((s.l * s.input_gain).abs())
            .max((s.r * s.input_gain).abs());

        let target = if peak > limit { limit / peak } else { 1.0 };
        if target < 1.0 {
            self.over_run += 1;
        } else if self.over_run > 0 {
            self.last_over = self.over_run;
            self.over_run = 0;
        }
        let held = self.hold.push(self.n, target);
        self.n += 1;
        if held <= self.env {
            self.env = held;
        } else {
            let a = if self.last_over < self.short_over {
                self.release_fast
            } else {
                self.release_slow
            };
            let gap = (held - self.env) * a;
            self.env = if gap < FLUSH { held } else { held - gap };
        }
        let [x4, x8] = &mut self.smooth;
        let (a4, a8) = (x4.push(self.env), x8.push(self.env));
        if self.fine { a8 } else { a4 }
    }

    /// Start the gain path from rest and rebuild it from the frames in
    /// the delay line (all of them were input while asleep).
    fn wake(&mut self) {
        for d in self.detectors.iter_mut().flatten() {
            d.reset();
        }
        self.hold.clear();
        for s in &mut self.smooth {
            s.fill(1.0);
        }
        self.env = 1.0;
        self.over_run = 0;
        self.last_over = 0;
        let newest = self.pos;
        let len = self.ring.len();
        // Oldest first; the index counter replays those frames.
        self.n -= (len - 1) as u64;
        for back in (0..len - 1).rev() {
            self.pos = (newest + len - back) % len;
            let _ = self.envelope();
        }
        self.pos = newest;
    }

    /// The bypass crossfade just ended: finish the ramps now (inaudible).
    fn fall_asleep(&mut self) {
        for s in [&mut self.input_gain, &mut self.ceiling] {
            let t = s.target();
            s.snap(t);
        }
        self.asleep = true;
    }
}

impl StereoProcessor for TruePeakLimiter {
    /// Allocates the delay line and the windows.
    fn prepare(&mut self, sample_rate: f64, _max_block_size: usize) {
        self.sample_rate = sample_rate;
        self.input_gain
            .set_ramp(sample_rate, smoothing_ms(LimiterField::Input));
        self.ceiling
            .set_ramp(sample_rate, smoothing_ms(LimiterField::Ceiling));
        self.wet
            .set_ramp(sample_rate, smoothing_ms(LimiterField::Bypass));
        self.update_release();
        let d = latency_for(sample_rate);
        self.delay = d;
        let len = d + EXTRA;
        if self.ring.len() != len {
            self.ring = vec![Frame::default(); len];
        }
        // See the module docs: A and H against D, the interpolator span
        // and the detector delays.
        self.smooth[0].prepare(d + 1 - SPAN - ATTACK_DELAY_X4);
        self.smooth[1].prepare(d + 1 - SPAN - DETECTOR_DELAY_X8);
        self.hold.prepare(d + 1 + SPAN - DETECTOR_DELAY_X4);
        self.reset();
    }

    fn reset(&mut self) {
        for s in [&mut self.input_gain, &mut self.ceiling, &mut self.wet] {
            let t = s.target();
            s.snap(t);
        }
        let f = Frame {
            input_gain: self.input_gain.current(),
            ceiling: self.ceiling.current(),
            wet: self.wet.current(),
            ..Frame::default()
        };
        self.ring.fill(f);
        self.dry_run = if f.wet == 0.0 { self.ring.len() } else { 0 };
        self.pos = 0;
        self.n = self.ring.len() as u64;
        self.gain_min = 1.0;
        self.asleep = self.is_asleep();
        // Same state as waking up on silence.
        self.wake();
    }

    fn latency_samples(&self) -> u32 {
        u32::try_from(self.delay).unwrap_or(u32::MAX)
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        debug_assert_eq!(left.len(), right.len());
        self.gain_min = 1.0;
        // Woken by a bypass change (between blocks: the host splits them
        // at parameter changes).
        if self.asleep && self.wet.target() != 0.0 {
            self.wake();
            self.asleep = false;
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (xl, xr) = (f64::from(*l), f64::from(*r));
            let frame = Frame {
                l: if xl.is_finite() { xl } else { 0.0 },
                r: if xr.is_finite() { xr } else { 0.0 },
                input_gain: self.input_gain.next_value(),
                ceiling: self.ceiling.next_value(),
                wet: self.wet.next_value(),
            };
            self.dry_run = if frame.wet == 0.0 {
                self.dry_run.saturating_add(1)
            } else {
                0
            };
            self.push_frame(frame);
            let out = self.frame(self.delay);
            #[allow(clippy::cast_possible_truncation)]
            if self.asleep {
                self.n += 1;
                *l = out.l as f32;
                *r = out.r as f32;
                continue;
            }
            let g = self.envelope();
            self.gain_min = self.gain_min.min(g);
            let c = f32_floor(out.ceiling);
            let k = out.input_gain * g;
            let yl = (out.l * k).clamp(-c, c);
            let yr = (out.r * k).clamp(-c, c);
            let w = out.wet;
            #[allow(clippy::cast_possible_truncation)]
            {
                *l = (out.l + w * (yl - out.l)) as f32;
                *r = (out.r + w * (yr - out.r)) as f32;
            }
            if self.is_asleep() {
                self.fall_asleep();
            }
        }
        if self.asleep {
            self.gain_min = 1.0;
        }
    }
}
