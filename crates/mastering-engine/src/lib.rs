//! The mastering chain (ADR 0002 §3.3).
//!
//! `Engine::set_param` is the only way values reach the DSP: the plugin
//! adapter, the offline renderer and later the agent all go through it.
//! The engine knows nothing of truce, files or GUI.
//!
//! Chain (ADR 0004 §3.5, ADR 0006 §3.4): the reorderable section (the
//! modules of `chain.slot1`..`chain.slot6`, see
//! [`mastering_protocol::chain_order`]), the true-peak limiter, then the
//! output gain, wrapped by the global bypass (a crossfade between the
//! chain output and the dry input, delayed by the chain latency).
//! With `global.bypass_match` on, the chain output is brought down to
//! the loudness of the input (see [`LevelMatch`]), so bypassing compares
//! the processing, not the level, and the bypass stays the input as is.
//! Changing the order fades the section's output out (5 ms), swaps, and
//! fades it back in.
//!
//! Output gain (ADR 0004 §3.4, option B): after the limiter, capped at
//! 0 dB while the limiter is on, so the ceiling holds at the output.
//!
//! Latency: the limiter's lookahead, whether it runs or not, so the host
//! compensation never changes with a parameter. Every parameter acts on
//! the input frame where it changes: the output gain and the global
//! bypass, applied after the lookahead, are computed per input frame and
//! delayed with the audio.
//!
//! Real-time contract (ADR 0002 §4): `reset`, `set_param`, `apply_state`,
//! `process`, `take_meters` and `reset_integrated` never allocate, lock or
//! block. Output is independent of block size: every module advances one
//! step per sample.
//!
//! Listening (ADR 0008, [`mastering_protocol::Listen`]): set with
//! [`Engine::set_listen`], not a parameter. The last stage, after the
//! meters, level match and global bypass: the output plays the delta of
//! one stage (its input minus its output, aligned in time) instead of
//! the master, or solo: the chain up to the end of one module. Switching fades out (10 ms), changes the tap, waits the
//! chain latency so the tap's delay is full, and fades in. The meters
//! never hear it.
//!
//! Meters (ADR 0004 §3.5): the engine measures its own input and output
//! (the master: after the output gain, before the level match and the
//! global bypass, so they always describe the real master),
//! so the plugin and the offline renderer read the same numbers. They
//! only read the signal: the output does not depend on them.

mod solo;

use mastering_analysis::kweight::KWeighting;
use mastering_analysis::{LoudnessMeter, MeterFrame};
use mastering_dsp::crossover::BandSplitter4;
use mastering_dsp::det::Det;
use mastering_dsp::smoother::LinearSmoother;
use mastering_dsp::{
    Compressor, CorrelationMeter, DynamicEq, Exciter, GainStage, MultibandDynamics, ParametricEq,
    StereoImager, StereoProcessor, TruePeakDetector, TruePeakLimiter,
};
use mastering_protocol::{
    CHAIN_SLOTS, ChainModule, CompressorSettings, DYN_EQ_BAND_COUNT, DynEqBand, EQ_BAND_COUNT,
    EngineState, EqBand, ExciterSettings, GLOBAL_BYPASS, GLOBAL_BYPASS_MATCH, ImagerSettings,
    LimiterField, LimiterSettings, Listen, ListenTap, ModuleId, Monitor, MultibandSettings,
    ParamId, TpOversampling, chain_order, ids,
};

/// Order of the reorderable section.
type Order = [ChainModule; CHAIN_SLOTS];

/// Length of each half of the order change: fade out, swap, fade in.
pub const ORDER_FADE_MS: f64 = 5.0;

/// Fade of a listening switch, each way.
pub const LISTEN_FADE_MS: f64 = 10.0;

/// Sample rate and block size used until `prepare` is called.
const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;
const DEFAULT_MAX_BLOCK: usize = 1024;

#[derive(Debug, Clone)]
pub struct Engine {
    eq: ParametricEq,
    dyn_eq: DynamicEq,
    mb: MultibandDynamics,
    imager: StereoImager,
    exciter: Exciter,
    comp: Compressor,
    limiter: TruePeakLimiter,
    output: GainStage,
    /// Order the section runs in now.
    order: Order,
    /// Order asked for; reached at the bottom of the fade.
    desired_order: Order,
    /// Gain on the section's output: 1 normally, ramps to 0 and back
    /// around an order change.
    order_fade: LinearSmoother,
    /// 1.0 = chain output, 0.0 = global bypass (dry input).
    wet: LinearSmoother,
    /// Loudness ratio of the chain output over the input.
    level_match: LevelMatch,
    /// 1.0 = level match on, 0.0 = off (`global.bypass_match`).
    match_mix: LinearSmoother,
    current: EngineState,
    /// Dry copy of the input, for the global bypass crossfade. Sized in
    /// `prepare`; longer blocks are processed in chunks.
    dry_l: Vec<f32>,
    dry_r: Vec<f32>,
    /// Delays the dry copy by the chain latency.
    dry_delay: DelayLine,
    /// The master as it leaves the output gain, before the level match
    /// and the bypass: what the meters (and the plugin's captures) read.
    master_l: Vec<f32>,
    master_r: Vec<f32>,
    /// Per-frame output gain and global wet, computed at input time
    /// (sized like the dry copy), then delayed by the chain latency.
    ctrl_gain: Vec<f32>,
    ctrl_wet: Vec<f32>,
    ctrl_delay: DelayLine,
    non_finite_samples: u64,
    meters: Meters,
    /// Listening control playing now, and the one asked for.
    listen: Listen,
    listen_want: Listen,
    /// 0 = master, 1 = listening signal.
    listen_mix: LinearSmoother,
    /// Samples left before fading in a new tap (its delay filling).
    listen_wait: usize,
    /// The listening signal of the chunk, aligned with the output.
    tap_l: Vec<f32>,
    tap_r: Vec<f32>,
    /// Delays a section tap by the chain latency.
    tap_delay: DelayLine,
    /// Output trim of each section module (linear gain), in
    /// [`ChainModule`] order (schema 6).
    trims: [LinearSmoother; CHAIN_SLOTS],
    /// The plugin's dither, the master's last stage (schema 6).
    dither_depth: mastering_protocol::DitherDepth,
    dither: mastering_dsp::dither::Dither,
    /// Spare modules: the soloed one hears the plugin's input alone.
    solo: Box<solo::SoloModules>,
    /// Delays the limiter's input by its lookahead, for its delta.
    lim_in_delay: DelayLine,
    /// Channel matrix of the ear (mono, side, swap): asked for, and the
    /// crossfade from the previous matrix (0) to the current one (1).
    monitor: Monitor,
    monitor_from: [f32; 4],
    monitor_to: [f32; 4],
    monitor_mix: LinearSmoother,
}

