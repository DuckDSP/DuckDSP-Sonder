//! 8-band minimum-phase parametric EQ.
//!
//! Continuous parameters are smoothed per sample (frequency and Q in the
//! log domain, gain in dB) and the coefficients are recomputed on every
//! sample of a ramp only. Discrete changes (filter type, slope) crossfade
//! between the old and the new filter; band on/off and module bypass
//! crossfade with the dry signal. Latency is zero.
//!
//! Mid/side (ADR 0006, É2): each band acts on its own channel, in band
//! order. A mid or side band encodes `m = (l + r)/2`, `s = (l − r)/2`,
//! filters one of them and decodes `l = m + s`, `r = m − s`; the other one
//! passes untouched. A stereo band filters left and right as before, so
//! an EQ without mid or side bands is unchanged to the bit. A change of
//! channel crossfades like a change of shape.

use crate::det::Det;
use mastering_protocol::{
    EQ_BAND_COUNT, EQ_BYPASS, EqBand, EqChannel, EqField, FilterType, ParamId, Slope,
};

use crate::StereoProcessor;
use crate::biquad::{BandDesign, Biquad, MAX_SECTIONS, design};
use crate::smoother::LinearSmoother;

/// Shape of a band that needs a crossfade when it changes. The slope is
/// only part of it for low/high pass, so changing the (unused) slope of
/// a bell does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    kind: FilterType,
    slope: Slope,
    channel: EqChannel,
}

