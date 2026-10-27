//! The mastering chain (ADR 0002 §3.3).
//!
//! `Engine::set_param` is the only way values reach the DSP: the plugin
//! adapter, the offline renderer and later the agent all go through it.
//! The engine knows nothing of truce, files or GUI.
//!
//! Phase 1 chain, fixed: EQ → output gain, wrapped by the global bypass
//! (a crossfade between the chain output and the dry input).
//!
//! Real-time contract (ADR 0002 §4): `reset`, `set_param`, `apply_state`,
//! `process`, `take_meters` and `reset_integrated` never allocate, lock or
//! block. Output is independent of block size: every module advances one
//! step per sample.
//!
//! Meters (ADR 0004 §3.5): the engine measures its own input and output,
//! so the plugin and the offline renderer read the same numbers. They
//! only read the signal: the output does not depend on them.

use mastering_analysis::{LoudnessMeter, MeterFrame};
use mastering_dsp::smoother::LinearSmoother;
use mastering_dsp::{GainStage, ParametricEq, StereoProcessor, TruePeakDetector};
use mastering_protocol::{
    EQ_BAND_COUNT, EngineState, EqBand, GLOBAL_BYPASS, ModuleId, ParamId, TpOversampling, ids,
};

/// Processing order of the modules. Only one order is valid in phase 1;
/// user reordering arrives with the compressor (phase 2).
pub const CHAIN: [ModuleId; 2] = [ModuleId::Eq, ModuleId::Output];

/// Sample rate and block size used until `prepare` is called.
const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;
const DEFAULT_MAX_BLOCK: usize = 1024;

#[derive(Debug, Clone)]
pub struct Engine {
    eq: ParametricEq,
    output: GainStage,
    /// 1.0 = chain output, 0.0 = global bypass (dry input).
    wet: LinearSmoother,
    current: EngineState,
    /// Dry copy of the input, for the global bypass crossfade. Sized in
    /// `prepare`; longer blocks are processed in chunks.
    dry_l: Vec<f32>,
    dry_r: Vec<f32>,
    non_finite_samples: u64,
    meters: Meters,
}

/// Input and output meters. Peaks are maxima since the last
/// `take_meters`; loudness runs on the output.
#[derive(Debug, Clone)]
struct Meters {
    in_peak: [f32; 2],
    out_peak: [f32; 2],
    out_true_peak: [f32; 2],
    clipped: u32,
    true_peak: [TruePeakDetector; 2],
    loudness: LoudnessMeter,
}

/// A sample at or above full scale counts as clipped (same rule as
/// `mastering_analysis::PeakMeter`).
const CLIP_LEVEL: f32 = 1.0;

impl Meters {
    /// Allocates (loudness histograms).
    fn new(sample_rate: f64) -> Self {
        Self {
            in_peak: [0.0; 2],
            out_peak: [0.0; 2],
            out_true_peak: [0.0; 2],
            clipped: 0,
            // BS.1770-4 annex 2 interpolator, as in the offline report.
            true_peak: [
                TruePeakDetector::new(TpOversampling::X4),
                TruePeakDetector::new(TpOversampling::X4),
            ],
            loudness: LoudnessMeter::new(sample_rate),
        }
    }

    fn input(&mut self, left: &[f32], right: &[f32]) {
        for (ch, x) in [left, right].into_iter().enumerate() {
            self.in_peak[ch] = x.iter().fold(self.in_peak[ch], |m, s| m.max(s.abs()));
        }
    }

    /// `left` and `right` are finite (the chain only sees sanitized
    /// samples).
    fn output(&mut self, left: &[f32], right: &[f32]) {
        for (ch, x) in [left, right].into_iter().enumerate() {
            let (mut peak, mut tp) = (self.out_peak[ch], self.out_true_peak[ch]);
            for &s in x {
                let a = s.abs();
                peak = peak.max(a);
                if a >= CLIP_LEVEL {
                    self.clipped = self.clipped.saturating_add(1);
                }
                // A true peak is never below the sample peak.
                tp = tp.max(self.true_peak[ch].process_sample(s)).max(a);
            }
            (self.out_peak[ch], self.out_true_peak[ch]) = (peak, tp);
        }
        self.loudness.process(left, right);
    }

