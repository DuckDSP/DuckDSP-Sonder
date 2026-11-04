//! Multiband compressor (ADR 0006 §3.2, É4).
//!
//! Three Linkwitz-Riley 24 dB/oct crossovers split the input into four
//! bands that sum to an all-pass ([`BandSplitter4`]). Each band runs
//! through its own [`Compressor`], the phase 2 module with its gain
//! computer and envelope, set to full stereo link, 6 dB soft knee, no
//! sidechain filter, no parallel mix. In 3-band mode the top compressor
//! takes bands 3 and 4 together and the fourth one is idle.
//!
//! With every band compressor neutral, the output is the all-pass of the
//! splitter: flat in magnitude, not bit-identical to the input. Bypassed
//! and settled, nothing runs and the input passes untouched, bit for bit.
//!
//! Changes: crossovers are smoothed in the log domain (coefficients
//! recomputed on every sample of a ramp only); band bypass, detection
//! and solo crossfade; a change of band count bypasses the band
//! compressors (their own 10 ms fade), switches at silence of the
//! compression (the bands still sum to the same all-pass), and fades
//! them back in. Latency is zero.

use crate::det::Det;
use mastering_protocol::{
    CompField, CompressorSettings, MB_BANDS, MB_CROSSOVERS, MbBandCount, MbField,
    MultibandSettings, ParamId,
};

use crate::StereoProcessor;
use crate::compressor::Compressor;
use crate::crossover::BandSplitter4;
use crate::smoother::LinearSmoother;

/// Fixed soft knee of the band compressors, dB.
pub const MB_KNEE_DB: f64 = 6.0;

/// State values below this are set to zero.
const FLUSH: f64 = 1e-30;

fn band_settings(s: &MultibandSettings, band: usize, bypass: bool) -> CompressorSettings {
    let b = &s.bands[band];
    CompressorSettings {
        bypass: bypass || b.bypass,
        threshold_db: b.threshold_db,
        ratio: b.ratio,
        attack_ms: b.attack_ms,
        release_ms: b.release_ms,
        knee_db: MB_KNEE_DB,
        makeup_db: b.makeup_db,
        detection: s.detection,
        stereo_link: 1.0,
        sc_hpf_on: false,
        sc_hpf_hz: 100.0,
        mix: 1.0,
        adaptive_release: false,
        auto_gain: false,
    }
}

/// The multiband module.
#[derive(Debug, Clone)]
pub struct MultibandDynamics {
    sample_rate: f64,
    settings: MultibandSettings,
    splitter: BandSplitter4,
    log_xover: [LinearSmoother; MB_CROSSOVERS],
    comps: [Compressor; MB_BANDS],
    /// Band count the compressors are set for now.
    count: MbBandCount,
    /// Samples left until the band compressors are silent during a
    /// change of band count (0 = no change running).
    switching: usize,
    /// Per-band output gain: 1, or 0 for a band not soloed while another
    /// one is.
    solo: [LinearSmoother; MB_BANDS],
    /// 1 = processed, 0 = bypassed.
    wet: LinearSmoother,
    asleep: bool,
    /// Band signals of the current chunk, sized in `prepare`.
    band_l: [Vec<f32>; MB_BANDS],
    band_r: [Vec<f32>; MB_BANDS],
    /// Delta reference: the bands before compression, at the static gain
    /// of their compressor (sized in `prepare`, used only by
    /// [`MultibandDynamics::process_with_reference`]).
    ref_l: [Vec<f32>; MB_BANDS],
    ref_r: [Vec<f32>; MB_BANDS],
}

impl Default for MultibandDynamics {
    fn default() -> Self {
        Self::new()
    }
}

