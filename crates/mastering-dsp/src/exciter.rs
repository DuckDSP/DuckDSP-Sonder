//! Harmonic exciter (ADR 0006 §3.3, É6).
//!
//! At the oversampled rate, the signal `v` goes through a saturation
//! curve (drive, then level compensation) and the difference `sat − v`
//! through a 12 dB/oct high-pass at the tone frequency; the output is
//! `v + mix·HP(sat − v)`: the clean signal below the tone frequency is
//! always there, the saturated one replaces it above in proportion to
//! the mix. With the mix at 0 the output is the input through the same
//! resampling round trip, so dry and saturated paths keep the same phase
//! at any mix.
//!
//! Oversampling (1×, 2×, 4×) uses minimum-phase polyphase IIR
//! half-bands ([`crate::halfband`]): no latency, a small phase shift in
//! the highs, measured in the tests. Changes of character or of
//! oversampling crossfade (both sides run during the fade); drive, mix,
//! tone and output gain are smoothed. Bypassed and settled, nothing runs
//! and the input passes untouched, bit for bit.

use crate::det::Det;
use mastering_protocol::{
    EXCITER_TONE_MAX_HZ, EXCITER_TONE_MIN_HZ, ExciterCharacter, ExciterField, ExciterOversampling,
    ExciterSettings, FilterType, ParamId, Slope,
};

use crate::biquad::{Biquad, BiquadCoefs, design};
use crate::halfband::{
    HalfBand, STAGE1_COEFS, STAGE2_COEFS, design as hb_design, stage1_transition, stage2_transition,
};
use crate::smoother::LinearSmoother;
use crate::{StereoProcessor, db_to_gain};

/// State values below this are set to zero.
const FLUSH: f64 = 1e-30;

/// Peak level whose sine keeps its level through the saturation (−12
/// dBFS); the compensation is computed for it.
pub const EXCITER_REF_PEAK: f64 = 0.251_188_643_150_958; // 10^(−12/20)

/// Crossfade of a change of character or of oversampling, ms.
const SWITCH_MS: f64 = 10.0;

/// The saturation curve of `c`, before compensation.
#[must_use]
#[inline]
pub fn curve(c: ExciterCharacter, u: f64) -> f64 {
    match c {
        ExciterCharacter::Tape => u.dtanh(),
        ExciterCharacter::Tube => {
            let t = u.dtanh();
            t + 0.3 * t * t
        }
        ExciterCharacter::WarmClip => {
            // Cubic, slope 1 at 0, flat at ±1 from |u| = 1.5.
            let v = u.clamp(-1.5, 1.5);
            v - (4.0 / 27.0) * v * v * v
        }
        ExciterCharacter::HardClip => u.clamp(-1.0, 1.0),
    }
}

/// Gain after the curve of `c` for drive gain `g`: a sine of peak
/// [`EXCITER_REF_PEAK`] comes out at that peak (the positive one for the
/// asymmetric Tube).
#[must_use]
pub fn compensation(c: ExciterCharacter, g: f64) -> f64 {
    let a = EXCITER_REF_PEAK;
    let peak = match c {
        // The odd part sets the level.
        ExciterCharacter::Tube => (g * a).dtanh(),
        _ => curve(c, g * a),
    };
    a / peak
}

/// Per-sample settings shared by every oversampled sample of one input
/// sample.
#[derive(Debug, Clone, Copy)]
struct Core {
    g: f64,
    from: ExciterCharacter,
    to: ExciterCharacter,
    comp_from: f64,
    comp_to: f64,
    /// 0 = `from`, 1 = `to`.
    t: f64,
    mix: f64,
}

impl Core {
    #[inline]
    fn sat(&self, v: f64) -> f64 {
        let u = self.g * v;
        let a = self.comp_from * curve(self.from, u);
        if self.t == 0.0 {
            return a;
        }
        let b = self.comp_to * curve(self.to, u);
        a + self.t * (b - a)
    }
}

fn high_pass(sample_rate: f64, freq: f64) -> BiquadCoefs {
    design(
        FilterType::HighPass,
        sample_rate,
        freq.min(0.45 * sample_rate),
        0.0,
        std::f64::consts::FRAC_1_SQRT_2,
        Slope::Db12,
    )
    .sections[0]
}

/// One oversampling path: resamplers per channel and the tone high-pass
/// at the oversampled rate.
#[derive(Debug, Clone, Copy)]
struct Path {
    factor: ExciterOversampling,
    /// [stage][channel].
    up: [[HalfBand; 2]; 2],
    down: [[HalfBand; 2]; 2],
    hp: Biquad,
}

