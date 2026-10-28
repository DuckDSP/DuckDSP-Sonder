//! Comparison of two iterations (cahier §8.1 points 7 and 8, §3.1
//! « compensation de gain pour les comparaisons »).
//!
//! Level differences are given raw, and the spectral ones also **at
//! equal loudness**: the louder side is brought down by the difference in
//! integrated loudness before its bands are compared, so that "more
//! highs" means a change of balance and not of level.

use mastering_analysis::full::AnalysisReport;
use serde::{Deserialize, Serialize};

use crate::error::AgentError;
use crate::session::{AnalysisKey, RenderId, Session};

/// One side of a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderRef {
    /// The unprocessed source.
    Source,
    Render(RenderId),
}

/// The figures of one side.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub integrated_lufs: Option<f64>,
    pub max_short_term_lufs: Option<f64>,
    pub loudness_range_lu: f64,
    pub true_peak_dbtp: Option<f64>,
    pub plr_db: Option<f64>,
    pub crest_factor_db: Option<f64>,
    pub clipped_samples: u64,
    pub correlation: Option<f64>,
    pub side_to_mid_db: Option<f64>,
    pub mono_loss_lu: Option<f64>,
    pub spectral_slope_db_per_oct: Option<f64>,
}

impl Summary {
    #[must_use]
    pub fn of(r: &AnalysisReport) -> Self {
        Self {
            integrated_lufs: r.levels.integrated_lufs,
            max_short_term_lufs: r.levels.max_short_term_lufs,
            loudness_range_lu: r.levels.loudness_range_lu,
            true_peak_dbtp: r.levels.max_true_peak_dbtp,
            plr_db: r.levels.plr_db,
            crest_factor_db: r.levels.crest_factor_db,
            clipped_samples: r.levels.clipped_samples,
            correlation: r.stereo.correlation,
            side_to_mid_db: r.stereo.side_to_mid_db,
            mono_loss_lu: r.stereo.mono_loss_lu,
            spectral_slope_db_per_oct: r.spectrum.slope_db_per_oct,
        }
    }
}

/// `b − a` for each figure (`None` when either side has none).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LevelDeltas {
    pub integrated_lu: Option<f64>,
    pub loudness_range_lu: f64,
    pub true_peak_db: Option<f64>,
    pub plr_db: Option<f64>,
    pub crest_factor_db: Option<f64>,
    pub correlation: Option<f64>,
    pub side_to_mid_db: Option<f64>,
    pub spectral_slope_db_per_oct: Option<f64>,
}

/// Change of one band's level, raw and at equal loudness.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BandDelta {
    pub name: &'static str,
    pub raw_db: Option<f64>,
    pub matched_db: Option<f64>,
}

/// Result of [`Session::compare`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    pub a: RenderRef,
    pub b: RenderRef,
    pub a_summary: Summary,
    pub b_summary: Summary,
    pub deltas: LevelDeltas,
    /// Integrated loudness of `b` minus `a`: the gain taken off `b` for
    /// the matched figures. `None` if either is silent.
    pub loudness_offset_db: Option<f64>,
    /// The five bands of the analysis.
    pub bands: Vec<BandDelta>,
    /// Matched difference per octave (band centres 20 Hz · 2^k), Hz and dB.
    pub octaves_matched_db: Vec<(f64, Option<f64>)>,
    /// Both sides cover the same stretch of the source.
    pub same_range: bool,
    /// What to keep in mind when reading it.
    pub notes: Vec<String>,
}

fn sub(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    a.zip(b).map(|(a, b)| b - a)
}

pub(crate) fn compare(
    s: &mut Session,
    a: RenderRef,
    b: RenderRef,
) -> Result<Comparison, AgentError> {
    // A source side follows the other side's range.
    let range = |r: RenderRef| match r {
        RenderRef::Render(id) => s.source_range_of(id),
        RenderRef::Source => None,
    };
    let (ra, rb) = (range(a), range(b));
    let ka = s.key_of(a, rb)?;
    let kb = s.key_of(b, ra)?;
    let span = |k: AnalysisKey, r: Option<(u64, u64)>| match k {
        AnalysisKey::Source(x, y) => Some((x, y)),
        AnalysisKey::Render(_) => r,
    };
    let same_range = span(ka, ra) == span(kb, rb) || (ra.is_none() && rb.is_none());
    let ra_rep = s.analysis_of(ka)?.clone();
    let rb_rep = s.analysis_of(kb)?;
    let (x, y) = (&ra_rep, rb_rep);

    let offset = sub(x.levels.integrated_lufs, y.levels.integrated_lufs);
    let matched = |raw: Option<f64>| raw.zip(offset).map(|(d, o)| d - o);
    let bands = x
        .bands
        .iter()
        .zip(&y.bands)
        .map(|(p, q)| {
            let raw = sub(p.level_db, q.level_db);
            BandDelta {
                name: p.name,
                raw_db: raw,
                matched_db: matched(raw),
            }
        })
        .collect();
    let octaves_matched_db = x
        .spectrum
        .freqs_hz
        .iter()
        .enumerate()
        .step_by(6)
        .map(|(i, f)| {
            (
                *f,
                matched(sub(x.spectrum.level_db[i], y.spectrum.level_db[i])),
            )
        })
        .collect();
    let (sa, sb) = (Summary::of(x), Summary::of(y));
    let deltas = LevelDeltas {
        integrated_lu: offset,
        loudness_range_lu: sb.loudness_range_lu - sa.loudness_range_lu,
        true_peak_db: sub(sa.true_peak_dbtp, sb.true_peak_dbtp),
        plr_db: sub(sa.plr_db, sb.plr_db),
        crest_factor_db: sub(sa.crest_factor_db, sb.crest_factor_db),
        correlation: sub(sa.correlation, sb.correlation),
        side_to_mid_db: sub(sa.side_to_mid_db, sb.side_to_mid_db),
        spectral_slope_db_per_oct: sub(sa.spectral_slope_db_per_oct, sb.spectral_slope_db_per_oct),
    };
    let mut notes = Vec::new();
    if !same_range {
        notes.push(
            "the two sides cover different stretches of the source: differences mix the \
             processing with the music"
                .to_string(),
        );
    }
    if offset.is_some_and(|o| o.abs() > 0.5) {
        notes.push(
            "loudness differs: judge balance by the matched figures, and listen at equal \
             loudness (louder reads as better)"
                .to_string(),
        );
    }
    Ok(Comparison {
        a,
        b,
        a_summary: sa,
        b_summary: sb,
        deltas,
        loudness_offset_db: offset,
        bands,
        octaves_matched_db,
        same_range,
        notes,
    })
}