/// Input and output meters. Peaks are maxima since the last
/// `take_meters`; loudness runs on the output.
#[derive(Debug, Clone)]
struct Meters {
    in_peak: [f32; 2],
    out_peak: [f32; 2],
    out_true_peak: [f32; 2],
    clipped: u32,
    comp_gr_db: f32,
    limiter_gr_db: f32,
    /// Dynamic EQ gain change per band, positive dB (maximum).
    dyn_eq_db: [f32; 4],
    /// Multiband gain reduction per band, positive dB (maximum).
    mb_gr_db: [f32; 4],
    true_peak: [TruePeakDetector; 2],
    loudness: LoudnessMeter,
    /// The same measures on the input (Levels in/out side by side).
    in_true_peak: [f32; 2],
    in_true_peak_det: [TruePeakDetector; 2],
    in_loudness: LoudnessMeter,
    /// Output correlation, whole band and in the imager's bands (split
    /// at its crossovers, unsmoothed).
    correlation: CorrelationMeter,
    splitter: BandSplitter4,
    band_correlation: [CorrelationMeter; 4],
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
            comp_gr_db: 0.0,
            limiter_gr_db: 0.0,
            dyn_eq_db: [0.0; 4],
            mb_gr_db: [0.0; 4],
            // BS.1770-4 annex 2 interpolator, as in the offline report.
            true_peak: [
                TruePeakDetector::new(TpOversampling::X4),
                TruePeakDetector::new(TpOversampling::X4),
            ],
            loudness: LoudnessMeter::new(sample_rate),
            in_true_peak: [0.0; 2],
            in_true_peak_det: [
                TruePeakDetector::new(TpOversampling::X4),
                TruePeakDetector::new(TpOversampling::X4),
            ],
            in_loudness: LoudnessMeter::new(sample_rate),
            correlation: CorrelationMeter::new(sample_rate),
            splitter: BandSplitter4::default(),
            band_correlation: [CorrelationMeter::new(sample_rate); 4],
        }
    }

    fn set_crossovers(&mut self, freqs: [f64; 3]) {
        self.splitter.set_freqs(self.loudness.sample_rate(), freqs);
    }

    fn input(&mut self, left: &[f32], right: &[f32]) {
        for (ch, x) in [left, right].into_iter().enumerate() {
            let (mut peak, mut tp) = (self.in_peak[ch], self.in_true_peak[ch]);
            for &s in x {
                let a = s.abs();
                peak = peak.max(a);
                tp = tp.max(self.in_true_peak_det[ch].process_sample(s)).max(a);
            }
            (self.in_peak[ch], self.in_true_peak[ch]) = (peak, tp);
        }
        self.in_loudness.process(left, right);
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
        for (&l, &r) in left.iter().zip(right) {
            let (l, r) = (f64::from(l), f64::from(r));
            self.correlation.push(l, r);
            for (m, (bl, br)) in self
                .band_correlation
                .iter_mut()
                .zip(self.splitter.split(l, r))
            {
                m.push(bl, br);
            }
        }
        self.splitter.flush_denormals(1e-30);
    }

    #[allow(clippy::cast_possible_truncation)]
    fn take(&mut self) -> MeterFrame {
        let l = &self.loudness;
        let f = MeterFrame {
            in_peak: self.in_peak,
            out_peak: self.out_peak,
            out_true_peak: self.out_true_peak,
            comp_gr_db: self.comp_gr_db,
            limiter_gr_db: self.limiter_gr_db,
            momentary_lufs: l.momentary_lufs() as f32,
            short_term_lufs: l.short_term_lufs() as f32,
            integrated_lufs: l.integrated_lufs() as f32,
            loudness_range_lu: l.loudness_range_lu() as f32,
            clipped_samples: self.clipped,
            correlation: self.correlation.correlation() as f32,
            band_correlation: self
                .band_correlation
                .each_ref()
                .map(|m| m.correlation() as f32),
            mono_loss_db: self.correlation.mono_loss_db() as f32,
            dyn_eq_db: self.dyn_eq_db,
            mb_gr_db: self.mb_gr_db,
            bypass_match_db: 0.0,
            listen: 0,
            monitor: 0,
            in_true_peak: self.in_true_peak,
            in_momentary_lufs: self.in_loudness.momentary_lufs() as f32,
            in_short_term_lufs: self.in_loudness.short_term_lufs() as f32,
            in_integrated_lufs: self.in_loudness.integrated_lufs() as f32,
            in_loudness_range_lu: self.in_loudness.loudness_range_lu() as f32,
        };
        self.in_peak = [0.0; 2];
        self.in_true_peak = [0.0; 2];
        self.out_peak = [0.0; 2];
        self.out_true_peak = [0.0; 2];
        self.clipped = 0;
        self.comp_gr_db = 0.0;
        self.limiter_gr_db = 0.0;
        self.dyn_eq_db = [0.0; 4];
        self.mb_gr_db = [0.0; 4];
        f
    }

    /// Host stop or relocation: filters and sliding windows restart,
    /// integrated loudness and range keep counting (ADR 0004 §3.3).
    fn reset(&mut self) {
        for d in self.true_peak.iter_mut().chain(&mut self.in_true_peak_det) {
            d.reset();
        }
        self.loudness.reset_windows();
        self.in_loudness.reset_windows();
        self.correlation.reset();
        self.splitter.reset();
        for m in &mut self.band_correlation {
            m.reset();
        }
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

/// Output gain actually applied (option B): capped at 0 dB while the
/// limiter is on.
fn output_gain_db(s: &EngineState) -> f64 {
    let gain = s.get(ParamId::OUTPUT_GAIN);
    if LimiterSettings::from_state(s).bypass {
        gain
    } else {
        gain.min(0.0)
    }
}

/// Averaging time of the level match: long enough to follow the song's
/// loudness rather than its notes.
pub const LEVEL_MATCH_TIME_S: f64 = 3.0;
/// Largest correction of the level match, either way.
pub const LEVEL_MATCH_MAX_DB: f64 = 24.0;
/// Below this K-weighted mean square (about -70 LUFS) the dry input is
/// treated as silence and the gain is held.
const LEVEL_MATCH_FLOOR: f64 = 1e-7;

/// Loudness match between the dry input and the chain output, for
/// `global.bypass_match`. Both are K-weighted (BS.1770) and averaged with a
/// one-pole of [`LEVEL_MATCH_TIME_S`]; the gain is the square root of the
/// ratio (output over input), clamped to ±[`LEVEL_MATCH_MAX_DB`], and held while the input is
/// silent. It runs whether bypassed or not (the chain always runs), so
/// the gain is ready the moment the bypass is pressed. Per sample, so
/// independent of block size.
#[derive(Debug, Clone)]
struct LevelMatch {
    k_dry: KWeighting,
    k_wet: KWeighting,
    p_dry: f64,
    p_wet: f64,
    /// One-pole coefficient.
    a: f64,
    gain: f64,
}

impl LevelMatch {
    fn new(sample_rate: f64) -> Self {
        Self {
            k_dry: KWeighting::new(sample_rate),
            k_wet: KWeighting::new(sample_rate),
            p_dry: 0.0,
            p_wet: 0.0,
            a: (-1.0 / (LEVEL_MATCH_TIME_S * sample_rate)).dexp(),
            gain: 1.0,
        }
    }

    fn reset(&mut self) {
        self.k_dry.reset();
        self.k_wet.reset();
        self.p_dry = 0.0;
        self.p_wet = 0.0;
        self.gain = 1.0;
    }

    /// Push one frame of each signal; return the output-over-input gain.
    fn push(&mut self, dry: (f32, f32), wet: (f32, f32)) -> f64 {
        let (dl, dr) = self
            .k_dry
            .process_sample(f64::from(dry.0), f64::from(dry.1));
        let (wl, wr) = self
            .k_wet
            .process_sample(f64::from(wet.0), f64::from(wet.1));
        let b = 1.0 - self.a;
        self.p_dry = self.a * self.p_dry + b * (dl * dl + dr * dr);
        self.p_wet = self.a * self.p_wet + b * (wl * wl + wr * wr);
        if self.p_dry > LEVEL_MATCH_FLOOR {
            let max = MAX_MATCH_GAIN;
            self.gain = (self.p_wet / self.p_dry).sqrt().clamp(1.0 / max, max);
        }
        self.gain
    }

    fn gain_db(&self) -> f64 {
        20.0 * self.gain.dlog10()
    }
}

/// `LEVEL_MATCH_MAX_DB` as a linear factor (10^(24/20)).
const MAX_MATCH_GAIN: f64 = 15.848_931_924_611_133;

/// Fixed stereo delay, for the dry path. Allocated in `resize`.
#[derive(Debug, Clone, Default)]
struct DelayLine {
    l: Vec<f32>,
    r: Vec<f32>,
    pos: usize,
}

impl DelayLine {
    fn resize(&mut self, samples: usize) {
        self.l = vec![0.0; samples];
        self.r = vec![0.0; samples];
        self.pos = 0;
    }

    fn fill(&mut self, l: f32, r: f32) {
        self.l.fill(l);
        self.r.fill(r);
        self.pos = 0;
    }

    /// Delay `left` and `right` in place.
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = self.l.len();
        if len == 0 {
            return;
        }
        for (x, y) in left.iter_mut().zip(right.iter_mut()) {
            std::mem::swap(x, &mut self.l[self.pos]);
            std::mem::swap(y, &mut self.r[self.pos]);
            self.pos += 1;
            if self.pos == len {
                self.pos = 0;
            }
        }
    }
}

