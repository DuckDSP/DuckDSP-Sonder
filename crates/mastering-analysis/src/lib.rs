//! Audio measurements, separate from processing (cahier §5, ADR 0004
//! §3.3).
//!
//! Everything here is streaming: feed blocks of any size, read values at
//! any time. Constructors allocate; `process` and `reset*` never allocate,
//! lock or block, so the same meters run in the plugin's audio thread and
//! in the offline report, and give the same numbers.
//!
//! - [`LoudnessMeter`]: ITU-R BS.1770-4 / EBU R128 loudness (momentary,
//!   short-term, integrated) and EBU Tech 3342 loudness range.
//! - [`PeakMeter`]: sample peak, true peak (BS.1770-4 annex 2), clipped
//!   samples, RMS.
//! - [`measure`]: whole-file report built from both.
//! - [`full`]: whole-file analysis for the agent (spectrum, bands,
//!   stereo image, sections), offline only.
//! - [`reference`]: source against reference tracks, at equal loudness.
//! - [`share`]: audio → UI transport (rings, meter cells, commands).
//! - [`spectrum`]: the editor's spectrum analyzer (UI thread only).

pub mod full;
mod histogram;
pub mod kweight;
pub mod loudness;
pub mod peak;
pub mod peaks;
pub mod reference;
pub mod report;
pub mod share;
pub mod spectrum;

pub use full::{AnalysisReport, analyze};
pub use loudness::LoudnessMeter;
pub use peak::PeakMeter;
pub use reference::{ReferenceComparison, compare_reference};
pub use report::{Report, SeriesPoint, measure, measure_mono};
pub use share::{AnalysisShared, MeterFrame};
pub use spectrum::SpectrumAnalyzer;

/// Loudness of a mean-square energy (K-weighted, channels summed), in
/// LUFS. `-inf` for silence.
#[inline]
#[must_use]
pub fn energy_to_lufs(energy: f64) -> f64 {
    -0.691 + 10.0 * energy.log10()
}

/// Inverse of [`energy_to_lufs`].
#[inline]
#[must_use]
pub fn lufs_to_energy(lufs: f64) -> f64 {
    10f64.powf((lufs + 0.691) / 10.0)
}

/// Linear amplitude to dBFS (`-inf` for 0).
#[inline]
#[must_use]
pub fn amp_to_db(amp: f64) -> f64 {
    20.0 * amp.log10()
}