    #[allow(clippy::cast_possible_truncation)]
    fn take(&mut self) -> MeterFrame {
        let l = &self.loudness;
        let f = MeterFrame {
            in_peak: self.in_peak,
            out_peak: self.out_peak,
            out_true_peak: self.out_true_peak,
            // Compressor and limiter arrive in É6 and É7.
            comp_gr_db: 0.0,
            limiter_gr_db: 0.0,
            momentary_lufs: l.momentary_lufs() as f32,
            short_term_lufs: l.short_term_lufs() as f32,
            integrated_lufs: l.integrated_lufs() as f32,
            loudness_range_lu: l.loudness_range_lu() as f32,
            clipped_samples: self.clipped,
        };
        self.in_peak = [0.0; 2];
        self.out_peak = [0.0; 2];
        self.out_true_peak = [0.0; 2];
        self.clipped = 0;
        f
    }

    /// Host stop or relocation: filters and sliding windows restart,
    /// integrated loudness and range keep counting (ADR 0004 §3.3).
    fn reset(&mut self) {
        for d in &mut self.true_peak {
            d.reset();
        }
        self.loudness.reset_windows();
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

fn wet_for(bypass: f64) -> f64 {
    if bypass >= 0.5 { 0.0 } else { 1.0 }
}

impl Engine {
    /// Chain at protocol defaults, prepared for 48 kHz. May allocate.
    #[must_use]
    pub fn new() -> Self {
        let current = EngineState::default();
        let mut e = Self {
            eq: ParametricEq::new(),
            output: GainStage::new(),
            wet: LinearSmoother::new(wet_for(current.get(ParamId::GLOBAL_BYPASS))),
            current,
            dry_l: Vec::new(),
            dry_r: Vec::new(),
            non_finite_samples: 0,
            meters: Meters::new(DEFAULT_SAMPLE_RATE),
        };
        e.prepare(DEFAULT_SAMPLE_RATE, DEFAULT_MAX_BLOCK);
        let s = e.current;
        e.apply_state(&s, true);
        e
    }

    /// Off the audio thread, whenever sample rate or maximum block size
    /// changes. Allocates. Signal state is cleared, parameters are kept.
    /// The meters start over (integrated loudness included) when the
    /// sample rate changes.
    pub fn prepare(&mut self, sample_rate: f64, max_block_size: usize) {
        let n = max_block_size.max(1);
        if sample_rate != self.meters.loudness.sample_rate() {
            self.meters = Meters::new(sample_rate);
        }
        self.dry_l = vec![0.0; n];
        self.dry_r = vec![0.0; n];
        self.eq.prepare(sample_rate, n);
        self.output.prepare(sample_rate, n);
        self.wet.set_ramp(sample_rate, GLOBAL_BYPASS.smoothing_ms);
        self.reset();
    }

    /// Clear signal state (filters) and finish running ramps. Real-time
    /// safe. Meters: the sliding windows restart; integrated loudness and
    /// loudness range are kept (see `reset_integrated`).
    pub fn reset(&mut self) {
        self.eq.reset();
        self.output.reset();
        let w = self.wet.target();
        self.wet.snap(w);
        self.meters.reset();
    }

    /// Meter readings since the previous call: peaks are maxima over that
    /// time and restart from zero; loudness values are the current ones.
    /// Real-time safe.
    pub fn take_meters(&mut self) -> MeterFrame {
        self.meters.take()
    }

    /// Start the integrated loudness and the loudness range over (the
    /// user's reset button). Real-time safe.
    pub fn reset_integrated(&mut self) {
        self.meters.loudness.reset();
    }

    /// Set one parameter (plain value). Out-of-range and non-finite values
    /// are sanitized against the protocol spec. Smoothed. O(1), real-time
    /// safe.
    pub fn set_param(&mut self, id: ParamId, plain: f64) {
        self.current.set(id, plain);
        let v = self.current.get(id);
        let spec = id.spec();
        match spec.module {
            // Recorded in `current` only until the compressor exists
            // (ADR 0004, É6): one module cannot be reordered.
            ModuleId::Global if spec.host_id == ids::CHAIN_ORDER => {}
            ModuleId::Global => self.wet.set_target(wet_for(v)),
            // Phase 2 modules not built yet (É6, É7): values are kept in
            // `current`, nothing is processed, so the output is the
            // phase 1 output whatever they are set to.
            ModuleId::Compressor | ModuleId::Limiter => {}
            ModuleId::Output => self.output.set_gain_db(v),
            ModuleId::Eq if spec.host_id == ids::EQ_BYPASS => self.eq.set_bypass(v >= 0.5),
            ModuleId::Eq => {
                let band = ((spec.host_id - ids::EQ_BAND_BASE) / ids::EQ_BAND_STRIDE) as usize;
                self.eq
                    .set_band(band, &EqBand::from_state(&self.current, band));
            }
        }
    }

    /// Apply a whole state. `snap = true` jumps to it without ramps (state
    /// recall before playback); otherwise only the values that differ are
    /// set, smoothed, exactly as through `set_param`. Real-time safe.
    pub fn apply_state(&mut self, s: &EngineState, snap: bool) {
        if snap {
            self.current = *s;
            let c = &self.current;
            let bands: [EqBand; EQ_BAND_COUNT] = std::array::from_fn(|b| EqBand::from_state(c, b));
            self.eq.snap(&bands, c.get(ParamId::EQ_BYPASS) >= 0.5);
            self.output.snap(c.get(ParamId::OUTPUT_GAIN), false);
            self.wet.snap(wet_for(c.get(ParamId::GLOBAL_BYPASS)));
            return;
        }
        for id in ParamId::all() {
            let v = s.get(id);
            if v != self.current.get(id) {
                self.set_param(id, v);
            }
        }
    }

    /// Current parameter values (targets, not smoothed values).
    #[must_use]
    pub fn state(&self) -> &EngineState {
        &self.current
    }

    /// Total latency of the chain. Constant whatever the bypass states.
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        self.eq.latency_samples() + self.output.latency_samples()
    }

    /// Non-finite input samples replaced by silence since creation.
    #[must_use]
    pub fn non_finite_samples(&self) -> u64 {
        self.non_finite_samples
    }

    /// Process in place. Any length; `left` and `right` must have the same
    /// length (the shorter one bounds the work otherwise). Real-time safe.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        let chunk = self.dry_l.len();
        let mut start = 0;
        while start < n {
            let end = (start + chunk).min(n);
            self.process_chunk(&mut left[start..end], &mut right[start..end]);
            self.meters.output(&left[start..end], &right[start..end]);
            start = end;
        }
    }

