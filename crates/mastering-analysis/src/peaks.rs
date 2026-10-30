//! Where the peaks are (analysis version 3): the peaks of each of
//! [`BANDS`] and the loudest true peaks of the whole signal, each with
//! the band that dominates it. It lets an agent find the zone at fault
//! without trying settings blindly. Offline only, like [`crate::full`].
//!
//! The bands are split with cascaded Linkwitz-Riley 24 dB/oct crossovers
//! at the inner edges of [`BANDS`] (60, 250, 2000, 6000 Hz): the lowest
//! band takes everything below 60 Hz, the highest everything above
//! 6 kHz. These filters overlap: a tone in the middle of a band reads
//! 1 to 1.5 dB low, at a band edge 6 dB low in both neighbours. Band levels are sample peaks of that band's signal; the whole
//! signal's are true peaks (4×, BS.1770-4). Times are the start of the
//! 50 ms block holding the peak.

use mastering_dsp::TruePeakDetector;
use mastering_dsp::crossover::LinkwitzRiley4;
use mastering_protocol::TpOversampling;

use crate::full::BANDS;

/// Resolution of the peak times.
pub const PEAK_BLOCK_S: f64 = 0.05;
/// Moments listed per band, and their minimum spacing.
pub const BAND_MOMENTS: usize = 3;
pub const BAND_MOMENT_SPACING_S: f64 = 1.0;
/// Whole-signal peak events listed, and their minimum spacing.
pub const PEAK_EVENTS: usize = 10;
pub const PEAK_EVENT_SPACING_S: f64 = 0.5;

/// A moment where a band peaks.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PeakMoment {
    pub time_s: f64,
    /// Sample peak of the band in that block, dBFS.
    pub peak_dbfs: f64,
}

/// Peaks of one of [`BANDS`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct BandPeaks {
    pub name: &'static str,
    pub from_hz: f64,
    pub to_hz: f64,
    /// Highest sample peak of the band, dBFS.
    pub peak_dbfs: Option<f64>,
    /// RMS of the band over the whole signal, dBFS.
    pub rms_dbfs: Option<f64>,
    /// Peak minus RMS, dB: high values mean sharp transients in the band.
    pub crest_db: Option<f64>,
    /// The band's loudest moments, loudest first, at least 1 s apart.
    pub loudest: Vec<PeakMoment>,
}

/// One of the loudest true peaks of the whole signal.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PeakEvent {
    pub time_s: f64,
    /// True peak of the whole signal in that block, dBTP.
    pub true_peak_dbtp: f64,
    /// Band with the highest peak in that block: the likely cause.
    pub dominant_band: &'static str,
    /// Sample peak of each band in that block, dBFS, in [`BANDS`] order
    /// (`None` for a silent band).
    pub band_peaks_dbfs: Vec<Option<f64>>,
}

/// What [`peaks`] measures.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Peaks {
    pub bands: Vec<BandPeaks>,
    /// Loudest first, at least 0.5 s apart.
    pub events: Vec<PeakEvent>,
}

fn db20(a: f64) -> Option<f64> {
    (a > 0.0).then(|| 20.0 * a.log10())
}

/// Indices of the highest values, highest first, at least `spacing`
/// blocks apart, values above zero only.
fn top_spaced(values: &[f64], count: usize, spacing: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).filter(|&i| values[i] > 0.0).collect();
    order.sort_by(|&a, &b| values[b].total_cmp(&values[a]).then(a.cmp(&b)));
    let mut picked: Vec<usize> = Vec::new();
    for i in order {
        if picked.len() == count {
            break;
        }
        if picked.iter().all(|&p| p.abs_diff(i) >= spacing) {
            picked.push(i);
        }
    }
    picked
}

/// Band peaks and peak events of a stereo signal.
pub fn peaks(left: &[f32], right: &[f32], sample_rate: f64) -> Peaks {
    let n = left.len().min(right.len());
    let nyquist = sample_rate / 2.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let block = ((PEAK_BLOCK_S * sample_rate).round() as usize).max(1);
    let blocks = n.div_ceil(block);
    let nb = BANDS.len();

    let mut splits = [LinkwitzRiley4::default(); 4];
    for (s, &(_, from, _)) in splits.iter_mut().zip(&BANDS[1..]) {
        s.set_freq(sample_rate, from.min(0.45 * sample_rate));
    }
    let mut tp = [
        TruePeakDetector::new(TpOversampling::X4),
        TruePeakDetector::new(TpOversampling::X4),
    ];
    let mut band_block = vec![vec![0.0f64; blocks]; nb];
    let mut tp_block = vec![0.0f64; blocks];
    let mut band_ms = vec![0.0f64; nb];

    for i in 0..n {
        let k = i / block;
        let (l, r) = (left[i], right[i]);
        let t = tp[0]
            .process_sample(l)
            .max(tp[1].process_sample(r))
            .max(l.abs())
            .max(r.abs());
        tp_block[k] = tp_block[k].max(f64::from(t));
        let mut rest = (f64::from(l), f64::from(r));
        for b in 0..nb {
            let (bl, br) = if b + 1 < nb {
                let (low, high) = splits[b].split(rest.0, rest.1);
                rest = high;
                low
            } else {
                rest
            };
            band_ms[b] += bl * bl + br * br;
            let a = bl.abs().max(br.abs());
            if a > band_block[b][k] {
                band_block[b][k] = a;
            }
        }
        if i % 4096 == 0 {
            for s in &mut splits {
                s.flush_denormals(1e-30);
            }
        }
    }

    #[allow(clippy::cast_precision_loss)]
    let time = |k: usize| (k * block) as f64 / sample_rate;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let spacing = |s: f64| ((s / PEAK_BLOCK_S).round() as usize).max(1);

    let bands = BANDS
        .iter()
        .enumerate()
        .map(|(b, &(name, from, to))| {
            let peak = band_block[b].iter().copied().fold(0.0, f64::max);
            #[allow(clippy::cast_precision_loss)]
            let ms = band_ms[b] / (2 * n.max(1)) as f64;
            let peak_dbfs = db20(peak);
            let rms_dbfs = (ms > 0.0).then(|| 10.0 * ms.log10());
            BandPeaks {
                name,
                from_hz: if b == 0 { 0.0 } else { from },
                to_hz: if b + 1 == nb { nyquist } else { to },
                peak_dbfs,
                rms_dbfs,
                crest_db: peak_dbfs.zip(rms_dbfs).map(|(p, r)| p - r),
                loudest: top_spaced(&band_block[b], BAND_MOMENTS, spacing(BAND_MOMENT_SPACING_S))
                    .into_iter()
                    .map(|k| PeakMoment {
                        time_s: time(k),
                        peak_dbfs: 20.0 * band_block[b][k].log10(),
                    })
                    .collect(),
            }
        })
        .collect();

    let events = top_spaced(&tp_block, PEAK_EVENTS, spacing(PEAK_EVENT_SPACING_S))
        .into_iter()
        .map(|k| {
            let dominant = (0..nb)
                .max_by(|&a, &b| band_block[a][k].total_cmp(&band_block[b][k]))
                .unwrap_or(0);
            PeakEvent {
                time_s: time(k),
                true_peak_dbtp: 20.0 * tp_block[k].log10(),
                dominant_band: BANDS[dominant].0,
                band_peaks_dbfs: (0..nb).map(|b| db20(band_block[b][k])).collect(),
            }
        })
        .collect();

    Peaks { bands, events }
}