impl Engine {
    /// Chain at protocol defaults, prepared for 48 kHz. May allocate.
    #[must_use]
    pub fn new() -> Self {
        let current = EngineState::default();
        let order = chain_order(&current);
        let mut e = Self {
            eq: ParametricEq::new(),
            dyn_eq: DynamicEq::new(),
            mb: MultibandDynamics::new(),
            imager: StereoImager::new(),
            exciter: Exciter::new(),
            comp: Compressor::new(),
            limiter: TruePeakLimiter::new(),
            output: GainStage::new(),
            order,
            desired_order: order,
            order_fade: LinearSmoother::new(1.0),
            wet: LinearSmoother::new(wet_for(current.get(ParamId::GLOBAL_BYPASS))),
            level_match: LevelMatch::new(DEFAULT_SAMPLE_RATE),
            match_mix: LinearSmoother::new(current.get(ParamId::GLOBAL_BYPASS_MATCH)),
            current,
            dry_l: Vec::new(),
            dry_r: Vec::new(),
            dry_delay: DelayLine::default(),
            master_l: Vec::new(),
            master_r: Vec::new(),
            ctrl_gain: Vec::new(),
            ctrl_wet: Vec::new(),
            ctrl_delay: DelayLine::default(),
            non_finite_samples: 0,
            meters: Meters::new(DEFAULT_SAMPLE_RATE),
            listen: Listen::Off,
            listen_want: Listen::Off,
            listen_mix: LinearSmoother::new(0.0),
            listen_wait: 0,
            tap_l: Vec::new(),
            tap_r: Vec::new(),
            tap_delay: DelayLine::default(),
            solo: Box::default(),
            trims: std::array::from_fn(|_| LinearSmoother::new(1.0)),
            dither_depth: mastering_protocol::DitherDepth::Off,
            dither: mastering_dsp::dither::Dither::default(),
            lim_in_delay: DelayLine::default(),
            monitor: Monitor::default(),
            monitor_from: Monitor::default().matrix(),
            monitor_to: Monitor::default().matrix(),
            monitor_mix: LinearSmoother::new(1.0),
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
            self.level_match = LevelMatch::new(sample_rate);
            self.meters = Meters::new(sample_rate);
            self.meters
                .set_crossovers(ImagerSettings::from_state(&self.current).crossovers());
        }
        self.dry_l = vec![0.0; n];
        self.dry_r = vec![0.0; n];
        self.master_l = vec![0.0; n];
        self.master_r = vec![0.0; n];
        self.eq.prepare(sample_rate, n);
        self.dyn_eq.prepare(sample_rate, n);
        self.mb.prepare(sample_rate, n);
        self.imager.prepare(sample_rate, n);
        self.exciter.prepare(sample_rate, n);
        self.comp.prepare(sample_rate, n);
        self.limiter.prepare(sample_rate, n);
        self.output.prepare(sample_rate, n);
        self.ctrl_gain = vec![0.0; n];
        self.ctrl_wet = vec![0.0; n];
        let d = self.latency_samples() as usize;
        self.dry_delay.resize(d);
        self.ctrl_delay.resize(d);
        self.tap_l = vec![0.0; n];
        self.tap_r = vec![0.0; n];
        self.tap_delay.resize(d);
        self.solo.prepare(sample_rate, n);
        for t in &mut self.trims {
            t.set_ramp(sample_rate, mastering_protocol::TRIMS[0].smoothing_ms);
        }
        self.lim_in_delay
            .resize(self.limiter.latency_samples() as usize);
        self.listen_mix.set_ramp(sample_rate, LISTEN_FADE_MS);
        self.monitor_mix.set_ramp(sample_rate, LISTEN_FADE_MS);
        self.order_fade.set_ramp(sample_rate, ORDER_FADE_MS);
        self.wet.set_ramp(sample_rate, GLOBAL_BYPASS.smoothing_ms);
        self.match_mix
            .set_ramp(sample_rate, GLOBAL_BYPASS_MATCH.smoothing_ms);
        self.reset();
    }