impl MultibandDynamics {
    /// At protocol defaults (bypassed), prepared for 48 kHz.
    #[must_use]
    pub fn new() -> Self {
        let s = MultibandSettings::from_state(&mastering_protocol::EngineState::default());
        let x = s.crossovers();
        let mut m = Self {
            sample_rate: 48_000.0,
            settings: s,
            splitter: BandSplitter4::default(),
            log_xover: x.map(|f| LinearSmoother::new(f.dln())),
            comps: std::array::from_fn(|_| Compressor::new()),
            count: s.band_count,
            switching: 0,
            solo: std::array::from_fn(|_| LinearSmoother::new(1.0)),
            wet: LinearSmoother::new(if s.bypass { 0.0 } else { 1.0 }),
            asleep: s.bypass,
            band_l: Default::default(),
            band_r: Default::default(),
            ref_l: Default::default(),
            ref_r: Default::default(),
        };
        m.prepare(48_000.0, 1024);
        m.snap(&s);
        m
    }

    /// New settings. Smoothed. Real-time safe.
    pub fn set_params(&mut self, s: &MultibandSettings) {
        self.settings = *s;
        for (x, f) in self.log_xover.iter_mut().zip(s.crossovers()) {
            x.set_target(f.dln());
        }
        self.wet.set_target(if s.bypass { 0.0 } else { 1.0 });
        self.set_solo_targets();
        if s.band_count != self.count && self.switching == 0 {
            if self.asleep {
                // Nothing runs: switch at once.
                self.count = s.band_count;
            } else {
                self.start_switch();
            }
        }
        if self.switching == 0 {
            self.push_band_settings(false);
        }
    }

    /// Jump to `s` without ramps (state recall).
    pub fn snap(&mut self, s: &MultibandSettings) {
        self.settings = *s;
        for (x, f) in self.log_xover.iter_mut().zip(s.crossovers()) {
            x.snap(f.dln());
        }
        self.update_crossovers();
        self.wet.snap(if s.bypass { 0.0 } else { 1.0 });
        self.count = s.band_count;
        self.switching = 0;
        let bands = self.count.bands();
        for (b, c) in self.comps.iter_mut().enumerate() {
            c.snap(&band_settings(s, b, b >= bands));
        }
        self.set_solo_targets();
        for g in &mut self.solo {
            let t = g.target();
            g.snap(t);
        }
        self.splitter.reset();
        self.asleep = self.is_settled_bypass();
    }

    /// Gain reduction of each band during the last `process` call,
    /// positive dB (0 for the idle fourth band in 3-band mode).
    #[must_use]
    pub fn gain_reduction_db(&self) -> [f32; MB_BANDS] {
        std::array::from_fn(|b| self.comps[b].gain_reduction_db())
    }

    /// Band count the module runs with now.
    #[must_use]
    pub fn band_count(&self) -> MbBandCount {
        self.count
    }

    /// Whether band `b` has no compressor of its own in the current mode.
    fn idle_band(&self, b: usize) -> bool {
        b >= self.count.bands()
    }

    fn push_band_settings(&mut self, all_bypassed: bool) {
        let s = self.settings;
        for b in 0..MB_BANDS {
            let off = all_bypassed || self.idle_band(b);
            self.comps[b].set_params(&band_settings(&s, b, off));
        }
    }

    fn set_solo_targets(&mut self) {
        let any = self.settings.bands.iter().any(|b| b.solo);
        for (g, b) in self.solo.iter_mut().zip(&self.settings.bands) {
            g.set_target(if !any || b.solo { 1.0 } else { 0.0 });
        }
    }

    fn start_switch(&mut self) {
        self.push_band_settings(true);
        // The compressors' bypass fade, to the sample.
        let ms = ParamId::comp(CompField::Bypass).spec().smoothing_ms;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (self.sample_rate * ms / 1000.0).round() as usize;
        self.switching = n.max(1);
    }

    fn finish_switch(&mut self) {
        self.count = self.settings.band_count;
        for c in &mut self.comps {
            c.reset();
        }
        self.push_band_settings(false);
        if self.settings.band_count != self.count {
            self.start_switch();
        }
    }

