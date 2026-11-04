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
    /// Levels and gain reductions over the last [`HISTORY_SECONDS`].
    pub history: Option<&'a History>,
    /// Latest output samples (left, right), for the vectorscope.
    pub scope: Option<[&'a [f32]; 2]>,
}

/// Length of the history plots.
pub const HISTORY_SECONDS: f32 = 6.0;
/// Columns of the history: one per 1/60 s.
pub const HISTORY_LEN: usize = 360;
const HISTORY_STEP_S: f32 = HISTORY_SECONDS / HISTORY_LEN as f32;

/// One history column: the maxima over its 1/60 s.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistoryPoint {
    /// Input and output peaks, dBFS (`-inf` when silent).
    pub input_db: f32,
    pub output_db: f32,
    /// Gain reductions, positive dB.
    pub comp_gr_db: f32,
    pub limiter_gr_db: f32,
}

impl HistoryPoint {
    const SILENT: Self = Self {
        input_db: f32::NEG_INFINITY,
        output_db: f32::NEG_INFINITY,
        comp_gr_db: 0.0,
        limiter_gr_db: 0.0,
    };

    fn max(self, o: Self) -> Self {
        Self {
            input_db: self.input_db.max(o.input_db),
            output_db: self.output_db.max(o.output_db),
            comp_gr_db: self.comp_gr_db.max(o.comp_gr_db),
            limiter_gr_db: self.limiter_gr_db.max(o.limiter_gr_db),
        }
    }
}

/// Fixed ring of [`HISTORY_LEN`] columns, filled at a steady 60 per
/// second of UI time whatever the frame rate. No allocation.
#[derive(Debug, Clone)]
pub struct History {
    cols: [HistoryPoint; HISTORY_LEN],
    /// Next column to write.
    head: usize,
    /// Readings since the last column, and the time they cover.
    pending: HistoryPoint,
    acc_s: f32,
}

impl Default for History {
    fn default() -> Self {
        Self {
            cols: [HistoryPoint::SILENT; HISTORY_LEN],
            head: 0,
            pending: HistoryPoint::SILENT,
            acc_s: 0.0,
        }
    }
}

impl History {
    /// Fold in a meter reading covering `dt_s` seconds.
    pub fn push(&mut self, m: &MeterFrame, dt_s: f32) {
        self.pending = self.pending.max(HistoryPoint {
            input_db: to_db(m.in_peak[0].max(m.in_peak[1])),
            output_db: to_db(m.out_peak[0].max(m.out_peak[1])),
            comp_gr_db: m.comp_gr_db,
            limiter_gr_db: m.limiter_gr_db,
        });
        self.acc_s += dt_s.max(0.0);
        if self.acc_s >= HISTORY_SECONDS {
            // A pause longer than the plot (editor hidden): start over
            // from silence, the reading in the newest column only.
            self.cols = [HistoryPoint::SILENT; HISTORY_LEN];
            self.acc_s = HISTORY_STEP_S;
        }
        while self.acc_s >= HISTORY_STEP_S {
            self.acc_s -= HISTORY_STEP_S;
            self.cols[self.head] = self.pending;
            self.head = (self.head + 1) % HISTORY_LEN;
            self.pending = HistoryPoint::SILENT;
        }
    }

    /// Columns from the oldest to the newest.
    pub fn iter(&self) -> impl Iterator<Item = HistoryPoint> + '_ {
        let (new, old) = self.cols.split_at(self.head);
        old.iter().chain(new).copied()
    }
}

/// Spectra on a shared frequency axis (dB, display slope applied).
#[derive(Debug, Clone, Copy)]
pub struct SpectrumView<'a> {
    pub freqs: &'a [f32],
    pub pre_db: &'a [f32],
    pub post_db: &'a [f32],
    /// Output averaged over the last seconds (power mean, no release):
    /// set beside a reference's long-term spectrum (É8).
    pub post_avg_db: &'a [f32],
}