    /// Clear signal state (filters) and finish running ramps. Real-time
    /// safe. Meters: the sliding windows restart; integrated loudness and
    /// loudness range are kept (see `reset_integrated`).
    pub fn reset(&mut self) {
        self.eq.reset();
        self.dyn_eq.reset();
        self.mb.reset();
        self.imager.reset();
        self.exciter.reset();
        self.comp.reset();
        self.limiter.reset();
        self.output.reset();
        self.dry_delay.fill(0.0, 0.0);
        for t in &mut self.trims {
            let v = t.target();
            t.snap(v);
        }
        // The same noise from every start: renders stay reproducible.
        self.dither = mastering_dsp::dither::Dither::default();
        // A pending order change completes at once.
        self.order = self.desired_order;
        self.order_fade.snap(1.0);
        let w = self.wet.target();
        self.wet.snap(w);
        let m = self.match_mix.target();
        self.match_mix.snap(m);
        self.level_match.reset();
        self.settle_controls();
        self.meters.reset();
        // A pending listening switch completes at once.
        self.listen = self.listen_want;
        self.listen_wait = 0;
        if let Listen::Solo(m) = self.listen {
            self.solo.start(m, &self.current);
        }
        self.listen_mix
            .snap(if self.listen.is_active() { 1.0 } else { 0.0 });
        self.tap_delay.fill(0.0, 0.0);
        self.lim_in_delay.fill(0.0, 0.0);
        self.monitor_from = self.monitor_to;
        self.monitor_mix.snap(1.0);
    }

