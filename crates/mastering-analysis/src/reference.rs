//! Comparison of a source with one or several reference tracks (phase 4
//! É11, cahier §5.1 « analyse de référence »).
//!
//! Every spectral figure is taken **at equal loudness**: each reference
//! is brought to the source's integrated loudness before its spectrum,
//! bands and sections are compared, so a reference 6 dB louder with the
//! same balance shows no spectral difference. Deltas are `reference −
//! source`: positive means the reference has more. With several
//! references, a delta is their mean and `spread_db` the distance
//! between the lowest and highest: a wide spread says the references
//! disagree, and the mean means little there.
//!
//! A reference describes a choice someone made on other music; it is
//! not a target (the guide says so too).

use crate::full::AnalysisReport;

/// Differences of the level figures (raw, not matched).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct LevelDeltas {
    pub integrated_lu: Option<f64>,
    pub loudness_range_lu: Option<f64>,
    pub plr_db: Option<f64>,
    pub crest_factor_db: Option<f64>,
    pub true_peak_db: Option<f64>,
}

/// A delta averaged over the references.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Delta {
    /// Mean of `reference − source`; `None` if no reference has a value.
    pub mean: Option<f64>,
    /// Highest minus lowest (0 with one reference).
    pub spread: Option<f64>,
}

/// A 1/6-octave band of the spectrum.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SpectrumDelta {
    pub freq_hz: f64,
    /// At equal loudness, dB.
    pub delta_db: Delta,
}

/// One of the five fixed bands, or a correlation band.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct NamedDelta {
    pub name: &'static str,
    pub delta: Delta,
}

/// Stereo image.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct StereoDeltas {
    pub correlation: Delta,
    pub band_correlation: Vec<NamedDelta>,
    pub side_to_mid_db: Delta,
    pub mono_loss_lu: Delta,
}

/// Evolution over time: sections relative to each file's own
/// integrated loudness.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SectionDeltas {
    /// Loudest section minus integrated loudness, LU.
    pub loudest_lu: Delta,
    /// Quietest section minus integrated loudness, LU.
    pub quietest_lu: Delta,
}

/// Figures of one reference.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ReferenceSummary {
    pub integrated_lufs: Option<f64>,
    /// Gain taken off this reference for the matched figures, dB.
    pub loudness_offset_db: Option<f64>,
    pub duration_s: f64,
}

/// Result of [`compare_reference`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ReferenceComparison {
    pub references: Vec<ReferenceSummary>,
    /// Mean of the references' level deltas.
    pub levels: LevelDeltas,
    pub spectrum: Vec<SpectrumDelta>,
    pub bands: Vec<NamedDelta>,
    pub stereo: StereoDeltas,
    pub sections: SectionDeltas,
}

fn sub(src: Option<f64>, rf: Option<f64>) -> Option<f64> {
    src.zip(rf).map(|(s, r)| r - s)
}

fn delta(values: impl Iterator<Item = Option<f64>>) -> Delta {
    let v: Vec<f64> = values.flatten().collect();
    if v.is_empty() {
        return Delta {
            mean: None,
            spread: None,
        };
    }
    #[allow(clippy::cast_precision_loss)]
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    Delta {
        mean: Some(mean),
        spread: Some(hi - lo),
    }
}

/// Loudest and quietest section relative to the integrated loudness.
fn section_extremes(r: &AnalysisReport) -> (Option<f64>, Option<f64>) {
    let Some(i) = r.levels.integrated_lufs else {
        return (None, None);
    };
    let v: Vec<f64> = r.sections.iter().filter_map(|s| s.loudness_lufs).collect();
    if v.is_empty() {
        return (None, None);
    }
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    (Some(hi - i), Some(lo - i))
}

