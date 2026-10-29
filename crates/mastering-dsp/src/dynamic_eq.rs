//! 4-band dynamic EQ (ADR 0006 §3.2, É3).
//!
//! Each band, in band order, computes `y = x + k(t)·(E(x) − x)`, where
//! `E` is the static EQ shape (bell or shelf, as in the EQ) at the
//! band's full range `R`, and
//! `k = (10^(g/20) − 1) / (10^(R/20) − 1)` for the current dynamic gain
//! `g` (dB, between 0 and `R`). At the centre of a bell (or on the
//! plateau of a shelf) the gain is exactly `g`; at `g = R` the band is
//! exactly the static EQ band. Only `k` moves with the signal: the
//! coefficients change when frequency, Q or range move (smoothed),
//! never with the level.
//!
//! Gain computer: the band's own level, the RMS (one-pole, 10 ms) of the
//! signal through the detection filter (band-pass at the band's
//! frequency and Q for a bell, 12 dB/oct low or high pass at its
//! frequency for a shelf), linked over left and right (the louder one)
//! for a stereo band. Above the threshold (mode Above) or below it (mode
//! Below), the gain moves by `(1 − 1/ratio)` dB per dB, as the
//! compressor's static curve with a hard knee, capped at `|R|`, signed
//! like `R`. The change is smoothed with attack (toward a larger change)
//! and release (back toward 0 dB).
//!
//! Mid/side: like the EQ (É2), a mid or side band encodes, acts on one
//! of the two and decodes. Shape, mode or channel changes fade the
//! band's contribution out (10 ms), switch, and fade it back in; band
//! on/off and module bypass fade it too. A band whose contribution is
//! zero and settled does not run, and the module with no band running
//! leaves its input untouched, bit for bit. Latency is zero.

use crate::det::Det;
use std::f64::consts::{FRAC_1_SQRT_2, PI};

use mastering_protocol::{
    DYN_EQ_BAND_COUNT, DYN_EQ_BYPASS, DynEqBand, DynEqField, DynEqMode, DynEqType, EqChannel,
    FilterType, ParamId, Slope,
};

use crate::StereoProcessor;
use crate::biquad::{Biquad, BiquadCoefs, band_pass, design};
use crate::compressor::static_curve_db;
use crate::smoother::LinearSmoother;

/// Time constant of the level detector (mean square), ms.
pub const DETECTOR_MS: f64 = 10.0;

/// Level of silence, dB.
const FLOOR_DB: f64 = -200.0;

/// Ranges smaller than this, dB, have no effect (`k` would divide by
/// almost zero).
const MIN_RANGE_DB: f64 = 1e-3;

/// Mean squares and envelopes below this are set to zero (no subnormal
/// numbers).
const FLUSH: f64 = 1e-30;

/// The parts of a band that change by fading it out and back in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    kind: DynEqType,
    mode: DynEqMode,
    channel: EqChannel,
}

impl Shape {
    fn of(p: &DynEqBand) -> Self {
        Self {
            kind: p.kind,
            mode: p.mode,
            channel: p.channel,
        }
    }
}

fn spec_ms(band: usize, field: DynEqField) -> f64 {
    ParamId::dyn_eq(band, field).spec().smoothing_ms
}

fn sanitize(band: usize, p: &DynEqBand) -> DynEqBand {
    let s = |f: DynEqField, v: f64| ParamId::dyn_eq(band, f).spec().kind.sanitize(v);
    DynEqBand {
        freq_hz: s(DynEqField::Freq, p.freq_hz),
        q: s(DynEqField::Q, p.q),
        threshold_db: s(DynEqField::Threshold, p.threshold_db),
        ratio: s(DynEqField::Ratio, p.ratio),
        range_db: s(DynEqField::Range, p.range_db),
        attack_ms: s(DynEqField::Attack, p.attack_ms),
        release_ms: s(DynEqField::Release, p.release_ms),
        ..*p
    }
}