    fn process_chunk(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        for (x, d) in left.iter_mut().zip(&mut self.dry_l[..n]) {
            *x = sanitize(*x, &mut self.non_finite_samples);
            *d = *x;
        }
        for (x, d) in right.iter_mut().zip(&mut self.dry_r[..n]) {
            *x = sanitize(*x, &mut self.non_finite_samples);
            *d = *x;
        }
        self.meters.input(left, right);

        if !self.wet.is_ramping() && self.wet.current() == 0.0 {
            // Bypassed: the chain still runs so its filters and ramps stay
            // in time and un-bypassing never clicks; output is the input.
            self.run_chain(left, right);
            left.copy_from_slice(&self.dry_l[..n]);
            right.copy_from_slice(&self.dry_r[..n]);
            return;
        }
        self.run_chain(left, right);
        if !self.wet.is_ramping() {
            return; // wet == 1: chain output as is.
        }
        for i in 0..n {
            let w = self.wet.next_value();
            #[allow(clippy::cast_possible_truncation)]
            let w = w as f32;
            if w == 1.0 {
                // Same as the steady path: chain output untouched, so the
                // result does not depend on where the ramp ends in a block.
                continue;
            }
            left[i] = self.dry_l[i] + w * (left[i] - self.dry_l[i]);
            right[i] = self.dry_r[i] + w * (right[i] - self.dry_r[i]);
        }
    }

    fn run_chain(&mut self, left: &mut [f32], right: &mut [f32]) {
        for m in CHAIN {
            match m {
                ModuleId::Eq => self.eq.process(left, right),
                ModuleId::Output => self.output.process(left, right),
                ModuleId::Global | ModuleId::Compressor | ModuleId::Limiter => {}
            }
        }
    }
}

#[inline]
fn sanitize(x: f32, count: &mut u64) -> f32 {
    if x.is_finite() {
        x
    } else {
        *count += 1;
        0.0
    }
}