/// Compare `source` with `refs` (see the module). The spectrum is
/// compared band by band where both have the band: files at different
/// rates share the bands below the lower 0.45 fs.
#[must_use]
pub fn compare_reference(source: &AnalysisReport, refs: &[AnalysisReport]) -> ReferenceComparison {
    let s = source;
    let offsets: Vec<Option<f64>> = refs
        .iter()
        .map(|r| sub(s.levels.integrated_lufs, r.levels.integrated_lufs))
        .collect();
    // A matched delta: the raw dB difference minus the loudness offset.
    let matched = |raw: Option<f64>, o: Option<f64>| raw.zip(o).map(|(d, o)| d - o);
    let over = |f: &dyn Fn(&AnalysisReport, Option<f64>) -> Option<f64>| {
        delta(refs.iter().zip(&offsets).map(|(r, &o)| f(r, o)))
    };
    let l = &s.levels;
    let mean = |f: &dyn Fn(&AnalysisReport) -> Option<f64>| over(&|r, _| f(r)).mean;
    let levels = LevelDeltas {
        integrated_lu: mean(&|r| sub(l.integrated_lufs, r.levels.integrated_lufs)),
        loudness_range_lu: mean(&|r| {
            (l.integrated_lufs.is_some() && r.levels.integrated_lufs.is_some())
                .then_some(r.levels.loudness_range_lu - l.loudness_range_lu)
        }),
        plr_db: mean(&|r| sub(l.plr_db, r.levels.plr_db)),
        crest_factor_db: mean(&|r| sub(l.crest_factor_db, r.levels.crest_factor_db)),
        true_peak_db: mean(&|r| sub(l.max_true_peak_dbtp, r.levels.max_true_peak_dbtp)),
    };
    let spectrum = s
        .spectrum
        .freqs_hz
        .iter()
        .enumerate()
        .map(|(i, &f)| SpectrumDelta {
            freq_hz: f,
            delta_db: over(&|r, o| {
                matched(
                    sub(
                        s.spectrum.level_db[i],
                        r.spectrum.level_db.get(i).copied().flatten(),
                    ),
                    o,
                )
            }),
        })
        .collect();
    let bands = s
        .bands
        .iter()
        .enumerate()
        .map(|(i, b)| NamedDelta {
            name: b.name,
            delta: over(&|r, o| matched(sub(b.level_db, r.bands[i].level_db), o)),
        })
        .collect();
    let st = &s.stereo;
    let stereo = StereoDeltas {
        correlation: over(&|r, _| sub(st.correlation, r.stereo.correlation)),
        band_correlation: st
            .band_correlation
            .iter()
            .enumerate()
            .map(|(i, b)| NamedDelta {
                name: b.name,
                delta: over(&|r, _| sub(b.correlation, r.stereo.band_correlation[i].correlation)),
            })
            .collect(),
        side_to_mid_db: over(&|r, _| sub(st.side_to_mid_db, r.stereo.side_to_mid_db)),
        mono_loss_lu: over(&|r, _| sub(st.mono_loss_lu, r.stereo.mono_loss_lu)),
    };
    let (s_hi, s_lo) = section_extremes(s);
    let sections = SectionDeltas {
        loudest_lu: over(&|r, _| sub(s_hi, section_extremes(r).0)),
        quietest_lu: over(&|r, _| sub(s_lo, section_extremes(r).1)),
    };
    let references = refs
        .iter()
        .zip(&offsets)
        .map(|(r, &o)| ReferenceSummary {
            integrated_lufs: r.levels.integrated_lufs,
            loudness_offset_db: o,
            duration_s: r.levels.duration_s,
        })
        .collect();
    ReferenceComparison {
        references,
        levels,
        spectrum,
        bands,
        stereo,
        sections,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::full::analyze;

    fn noise(len: usize, gain: f32, seed: u32) -> (Vec<f32>, Vec<f32>) {
        let mut x = seed;
        let mut next = || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            #[allow(clippy::cast_precision_loss)]
            let v = (x >> 8) as f32 / (1u32 << 24) as f32;
            (v - 0.5) * gain
        };
        let l: Vec<f32> = (0..len).map(|_| next()).collect();
        let r: Vec<f32> = l.iter().map(|v| v * 0.8 + next() * 0.3).collect();
        (l, r)
    }

    fn all_near_zero(c: &ReferenceComparison) {
        let z = |d: &Delta| d.mean.is_none_or(|m| m.abs() < 1e-9);
        assert!(c.spectrum.iter().all(|d| z(&d.delta_db)));
        assert!(c.bands.iter().all(|d| z(&d.delta)));
        assert!(z(&c.stereo.correlation) && z(&c.stereo.side_to_mid_db));
        assert!(z(&c.sections.loudest_lu) && z(&c.sections.quietest_lu));
    }

    #[test]
    fn a_reference_equal_to_the_source_has_no_delta() {
        let (l, r) = noise(48_000 * 7, 0.5, 1);
        let a = analyze(&l, &r, 48_000.0);
        let c = compare_reference(&a, &[a.clone(), a.clone()]);
        all_near_zero(&c);
        assert_eq!(c.levels.integrated_lu, Some(0.0));
        assert_eq!(c.levels.plr_db, Some(0.0));
        assert_eq!(c.levels.loudness_range_lu, Some(0.0));
        assert!(c.spectrum.iter().all(|d| d.delta_db.spread == Some(0.0)));
    }

    #[test]
    fn a_louder_copy_differs_only_in_level() {
        let (l, r) = noise(48_000 * 7, 0.25, 2);
        let g = 10f32.powf(6.0 / 20.0);
        let (l2, r2): (Vec<f32>, Vec<f32>) = (
            l.iter().map(|v| v * g).collect(),
            r.iter().map(|v| v * g).collect(),
        );
        let a = analyze(&l, &r, 48_000.0);
        let b = analyze(&l2, &r2, 48_000.0);
        let c = compare_reference(&a, &[b]);
        let i = c.levels.integrated_lu.unwrap();
        assert!((i - 6.0).abs() < 0.01, "{i}");
        for d in &c.spectrum {
            assert!(d.delta_db.mean.unwrap().abs() < 1e-3, "{d:?}");
        }
        for d in &c.bands {
            assert!(d.delta.mean.unwrap().abs() < 1e-3, "{d:?}");
        }
        assert!(c.stereo.correlation.mean.unwrap().abs() < 1e-6);
        assert!(c.sections.loudest_lu.mean.unwrap().abs() < 1e-3);
        assert!(c.levels.plr_db.unwrap().abs() < 0.05);
    }

    #[test]
    fn the_mean_and_spread_follow_the_references() {
        let (l, r) = noise(48_000 * 4, 0.25, 3);
        let a = analyze(&l, &r, 48_000.0);
        // A dull reference: one-pole low pass.
        let lp = |x: &[f32]| {
            let mut y = 0.0f32;
            x.iter()
                .map(|v| {
                    y += 0.2 * (v - y);
                    y
                })
                .collect::<Vec<f32>>()
        };
        let dull = analyze(&lp(&l), &lp(&r), 48_000.0);
        let c = compare_reference(&a, &[a.clone(), dull]);
        let high = c.bands.iter().find(|b| b.name == "high").unwrap();
        // Half of a negative delta, and a spread as large as it.
        let m = high.delta.mean.unwrap();
        assert!(m < -1.0, "{m}");
        assert!((high.delta.spread.unwrap() + 2.0 * m).abs() < 1e-9);
    }
}