    fn update_crossovers(&mut self) {
        let f = [0, 1, 2].map(|i| self.log_xover[i].current().dexp());
        self.splitter.set_freqs(self.sample_rate, f);
    }

    fn is_settled_bypass(&self) -> bool {
        self.wet.current() == 0.0 && !self.wet.is_ramping()
    }

    fn fall_asleep(&mut self) {
        for x in &mut self.log_xover {
            let t = x.target();
            x.snap(t);
        }
        self.update_crossovers();
        self.splitter.reset();
        if self.switching > 0 {
            self.switching = 0;
            self.count = self.settings.band_count;
        }
        for (b, c) in self.comps.iter_mut().enumerate() {
            c.snap(&band_settings(&self.settings, b, b >= self.count.bands()));
            c.reset();
        }
        for g in &mut self.solo {
            let t = g.target();
            g.snap(t);
        }
        self.asleep = true;
    }

    /// Like [`StereoProcessor::process`], and writes into `ref_l`/`ref_r`
    /// the neutral counterpart of the output for the Delta (ADR 0008):
    /// the same split and sum (the same all-pass), solo and bypass, each
    /// band at the static gain of its compressor (makeup) but without its
    /// compression. With every band neutral, output and reference are
    /// equal. The output is bit-identical to `process`. Real-time safe.
    pub fn process_with_reference(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        ref_l: &mut [f32],
        ref_r: &mut [f32],
    ) {
        debug_assert_eq!(left.len(), ref_l.len());
        debug_assert_eq!(right.len(), ref_r.len());
        self.process_inner(left, right, Some((ref_l, ref_r)));
    }

    fn process_inner(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        mut reference: Option<(&mut [f32], &mut [f32])>,
    ) {
        debug_assert_eq!(left.len(), right.len());
        if let Some((rl, rr)) = reference.as_mut() {
            rl.copy_from_slice(left);
            rr.copy_from_slice(right);
        }
        if self.is_settled_bypass() {
            if !self.asleep {
                self.fall_asleep();
            }
            return; // Bypassed: input untouched, bit for bit.
        }
        self.asleep = false;
        let chunk = self.band_l[0].len();
        let mut pos = 0;
        while pos < left.len() {
            let mut end = (pos + chunk).min(left.len());
            if self.switching > 0 {
                end = end.min(pos + self.switching);
            }
            if self.wet.target() == 0.0 && self.wet.is_ramping() {
                // Stop where the bypass fade ends, so falling asleep
                // happens at the same sample whatever the block size.
                end = end.min(pos + self.wet.remaining());
            }
            let r = reference
                .as_mut()
                .map(|(rl, rr)| (&mut rl[pos..end], &mut rr[pos..end]));
            self.run(&mut left[pos..end], &mut right[pos..end], r);
            if self.switching > 0 {
                self.switching -= end - pos;
                if self.switching == 0 {
                    self.finish_switch();
                }
            }
            pos = end;
            if self.is_settled_bypass() {
                self.fall_asleep();
                return;
            }
        }
    }