/// One-pole coefficient for a time constant (`exp(-1 / (tau * fs))`).
fn coef(ms: f64, sample_rate: f64) -> f64 {
    (-1.0 / (ms / 1000.0 * sample_rate)).dexp()
}

#[inline]
fn power_db(p: f64) -> f64 {
    if p > 0.0 {
        (10.0 * p.dlog10()).max(FLOOR_DB)
    } else {
        FLOOR_DB
    }
}

/// Dynamic gain change for a steady band level `x` (dB, RMS): positive
/// dB, at most `|range|`. The sign is the range's.
#[must_use]
pub fn gain_change_db(x: f64, p: &DynEqBand) -> f64 {
    let r = p.ratio.max(1.0);
    let amount = match p.mode {
        DynEqMode::Above => x - static_curve_db(x, p.threshold_db, r, 0.0),
        // The same curve, mirrored around the threshold.
        DynEqMode::Below => -x - static_curve_db(-x, -p.threshold_db, r, 0.0),
    };
    amount.clamp(0.0, p.range_db.abs())
}

/// Static shape `E` at the full range and the detection filter.
fn coefs(kind: DynEqType, sample_rate: f64, freq: f64, q: f64, range_db: f64) -> [BiquadCoefs; 2] {
    let e = design(
        kind.filter_type(),
        sample_rate,
        freq,
        range_db,
        q,
        Slope::Db12,
    );
    let det = match kind {
        DynEqType::Bell => band_pass(sample_rate, freq, q),
        DynEqType::LowShelf | DynEqType::HighShelf => {
            let pass = if kind == DynEqType::LowShelf {
                FilterType::LowPass
            } else {
                FilterType::HighPass
            };
            design(pass, sample_rate, freq, 0.0, FRAC_1_SQRT_2, Slope::Db12).sections[0]
        }
    };
    [e.sections[0], det]
}

#[derive(Debug, Clone)]
struct Band {
    index: usize,
    sample_rate: f64,
    settings: DynEqBand,
    shape: Shape,
    log_freq: LinearSmoother,
    log_q: LinearSmoother,
    range: LinearSmoother,
    threshold: LinearSmoother,
    ratio: LinearSmoother,
    /// 0 = band off, 1 = on.
    on: LinearSmoother,
    /// 1 normally; ramps to 0 and back around a shape change.
    shape_fade: LinearSmoother,
    attack: f64,
    release: f64,
    det_coef: f64,
    eq: Biquad,
    det: Biquad,
    /// Mean square of the detected signal, per lane.
    ms: [f64; 2],
    /// Smoothed gain change, positive dB.
    env: f64,
    /// Not running: contribution zero and settled, signal state cleared.
    asleep: bool,
}

impl Band {
    fn new(index: usize, p: &DynEqBand) -> Self {
        Self {
            index,
            sample_rate: 48_000.0,
            settings: *p,
            shape: Shape::of(p),
            log_freq: LinearSmoother::new(p.freq_hz.dln()),
            log_q: LinearSmoother::new(p.q.dln()),
            range: LinearSmoother::new(p.range_db),
            threshold: LinearSmoother::new(p.threshold_db),
            ratio: LinearSmoother::new(p.ratio),
            on: LinearSmoother::new(if p.enabled { 1.0 } else { 0.0 }),
            shape_fade: LinearSmoother::new(1.0),
            attack: 0.0,
            release: 0.0,
            det_coef: 0.0,
            eq: Biquad::default(),
            det: Biquad::default(),
            ms: [0.0; 2],
            env: 0.0,
            asleep: !p.enabled,
        }
    }

    fn smoothers(&mut self) -> [(&mut LinearSmoother, DynEqField); 7] {
        [
            (&mut self.log_freq, DynEqField::Freq),
            (&mut self.log_q, DynEqField::Q),
            (&mut self.range, DynEqField::Range),
            (&mut self.threshold, DynEqField::Threshold),
            (&mut self.ratio, DynEqField::Ratio),
            (&mut self.on, DynEqField::Enabled),
            (&mut self.shape_fade, DynEqField::Type),
        ]
    }

