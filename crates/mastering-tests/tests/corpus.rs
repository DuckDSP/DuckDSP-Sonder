//! É5 acceptance: the corpus matches its expected values, and a
//! deliberate 0.01 dB change of the output gain is caught.

use std::collections::HashSet;

use mastering_protocol::ParamId;
use mastering_tests::cases;
use mastering_tests::corpus::{self, CORPUS_VERSION, STATES};
use mastering_tests::fingerprint::{self, ExpectedFile, Fingerprint, Verdict};

#[test]
fn corpus_matches_expected() {
    let expected = ExpectedFile::load().expect("expected values");
    assert_eq!(
        expected.corpus_version, CORPUS_VERSION,
        "re-bless the corpus"
    );
    let all = cases();
    let platform = fingerprint::platform();
    let fps = fingerprint::fingerprint_all(&all);
    let mut failures = Vec::new();
    let mut unhashed = 0;
    for (case, fp) in all.iter().zip(&fps) {
        match fingerprint::check(case, expected.cases.get(&case.name), fp, &platform) {
            Verdict::Pass => {}
            Verdict::PassNoHash => unhashed += 1,
            Verdict::Fail(d) => failures.push(format!("{}:\n    {}", case.name, d.join("\n    "))),
        }
    }
    let names: HashSet<_> = all.iter().map(|c| c.name.as_str()).collect();
    for stale in expected
        .cases
        .keys()
        .filter(|k| !names.contains(k.as_str()))
    {
        failures.push(format!(
            "{stale}: expected values for a case that no longer exists"
        ));
    }
    if unhashed > 0 {
        println!("{unhashed} cases checked on metrics only: no {platform} hash recorded");
        // CI sets it: a platform it runs on must have every hash.
        assert!(
            std::env::var_os("SONDER_CORPUS_STRICT").is_none(),
            "SONDER_CORPUS_STRICT: {unhashed} cases without a {platform} hash"
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The acceptance criterion of É5: +0.01 dB of output gain fails the
/// metrics alone (whatever the platform), and the hash.
#[test]
fn deliberate_gain_change_is_caught() {
    let expected = ExpectedFile::load().expect("expected values");
    let platform = fingerprint::platform();
    for name in [
        "pink/phase1-reference",
        "sweep/eight-bands",
        "bursts/default",
    ] {
        let case = cases().into_iter().find(|c| c.name == name).unwrap();
        let mut state = corpus::state(&case.state);
        let gain = state.get(ParamId::OUTPUT_GAIN);
        state.set(ParamId::OUTPUT_GAIN, gain + 0.01);
        let got = Fingerprint::of(&case.render_with(&state), case.sample_rate);
        let e = &expected.cases[name];
        let diffs = fingerprint::metric_differences(&e.metrics, &got.metrics);
        assert!(
            !diffs.is_empty(),
            "{name}: +0.01 dB not seen by the metrics"
        );
        assert!(
            matches!(
                fingerprint::check(&case, Some(e), &got, &platform),
                Verdict::Fail(_)
            ),
            "{name}"
        );
        assert!(
            !e.hashes.values().any(|h| *h == got.hash),
            "{name}: the hash did not change"
        );
    }
}

#[test]
fn cases_are_well_formed() {
    let all = cases();
    let mut names = HashSet::new();
    for c in &all {
        assert!(names.insert(c.name.clone()), "duplicate case {}", c.name);
        let _ = corpus::state(&c.state); // panics on a broken state
        let _ = c.options(); // panics on a broken automation key
        assert!(c.frames > 0);
    }
    for (name, _) in STATES {
        assert!(
            all.iter().any(|c| c.state.starts_with(name)),
            "state {name} is not used"
        );
    }
}

#[test]
fn signals_are_deterministic() {
    for c in cases().iter().filter(|c| c.frames <= 192_000) {
        let a = c.input();
        assert_eq!(a.frames(), c.frames, "{}", c.name);
        assert_eq!(a, c.input(), "{}", c.name);
        assert!(
            a.left
                .iter()
                .chain(&a.right)
                .all(|x| x.is_finite() && x.abs() <= 1.0),
            "{}",
            c.name
        );
    }
}

/// A few signals checked for what their name promises.
#[test]
fn signals_are_what_they_claim() {
    use mastering_renderer::measure;
    use mastering_tests::signals::Signal;
    let sr = 48_000.0;

    let isp = measure(
        &Signal::InterSamplePeak { peak_dbfs: -0.5 }.generate(sr, 48_000),
        sr,
    );
    let sp = isp.max_sample_peak_dbfs.unwrap();
    let tp = isp.max_true_peak_dbtp.unwrap();
    assert!((sp + 0.5).abs() < 1e-3, "sample peak {sp}");
    assert!(
        (tp - sp - 3.01).abs() < 0.1,
        "true peak {tp} vs sample peak {sp}"
    );

    let left = Signal::LeftOnly { peak_dbfs: -6.0 }.generate(sr, 4800);
    assert!(left.right.iter().all(|x| *x == 0.0));

    let anti = Signal::AntiPhase { peak_dbfs: -6.0 }.generate(sr, 4800);
    assert!(anti.left.iter().zip(&anti.right).all(|(l, r)| *l == -*r));

    // Pink: about -3 dB per octave, so equal power per octave. Compare
    // the power of two one-pole-filtered bands crudely through the
    // difference signal (a first-order high-pass) at two rates: white
    // noise would gain 3 dB more than pink between them.
    let pink = Signal::Pink { peak_dbfs: -6.0 }.generate(sr, 480_000);
    let white = Signal::White { peak_dbfs: -6.0 }.generate(sr, 480_000);
    let hf_ratio = |x: &[f32]| {
        let total: f64 = x.iter().map(|v| f64::from(*v).powi(2)).sum();
        let diff: f64 = x.windows(2).map(|w| f64::from(w[1] - w[0]).powi(2)).sum();
        10.0 * (diff / total).log10()
    };
    let (p, w) = (hf_ratio(&pink.left), hf_ratio(&white.left));
    assert!(w - p > 6.0, "pink {p:.1} dB vs white {w:.1} dB of high end");

    let bursts = measure(
        &Signal::Bursts { peak_dbfs: -3.0 }.generate(sr, 384_000),
        sr,
    );
    assert!(
        bursts.loudness_range_lu > 5.0,
        "LRA {}",
        bursts.loudness_range_lu
    );
}

#[test]
fn bless_keeps_matching_values_and_drops_stale_hashes() {
    let all: Vec<_> = cases()
        .into_iter()
        .filter(|c| c.name == "silence/default" || c.name == "sine-997/default")
        .collect();
    let fps = fingerprint::fingerprint_all(&all);
    let first = fingerprint::bless(None, &all, &fps, "os-a");
    let second = fingerprint::bless(Some(&first), &all, &fps, "os-b");
    for c in &all {
        assert_eq!(second.cases[&c.name].hashes.len(), 2, "{}", c.name);
    }
    // A change of samples on os-a drops os-b's hash.
    let mut changed = fps.clone();
    changed[1].hash = "fnv1a64:0".into();
    let third = fingerprint::bless(Some(&second), &all, &changed, "os-a");
    assert_eq!(third.cases[&all[1].name].hashes.len(), 1);
    assert_eq!(third.cases[&all[0].name].hashes.len(), 2);
    // Changed metrics replace the stored ones.
    let mut louder = fps.clone();
    let sine = all
        .iter()
        .position(|c| c.name == "sine-997/default")
        .unwrap();
    louder[sine].metrics.rms_dbfs = louder[sine].metrics.rms_dbfs.map(|x| x + 0.01);
    let fourth = fingerprint::bless(Some(&second), &all, &louder, "os-b");
    assert_eq!(fourth.cases[&all[sine].name].metrics, louder[sine].metrics);
    assert_eq!(fourth.cases[&all[sine].name].hashes.len(), 1);
}

/// Relations the expected values must keep, whatever the platform: a
/// neutral chain and the global bypass return the input unchanged, and
/// the block size does not change a sample.
#[test]
fn expected_values_keep_the_invariants() {
    let expected = ExpectedFile::load().expect("expected values");
    let hashes = |name: &str| expected.cases[name].hashes.clone();
    let pink = cases()
        .into_iter()
        .find(|c| c.name == "pink/default")
        .unwrap();
    let input = fingerprint::hash(&pink.input());
    for name in ["pink/default", "pink/global-bypass"] {
        assert!(
            hashes(name).values().all(|h| *h == input),
            "{name} is not the input"
        );
    }
    for block in ["pink/eight-bands/block-37", "pink/eight-bands/block-4096"] {
        assert_eq!(hashes(block), hashes("pink/eight-bands"), "{block}");
    }
}

/// Reading and rewriting the expected values changes nothing: a bless
/// on another platform must not move stored metrics by an ulp (serde_json
/// parses floats exactly only with `float_roundtrip`).
#[test]
fn expected_file_round_trips_exactly() {
    let text = std::fs::read_to_string(fingerprint::expected_path()).unwrap();
    let parsed: ExpectedFile = serde_json::from_str(&text).unwrap();
    let mut again = serde_json::to_string_pretty(&parsed).unwrap();
    again.push('\n');
    assert!(again == text, "corpus.json does not round-trip");
}

/// É7 acceptance: every corpus case through a running limiter stays
/// under its ceiling, measured on the rendered output with the É3 meter
/// (4×).
#[test]
fn limiter_cases_hold_their_ceiling() {
    use mastering_protocol::LimiterSettings;

    let mut checked = 0;
    for case in cases() {
        let s = corpus::state(&case.state);
        let lim = LimiterSettings::from_state(&s);
        if lim.bypass || !case.automation.is_empty() || case.block_size == 1 {
            continue;
        }
        let r = mastering_renderer::measure(&case.render(), case.sample_rate);
        if let Some(tp) = r.max_true_peak_dbtp {
            assert!(
                tp <= lim.ceiling_db,
                "{}: {tp} dBTP > {} dB",
                case.name,
                lim.ceiling_db
            );
        }
        checked += 1;
    }
    assert!(checked >= 40, "{checked} cases");
}