    /// One chunk no longer than the band buffers, with no band count
    /// switch inside it. `reference`: see `process_with_reference`.
    fn run(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        mut reference: Option<(&mut [f32], &mut [f32])>,
    ) {
        let n = left.len();
        let xr = self.log_xover.iter().any(LinearSmoother::is_ramping);
        for i in 0..n {
            if xr {
                for x in &mut self.log_xover {
                    x.next_value();
                }
                self.update_crossovers();
            }
            let bands = self.splitter.split(f64::from(left[i]), f64::from(right[i]));
            #[allow(clippy::cast_possible_truncation)]
            for (b, (l, r)) in bands.into_iter().enumerate() {
                self.band_l[b][i] = l as f32;
                self.band_r[b][i] = r as f32;
            }
        }
        self.splitter.flush_denormals(FLUSH);
        if self.count == MbBandCount::Three {
            // The top compressor takes bands 3 and 4 together.
            let (lo, hi) = self.band_l.split_at_mut(3);
            for (a, b) in lo[2][..n].iter_mut().zip(&mut hi[0][..n]) {
                *a += *b;
                *b = 0.0;
            }
            let (lo, hi) = self.band_r.split_at_mut(3);
            for (a, b) in lo[2][..n].iter_mut().zip(&mut hi[0][..n]) {
                *a += *b;
                *b = 0.0;
            }
        }
        if reference.is_some() {
            for b in 0..MB_BANDS {
                #[allow(clippy::cast_possible_truncation)]
                let g = self.comps[b].static_gain() as f32;
                for (d, s) in self.ref_l[b][..n].iter_mut().zip(&self.band_l[b][..n]) {
                    *d = g * *s;
                }
                for (d, s) in self.ref_r[b][..n].iter_mut().zip(&self.band_r[b][..n]) {
                    *d = g * *s;
                }
            }
        }
        for b in 0..MB_BANDS {
            self.comps[b].process(&mut self.band_l[b][..n], &mut self.band_r[b][..n]);
        }
        let solo_moving = self.solo.iter().any(LinearSmoother::is_ramping);
        let solo_on = self.solo.iter().any(|g| g.current() != 1.0);
        for i in 0..n {
            let wet = self.wet.next_value();
            let (mut yl, mut yr) = (0.0f64, 0.0f64);
            let (mut zl, mut zr) = (0.0f64, 0.0f64);
            for b in 0..MB_BANDS {
                let g = if solo_moving || solo_on {
                    self.solo[b].next_value()
                } else {
                    1.0
                };
                yl += g * f64::from(self.band_l[b][i]);
                yr += g * f64::from(self.band_r[b][i]);
                if reference.is_some() {
                    zl += g * f64::from(self.ref_l[b][i]);
                    zr += g * f64::from(self.ref_r[b][i]);
                }
            }
            let (xl, xr) = (f64::from(left[i]), f64::from(right[i]));
            if let Some((rl, rr)) = reference.as_mut() {
                #[allow(clippy::cast_possible_truncation)]
                {
                    rl[i] = (xl + wet * (zl - xl)) as f32;
                    rr[i] = (xr + wet * (zr - xr)) as f32;
                }
            }
            #[allow(clippy::cast_possible_truncation)]
            {
                left[i] = (xl + wet * (yl - xl)) as f32;
                right[i] = (xr + wet * (yr - xr)) as f32;
            }
        }
    }
}

impl StereoProcessor for MultibandDynamics {
    /// Allocates the band buffers and the compressors' RMS windows.
    fn prepare(&mut self, sample_rate: f64, max_block_size: usize) {
        self.sample_rate = sample_rate;
        let n = max_block_size.max(1);
        for v in self
            .band_l
            .iter_mut()
            .chain(self.band_r.iter_mut())
            .chain(self.ref_l.iter_mut())
            .chain(self.ref_r.iter_mut())
        {
            *v = vec![0.0; n];
        }
        for x in &mut self.log_xover {
            x.set_ramp(
                sample_rate,
                ParamId::mb(MbField::Xover1).spec().smoothing_ms,
            );
        }
        for g in &mut self.solo {
            g.set_ramp(sample_rate, 10.0);
        }
        self.wet.set_ramp(
            sample_rate,
            ParamId::mb(MbField::Bypass).spec().smoothing_ms,
        );
        for c in &mut self.comps {
            c.prepare(sample_rate, n);
        }
        self.update_crossovers();
        self.reset();
    }

    fn reset(&mut self) {
        let w = self.wet.target();
        self.wet.snap(w);
        self.fall_asleep();
        self.asleep = self.is_settled_bypass();
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.process_inner(left, right, None);
    }
}