/// Time constant of the averaged output spectrum, seconds.
pub const SPECTRUM_AVG_SECONDS: f32 = 4.0;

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
    /// The same on the input, for the side-by-side Levels.
    pub in_true_peak_max_db: f32,
    pub in_momentary_lufs: f32,
    pub in_short_term_lufs: f32,
    pub in_integrated_lufs: f32,
    pub in_loudness_range_lu: f32,
    /// Dynamic EQ gain change per band, positive dB, falling at
    /// [`PEAK_FALL_DB_PER_S`] (the band's range gives the sign).
    pub dyn_eq_db: [f32; 4],
    /// Multiband gain reduction per band, positive dB, same fall.
    pub mb_gr_db: [f32; 4],
    /// Output correlation (−1 to 1), whole band and in the imager's
    /// bands, and the level lost in mono (positive dB): current values.
    pub correlation: f32,
    pub band_correlation: [f32; 4],
    pub mono_loss_db: f32,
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
            in_true_peak_max_db: f32::NEG_INFINITY,
            in_momentary_lufs: f32::NEG_INFINITY,
            in_short_term_lufs: f32::NEG_INFINITY,
            in_integrated_lufs: f32::NEG_INFINITY,
            in_loudness_range_lu: 0.0,
            dyn_eq_db: [0.0; 4],
            mb_gr_db: [0.0; 4],
            correlation: 1.0,
            band_correlation: [1.0; 4],
            mono_loss_db: 0.0,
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
        let tp_in = to_db(m.in_true_peak[0].max(m.in_true_peak[1]));
        self.in_true_peak_max_db = self.in_true_peak_max_db.max(tp_in);
        self.in_momentary_lufs = m.in_momentary_lufs;
        self.in_short_term_lufs = m.in_short_term_lufs;
        self.in_integrated_lufs = m.in_integrated_lufs;
        self.in_loudness_range_lu = m.in_loudness_range_lu;
        for (shown, &g) in self.dyn_eq_db.iter_mut().zip(&m.dyn_eq_db) {
            *shown = g.max(*shown - fall).max(0.0);
        }
        for (shown, &g) in self.mb_gr_db.iter_mut().zip(&m.mb_gr_db) {
            *shown = g.max(*shown - fall).max(0.0);
        }
        self.correlation = m.correlation;
        self.band_correlation = m.band_correlation;
        self.mono_loss_db = m.mono_loss_db;
    }

    /// Clear the held values (the integrated loudness is cleared by the
    /// audio thread).
    pub fn reset_held(&mut self) {
        self.true_peak_max_db = f32::NEG_INFINITY;
        self.in_true_peak_max_db = f32::NEG_INFINITY;
        self.clipped = 0;
    }
}

/// The editor's side of [`AnalysisShared`]. Each [`frame`](Self::frame)
/// is a heartbeat: the audio thread feeds the rings while frames come.
pub struct AnalysisReader {
    shared: Arc<AnalysisShared>,
    meters: MeterDisplay,
    history: History,
    spectra: Option<Spectra>,
    last_time: Option<f64>,
}

struct Spectra {
    pre: SpectrumAnalyzer,
    post: SpectrumAnalyzer,
    buf: [Vec<f32>; 2],
    /// Whether each side holds a spectrum yet.
    valid: [bool; 2],
    /// Averaged output: power per point, and in dB.
    avg_power: Vec<f64>,
    avg_db: Vec<f32>,
    avg_started: bool,
}

impl Spectra {
    fn new(sample_rate: f64) -> Self {
        let n = fft_size_for(sample_rate);
        Self {
            pre: SpectrumAnalyzer::new(n, sample_rate),
            post: SpectrumAnalyzer::new(n, sample_rate),
            buf: [vec![0.0; n], vec![0.0; n]],
            valid: [false; 2],
            avg_power: Vec::new(),
            avg_db: Vec::new(),
            avg_started: false,
        }
    }

    /// Folds the post analyzer's last values into the average.
    fn average(&mut self, dt: f32) {
        let raw = self.post.raw_db();
        if self.avg_power.len() != raw.len() {
            self.avg_power = vec![0.0; raw.len()];
            self.avg_db = vec![mastering_analysis::spectrum::FLOOR_DB; raw.len()];
            self.avg_started = false;
        }
        let a = if self.avg_started {
            f64::from(dt / (SPECTRUM_AVG_SECONDS + dt))
        } else {
            1.0
        };
        self.avg_started = true;
        for ((p, d), &db) in self.avg_power.iter_mut().zip(&mut self.avg_db).zip(raw) {
            *p += a * (10f64.powf(f64::from(db) / 10.0) - *p);
            #[allow(clippy::cast_possible_truncation)]
            let v = (10.0 * p.log10()) as f32;
            *d = v.max(mastering_analysis::spectrum::FLOOR_DB);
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
            history: History::default(),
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
        let m = self.shared.meters.take();
        self.meters.update(&m, dt);
        self.history.push(&m, dt);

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
            let mut post_read = false;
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
                    post_read = i == 1;
                }
            }
            if post_read {
                s.average(dt);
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
                post_avg_db: &s.avg_db,
            });
        // The post ring was read last: the buffers hold the output.
        let scope = self
            .spectra
            .as_ref()
            .filter(|s| s.valid[1])
            .map(|s| [s.buf[0].as_slice(), s.buf[1].as_slice()]);
        AnalysisView {
            sample_rate,
            meters: self.meters,
            spectrum,
            history: Some(&self.history),
            scope,
        }
    }

    /// The user's reset: integrated loudness and range (audio thread),
    /// held true peak and clip count (here).
    pub fn reset(&mut self) {
        self.shared.commands.request_reset_integrated();
        self.meters.reset_held();
    }
}
