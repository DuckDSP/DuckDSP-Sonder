//! The mastering chain (ADR 0002 §3.3).
//!
//! `Engine::set_param` is the only way values reach the DSP: the plugin
//! adapter, the offline renderer and later the agent all go through it.
//! The engine knows nothing of truce, files or GUI.
//!
//! Phase 1 chain, fixed: EQ → output gain, wrapped by the global bypass
//! (a crossfade between the chain output and the dry input).
//!
//! Real-time contract (ADR 0002 §4): `reset`, `set_param`, `apply_state`
//! and `process` never allocate, lock or block. Output is independent of
//! block size: every module advances one step per sample.

use mastering_dsp::smoother::LinearSmoother;
use mastering_dsp::{GainStage, ParametricEq, StereoProcessor};
use mastering_protocol::{
    EQ_BAND_COUNT, EngineState, EqBand, GLOBAL_BYPASS, ModuleId, ParamId, ids,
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
        };
        e.prepare(DEFAULT_SAMPLE_RATE, DEFAULT_MAX_BLOCK);
        let s = e.current;
        e.apply_state(&s, true);
        e
    }

    /// Off the audio thread, whenever sample rate or maximum block size
    /// changes. Allocates. Signal state is cleared, parameters are kept.
    pub fn prepare(&mut self, sample_rate: f64, max_block_size: usize) {
        let n = max_block_size.max(1);
        self.dry_l = vec![0.0; n];
        self.dry_r = vec![0.0; n];
        self.eq.prepare(sample_rate, n);
        self.output.prepare(sample_rate, n);
        self.wet.set_ramp(sample_rate, GLOBAL_BYPASS.smoothing_ms);
        self.reset();
    }

    /// Clear signal state (filters) and finish running ramps. Real-time
    /// safe.
    pub fn reset(&mut self) {
        self.eq.reset();
        self.output.reset();
        let w = self.wet.target();
        self.wet.snap(w);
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