impl Path {
    fn new(factor: ExciterOversampling, sample_rate: f64) -> Self {
        let c1 = hb_design(STAGE1_COEFS, stage1_transition(sample_rate));
        let c2 = hb_design(STAGE2_COEFS, stage2_transition(sample_rate));
        let s1 = HalfBand::new(&c1[..STAGE1_COEFS]);
        let s2 = HalfBand::new(&c2[..STAGE2_COEFS]);
        Self {
            factor,
            up: [[s1; 2], [s2; 2]],
            down: [[s1; 2], [s2; 2]],
            hp: Biquad::default(),
        }
    }

    fn set_tone(&mut self, sample_rate: f64, freq: f64) {
        #[allow(clippy::cast_precision_loss)]
        let rate = sample_rate * self.factor.factor() as f64;
        self.hp.set_coefs(high_pass(rate, freq));
    }

    fn reset(&mut self) {
        for h in self.up.iter_mut().chain(self.down.iter_mut()).flatten() {
            h.reset();
        }
        self.hp.reset();
    }

    fn flush(&mut self) {
        for h in self.up.iter_mut().chain(self.down.iter_mut()).flatten() {
            h.flush_denormals(FLUSH);
        }
        self.hp.flush_denormals(FLUSH);
    }

    /// The saturation at the oversampled rate, or nothing for the clean
    /// Delta reference.
    #[inline]
    fn core<const CLEAN: bool>(&mut self, k: &Core, l: f64, r: f64) -> (f64, f64) {
        if CLEAN {
            return (l, r);
        }
        let (dl, dr) = self.hp.process_sample(k.sat(l) - l, k.sat(r) - r);
        (l + k.mix * dl, r + k.mix * dr)
    }

    /// One input sample.
    #[inline]
    fn process<const CLEAN: bool>(&mut self, k: &Core, l: f64, r: f64) -> (f64, f64) {
        match self.factor {
            ExciterOversampling::X1 => self.core::<CLEAN>(k, l, r),
            ExciterOversampling::X2 => {
                let ul = self.up[0][0].upsample(l);
                let ur = self.up[0][1].upsample(r);
                let a = self.core::<CLEAN>(k, ul[0], ur[0]);
                let b = self.core::<CLEAN>(k, ul[1], ur[1]);
                (
                    self.down[0][0].downsample([a.0, b.0]),
                    self.down[0][1].downsample([a.1, b.1]),
                )
            }
            ExciterOversampling::X4 => {
                let ul = self.up[0][0].upsample(l);
                let ur = self.up[0][1].upsample(r);
                let mut mid = [(0.0, 0.0); 2];
                for (j, m) in mid.iter_mut().enumerate() {
                    let ql = self.up[1][0].upsample(ul[j]);
                    let qr = self.up[1][1].upsample(ur[j]);
                    let a = self.core::<CLEAN>(k, ql[0], qr[0]);
                    let b = self.core::<CLEAN>(k, ql[1], qr[1]);
                    *m = (
                        self.down[1][0].downsample([a.0, b.0]),
                        self.down[1][1].downsample([a.1, b.1]),
                    );
                }
                (
                    self.down[0][0].downsample([mid[0].0, mid[1].0]),
                    self.down[0][1].downsample([mid[0].1, mid[1].1]),
                )
            }
        }
    }
}

/// The exciter module.
#[derive(Debug, Clone)]
pub struct Exciter {
    sample_rate: f64,
    settings: ExciterSettings,
    paths: [Path; 3],
    /// Delta reference: the same resampling round trips without the
    /// saturation, run only by [`Exciter::process_with_reference`].
    ref_paths: [Path; 3],
    /// Path in use, and the one being faded to (equal when none).
    os_from: ExciterOversampling,
    os_to: ExciterOversampling,
    os_fade: LinearSmoother,
    char_from: ExciterCharacter,
    char_to: ExciterCharacter,
    char_fade: LinearSmoother,
    drive_db: LinearSmoother,
    mix: LinearSmoother,
    log_tone: LinearSmoother,
    output_db: LinearSmoother,
    /// 1 = processed, 0 = bypassed.
    wet: LinearSmoother,
    asleep: bool,
}

impl Default for Exciter {
    fn default() -> Self {
        Self::new()
    }
}

fn tone(s: &ExciterSettings) -> f64 {
    if s.tone_hz.is_finite() {
        s.tone_hz.clamp(EXCITER_TONE_MIN_HZ, EXCITER_TONE_MAX_HZ)
    } else {
        EXCITER_TONE_MIN_HZ
    }
}