    fn prepare(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate;
        let i = self.index;
        for (s, f) in self.smoothers() {
            s.set_ramp(sample_rate, spec_ms(i, f));
        }
        self.det_coef = coef(DETECTOR_MS, sample_rate);
        self.update_times();
        self.update_coefs();
    }

    fn update_times(&mut self) {
        self.attack = coef(self.settings.attack_ms, self.sample_rate);
        self.release = coef(self.settings.release_ms, self.sample_rate);
    }

    fn update_coefs(&mut self) {
        let [e, d] = coefs(
            self.shape.kind,
            self.sample_rate,
            self.log_freq.current().dexp(),
            self.log_q.current().dexp(),
            self.range.current(),
        );
        self.eq.set_coefs(e);
        self.det.set_coefs(d);
    }

    fn set(&mut self, p: &DynEqBand) {
        let p = sanitize(self.index, p);
        self.log_freq.set_target(p.freq_hz.dln());
        self.log_q.set_target(p.q.dln());
        self.range.set_target(p.range_db);
        self.threshold.set_target(p.threshold_db);
        self.ratio.set_target(p.ratio);
        self.on.set_target(if p.enabled { 1.0 } else { 0.0 });
        let times =
            p.attack_ms != self.settings.attack_ms || p.release_ms != self.settings.release_ms;
        self.settings = p;
        if times {
            self.update_times();
        }
        // A new shape fades out first; asking back for the running one
        // during the fade out cancels it.
        let target = if Shape::of(&p) == self.shape {
            1.0
        } else {
            0.0
        };
        self.shape_fade.set_target(target);
    }

    fn snap(&mut self, p: &DynEqBand) {
        let p = sanitize(self.index, p);
        self.settings = p;
        self.shape = Shape::of(&p);
        self.log_freq.snap(p.freq_hz.dln());
        self.log_q.snap(p.q.dln());
        self.range.snap(p.range_db);
        self.threshold.snap(p.threshold_db);
        self.ratio.snap(p.ratio);
        self.on.snap(if p.enabled { 1.0 } else { 0.0 });
        self.shape_fade.snap(1.0);
        self.update_times();
        self.update_coefs();
        self.clear_signal_state();
        self.asleep = self.is_settled_off();
    }

    fn clear_signal_state(&mut self) {
        self.eq.reset();
        self.det.reset();
        self.ms = [0.0; 2];
        self.env = 0.0;
    }

    /// Contribution zero for good (until a parameter changes).
    fn is_settled_off(&self) -> bool {
        self.on.current() == 0.0 && !self.on.is_ramping()
    }

    /// Finish every ramp (inaudible while off) and stop running.
    fn fall_asleep(&mut self) {
        for (s, _) in self.smoothers() {
            let t = s.target();
            s.snap(t);
        }
        self.shape = Shape::of(&self.settings);
        self.shape_fade.snap(1.0);
        self.update_coefs();
        self.clear_signal_state();
        self.asleep = true;
    }

    /// Wake if needed; `true` if the band runs for this frame.
    fn awake(&mut self) -> bool {
        if self.asleep {
            if self.on.target() == 0.0 {
                return false;
            }
            // Silent until now: start from the settings as they are.
            for (s, f) in self.smoothers() {
                if f != DynEqField::Enabled {
                    let t = s.target();
                    s.snap(t);
                }
            }
            self.shape = Shape::of(&self.settings);
            self.shape_fade.snap(1.0);
            self.update_coefs();
            self.asleep = false;
        }
        true
    }

    /// Current signed gain change, dB.
    fn gain_db(&self) -> f64 {
        if self.asleep {
            0.0
        } else {
            self.env.copysign(self.range.current())
        }
    }