    /// Ask for a channel matrix of the ear (not a parameter, not saved).
    /// Real-time safe; crossfades over 10 ms.
    pub fn set_monitor(&mut self, monitor: Monitor) {
        if monitor == self.monitor {
            return;
        }
        self.monitor = monitor;
        // From wherever the running crossfade is.
        #[allow(clippy::cast_possible_truncation)]
        let k = self.monitor_mix.current() as f32;
        for (f, t) in self.monitor_from.iter_mut().zip(self.monitor_to) {
            *f += k * (t - *f);
        }
        self.monitor_to = monitor.matrix();
        self.monitor_mix.snap(0.0);
        self.monitor_mix.set_target(1.0);
    }

    /// The channel matrix asked for.
    #[must_use]
    pub fn monitor(&self) -> Monitor {
        self.monitor
    }

    /// Ask for a listening control (not a parameter, not saved). Real-time
    /// safe; takes effect with a fade.
    pub fn set_listen(&mut self, listen: Listen) {
        if listen == self.listen_want {
            return;
        }
        self.listen_want = listen;
        if listen != self.listen {
            self.listen_mix.set_target(0.0);
        } else if listen.is_active() && self.listen_wait == 0 {
            self.listen_mix.set_target(1.0);
        }
    }

    /// The listening control asked for (what the editor and the bridge show).
    #[must_use]
    pub fn listen_target(&self) -> Listen {
        self.listen_want
    }

    /// Meter readings since the previous call: peaks are maxima over that
    /// time and restart from zero; loudness values are the current ones.
    /// Real-time safe.
    pub fn take_meters(&mut self) -> MeterFrame {
        #[allow(clippy::cast_possible_truncation)]
        let bypass_match_db = self.bypass_match_db() as f32;
        MeterFrame {
            bypass_match_db,
            listen: self.listen_want.encode(),
            monitor: self.monitor.encode(),
            ..self.meters.take()
        }
    }

    /// Start the integrated loudness and the loudness range over (the
    /// user's reset button). Real-time safe.
    pub fn reset_integrated(&mut self) {
        self.meters.loudness.reset();
        self.meters.in_loudness.reset();
    }

    /// Set one parameter (plain value). Out-of-range and non-finite values
    /// are sanitized against the protocol spec. Smoothed. O(1), real-time
    /// safe.
    pub fn set_param(&mut self, id: ParamId, plain: f64) {
        self.current.set(id, plain);
        let v = self.current.get(id);
        let spec = id.spec();
        if let Listen::Solo(m) = self.listen
            && solo::module_id(m) == spec.module
        {
            self.solo.update(m, &self.current);
        }
        if let Some(m) = id.trim_module() {
            self.trims[m as usize].set_target(trim_target(&self.current, m));
            return;
        }
        if let Some(m) = id.in_chain_module() {
            // Removed: processed as bypassed (same fade, same latency),
            // its trim faded out.
            self.trims[m as usize].set_target(trim_target(&self.current, m));
            let c = &self.current;
            match m {
                ChainModule::Eq => self.eq.set_bypass(eq_off(c)),
                ChainModule::DynamicEq => self.dyn_eq.set_bypass(dyn_eq_off(c)),
                ChainModule::Compressor => self.comp.set_params(&CompressorSettings::from_state(c)),
                ChainModule::Multiband => self.mb.set_params(&MultibandSettings::from_state(c)),
                ChainModule::Imager => self.imager.set_params(&ImagerSettings::from_state(c)),
                ChainModule::Exciter => self.exciter.set_params(&ExciterSettings::from_state(c)),
            }
            return;
        }
        if id == ParamId::DITHER {
            self.dither_depth = mastering_protocol::DitherDepth::from_plain(v);
            return;
        }
        match spec.module {
            ModuleId::Global if id == ParamId::GLOBAL_BYPASS => self.wet.set_target(wet_for(v)),
            ModuleId::Global if id == ParamId::GLOBAL_BYPASS_MATCH => self.match_mix.set_target(v),
            ModuleId::Global => {
                // A chain slot.
                self.set_order(chain_order(&self.current));
            }
            ModuleId::Compressor => self
                .comp
                .set_params(&CompressorSettings::from_state(&self.current)),
            ModuleId::Limiter => {
                self.limiter
                    .set_params(&LimiterSettings::from_state(&self.current));
                if id == ParamId::limiter(LimiterField::Bypass) {
                    self.output.set_gain_db(output_gain_db(&self.current));
                }
            }
            ModuleId::Output => self.output.set_gain_db(output_gain_db(&self.current)),
            ModuleId::Eq if spec.host_id == ids::EQ_BYPASS => {
                self.eq.set_bypass(eq_off(&self.current))
            }
            ModuleId::Eq => {
                let band = ((spec.host_id - ids::EQ_BAND_BASE) / ids::EQ_BAND_STRIDE) as usize;
                self.eq
                    .set_band(band, &EqBand::from_state(&self.current, band));
            }
            ModuleId::DynamicEq if id == ParamId::DYN_EQ_BYPASS => {
                self.dyn_eq.set_bypass(dyn_eq_off(&self.current));
            }
            ModuleId::DynamicEq => {
                let band = ((spec.host_id - ids::DYN_EQ_BAND_BASE) / ids::EQ_BAND_STRIDE) as usize;
                self.dyn_eq
                    .set_band(band, &DynEqBand::from_state(&self.current, band));
            }
            ModuleId::Multiband => self
                .mb
                .set_params(&MultibandSettings::from_state(&self.current)),
            ModuleId::Imager => {
                let s = ImagerSettings::from_state(&self.current);
                self.imager.set_params(&s);
                self.meters.set_crossovers(s.crossovers());
            }
            ModuleId::Exciter => self
                .exciter
                .set_params(&ExciterSettings::from_state(&self.current)),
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
            self.eq.snap(&bands, eq_off(c));
            let dyn_bands: [DynEqBand; DYN_EQ_BAND_COUNT] =
                std::array::from_fn(|b| DynEqBand::from_state(c, b));
            self.dyn_eq.snap(&dyn_bands, dyn_eq_off(c));
            self.mb.snap(&MultibandSettings::from_state(c));
            let im = ImagerSettings::from_state(c);
            self.imager.snap(&im);
            self.exciter.snap(&ExciterSettings::from_state(c));
            self.meters.set_crossovers(im.crossovers());
            self.comp.snap(&CompressorSettings::from_state(c));
            self.limiter.snap(&LimiterSettings::from_state(c));
            self.order = chain_order(c);
            self.desired_order = self.order;
            self.order_fade.snap(1.0);
            self.output.snap(output_gain_db(c), false);
            self.wet.snap(wet_for(c.get(ParamId::GLOBAL_BYPASS)));
            self.match_mix.snap(c.get(ParamId::GLOBAL_BYPASS_MATCH));
            for m in ChainModule::ALL {
                self.trims[m as usize].snap(trim_target(c, m));
            }
            self.dither_depth = mastering_protocol::DitherDepth::from_plain(c.get(ParamId::DITHER));
            self.settle_controls();
            if let Listen::Solo(m) = self.listen {
                self.solo.start(m, &self.current);
            }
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

    /// Total latency of the chain: the limiter's lookahead. Constant
    /// whatever the parameters; depends on the sample rate only.
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        self.eq.latency_samples()
            + self.dyn_eq.latency_samples()
            + self.mb.latency_samples()
            + self.imager.latency_samples()
            + self.exciter.latency_samples()
            + self.comp.latency_samples()
            + self.limiter.latency_samples()
            + self.output.latency_samples()
    }

    /// Non-finite input samples replaced by silence since creation.
    #[must_use]
    pub fn non_finite_samples(&self) -> u64 {
        self.non_finite_samples
    }

    /// Process in place. Any length; `left` and `right` must have the same
    /// length (the shorter one bounds the work otherwise). Real-time safe.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.process_with_master(left, right, &mut [], &mut []);
    }

