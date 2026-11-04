//! Stereo imager (ADR 0006 §3.2, É5).
//!
//! The input is split into four bands by the multiband's crossovers
//! ([`BandSplitter4`], an all-pass once summed). The side `(l − r)/2` of
//! each band is scaled by its width (0 to 2), the mid `(l + r)/2` is left
//! alone, so mono content never changes. Mono bass then removes the side
//! below a frequency with two cascaded Linkwitz-Riley high-passes
//! (48 dB/oct); the mid goes through the matching all-passes, and so does
//! the side when mono bass is off, so mid and side keep the same phase
//! whatever the setting and switching it is a plain crossfade.
//!
//! At 100 % width and mono bass off, the output is the input through
//! all-passes: flat in magnitude, not bit-identical. Bypassed and
//! settled, nothing runs and the input passes untouched, bit for bit.
//! Crossovers and the mono frequency are smoothed in the log domain,
//! widths and mono bass linearly. Latency is zero.

use crate::det::Det;
use mastering_protocol::{
    IMAGER_BANDS, IMAGER_MONO_MAX_HZ, IMAGER_MONO_MIN_HZ, ImagerField, ImagerSettings,
    MB_CROSSOVERS, ParamId,
};

use crate::StereoProcessor;
use crate::biquad::Biquad;
use crate::crossover::{BandSplitter4, LinkwitzRiley4, all_pass};
use crate::smoother::LinearSmoother;

/// State values below this are set to zero.
const FLUSH: f64 = 1e-30;

fn mono_freq(s: &ImagerSettings) -> f64 {
    if s.mono_freq_hz.is_finite() {
        s.mono_freq_hz.clamp(IMAGER_MONO_MIN_HZ, IMAGER_MONO_MAX_HZ)
    } else {
        IMAGER_MONO_MIN_HZ
    }
}

fn width(w: f64) -> f64 {
    if w.is_finite() {
        w.clamp(0.0, 2.0)
    } else {
        1.0
    }
}

/// The imager module.
#[derive(Debug, Clone)]
pub struct StereoImager {
    sample_rate: f64,
    splitter: BandSplitter4,
    log_xover: [LinearSmoother; MB_CROSSOVERS],
    width: [LinearSmoother; IMAGER_BANDS],
    /// Mono bass: the all-passes of the mid (and of the side while mono
    /// bass is off), and the side high-passes.
    ap_mid: [Biquad; 2],
    ap_side: [Biquad; 2],
    hp_side: [LinkwitzRiley4; 2],
    /// Delta reference: the side at 100 % width through the all-passes,
    /// run only by [`StereoImager::process_with_reference`].
    ap_ref: [Biquad; 2],
    log_mono_freq: LinearSmoother,
    /// 1 = mono bass on.
    mono: LinearSmoother,
    /// 1 = processed, 0 = bypassed.
    wet: LinearSmoother,
    asleep: bool,
}

impl Default for StereoImager {
    fn default() -> Self {
        Self::new()
    }
}

impl StereoImager {
    /// At protocol defaults (bypassed), prepared for 48 kHz.
    #[must_use]
    pub fn new() -> Self {
        let s = ImagerSettings::from_state(&mastering_protocol::EngineState::default());
        let mut m = Self {
            sample_rate: 48_000.0,
            splitter: BandSplitter4::default(),
            log_xover: s.crossovers().map(|f| LinearSmoother::new(f.dln())),
            width: s.width.map(|w| LinearSmoother::new(width(w))),
            ap_mid: [Biquad::default(); 2],
            ap_side: [Biquad::default(); 2],
            hp_side: [LinkwitzRiley4::default(); 2],
            ap_ref: [Biquad::default(); 2],
            log_mono_freq: LinearSmoother::new(mono_freq(&s).dln()),
            mono: LinearSmoother::new(0.0),
            wet: LinearSmoother::new(0.0),
            asleep: true,
        };
        m.prepare(48_000.0, 1024);
        m.snap(&s);
        m
    }

    /// New settings. Smoothed. Real-time safe.
    pub fn set_params(&mut self, s: &ImagerSettings) {
        for (x, f) in self.log_xover.iter_mut().zip(s.crossovers()) {
            x.set_target(f.dln());
        }
        for (g, w) in self.width.iter_mut().zip(s.width) {
            g.set_target(width(w));
        }
        self.log_mono_freq.set_target(mono_freq(s).dln());
        self.mono.set_target(if s.mono_bass { 1.0 } else { 0.0 });
        self.wet.set_target(if s.bypass { 0.0 } else { 1.0 });
    }

    /// Jump to `s` without ramps (state recall).
    pub fn snap(&mut self, s: &ImagerSettings) {
        self.set_params(s);
        self.settle();
        let w = self.wet.target();
        self.wet.snap(w);
        self.clear_filters();
        self.asleep = self.is_settled_bypass();
    }

    fn settle(&mut self) {
        for g in self
            .log_xover
            .iter_mut()
            .chain(self.width.iter_mut())
            .chain([&mut self.log_mono_freq, &mut self.mono])
        {
            let t = g.target();
            g.snap(t);
        }
        self.update_filters();
    }

    fn clear_filters(&mut self) {
        self.splitter.reset();
        for b in self
            .ap_mid
            .iter_mut()
            .chain(self.ap_side.iter_mut())
            .chain(self.ap_ref.iter_mut())
        {
            b.reset();
        }
        for x in &mut self.hp_side {
            x.reset();
        }
    }

    fn update_crossovers(&mut self) {
        let f = [0, 1, 2].map(|i| self.log_xover[i].current().dexp());
        self.splitter.set_freqs(self.sample_rate, f);
    }