fn finite_or(v: f64, lo: f64, hi: f64, default: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        default
    }
}

impl Exciter {
    /// At protocol defaults (bypassed), prepared for 48 kHz.
    #[must_use]
    pub fn new() -> Self {
        let s = ExciterSettings::from_state(&mastering_protocol::EngineState::default());
        let mut e = Self {
            sample_rate: 48_000.0,
            settings: s,
            paths: ExciterOversampling::ALL.map(|f| Path::new(f, 48_000.0)),
            ref_paths: ExciterOversampling::ALL.map(|f| Path::new(f, 48_000.0)),
            os_from: s.oversampling,
            os_to: s.oversampling,
            os_fade: LinearSmoother::new(0.0),
            char_from: s.character,
            char_to: s.character,
            char_fade: LinearSmoother::new(0.0),
            drive_db: LinearSmoother::new(s.drive_db),
            mix: LinearSmoother::new(s.mix),
            log_tone: LinearSmoother::new(tone(&s).dln()),
            output_db: LinearSmoother::new(s.output_db),
            wet: LinearSmoother::new(0.0),
            asleep: true,
        };
        e.prepare(48_000.0, 1024);
        e.snap(&s);
        e
    }

    /// New settings. Smoothed. Real-time safe.
    pub fn set_params(&mut self, s: &ExciterSettings) {
        self.settings = *s;
        self.drive_db
            .set_target(finite_or(s.drive_db, 0.0, 24.0, 0.0));
        self.mix.set_target(finite_or(s.mix, 0.0, 1.0, 0.0));
        self.log_tone.set_target(tone(s).dln());
        self.output_db
            .set_target(finite_or(s.output_db, -12.0, 12.0, 0.0));
        self.wet.set_target(if s.bypass { 0.0 } else { 1.0 });
        if self.asleep {
            // Nothing runs: switch at once.
            self.char_from = s.character;
            self.char_to = s.character;
            self.os_from = s.oversampling;
            self.os_to = s.oversampling;
        } else {
            self.start_switches();
        }
    }

    /// Jump to `s` without ramps (state recall).
    pub fn snap(&mut self, s: &ExciterSettings) {
        self.settings = *s;
        self.asleep = true;
        self.set_params(s);
        self.settle();
        let w = self.wet.target();
        self.wet.snap(w);
        self.reset_paths();
        self.asleep = self.is_settled_bypass();
    }

    fn start_switches(&mut self) {
        let s = self.settings;
        if self.char_from == self.char_to && s.character != self.char_from {
            self.char_to = s.character;
            self.char_fade.snap(0.0);
            self.char_fade.set_target(1.0);
        }
        if self.os_from == self.os_to && s.oversampling != self.os_from {
            self.os_to = s.oversampling;
            self.paths[self.os_to as usize].reset();
            self.ref_paths[self.os_to as usize].reset();
            self.os_fade.snap(0.0);
            self.os_fade.set_target(1.0);
        }
    }

    /// End of a crossfade: the target becomes the one in use, and a
    /// change asked for meanwhile starts.
    fn finish_switches(&mut self) {
        if self.char_from != self.char_to && !self.char_fade.is_ramping() {
            self.char_from = self.char_to;
            self.char_fade.snap(0.0);
        }
        if self.os_from != self.os_to && !self.os_fade.is_ramping() {
            self.paths[self.os_from as usize].reset();
            self.ref_paths[self.os_from as usize].reset();
            self.os_from = self.os_to;
            self.os_fade.snap(0.0);
        }
        self.start_switches();
    }

    fn settle(&mut self) {
        for g in [
            &mut self.drive_db,
            &mut self.mix,
            &mut self.log_tone,
            &mut self.output_db,
        ] {
            let t = g.target();
            g.snap(t);
        }
        self.char_from = self.settings.character;
        self.char_to = self.char_from;
        self.char_fade.snap(0.0);
        self.os_from = self.settings.oversampling;
        self.os_to = self.os_from;
        self.os_fade.snap(0.0);
        self.update_tone();
    }

    fn update_tone(&mut self) {
        let f = self.log_tone.current().dexp();
        for p in &mut self.paths {
            p.set_tone(self.sample_rate, f);
        }
    }

    fn is_settled_bypass(&self) -> bool {
        self.wet.current() == 0.0 && !self.wet.is_ramping()
    }

    fn reset_paths(&mut self) {
        for p in self.paths.iter_mut().chain(self.ref_paths.iter_mut()) {
            p.reset();
        }
    }

    fn fall_asleep(&mut self) {
        self.settle();
        self.reset_paths();
        self.asleep = true;
    }