    /// One frame; `wet` is the module's bypass fade.
    #[inline]
    fn tick(&mut self, l: f64, r: f64, wet: f64) -> (f64, f64) {
        // Shape change: at the bottom of the fade, switch and fade in.
        if self.shape_fade.target() == 0.0 && !self.shape_fade.is_ramping() {
            self.shape = Shape::of(&self.settings);
            self.clear_signal_state();
            self.update_coefs();
            self.shape_fade.set_target(1.0);
        }
        let on = self.on.next_value();
        let fade = self.shape_fade.next_value();
        let t = self.threshold.next_value();
        let ratio = self.ratio.next_value();
        let ramping =
            self.log_freq.is_ramping() || self.log_q.is_ramping() || self.range.is_ramping();
        if ramping {
            self.log_freq.next_value();
            self.log_q.next_value();
            self.range.next_value();
            self.update_coefs();
        }
        let range = self.range.current();

        let (a, b) = match self.shape.channel {
            EqChannel::Stereo => (l, r),
            EqChannel::Mid => (0.5 * (l + r), 0.5 * (l - r)),
            EqChannel::Side => (0.5 * (l - r), 0.5 * (l + r)),
        };
        // Level: RMS of the detection filter output.
        let (da, db) = self.det.process_sample(a, b);
        let c = self.det_coef;
        for (m, x) in self.ms.iter_mut().zip([da, db]) {
            let v = c * *m + (1.0 - c) * x * x;
            *m = if v < FLUSH { 0.0 } else { v };
        }
        let level = match self.shape.channel {
            EqChannel::Stereo => self.ms[0].max(self.ms[1]),
            EqChannel::Mid | EqChannel::Side => self.ms[0],
        };
        let p = DynEqBand {
            threshold_db: t,
            ratio,
            range_db: range,
            ..self.settings
        };
        let target = gain_change_db(power_db(level), &p);
        let k_env = if target > self.env {
            self.attack
        } else {
            self.release
        };
        let env = k_env * self.env + (1.0 - k_env) * target;
        // Never past the range as it is now: lowering the range (or
        // crossing zero) pulls the gain with it, smoothly, since the
        // range itself is smoothed.
        let env = env.min(range.abs());
        self.env = if env < FLUSH { 0.0 } else { env };

        let k = if range.abs() < MIN_RANGE_DB {
            0.0
        } else {
            let g = 10f64.dpowf(self.env.copysign(range) / 20.0);
            (g - 1.0) / (10f64.dpowf(range / 20.0) - 1.0)
        } * on
            * fade
            * wet;
        let (ea, eb) = self.eq.process_sample(a, b);
        self.eq.flush_denormals(FLUSH);
        self.det.flush_denormals(FLUSH);
        let ya = a + k * (ea - a);
        match self.shape.channel {
            EqChannel::Stereo => (ya, b + k * (eb - b)),
            EqChannel::Mid => (ya + b, ya - b),
            EqChannel::Side => (b + ya, b - ya),
        }
    }
}

/// The dynamic EQ module.
#[derive(Debug, Clone)]
pub struct DynamicEq {
    bands: [Band; DYN_EQ_BAND_COUNT],
    /// 1 = processed, 0 = bypassed.
    wet: LinearSmoother,
    /// Largest |gain change| of each band during the last `process`, dB,
    /// with the sign of its range.
    peak_gain_db: [f32; DYN_EQ_BAND_COUNT],
}

impl Default for DynamicEq {
    fn default() -> Self {
        Self::new()
    }
}

impl DynamicEq {
    /// At protocol defaults (every band off), prepared for 48 kHz.
    #[must_use]
    pub fn new() -> Self {
        let s = mastering_protocol::EngineState::default();
        let bypass = s.get(ParamId::DYN_EQ_BYPASS) >= 0.5;
        let mut e = Self {
            bands: std::array::from_fn(|b| Band::new(b, &DynEqBand::from_state(&s, b))),
            wet: LinearSmoother::new(if bypass { 0.0 } else { 1.0 }),
            peak_gain_db: [0.0; DYN_EQ_BAND_COUNT],
        };
        e.prepare(48_000.0, 0);
        e
    }