    /// [`process`](Self::process), also copying the master (the chain
    /// output before the level match and the global bypass, what the
    /// meters read) into `master_l` / `master_r` where they are long
    /// enough. Real-time safe.
    pub fn process_with_master(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        master_l: &mut [f32],
        master_r: &mut [f32],
    ) {
        let n = left.len().min(right.len());
        let chunk = self.dry_l.len();
        let mut start = 0;
        while start < n {
            let end = (start + chunk).min(n);
            self.process_chunk(&mut left[start..end], &mut right[start..end]);
            let m = end - start;
            self.meters.output(&self.master_l[..m], &self.master_r[..m]);
            for (out, src) in [
                (&mut *master_l, &self.master_l),
                (&mut *master_r, &self.master_r),
            ] {
                if let Some(dst) = out.get_mut(start..end) {
                    dst.copy_from_slice(&src[..m]);
                }
            }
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
        if self.listen != self.listen_want
            && !self.listen_mix.is_ramping()
            && self.listen_mix.current() == 0.0
        {
            // Faded out: change the tap, let its delays fill, fade in.
            self.listen = self.listen_want;
            self.tap_delay.fill(0.0, 0.0);
            self.lim_in_delay.fill(0.0, 0.0);
            // Modules whose Delta reference has state start it in phase.
            match self.listen {
                Listen::Delta(ListenTap::Module(ChainModule::Imager)) => {
                    self.imager.start_reference();
                }
                Listen::Delta(ListenTap::Module(ChainModule::Exciter)) => {
                    self.exciter.start_reference();
                }
                Listen::Solo(m) => self.solo.start(m, &self.current),
                _ => {}
            }
            self.listen_wait = if self.listen.is_active() {
                self.latency_samples() as usize + 1
            } else {
                0
            };
        }

        // Output gain and global wet at input time, then late like the
        // audio. The gain stage run on ones yields its per-frame factor.
        let (gain, wet) = (&mut self.ctrl_gain[..n], &mut self.ctrl_wet[..n]);
        gain.fill(1.0);
        wet.fill(1.0);
        self.output.process(gain, wet);
        if self.wet.is_ramping() {
            for w in wet.iter_mut() {
                #[allow(clippy::cast_possible_truncation)]
                let v = self.wet.next_value() as f32;
                *w = v;
            }
        } else {
            #[allow(clippy::cast_possible_truncation)]
            wet.fill(self.wet.current() as f32);
        }
        self.ctrl_delay.process(gain, wet);
        self.dry_delay
            .process(&mut self.dry_l[..n], &mut self.dry_r[..n]);

        // The chain always runs, bypassed or not, so its filters and ramps
        // stay in time and un-bypassing never clicks.
        self.run_chain(left, right);
        // The match always measures, so its state never depends on where
        // blocks fall around a toggle of `global.bypass_match`.
        let matching = self.match_mix.is_ramping() || self.match_mix.current() != 0.0;
        let dither_bits = self.dither_depth.bits();
        for i in 0..n {
            let (k, w) = (self.ctrl_gain[i], self.ctrl_wet[i]);
            left[i] *= k;
            right[i] *= k;
            self.master_l[i] = left[i];
            self.master_r[i] = right[i];
            let (dl, dr) = (self.dry_l[i], self.dry_r[i]);
            let g = self.level_match.push((dl, dr), (left[i], right[i]));
            if matching {
                // The chain brought down to the input's loudness, never
                // raised (a quieter chain stays as it is: no clipping).
                let m = self.match_mix.next_value();
                #[allow(clippy::cast_possible_truncation)]
                let g = (1.0 + m * ((1.0 / g).min(1.0) - 1.0)) as f32;
                left[i] *= g;
                right[i] *= g;
            }
            if let Some(bits) = dither_bits
                && w != 0.0
            {
                // Last stage of the master; never while bypassed.
                left[i] = self.dither.quantize_f32(left[i], bits);
                right[i] = self.dither.quantize_f32(right[i], bits);
            }
            if w == 0.0 {
                // Bypassed: the input, delayed like the chain.
                left[i] = dl;
                right[i] = dr;
            } else if w != 1.0 {
                left[i] = dl + w * (left[i] - dl);
                right[i] = dr + w * (right[i] - dr);
            }
        }
        self.listen_stage(left, right);
        self.monitor_stage(left, right);
    }

    /// Very last: the channel matrix of the ear.
    fn monitor_stage(&mut self, left: &mut [f32], right: &mut [f32]) {
        let settled = !self.monitor_mix.is_ramping();
        if settled && !self.monitor.is_active() {
            return;
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let m = if settled {
                self.monitor_to
            } else {
                #[allow(clippy::cast_possible_truncation)]
                let k = self.monitor_mix.next_value() as f32;
                std::array::from_fn(|j| {
                    self.monitor_from[j] + k * (self.monitor_to[j] - self.monitor_from[j])
                })
            };
            let (x, y) = (*l, *r);
            *l = m[0] * x + m[1] * y;
            *r = m[2] * x + m[3] * y;
        }
    }

    /// Last stage: the listening signal instead of (or faded with) the output.
    fn listen_stage(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.listen.is_active() {
            return;
        }
        for i in 0..left.len() {
            if self.listen_wait > 0 {
                self.listen_wait -= 1;
                if self.listen_wait == 0 && self.listen == self.listen_want {
                    self.listen_mix.set_target(1.0);
                }
            }
            #[allow(clippy::cast_possible_truncation)]
            let m = self.listen_mix.next_value() as f32;
            if m == 1.0 {
                // Settled: the listening signal exactly.
                left[i] = self.tap_l[i];
                right[i] = self.tap_r[i];
            } else {
                left[i] += m * (self.tap_l[i] - left[i]);
                right[i] += m * (self.tap_r[i] - right[i]);
            }
        }
    }

    /// Current level match gain in dB: what `global.bypass_match` puts
    /// on the chain output to bring it to the input's loudness (0 or
    /// below; 0 when off).
    #[must_use]
    pub fn bypass_match_db(&self) -> f64 {
        if self.match_mix.target() == 0.0 {
            0.0
        } else {
            (-self.level_match.gain_db()).min(0.0)
        }
    }

    /// Fill the control delay with the current (settled) output gain and
    /// global wet: a reset or a snapped state acts at once.
    fn settle_controls(&mut self) {
        let (mut k, mut one) = ([1.0f32], [1.0f32]);
        self.output.process(&mut k, &mut one);
        #[allow(clippy::cast_possible_truncation)]
        let w = self.wet.current() as f32;
        self.ctrl_delay.fill(k[0], w);
    }

    /// Ask for an order of the section. A change fades it out, swaps
    /// it at silence and fades it back in; asking for the running order
    /// during the fade out cancels the swap.
    fn set_order(&mut self, order: Order) {
        self.desired_order = order;
        let target = if order == self.order { 1.0 } else { 0.0 };
        self.order_fade.set_target(target);
    }

    fn run_chain(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        let mut pos = 0;
        while pos < n {
            if self.order_fade.target() == 0.0 && !self.order_fade.is_ramping() {
                // Bottom of the fade: swap, then fade back in.
                self.order = self.desired_order;
                self.order_fade.set_target(1.0);
            }
            // Cut the block where the fade reaches silence, so the swap
            // happens at the same sample whatever the block size.
            let end = if self.order_fade.target() == 0.0 {
                (pos + self.order_fade.remaining()).min(n)
            } else {
                n
            };
            self.run_section(&mut left[pos..end], &mut right[pos..end], pos);
            pos = end;
        }
        match self.listen {
            Listen::Delta(ListenTap::Module(_)) | Listen::Solo(_) | Listen::Sidechain => {
                self.tap_delay
                    .process(&mut self.tap_l[..n], &mut self.tap_r[..n]);
            }
            Listen::Delta(ListenTap::Limiter) => {
                self.tap_l[..n].copy_from_slice(left);
                self.tap_r[..n].copy_from_slice(right);
                self.lim_in_delay
                    .process(&mut self.tap_l[..n], &mut self.tap_r[..n]);
                // What the limiting removes, not the drive's level change.
                #[allow(clippy::cast_possible_truncation)]
                let g = self.limiter.static_gain() as f32;
                scale(&mut self.tap_l[..n], &mut self.tap_r[..n], g);
            }
            Listen::Off => {}
        }
        self.limiter.process(left, right);
        if self.listen == Listen::Delta(ListenTap::Limiter) {
            subtract(&mut self.tap_l[..n], &mut self.tap_r[..n], left, right);
        }
        self.meters.limiter_gr_db = self
            .meters
            .limiter_gr_db
            .max(self.limiter.gain_reduction_db());
    }

    /// `at`: where `left` starts in the chunk (for the tap buffers).
    fn run_section(&mut self, left: &mut [f32], right: &mut [f32], at: usize) {
        let (tapped, solo) = match self.listen {
            Listen::Delta(ListenTap::Module(m)) => (Some(m), None),
            Listen::Solo(m) => (None, Some(m)),
            _ => (None, None),
        };
        let span = at..at + left.len();
        if let Some(m) = solo {
            // The plugin's input through this module alone.
            self.tap_l[span.clone()].copy_from_slice(left);
            self.tap_r[span.clone()].copy_from_slice(right);
            self.solo.process(
                m,
                &mut self.tap_l[span.clone()],
                &mut self.tap_r[span.clone()],
            );
        }
        for m in self.order {
            if tapped == Some(m) {
                self.tap_l[span.clone()].copy_from_slice(left);
                self.tap_r[span.clone()].copy_from_slice(right);
            }
            match m {
                ChainModule::Eq => self.eq.process(left, right),
                ChainModule::DynamicEq => self.dyn_eq.process(left, right),
                ChainModule::Compressor if self.listen == Listen::Sidechain => {
                    self.comp.process_with_sidechain(
                        left,
                        right,
                        &mut self.tap_l[span.clone()],
                        &mut self.tap_r[span.clone()],
                    );
                }
                ChainModule::Compressor => self.comp.process(left, right),
                // In Delta, these modules give their own reference: their
                // neutral output, with the same phase (crossovers,
                // resampling) and static gains.
                ChainModule::Multiband if tapped == Some(m) => {
                    self.mb.process_with_reference(
                        left,
                        right,
                        &mut self.tap_l[span.clone()],
                        &mut self.tap_r[span.clone()],
                    );
                }
                ChainModule::Imager if tapped == Some(m) => {
                    self.imager.process_with_reference(
                        left,
                        right,
                        &mut self.tap_l[span.clone()],
                        &mut self.tap_r[span.clone()],
                    );
                }
                ChainModule::Exciter if tapped == Some(m) => {
                    self.exciter.process_with_reference(
                        left,
                        right,
                        &mut self.tap_l[span.clone()],
                        &mut self.tap_r[span.clone()],
                    );
                }
                ChainModule::Multiband => self.mb.process(left, right),
                ChainModule::Imager => self.imager.process(left, right),
                ChainModule::Exciter => self.exciter.process(left, right),
            }
            // The module's trim, on its output and on its listening signal
            // (Delta reference, solo) with the same gains, so a trim alone
            // leaves the Delta silent.
            let t = &mut self.trims[m as usize];
            if t.is_ramping() || t.current() != 1.0 {
                let with_tap = tapped == Some(m) || solo == Some(m);
                for i in 0..left.len() {
                    #[allow(clippy::cast_possible_truncation)]
                    let g = t.next_value() as f32;
                    left[i] *= g;
                    right[i] *= g;
                    if with_tap {
                        self.tap_l[at + i] *= g;
                        self.tap_r[at + i] *= g;
                    }
                }
            }
            if tapped == Some(m) {
                if m == ChainModule::Compressor {
                    // What the compression removes, makeup compensated.
                    #[allow(clippy::cast_possible_truncation)]
                    let g = self.comp.static_gain() as f32;
                    scale(
                        &mut self.tap_l[span.clone()],
                        &mut self.tap_r[span.clone()],
                        g,
                    );
                }
                subtract(
                    &mut self.tap_l[span.clone()],
                    &mut self.tap_r[span.clone()],
                    left,
                    right,
                );
            }
        }
        self.meters.comp_gr_db = self.meters.comp_gr_db.max(self.comp.gain_reduction_db());
        for (m, g) in self.meters.dyn_eq_db.iter_mut().zip(self.dyn_eq.gain_db()) {
            *m = m.max(g.abs());
        }
        for (m, g) in self
            .meters
            .mb_gr_db
            .iter_mut()
            .zip(self.mb.gain_reduction_db())
        {
            *m = m.max(g);
        }
        if !self.order_fade.is_ramping() && self.order_fade.current() == 1.0 {
            return; // No change running: section output untouched.
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            #[allow(clippy::cast_possible_truncation)]
            let f = self.order_fade.next_value() as f32;
            *l *= f;
            *r *= f;
        }
    }
}

/// EQ off: bypassed or removed from the chain.
fn eq_off(c: &EngineState) -> bool {
    c.get(ParamId::EQ_BYPASS) >= 0.5 || !c.in_chain(ChainModule::Eq)
}

/// Dynamic EQ off: bypassed or removed from the chain.
fn dyn_eq_off(c: &EngineState) -> bool {
    c.get(ParamId::DYN_EQ_BYPASS) >= 0.5 || !c.in_chain(ChainModule::DynamicEq)
}

/// Trim gain of module `m`: unity while it is out of the chain.
fn trim_target(c: &EngineState, m: ChainModule) -> f64 {
    if c.in_chain(m) {
        trim_gain(c.get(ParamId::trim(m)))
    } else {
        1.0
    }
}

/// Linear gain of a trim in dB (sanitized by the spec already).
fn trim_gain(db: f64) -> f64 {
    mastering_dsp::db_to_gain(db)
}

fn scale(l: &mut [f32], r: &mut [f32], g: f32) {
    if g != 1.0 {
        for x in l.iter_mut().chain(r.iter_mut()) {
            *x *= g;
        }
    }
}

/// `a -= b`, both channels.
fn subtract(al: &mut [f32], ar: &mut [f32], bl: &[f32], br: &[f32]) {
    for (a, b) in al.iter_mut().zip(bl) {
        *a -= b;
    }
    for (a, b) in ar.iter_mut().zip(br) {
        *a -= b;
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