impl Shape {
    fn of(p: &EqBand) -> Self {
        Self {
            kind: p.kind,
            slope: if p.kind.uses_slope() {
                p.slope
            } else {
                Slope::Db12
            },
            channel: p.channel,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Cascade {
    shape: Shape,
    sections: [Biquad; MAX_SECTIONS],
    len: usize,
}

impl Cascade {
    fn new(shape: Shape) -> Self {
        Self {
            shape,
            sections: [Biquad::default(); MAX_SECTIONS],
            len: 0,
        }
    }

    fn load(&mut self, d: &BandDesign) {
        self.len = d.len;
        for (s, c) in self.sections.iter_mut().zip(&d.sections[..d.len]) {
            s.set_coefs(*c);
        }
    }

    fn reset(&mut self) {
        for s in &mut self.sections {
            s.reset();
        }
    }

    #[inline]
    fn run(&mut self, mut a: f64, mut b: f64) -> (f64, f64) {
        for s in &mut self.sections[..self.len] {
            (a, b) = s.process_sample(a, b);
        }
        (a, b)
    }

    /// Filter `(l, r)` on the shape's channel. For mid and side, the
    /// second lane carries the untouched component through the sections
    /// (its output is not used), so the work stays the same per band.
    #[inline]
    fn process(&mut self, l: f64, r: f64) -> (f64, f64) {
        match self.shape.channel {
            EqChannel::Stereo => self.run(l, r),
            EqChannel::Mid => {
                let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
                let (m, _) = self.run(m, s);
                (m + s, m - s)
            }
            EqChannel::Side => {
                let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
                let (s, _) = self.run(s, m);
                (m + s, m - s)
            }
        }
    }
}

fn smoothing_ms(band: usize, field: EqField) -> f64 {
    ParamId::eq(band, field).spec().smoothing_ms
}

#[derive(Debug, Clone)]
struct Band {
    index: usize,
    log_freq: LinearSmoother,
    gain_db: LinearSmoother,
    log_q: LinearSmoother,
    /// 0 = band off (dry), 1 = band on.
    on: LinearSmoother,
    active: Cascade,
    next: Cascade,
    /// 0 = `active`, 1 = `next`. Ramping only during a shape change.
    fade: LinearSmoother,
    /// Shape requested while a crossfade was running.
    pending: Option<Shape>,
}

impl Band {
    fn new(index: usize, p: &EqBand) -> Self {
        let shape = Shape::of(p);
        Self {
            index,
            log_freq: LinearSmoother::new(p.freq_hz.dln()),
            gain_db: LinearSmoother::new(p.gain_db),
            log_q: LinearSmoother::new(p.q.dln()),
            on: LinearSmoother::new(if p.enabled { 1.0 } else { 0.0 }),
            active: Cascade::new(shape),
            next: Cascade::new(shape),
            fade: LinearSmoother::new(0.0),
            pending: None,
        }
    }

    fn set_ramps(&mut self, sr: f64) {
        let i = self.index;
        self.log_freq.set_ramp(sr, smoothing_ms(i, EqField::Freq));
        self.gain_db.set_ramp(sr, smoothing_ms(i, EqField::Gain));
        self.log_q.set_ramp(sr, smoothing_ms(i, EqField::Q));
        self.on.set_ramp(sr, smoothing_ms(i, EqField::Enabled));
        self.fade.set_ramp(sr, smoothing_ms(i, EqField::Type));
    }

    fn design_for(&self, shape: Shape, sr: f64) -> BandDesign {
        design(
            shape.kind,
            sr,
            self.log_freq.current().dexp(),
            self.gain_db.current(),
            self.log_q.current().dexp(),
            shape.slope,
        )
    }

    fn update_coefs(&mut self, sr: f64) {
        let d = self.design_for(self.active.shape, sr);
        self.active.load(&d);
        if self.fade.is_ramping() || self.fade.current() > 0.0 {
            let d = self.design_for(self.next.shape, sr);
            self.next.load(&d);
        }
    }

    fn is_off(&self) -> bool {
        self.on.current() == 0.0 && !self.on.is_ramping()
    }

    fn start_fade(&mut self, shape: Shape, sr: f64) {
        self.next = Cascade::new(shape);
        let d = self.design_for(shape, sr);
        self.next.load(&d);
        self.fade.snap(0.0);
        self.fade.set_target(1.0);
        if !self.fade.is_ramping() {
            // Zero-length fade (0 ms smoothing): switch now.
            self.finish_fade();
        }
    }

    fn finish_fade(&mut self) {
        self.active = self.next;
        self.fade.snap(0.0);
    }

    fn set(&mut self, p: &EqBand, sr: f64) {
        self.log_freq.set_target(p.freq_hz.dln());
        self.gain_db.set_target(p.gain_db);
        self.log_q.set_target(p.q.dln());
        let shape = Shape::of(p);
        let was_off = self.is_off();
        if was_off {
            // Inaudible: change everything at once.
            self.log_freq.snap(p.freq_hz.dln());
            self.gain_db.snap(p.gain_db);
            self.log_q.snap(p.q.dln());
            self.active = Cascade::new(shape);
            self.fade.snap(0.0);
            self.pending = None;
            self.update_coefs(sr);
        } else if self.fade.is_ramping() {
            self.pending = (shape != self.next.shape).then_some(shape);
        } else if shape != self.active.shape {
            self.start_fade(shape, sr);
        }
        self.on.set_target(if p.enabled { 1.0 } else { 0.0 });
        if was_off && !self.is_off() {
            // Starting from silence: no stale state from the last use.
            self.active.reset();
        }
    }

    fn snap(&mut self, p: &EqBand, sr: f64) {
        self.log_freq.snap(p.freq_hz.dln());
        self.gain_db.snap(p.gain_db);
        self.log_q.snap(p.q.dln());
        self.on.snap(if p.enabled { 1.0 } else { 0.0 });
        self.active = Cascade::new(Shape::of(p));
        self.fade.snap(0.0);
        self.pending = None;
        self.update_coefs(sr);
    }

    fn reset(&mut self) {
        if self.fade.is_ramping() {
            self.finish_fade();
        }
        if let Some(shape) = self.pending.take() {
            self.active = Cascade::new(shape);
        }
        self.active.reset();
        self.next.reset();
    }

    #[inline]
    fn process(&mut self, l: f64, r: f64, sr: f64) -> (f64, f64) {
        if self.is_off() {
            return (l, r);
        }
        let ramping =
            self.log_freq.is_ramping() || self.gain_db.is_ramping() || self.log_q.is_ramping();
        if ramping {
            self.log_freq.next_value();
            self.gain_db.next_value();
            self.log_q.next_value();
            self.update_coefs(sr);
        }
        let on = self.on.next_value();
        let (mut yl, mut yr) = self.active.process(l, r);
        if self.fade.is_ramping() {
            let f = self.fade.next_value();
            let (nl, nr) = self.next.process(l, r);
            yl += f * (nl - yl);
            yr += f * (nr - yr);
            if !self.fade.is_ramping() {
                self.finish_fade();
                if let Some(shape) = self.pending.take()
                    && shape != self.active.shape
                {
                    self.start_fade(shape, sr);
                }
            }
        }
        if !(yl.is_finite() && yr.is_finite()) {
            // Cannot happen with sanitized parameters; never let it out.
            self.active.reset();
            self.next.reset();
            return (l, r);
        }
        (l + on * (yl - l), r + on * (yr - r))
    }
}

/// The parametric EQ module.
#[derive(Debug, Clone)]
pub struct ParametricEq {
    sample_rate: f64,
    bands: [Band; EQ_BAND_COUNT],
    /// 1 = processed, 0 = bypassed.
    wet: LinearSmoother,
    non_finite_samples: u64,
}

impl Default for ParametricEq {
    fn default() -> Self {
        Self::new()
    }
}

/// Parameter values of one band, sanitized against the protocol specs.
fn sanitized(band: usize, p: &EqBand) -> EqBand {
    let s = |f: EqField, v: f64| ParamId::eq(band, f).spec().kind.sanitize(v);
    EqBand {
        enabled: p.enabled,
        kind: p.kind,
        freq_hz: s(EqField::Freq, p.freq_hz),
        gain_db: s(EqField::Gain, p.gain_db),
        q: s(EqField::Q, p.q),
        slope: p.slope,
        channel: p.channel,
    }
}

impl ParametricEq {
    /// All bands at their protocol defaults (off), not bypassed.
    #[must_use]
    pub fn new() -> Self {
        let state = mastering_protocol::EngineState::default();
        let bands = std::array::from_fn(|i| Band::new(i, &EqBand::from_state(&state, i)));
        let mut eq = Self {
            sample_rate: 48_000.0,
            bands,
            wet: LinearSmoother::new(if EQ_BYPASS.kind.default_plain() >= 0.5 {
                0.0
            } else {
                1.0
            }),
            non_finite_samples: 0,
        };
        for b in &mut eq.bands {
            b.update_coefs(eq.sample_rate);
        }
        eq
    }

    /// New target values for band `band` (0-based). Real-time safe.
    /// An index `>= EQ_BAND_COUNT` is ignored: this runs on the audio
    /// thread, where a panic would take the host down.
    #[inline]
    pub fn set_band(&mut self, band: usize, p: &EqBand) {
        if band >= EQ_BAND_COUNT {
            return;
        }
        let p = sanitized(band, p);
        self.bands[band].set(&p, self.sample_rate);
    }

    #[inline]
    pub fn set_bypass(&mut self, bypass: bool) {
        self.wet.set_target(if bypass { 0.0 } else { 1.0 });
    }

    /// Jump straight to the given values (state restore before playback).
    pub fn snap(&mut self, bands: &[EqBand; EQ_BAND_COUNT], bypass: bool) {
        for (i, (b, p)) in self.bands.iter_mut().zip(bands).enumerate() {
            b.snap(&sanitized(i, p), self.sample_rate);
        }
        self.wet.snap(if bypass { 0.0 } else { 1.0 });
    }

    /// Number of non-finite input samples replaced by silence. Diagnostic.
    #[must_use]
    pub fn non_finite_samples(&self) -> u64 {
        self.non_finite_samples
    }

    #[inline]
    fn sanitize(&mut self, x: f32) -> f64 {
        if x.is_finite() {
            f64::from(x)
        } else {
            self.non_finite_samples += 1;
            0.0
        }
    }
}

impl StereoProcessor for ParametricEq {
    fn prepare(&mut self, sample_rate: f64, _max_block_size: usize) {
        self.sample_rate = sample_rate;
        self.wet.set_ramp(sample_rate, EQ_BYPASS.smoothing_ms);
        for b in &mut self.bands {
            b.set_ramps(sample_rate);
            b.update_coefs(sample_rate);
        }
    }

    fn reset(&mut self) {
        let w = self.wet.target();
        self.wet.snap(w);
        for b in &mut self.bands {
            b.reset();
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        debug_assert_eq!(left.len(), right.len());
        let sr = self.sample_rate;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (dl, dr) = (self.sanitize(*l), self.sanitize(*r));
            let wet = self.wet.next_value();
            let (mut yl, mut yr) = (dl, dr);
            if wet > 0.0 || self.wet.is_ramping() {
                for b in &mut self.bands {
                    (yl, yr) = b.process(yl, yr, sr);
                }
                yl = dl + wet * (yl - dl);
                yr = dr + wet * (yr - dr);
            }
            #[allow(clippy::cast_possible_truncation)]
            {
                *l = yl as f32;
                *r = yr as f32;
            }
        }
    }
}

/// Response in dB of the given settings at `freq`, every enabled band
/// counted whatever its channel (one band's curve, or an EQ without mid
/// or side bands). Pure: the UI never reads the audio object.
#[must_use]
pub fn eq_magnitude_db(bands: &[EqBand; EQ_BAND_COUNT], sample_rate: f64, freq: f64) -> f64 {
    bands
        .iter()
        .enumerate()
        .filter(|(_, p)| p.enabled)
        .map(|(i, p)| {
            let p = sanitized(i, p);
            let d = design(p.kind, sample_rate, p.freq_hz, p.gain_db, p.q, p.slope);
            20.0 * d.magnitude(sample_rate, freq).dlog10()
        })
        .sum()
}

/// Response in dB at `freq` heard on the mid (`EqChannel::Mid`) or the
/// side (`EqChannel::Side`) signal: the stereo bands plus the bands of
/// that channel. `EqChannel::Stereo` counts the stereo bands only.
#[must_use]
pub fn eq_channel_magnitude_db(
    bands: &[EqBand; EQ_BAND_COUNT],
    sample_rate: f64,
    freq: f64,
    view: EqChannel,
) -> f64 {
    let mut only = *bands;
    for b in &mut only {
        b.enabled &= b.channel == EqChannel::Stereo || b.channel == view;
    }
    eq_magnitude_db(&only, sample_rate, freq)
}