    /// Start of a Delta on this module: the reference resamplers take the
    /// state of the processing ones, so the reference starts in phase.
    pub fn start_reference(&mut self) {
        self.ref_paths = self.paths;
    }

    /// Like [`StereoProcessor::process`], and writes into `ref_l`/`ref_r`
    /// the neutral counterpart of the output for the Delta (ADR 0008):
    /// the same oversampling round trip (the same phase), output gain and
    /// bypass, without the saturation. With the mix at 0, output and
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

    fn run(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        mut reference: Option<(&mut [f32], &mut [f32])>,
    ) {
        let drive_moving = self.drive_db.is_ramping();
        let mut g = db_to_gain(self.drive_db.current());
        let (mut comp_from, mut comp_to) = (
            compensation(self.char_from, g),
            compensation(self.char_to, g),
        );
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            if drive_moving {
                g = db_to_gain(self.drive_db.next_value());
                comp_from = compensation(self.char_from, g);
                comp_to = compensation(self.char_to, g);
            }
            if self.log_tone.is_ramping() {
                self.log_tone.next_value();
                self.update_tone();
            }
            let k = Core {
                g,
                from: self.char_from,
                to: self.char_to,
                comp_from,
                comp_to,
                t: self.char_fade.next_value(),
                mix: self.mix.next_value(),
            };
            let (xl, xr) = (f64::from(*l), f64::from(*r));
            let mut y = self.paths[self.os_from as usize].process::<false>(&k, xl, xr);
            let mut u = 0.0;
            if self.os_from != self.os_to {
                u = self.os_fade.next_value();
                let z = self.paths[self.os_to as usize].process::<false>(&k, xl, xr);
                y = (y.0 + u * (z.0 - y.0), y.1 + u * (z.1 - y.1));
            }
            let out = db_to_gain(self.output_db.next_value());
            let wet = self.wet.next_value();
            if let Some((rl, rr)) = reference.as_mut() {
                let mut v = self.ref_paths[self.os_from as usize].process::<true>(&k, xl, xr);
                if self.os_from != self.os_to {
                    let z = self.ref_paths[self.os_to as usize].process::<true>(&k, xl, xr);
                    v = (v.0 + u * (z.0 - v.0), v.1 + u * (z.1 - v.1));
                }
                #[allow(clippy::cast_possible_truncation)]
                {
                    rl[i] = (xl + wet * (out * v.0 - xl)) as f32;
                    rr[i] = (xr + wet * (out * v.1 - xr)) as f32;
                }
            }
            #[allow(clippy::cast_possible_truncation)]
            {
                *l = (xl + wet * (out * y.0 - xl)) as f32;
                *r = (xr + wet * (out * y.1 - xr)) as f32;
            }
            if (self.char_from != self.char_to && !self.char_fade.is_ramping())
                || (self.os_from != self.os_to && !self.os_fade.is_ramping())
            {
                self.finish_switches();
                (comp_from, comp_to) = (
                    compensation(self.char_from, g),
                    compensation(self.char_to, g),
                );
            }
        }
        for p in &mut self.paths {
            p.flush();
        }
        if reference.is_some() {
            for p in &mut self.ref_paths {
                p.flush();
            }
        }
    }
}

impl StereoProcessor for Exciter {
    fn prepare(&mut self, sample_rate: f64, _max_block_size: usize) {
        self.sample_rate = sample_rate;
        self.paths = ExciterOversampling::ALL.map(|f| Path::new(f, sample_rate));
        self.ref_paths = self.paths;
        let ms = |f| ParamId::exciter(f).spec().smoothing_ms;
        self.drive_db.set_ramp(sample_rate, ms(ExciterField::Drive));
        self.mix.set_ramp(sample_rate, ms(ExciterField::Mix));
        self.log_tone.set_ramp(sample_rate, ms(ExciterField::Tone));
        self.output_db
            .set_ramp(sample_rate, ms(ExciterField::Output));
        self.wet.set_ramp(sample_rate, ms(ExciterField::Bypass));
        self.char_fade.set_ramp(sample_rate, SWITCH_MS);
        self.os_fade.set_ramp(sample_rate, SWITCH_MS);
        self.update_tone();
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

impl Exciter {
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
        if self.asleep {
            self.asleep = false;
            // Waking up: the switches asked for while asleep are done.
            self.settle_switches();
        }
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

    fn settle_switches(&mut self) {
        self.char_from = self.settings.character;
        self.char_to = self.char_from;
        self.char_fade.snap(0.0);
        self.os_from = self.settings.oversampling;
        self.os_to = self.os_from;
        self.os_fade.snap(0.0);
    }
}
