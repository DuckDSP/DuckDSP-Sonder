//! What the editor shows of the audio (ADR 0004 §3.3, §3.7): meters and
//! the spectrum before and after the chain.
//!
//! [`AnalysisReader`] lives with the editor. Once per frame it takes the
//! meter readings the audio thread published, copies the latest window
//! of each sample ring and runs the FFT, all on the UI thread. It only
//! reads atomics: nothing here can hold up the audio thread.

use std::sync::Arc;

use mastering_analysis::share::ReadResult;
use mastering_analysis::spectrum::fft_size_for;
use mastering_analysis::{AnalysisShared, MeterFrame, SpectrumAnalyzer};

/// Fall of the peak bars, dB per second.
const PEAK_FALL_DB_PER_S: f32 = 20.0;
/// Bars and spectrum floor, dBFS.
pub const METER_FLOOR_DB: f32 = -60.0;

/// One frame of analysis for [`crate::draw`].
#[derive(Debug, Clone, Copy, Default)]
pub struct AnalysisView<'a> {
    /// Sample rate of the running engine (draws the EQ curve as the
    /// engine applies it). `None` before the host started processing.
    pub sample_rate: Option<f64>,
    pub meters: MeterDisplay,
    pub spectrum: Option<SpectrumView<'a>>,
}

/// Spectra on a shared frequency axis (dB, display slope applied).
#[derive(Debug, Clone, Copy)]
pub struct SpectrumView<'a> {
    pub freqs: &'a [f32],
    pub pre_db: &'a [f32],
    pub post_db: &'a [f32],
}

/// Meter values as displayed: bars with ballistics, held maxima since
/// the last reset, current loudness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterDisplay {
    /// Peak bars, dBFS, falling at [`PEAK_FALL_DB_PER_S`].
    pub in_db: [f32; 2],
    pub out_db: [f32; 2],
    /// Highest output true peak since the last reset, dBTP.
    pub true_peak_max_db: f32,
    /// Output samples at or above full scale since the last reset.
    pub clipped: u64,
    pub momentary_lufs: f32,
    pub short_term_lufs: f32,
    pub integrated_lufs: f32,
    pub loudness_range_lu: f32,
}

impl Default for MeterDisplay {
    fn default() -> Self {
        Self {
            in_db: [f32::NEG_INFINITY; 2],
            out_db: [f32::NEG_INFINITY; 2],
            true_peak_max_db: f32::NEG_INFINITY,
            clipped: 0,
            momentary_lufs: f32::NEG_INFINITY,
            short_term_lufs: f32::NEG_INFINITY,
            integrated_lufs: f32::NEG_INFINITY,
            loudness_range_lu: 0.0,
        }
    }
}

fn to_db(x: f32) -> f32 {
    if x > 0.0 {
        20.0 * x.log10()
    } else {
        f32::NEG_INFINITY
    }
}

impl MeterDisplay {
    /// Fold in a reading taken `dt_s` after the previous one.
    pub fn update(&mut self, m: &MeterFrame, dt_s: f32) {
        let fall = PEAK_FALL_DB_PER_S * dt_s.max(0.0);
        let bar = |shown: f32, peak: f32| {
            let v = to_db(peak).max(shown - fall);
            if v < METER_FLOOR_DB {
                f32::NEG_INFINITY
            } else {
                v
            }
        };
        for ch in 0..2 {
            self.in_db[ch] = bar(self.in_db[ch], m.in_peak[ch]);
            self.out_db[ch] = bar(self.out_db[ch], m.out_peak[ch]);
        }
        let tp = to_db(m.out_true_peak[0].max(m.out_true_peak[1]));
        self.true_peak_max_db = self.true_peak_max_db.max(tp);
        self.clipped += u64::from(m.clipped_samples);
        self.momentary_lufs = m.momentary_lufs;
        self.short_term_lufs = m.short_term_lufs;
        self.integrated_lufs = m.integrated_lufs;
        self.loudness_range_lu = m.loudness_range_lu;
    }

    /// Clear the held values (the integrated loudness is cleared by the
    /// audio thread).
    pub fn reset_held(&mut self) {
        self.true_peak_max_db = f32::NEG_INFINITY;
        self.clipped = 0;
    }
}

/// The editor's side of [`AnalysisShared`]. Each [`frame`](Self::frame)
/// is a heartbeat: the audio thread feeds the rings while frames come.
pub struct AnalysisReader {
    shared: Arc<AnalysisShared>,
    meters: MeterDisplay,
    spectra: Option<Spectra>,
    last_time: Option<f64>,
}

struct Spectra {
    pre: SpectrumAnalyzer,
    post: SpectrumAnalyzer,
    buf: [Vec<f32>; 2],
    /// Whether each side holds a spectrum yet.
    valid: [bool; 2],
}

impl Spectra {
    fn new(sample_rate: f64) -> Self {
        let n = fft_size_for(sample_rate);
        Self {
            pre: SpectrumAnalyzer::new(n, sample_rate),
            post: SpectrumAnalyzer::new(n, sample_rate),
            buf: [vec![0.0; n], vec![0.0; n]],
            valid: [false; 2],
        }
    }
}

impl AnalysisReader {
    /// Allocates the FFTs on the first frame with a known sample rate.
    #[must_use]
    pub fn new(shared: Arc<AnalysisShared>) -> Self {
        Self {
            shared,
            meters: MeterDisplay::default(),
            spectra: None,
            last_time: None,
        }
    }

    /// Read what the audio thread published since the previous frame.
    /// `now_s` is the UI clock (egui's `input.time`).
    pub fn frame(&mut self, now_s: f64) -> AnalysisView<'_> {
        #[allow(clippy::cast_possible_truncation)]
        let dt = self.last_time.map_or(0.0, |t| (now_s - t).max(0.0) as f32);
        self.last_time = Some(now_s);
        self.shared.heartbeat();
        self.meters.update(&self.shared.meters.take(), dt);

        let sr = self.shared.sample_rate.load();
        let sample_rate = (sr > 0.0).then_some(sr);
        if let Some(sr) = sample_rate {
            if self
                .spectra
                .as_ref()
                .is_none_or(|s| s.pre.sample_rate() != sr)
            {
                self.spectra = Some(Spectra::new(sr));
            }
            let s = self.spectra.as_mut().expect("just built");
            let [l, r] = &mut s.buf;
            for (i, (ring, an)) in [
                (&self.shared.pre, &mut s.pre),
                (&self.shared.post, &mut s.post),
            ]
            .into_iter()
            .enumerate()
            {
                // Torn or too early: keep the previous picture.
                if let ReadResult::Ok { .. } = ring.read_latest(l, r) {
                    an.update(l, r, dt);
                    s.valid[i] = true;
                }
            }
        }
        let spectrum = self
            .spectra
            .as_ref()
            .filter(|s| s.valid == [true; 2])
            .map(|s| SpectrumView {
                freqs: s.pre.freqs(),
                pre_db: s.pre.bins_db(),
                post_db: s.post.bins_db(),
            });
        AnalysisView {
            sample_rate,
            meters: self.meters,
            spectrum,
        }
    }

    /// The user's reset: integrated loudness and range (audio thread),
    /// held true peak and clip count (here).
    pub fn reset(&mut self) {
        self.shared.commands.request_reset_integrated();
        self.meters.reset_held();
    }
}