    /// New settings for band `band` (0-based). Smoothed. Real-time safe.
    pub fn set_band(&mut self, band: usize, p: &DynEqBand) {
        self.bands[band].set(p);
    }

    /// Module bypass, crossfaded. Real-time safe.
    pub fn set_bypass(&mut self, bypass: bool) {
        self.wet.set_target(if bypass { 0.0 } else { 1.0 });
    }

    /// Jump to the given settings without ramps (state recall).
    pub fn snap(&mut self, bands: &[DynEqBand; DYN_EQ_BAND_COUNT], bypass: bool) {
        self.wet.snap(if bypass { 0.0 } else { 1.0 });
        for (b, p) in self.bands.iter_mut().zip(bands) {
            b.snap(p);
        }
    }

    /// Gain change of each band at its largest during the last
    /// `process` call, dB (negative = cut). For the meters and the
    /// editor.
    #[must_use]
    pub fn gain_db(&self) -> [f32; DYN_EQ_BAND_COUNT] {
        self.peak_gain_db
    }

    /// Whether nothing runs: input untouched.
    fn is_idle(&self) -> bool {
        let off = self.wet.current() == 0.0 && !self.wet.is_ramping();
        off || self.bands.iter().all(|b| b.asleep && b.on.target() == 0.0)
    }
}

impl StereoProcessor for DynamicEq {
    fn prepare(&mut self, sample_rate: f64, _max_block_size: usize) {
        self.wet.set_ramp(sample_rate, DYN_EQ_BYPASS.smoothing_ms);
        for b in &mut self.bands {
            b.prepare(sample_rate);
        }
        self.reset();
    }

    fn reset(&mut self) {
        let w = self.wet.target();
        self.wet.snap(w);
        for b in &mut self.bands {
            b.fall_asleep();
            b.asleep = b.on.target() == 0.0;
        }
        self.peak_gain_db = [0.0; DYN_EQ_BAND_COUNT];
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        debug_assert_eq!(left.len(), right.len());
        self.peak_gain_db = [0.0; DYN_EQ_BAND_COUNT];
        if self.wet.current() == 0.0 && !self.wet.is_ramping() {
            for b in &mut self.bands {
                if !b.asleep {
                    b.fall_asleep();
                }
            }
            return; // Bypassed: input untouched, bit for bit.
        }
        if self.is_idle() {
            return; // No band on: input untouched, bit for bit.
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let wet = self.wet.next_value();
            let (mut x, mut y) = (f64::from(*l), f64::from(*r));
            if !(x.is_finite() && y.is_finite()) {
                // The engine sanitizes its input; never let it in anyway.
                for b in &mut self.bands {
                    b.clear_signal_state();
                }
                (x, y) = (0.0, 0.0);
            }
            for (i, b) in self.bands.iter_mut().enumerate() {
                if !b.awake() {
                    continue;
                }
                (x, y) = b.tick(x, y, wet);
                let g = b.gain_db();
                #[allow(clippy::cast_possible_truncation)]
                if g.abs() > f64::from(self.peak_gain_db[i].abs()) {
                    self.peak_gain_db[i] = g as f32;
                }
                if b.is_settled_off() {
                    b.fall_asleep();
                }
            }
            #[allow(clippy::cast_possible_truncation)]
            {
                *l = x as f32;
                *r = y as f32;
            }
            if wet == 0.0 && !self.wet.is_ramping() {
                for b in &mut self.bands {
                    if !b.asleep {
                        b.fall_asleep();
                    }
                }
            }
        }
    }
}