    fn update_mono_filters(&mut self) {
        let f = self.log_mono_freq.current().dexp();
        let ap = all_pass(self.sample_rate, f);
        for b in self
            .ap_mid
            .iter_mut()
            .chain(self.ap_side.iter_mut())
            .chain(self.ap_ref.iter_mut())
        {
            b.set_coefs(ap);
        }
        for x in &mut self.hp_side {
            x.set_freq(self.sample_rate, f);
        }
    }

    fn update_filters(&mut self) {
        self.update_crossovers();
        self.update_mono_filters();
    }

    fn is_settled_bypass(&self) -> bool {
        self.wet.current() == 0.0 && !self.wet.is_ramping()
    }

    fn fall_asleep(&mut self) {
        self.settle();
        self.clear_filters();
        self.asleep = true;
    }

    /// Start of a Delta on this module: the reference all-passes take the
    /// state of the side ones, so the reference starts in phase.
    pub fn start_reference(&mut self) {
        self.ap_ref = self.ap_side;
    }

    /// Like [`StereoProcessor::process`], and writes into `ref_l`/`ref_r`
    /// the neutral counterpart of the output for the Delta (ADR 0008):
    /// the same split, mid and all-passes, the side at 100 % width and
    /// without mono bass. At 100 % width and mono bass off, output and
    /// reference are equal. The output is bit-identical to `process`.
    /// Real-time safe.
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
        let mut pos = 0;
        while pos < left.len() {
            let mut end = left.len();
            if self.wet.target() == 0.0 && self.wet.is_ramping() {
                // Stop where the bypass fade ends, so falling asleep
                // happens at the same sample whatever the block size.
                end = end.min(pos + self.wet.remaining());
            }
            let r = reference
                .as_mut()
                .map(|(rl, rr)| (&mut rl[pos..end], &mut rr[pos..end]));
            self.run(&mut left[pos..end], &mut right[pos..end], r);
            pos = end;
            if self.is_settled_bypass() {
                self.fall_asleep();
                return;
            }
        }
    }

    fn run(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        mut reference: Option<(&mut [f32], &mut [f32])>,
    ) {
        let xr = self.log_xover.iter().any(LinearSmoother::is_ramping);
        let fr = self.log_mono_freq.is_ramping();
        let with_ref = reference.is_some();
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            if xr {
                for x in &mut self.log_xover {
                    x.next_value();
                }
                self.update_crossovers();
            }
            if fr {
                self.log_mono_freq.next_value();
                self.update_mono_filters();
            }
            let (xl, xr_) = (f64::from(*l), f64::from(*r));
            let bands = self.splitter.split(xl, xr_);
            let (mut m, mut s, mut s0) = (0.0, 0.0, 0.0);
            for (b, (bl, br)) in bands.into_iter().enumerate() {
                m += 0.5 * (bl + br);
                s += 0.5 * (bl - br) * self.width[b].next_value();
                if with_ref {
                    s0 += 0.5 * (bl - br);
                }
            }
            // Mono bass. The biquads are stereo: mid and side both pass
            // through the left lane, the right lane stays at zero.
            let (m1, _) = self.ap_mid[0].process_sample(m, 0.0);
            let (m2, _) = self.ap_mid[1].process_sample(m1, 0.0);
            let (a1, _) = self.ap_side[0].process_sample(s, 0.0);
            let (a2, _) = self.ap_side[1].process_sample(a1, 0.0);
            let (h1, _) = self.hp_side[0].high(s, 0.0);
            let (h2, _) = self.hp_side[1].high(h1, 0.0);
            let k = self.mono.next_value();
            let s2 = a2 + k * (h2 - a2);
            let wet = self.wet.next_value();
            if let Some((rl, rr)) = reference.as_mut() {
                let (z1, _) = self.ap_ref[0].process_sample(s0, 0.0);
                let (z2, _) = self.ap_ref[1].process_sample(z1, 0.0);
                #[allow(clippy::cast_possible_truncation)]
                {
                    rl[i] = (xl + wet * (m2 + z2 - xl)) as f32;
                    rr[i] = (xr_ + wet * (m2 - z2 - xr_)) as f32;
                }
            }
            #[allow(clippy::cast_possible_truncation)]
            {
                *l = (xl + wet * (m2 + s2 - xl)) as f32;
                *r = (xr_ + wet * (m2 - s2 - xr_)) as f32;
            }
        }
        self.splitter.flush_denormals(FLUSH);
        for b in self
            .ap_mid
            .iter_mut()
            .chain(self.ap_side.iter_mut())
            .chain(self.ap_ref.iter_mut())
        {
            b.flush_denormals(FLUSH);
        }
        for x in &mut self.hp_side {
            x.flush_denormals(FLUSH);
        }
    }
}

impl StereoProcessor for StereoImager {
    fn prepare(&mut self, sample_rate: f64, _max_block_size: usize) {
        self.sample_rate = sample_rate;
        let ms = |f| ParamId::imager(f).spec().smoothing_ms;
        for x in &mut self.log_xover {
            x.set_ramp(sample_rate, ms(ImagerField::Xover1));
        }
        for g in &mut self.width {
            g.set_ramp(sample_rate, ms(ImagerField::Width1));
        }
        self.log_mono_freq
            .set_ramp(sample_rate, ms(ImagerField::MonoFreq));
        self.mono.set_ramp(sample_rate, ms(ImagerField::MonoBass));
        self.wet.set_ramp(sample_rate, ms(ImagerField::Bypass));
        self.update_filters();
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
