//! What the corpus remembers of each render, and how it is compared.
//!
//! Two layers:
//! - **metrics** (É3 report and RMS per time segment), compared within
//!   [`TOLERANCE_DB`] on every platform;
//! - a **hash** of the output samples, exact, stored per platform
//!   (`{os}-{arch}`): the maths library behind `sin`, `tan` or `powf`
//!   may differ in the last bit between systems, which moves samples by
//!   one ulp without changing anything audible. A platform with no hash
//!   yet is reported, not failed; `sonder-corpus --bless` records it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use mastering_renderer::{StereoAudio, measure};
use serde::{Deserialize, Serialize};

use crate::corpus::{CORPUS_VERSION, Case};

/// Largest accepted metric difference, dB (LU for loudness). Ten times
/// under the smallest change the corpus must catch (0.01 dB).
pub const TOLERANCE_DB: f64 = 1e-3;

/// Time segments of the RMS profile.
pub const SEGMENTS: usize = 8;

/// Key of this platform's hashes.
#[must_use]
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The expected-values file, `corpus/expected/corpus.json`.
#[must_use]
pub fn expected_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("corpus/expected/corpus.json")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub integrated_lufs: Option<f64>,
    pub loudness_range_lu: f64,
    pub max_momentary_lufs: Option<f64>,
    pub max_short_term_lufs: Option<f64>,
    pub true_peak_dbtp: [Option<f64>; 2],
    pub sample_peak_dbfs: [Option<f64>; 2],
    pub rms_dbfs: Option<f64>,
    pub crest_factor_db: Option<f64>,
    pub plr_db: Option<f64>,
    pub clipped_samples: u64,
    /// RMS of each channel over [`SEGMENTS`] equal parts, dBFS.
    pub segments_rms_dbfs: Vec<[Option<f64>; 2]>,
}

/// Measured fingerprint of one render.
#[derive(Debug, Clone, PartialEq)]
pub struct Fingerprint {
    pub metrics: Metrics,
    pub hash: String,
}

impl Fingerprint {
    #[must_use]
    pub fn of(audio: &StereoAudio, sample_rate: f64) -> Self {
        let r = measure(audio, sample_rate);
        let metrics = Metrics {
            integrated_lufs: r.integrated_lufs,
            loudness_range_lu: r.loudness_range_lu,
            max_momentary_lufs: r.max_momentary_lufs,
            max_short_term_lufs: r.max_short_term_lufs,
            true_peak_dbtp: r.true_peak_dbtp,
            sample_peak_dbfs: r.sample_peak_dbfs,
            rms_dbfs: r.rms_dbfs,
            crest_factor_db: r.crest_factor_db,
            plr_db: r.plr_db,
            clipped_samples: r.clipped_samples,
            segments_rms_dbfs: segments(audio),
        };
        Self {
            metrics,
            hash: hash(audio),
        }
    }
}

fn segments(audio: &StereoAudio) -> Vec<[Option<f64>; 2]> {
    let n = audio.frames();
    (0..SEGMENTS)
        .map(|k| {
            let (a, b) = (n * k / SEGMENTS, n * (k + 1) / SEGMENTS);
            let rms = |x: &[f32]| {
                if b == a {
                    return None;
                }
                let sum: f64 = x[a..b].iter().map(|v| f64::from(*v).powi(2)).sum();
                #[allow(clippy::cast_precision_loss)]
                let ms = sum / (b - a) as f64;
                (ms > 0.0).then(|| 10.0 * ms.log10())
            };
            [rms(&audio.left), rms(&audio.right)]
        })
        .collect()
}

/// FNV-1a 64 over the interleaved samples' bits (little endian).
#[must_use]
pub fn hash(audio: &StereoAudio) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for i in 0..audio.frames() {
        for x in [audio.left[i], audio.right[i]] {
            for byte in x.to_bits().to_le_bytes() {
                h ^= u64::from(byte);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    format!("fnv1a64:{h:016x}")
}

/// Expected values of one case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Expected {
    pub definition: String,
    pub metrics: Metrics,
    /// Output hash per platform.
    pub hashes: BTreeMap<String, String>,
}

/// The whole expected-values file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpectedFile {
    pub corpus_version: u32,
    pub cases: BTreeMap<String, Expected>,
}