/// Response of a band (dB) at `freq`, with the band's gain change at
/// `gain_db` (between 0 and its range, signed like it): what the band
/// does to a steady signal once its level has settled. For the editor
/// and the tests.
#[must_use]
pub fn dyn_eq_band_response_db(p: &DynEqBand, sample_rate: f64, freq: f64, gain_db: f64) -> f64 {
    let range = p.range_db;
    if range.abs() < MIN_RANGE_DB {
        return 0.0;
    }
    let k = (10f64.dpowf(gain_db / 20.0) - 1.0) / (10f64.dpowf(range / 20.0) - 1.0);
    let [e, _] = coefs(p.kind, sample_rate, p.freq_hz, p.q, range);
    // H = 1 + k (E - 1), complex.
    let w = 2.0 * PI * freq / sample_rate;
    let (c1, s1, c2, s2) = (w.dcos(), w.dsin(), (2.0 * w).dcos(), (2.0 * w).dsin());
    let (nr, ni) = (e.b0 + e.b1 * c1 + e.b2 * c2, -(e.b1 * s1 + e.b2 * s2));
    let (dr, di) = (1.0 + e.a1 * c1 + e.a2 * c2, -(e.a1 * s1 + e.a2 * s2));
    let den = dr * dr + di * di;
    let (er, ei) = ((nr * dr + ni * di) / den, (ni * dr - nr * di) / den);
    let (hr, hi) = (1.0 + k * (er - 1.0), k * ei);
    10.0 * (hr * hr + hi * hi).dlog10()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(mode: DynEqMode, range: f64) -> DynEqBand {
        DynEqBand {
            enabled: true,
            kind: DynEqType::Bell,
            freq_hz: 1000.0,
            q: 1.0,
            threshold_db: -20.0,
            ratio: 4.0,
            range_db: range,
            mode,
            attack_ms: 5.0,
            release_ms: 100.0,
            channel: EqChannel::Stereo,
        }
    }

    #[test]
    fn gain_computer_follows_threshold_ratio_and_range() {
        let p = band(DynEqMode::Above, -6.0);
        assert_eq!(gain_change_db(-30.0, &p), 0.0);
        assert!((gain_change_db(-16.0, &p) - 3.0).abs() < 1e-12);
        assert_eq!(gain_change_db(0.0, &p), 6.0, "capped at the range");
        let p = band(DynEqMode::Below, -6.0);
        assert_eq!(gain_change_db(-10.0, &p), 0.0);
        assert!((gain_change_db(-24.0, &p) - 3.0).abs() < 1e-12);
        assert_eq!(gain_change_db(-200.0, &p), 6.0);
    }

    #[test]
    fn full_range_response_is_the_static_eq_band() {
        for kind in DynEqType::ALL {
            for range in [-12.0, 6.0] {
                let p = DynEqBand {
                    kind,
                    ..band(DynEqMode::Above, range)
                };
                let d = design(
                    kind.filter_type(),
                    48_000.0,
                    1000.0,
                    range,
                    1.0,
                    Slope::Db12,
                );
                for f in [50.0, 300.0, 1000.0, 3000.0, 15_000.0] {
                    let want = 20.0 * d.magnitude(48_000.0, f).log10();
                    let got = dyn_eq_band_response_db(&p, 48_000.0, f, range);
                    assert!((got - want).abs() < 1e-9, "{kind:?} {range} {f}");
                }
                // Halfway gain: exact at the centre or on the plateau.
                let at = match kind {
                    DynEqType::Bell => 1000.0,
                    DynEqType::LowShelf => 20.0,
                    DynEqType::HighShelf => 20_000.0,
                };
                let got = dyn_eq_band_response_db(&p, 48_000.0, at, range / 2.0);
                let tol = if kind == DynEqType::Bell { 1e-9 } else { 0.05 };
                assert!((got - range / 2.0).abs() < tol, "{kind:?} {range}: {got}");
            }
        }
    }
}