impl ExpectedFile {
    /// # Errors
    /// Unreadable file or invalid JSON.
    pub fn load() -> Result<Self, String> {
        let path = expected_path();
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// # Errors
    /// Write failure.
    pub fn save(&self) -> Result<(), String> {
        let path = expected_path();
        let mut text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        text.push('\n');
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Differences between a measured fingerprint and the expected values
/// (empty: the metrics match).
#[must_use]
pub fn metric_differences(expected: &Metrics, got: &Metrics) -> Vec<String> {
    let mut out = Vec::new();
    let mut cmp = |name: String, e: Option<f64>, g: Option<f64>| match (e, g) {
        (None, None) => {}
        (Some(e), Some(g)) if (e - g).abs() <= TOLERANCE_DB => {}
        _ => out.push(format!("{name}: expected {e:?}, got {g:?}")),
    };
    cmp(
        "integrated_lufs".into(),
        expected.integrated_lufs,
        got.integrated_lufs,
    );
    cmp(
        "loudness_range_lu".into(),
        Some(expected.loudness_range_lu),
        Some(got.loudness_range_lu),
    );
    cmp(
        "max_momentary_lufs".into(),
        expected.max_momentary_lufs,
        got.max_momentary_lufs,
    );
    cmp(
        "max_short_term_lufs".into(),
        expected.max_short_term_lufs,
        got.max_short_term_lufs,
    );
    for ch in 0..2 {
        cmp(
            format!("true_peak_dbtp[{ch}]"),
            expected.true_peak_dbtp[ch],
            got.true_peak_dbtp[ch],
        );
        cmp(
            format!("sample_peak_dbfs[{ch}]"),
            expected.sample_peak_dbfs[ch],
            got.sample_peak_dbfs[ch],
        );
    }
    cmp("rms_dbfs".into(), expected.rms_dbfs, got.rms_dbfs);
    cmp(
        "crest_factor_db".into(),
        expected.crest_factor_db,
        got.crest_factor_db,
    );
    cmp("plr_db".into(), expected.plr_db, got.plr_db);
    if expected.segments_rms_dbfs.len() == got.segments_rms_dbfs.len() {
        for (k, (e, g)) in expected
            .segments_rms_dbfs
            .iter()
            .zip(&got.segments_rms_dbfs)
            .enumerate()
        {
            for ch in 0..2 {
                cmp(format!("segments_rms_dbfs[{k}][{ch}]"), e[ch], g[ch]);
            }
        }
    } else {
        out.push(format!(
            "segments: expected {}, got {}",
            expected.segments_rms_dbfs.len(),
            got.segments_rms_dbfs.len()
        ));
    }
    if expected.clipped_samples != got.clipped_samples {
        out.push(format!(
            "clipped_samples: expected {}, got {}",
            expected.clipped_samples, got.clipped_samples
        ));
    }
    out
}

/// Outcome of one case.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Pass,
    /// Metrics match, no hash recorded for this platform.
    PassNoHash,
    Fail(Vec<String>),
}

/// Compare `got` with `expected` for `platform`.
#[must_use]
pub fn check(
    case: &Case,
    expected: Option<&Expected>,
    got: &Fingerprint,
    platform: &str,
) -> Verdict {
    let Some(e) = expected else {
        return Verdict::Fail(vec!["no expected values (new case: bless it)".into()]);
    };
    let mut diffs = Vec::new();
    if e.definition != case.describe() {
        diffs.push(format!(
            "definition changed: expected `{}`, now `{}`",
            e.definition,
            case.describe()
        ));
    }
    diffs.extend(metric_differences(&e.metrics, &got.metrics));
    match e.hashes.get(platform) {
        Some(h) if *h != got.hash => {
            diffs.push(format!("samples changed: hash {} instead of {h}", got.hash));
        }
        Some(_) => {}
        None if diffs.is_empty() => return Verdict::PassNoHash,
        None => {}
    }
    if diffs.is_empty() {
        Verdict::Pass
    } else {
        Verdict::Fail(diffs)
    }
}

/// Render and fingerprint every case, on all cores. The order of the
/// result is the order of `cases`.
#[must_use]
pub fn fingerprint_all(cases: &[Case]) -> Vec<Fingerprint> {
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<Option<Fingerprint>> = vec![None; cases.len()];
    let results = std::sync::Mutex::new(&mut out);
    std::thread::scope(|s| {
        for _ in 0..threads.min(cases.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(case) = cases.get(i) else { break };
                    let fp = Fingerprint::of(&case.render(), case.sample_rate);
                    results.lock().expect("no panic while holding")[i] = Some(fp);
                }
            });
        }
    });
    out.into_iter()
        .map(|f| f.expect("every case rendered"))
        .collect()
}

/// Expected values from `fingerprints`, keeping what `old` already
/// holds when it still matches: unchanged metrics keep their stored
/// values and the other platforms' hashes; changed metrics, or a changed
/// hash on this platform, replace them and drop the other platforms'
/// hashes, which no longer apply.
#[must_use]
pub fn bless(
    old: Option<&ExpectedFile>,
    cases: &[Case],
    fingerprints: &[Fingerprint],
    platform: &str,
) -> ExpectedFile {
    let mut out = ExpectedFile {
        corpus_version: CORPUS_VERSION,
        cases: BTreeMap::new(),
    };
    for (case, fp) in cases.iter().zip(fingerprints) {
        let kept = old
            .filter(|o| o.corpus_version == CORPUS_VERSION)
            .and_then(|o| o.cases.get(&case.name))
            .filter(|e| {
                e.definition == case.describe()
                    && metric_differences(&e.metrics, &fp.metrics).is_empty()
            });
        let mut e = kept.cloned().unwrap_or_else(|| Expected {
            definition: case.describe(),
            metrics: fp.metrics.clone(),
            hashes: BTreeMap::new(),
        });
        // This platform's samples changed: so did the others'.
        if e.hashes.get(platform).is_some_and(|h| *h != fp.hash) {
            e.hashes.clear();
        }
        e.hashes.insert(platform.to_owned(), fp.hash.clone());
        out.cases.insert(case.name.clone(), e);
    }
    out
}
