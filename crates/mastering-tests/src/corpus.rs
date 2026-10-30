//! The corpus: which signal goes through which settings, at which rate.
//!
//! Adding, removing or changing a case changes the corpus: bump
//! [`CORPUS_VERSION`] when the change is not just an addition, and
//! re-bless the expected values (`sonder-corpus --bless`).

use mastering_protocol::{ChainOrder, EngineState, LEGACY_CHAIN_ORDER, ParamId};
use mastering_renderer::{AutomationPoint, RenderOptions, StereoAudio, render};

use crate::signals::Signal;

/// Version of the corpus definition, stored with the expected values.
pub const CORPUS_VERSION: u32 = 1;

/// Length of most cases: long enough for a few short-term (3 s)
/// loudness windows.
const SECONDS: f64 = 4.0;

/// Reference states, versioned in `corpus/states/`.
pub const STATES: &[(&str, &str)] = &[
    (
        "phase1-reference",
        include_str!("../corpus/states/phase1-reference.json"),
    ),
    (
        "eight-bands",
        include_str!("../corpus/states/eight-bands.json"),
    ),
    (
        "eq-extreme",
        include_str!("../corpus/states/eq-extreme.json"),
    ),
    ("comp-glue", include_str!("../corpus/states/comp-glue.json")),
    ("comp-hard", include_str!("../corpus/states/comp-hard.json")),
    (
        "comp-parallel",
        include_str!("../corpus/states/comp-parallel.json"),
    ),
    ("eq-comp", include_str!("../corpus/states/eq-comp.json")),
    ("limiter", include_str!("../corpus/states/limiter.json")),
    (
        "limiter-hot",
        include_str!("../corpus/states/limiter-hot.json"),
    ),
    (
        "limiter-8x",
        include_str!("../corpus/states/limiter-8x.json"),
    ),
    (
        "master-chain",
        include_str!("../corpus/states/master-chain.json"),
    ),
    ("eq-ms", include_str!("../corpus/states/eq-ms.json")),
    ("dyneq", include_str!("../corpus/states/dyneq.json")),
    ("multiband", include_str!("../corpus/states/multiband.json")),
    ("imager", include_str!("../corpus/states/imager.json")),
    ("exciter", include_str!("../corpus/states/exciter.json")),
];

/// A named state: `"default"` or one of [`STATES`], optionally followed
/// by `+key=value` overrides (`"phase1-reference+eq.bypass=1"`).
///
/// # Panics
/// Unknown state or key, invalid JSON: a broken corpus definition.
#[must_use]
pub fn state(spec: &str) -> EngineState {
    let mut parts = spec.split('+');
    let name = parts.next().unwrap_or_default();
    let mut s = if name == "default" {
        EngineState::default()
    } else {
        let json = STATES
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("unknown corpus state {name}"))
            .1;
        let loaded = EngineState::from_json(json).expect("corpus state JSON");
        assert!(
            loaded.unknown_keys.is_empty() && loaded.adjusted_keys.is_empty(),
            "corpus state {name}: unknown {:?}, adjusted {:?}",
            loaded.unknown_keys,
            loaded.adjusted_keys
        );
        loaded.state
    };
    for o in parts {
        let (key, value) = o.split_once('=').expect("override key=value");
        let value: f64 = value.parse().expect("override value");
        for (id, v) in resolve_key(key, value) {
            s.set(id, v);
        }
    }
    s
}

/// The parameters a corpus key sets. The definitions predate schema 4
/// and use `chain.order`, retired since (ADR 0006 §3.1); it is read as
/// the v3 → v4 migration reads it, so the cases keep their definition
/// and their expected audio.
fn resolve_key(key: &str, value: f64) -> Vec<(ParamId, f64)> {
    if key == LEGACY_CHAIN_ORDER.key {
        let order = ChainOrder::from_plain(LEGACY_CHAIN_ORDER.kind.sanitize(value));
        return order
            .slots()
            .iter()
            .enumerate()
            .map(|(slot, m)| (ParamId::chain_slot(slot), f64::from(*m as u8)))
            .collect();
    }
    let id = ParamId::from_key(key).unwrap_or_else(|| panic!("unknown key {key}"));
    vec![(id, value)]
}

/// One rendering of the corpus.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    /// Stable name, the key of the expected values.
    pub name: String,
    pub signal: Signal,
    /// See [`state`].
    pub state: String,
    pub sample_rate: f64,
    pub frames: usize,
    pub block_size: usize,
    /// `(frame, key, plain value)`.
    pub automation: Vec<(u64, &'static str, f64)>,
}

impl Case {
    fn new(name: &str, signal: Signal, state: &str) -> Self {
        Self {
            name: name.to_owned(),
            signal,
            state: state.to_owned(),
            sample_rate: 48_000.0,
            frames: frames(48_000.0, SECONDS),
            block_size: 512,
            automation: Vec::new(),
        }
    }

    fn at(mut self, sample_rate: f64) -> Self {
        self.sample_rate = sample_rate;
        self.frames = frames(sample_rate, SECONDS);
        self
    }

    /// The input signal.
    #[must_use]
    pub fn input(&self) -> StereoAudio {
        self.signal.generate(self.sample_rate, self.frames)
    }

    /// The render options of the case.
    ///
    /// # Panics
    /// Unknown automation key.
    #[must_use]
    pub fn options(&self) -> RenderOptions {
        RenderOptions {
            block_size: self.block_size,
            automation: self
                .automation
                .iter()
                .flat_map(|&(frame, key, plain)| {
                    resolve_key(key, plain)
                        .into_iter()
                        .map(move |(id, plain)| AutomationPoint { frame, id, plain })
                })
                .collect(),
            ..RenderOptions::default()
        }
    }

    /// Render the case through `state` (normally [`state`]`(&self.state)`;
    /// tests pass a modified one).
    #[must_use]
    pub fn render_with(&self, state: &EngineState) -> StereoAudio {
        render(&self.input(), self.sample_rate, state, &self.options())
    }

    #[must_use]
    pub fn render(&self) -> StereoAudio {
        self.render_with(&state(&self.state))
    }

    /// Human-readable definition, stored next to the expected values so
    /// a change of definition shows in review.
    #[must_use]
    pub fn describe(&self) -> String {
        let mut s = format!(
            "{} | {} | {} Hz | {} frames | block {}",
            self.signal.describe(),
            self.state,
            self.sample_rate,
            self.frames,
            self.block_size
        );
        for (frame, key, v) in &self.automation {
            s.push_str(&format!(" | @{frame} {key}={v}"));
        }
        s
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn frames(sample_rate: f64, seconds: f64) -> usize {
    (sample_rate * seconds).round() as usize
}

/// Every case, in a fixed order with unique names.
#[must_use]
pub fn cases() -> Vec<Case> {
    let signals: [(&str, Signal); 16] = [
        ("white", Signal::White { peak_dbfs: -12.0 }),
        ("pink", Signal::Pink { peak_dbfs: -6.0 }),
        (
            "sine-997",
            Signal::Sine {
                freq_hz: 997.0,
                peak_dbfs: -6.0,
            },
        ),
        (
            "sine-50",
            Signal::Sine {
                freq_hz: 50.0,
                peak_dbfs: -6.0,
            },
        ),
        (
            "sine-10k",
            Signal::Sine {
                freq_hz: 10_000.0,
                peak_dbfs: -6.0,
            },
        ),
        (
            "sweep",
            Signal::Sweep {
                from_hz: 20.0,
                to_hz: 20_000.0,
                peak_dbfs: -6.0,
            },
        ),
        ("multitone", Signal::Multitone { peak_dbfs: -3.0 }),
        (
            "impulses",
            Signal::Impulses {
                period_s: 0.25,
                peak_dbfs: -1.0,
            },
        ),
        ("bursts", Signal::Bursts { peak_dbfs: -3.0 }),
        ("left-only", Signal::LeftOnly { peak_dbfs: -6.0 }),
        ("anti-phase", Signal::AntiPhase { peak_dbfs: -6.0 }),
        ("isp", Signal::InterSamplePeak { peak_dbfs: -0.5 }),
        (
            "square-100",
            Signal::Square {
                freq_hz: 100.0,
                peak_dbfs: -12.0,
            },
        ),
        ("loud-master", Signal::LoudMaster { peak_dbfs: -0.3 }),
        ("quiet", Signal::Pink { peak_dbfs: -70.0 }),
        ("silence", Signal::Silence),
    ];

    let mut out = Vec::new();
    for state in ["default", "phase1-reference", "eight-bands"] {
        for (sig_name, signal) in signals {
            out.push(Case::new(&format!("{sig_name}/{state}"), signal, state));
        }
    }

    let pink = signals[1].1;
    let sweep = signals[5].1;
    let master = signals[13].1;
    let mut more = vec![
        Case::new("pink/eq-extreme", pink, "eq-extreme"),
        Case::new("sweep/eq-extreme", sweep, "eq-extreme"),
        Case::new("loud-master/hot-output", master, "default+output.gain_db=6"),
        Case::new(
            "loud-master/phase1-hot",
            master,
            "phase1-reference+output.gain_db=6",
        ),
        Case::new(
            "pink/global-bypass",
            pink,
            "eight-bands+global.bypass=1+global.bypass_match=0",
        ),
        Case::new("pink/eq-bypass", pink, "eight-bands+eq.bypass=1"),
        Case::new("pink/phase1-reference@44100", pink, "phase1-reference").at(44_100.0),
        Case::new("pink/phase1-reference@96000", pink, "phase1-reference").at(96_000.0),
        Case::new("sweep/eight-bands@44100", sweep, "eight-bands").at(44_100.0),
        Case::new("sweep/eight-bands@96000", sweep, "eight-bands").at(96_000.0),
        Case::new("sweep/eq-extreme@96000", sweep, "eq-extreme").at(96_000.0),
    ];
    for block in [1, 37, 4096] {
        let mut c = Case::new(
            &format!("pink/eight-bands/block-{block}"),
            pink,
            "eight-bands",
        );
        c.block_size = block;
        // Block 1 is slow: keep it short.
        if block == 1 {
            c.frames = 48_000;
        }
        more.push(c);
    }

    // Parameter changes during the render: gain steps (ramped), a band
    // switched off and on, the EQ and the whole chain bypassed.
    let mut automation = Case::new("pink/automation", pink, "eight-bands+global.bypass_match=0");
    automation.automation = vec![
        (24_000, "output.gain_db", -6.0),
        (48_123, "eq.band5.enabled", 0.0),
        (72_000, "eq.band3.gain_db", 6.0),
        (96_001, "eq.bypass", 1.0),
        (120_000, "eq.bypass", 0.0),
        (144_000, "global.bypass", 1.0),
        (168_000, "global.bypass", 0.0),
    ];
    more.push(automation);

    // Phase 1 host validation (docs/phase1-logic-checklist.md): 12 s of
    // white noise at -12 dBFS through the reference settings, static and
    // with band 2 switched off at bar 3 beat 2 (frame 216000). Logic's
    // bounces matched these renders within -90 dBFS.
    let white = signals[0].1;
    let mut p1 = Case::new("phase1/static", white, "phase1-reference");
    p1.frames = 576_000;
    let mut p1a = p1.clone();
    p1a.name = "phase1/automation".into();
    p1a.automation = vec![(216_000, "eq.band2.enabled", 0.0)];
    more.push(p1);
    more.push(p1a);

    out.extend(more);
    out.extend(compressor_cases(&signals));
    out.extend(limiter_cases(&signals));
    out.extend(phase4_cases(&signals));
    out
}

/// Compressor cases (É6). Every signal through the glue and the hard
/// settings, a few through the others; both orders of the pair; the
/// compressor switched on and off, and the order changed, while running.
fn compressor_cases(signals: &[(&str, Signal)]) -> Vec<Case> {
    let mut out = Vec::new();
    for state in ["comp-glue", "comp-hard"] {
        for (sig_name, signal) in signals {
            out.push(Case::new(&format!("{sig_name}/{state}"), *signal, state));
        }
    }
    let by_name = |n: &str| signals.iter().find(|(s, _)| *s == n).expect("signal").1;
    for sig in [
        "pink",
        "bursts",
        "loud-master",
        "left-only",
        "anti-phase",
        "sine-50",
    ] {
        out.push(Case::new(
            &format!("{sig}/comp-parallel"),
            by_name(sig),
            "comp-parallel",
        ));
    }
    for sig in ["pink", "bursts", "sweep", "loud-master"] {
        out.push(Case::new(
            &format!("{sig}/eq-comp"),
            by_name(sig),
            "eq-comp",
        ));
        out.push(Case::new(
            &format!("{sig}/comp-eq"),
            by_name(sig),
            "eq-comp+chain.order=1",
        ));
    }
    let pink = by_name("pink");
    out.push(Case::new("pink/eq-comp@44100", pink, "eq-comp").at(44_100.0));
    out.push(Case::new("pink/eq-comp@96000", pink, "eq-comp").at(96_000.0));
    for block in [1, 37, 4096] {
        let mut c = Case::new(&format!("pink/eq-comp/block-{block}"), pink, "eq-comp");
        c.block_size = block;
        if block == 1 {
            c.frames = 48_000;
        }
        out.push(c);
    }
    let mut automation = Case::new("bursts/comp-automation", by_name("bursts"), "eq-comp");
    automation.automation = vec![
        (24_000, "comp.bypass", 1.0),
        (48_123, "comp.bypass", 0.0),
        (72_000, "chain.order", 1.0),
        (96_001, "comp.ratio", 8.0),
        (110_000, "comp.detection", 0.0),
        (120_000, "comp.sc_hpf_on", 0.0),
        (144_000, "chain.order", 0.0),
        (150_000, "comp.mix", 30.0),
        (168_000, "comp.stereo_link", 0.0),
    ];
    out.push(automation);
    out
}

/// Limiter cases (É7). Every signal through the default and the hot
/// settings, the loud ones through 8× detection and the whole chain; the
/// rates 44.1 to 192 kHz; block sizes; the limiter switched and changed
/// while running, with the output gain pushed up (capped, option B).
fn limiter_cases(signals: &[(&str, Signal)]) -> Vec<Case> {
    let mut out = Vec::new();
    for state in ["limiter", "limiter-hot"] {
        for (sig_name, signal) in signals {
            out.push(Case::new(&format!("{sig_name}/{state}"), *signal, state));
        }
    }
    let by_name = |n: &str| signals.iter().find(|(s, _)| *s == n).expect("signal").1;
    for sig in [
        "isp",
        "sine-10k",
        "bursts",
        "impulses",
        "square-100",
        "loud-master",
        "white",
    ] {
        out.push(Case::new(
            &format!("{sig}/limiter-8x"),
            by_name(sig),
            "limiter-8x",
        ));
    }
    for sig in ["pink", "bursts", "sweep", "loud-master", "multitone"] {
        out.push(Case::new(
            &format!("{sig}/master-chain"),
            by_name(sig),
            "master-chain",
        ));
    }
    let master = by_name("loud-master");
    for rate in [44_100.0, 96_000.0, 192_000.0] {
        out.push(
            Case::new(
                &format!("loud-master/limiter-hot@{rate}"),
                master,
                "limiter-hot",
            )
            .at(rate),
        );
    }
    out.push(Case::new("isp/limiter-hot@44100", by_name("isp"), "limiter-hot").at(44_100.0));
    for block in [1, 37, 4096] {
        let mut c = Case::new(
            &format!("loud-master/master-chain/block-{block}"),
            master,
            "master-chain",
        );
        c.block_size = block;
        if block == 1 {
            c.frames = 48_000;
        }
        out.push(c);
    }
    let mut automation = Case::new(
        "loud-master/limiter-automation",
        master,
        "master-chain+global.bypass_match=0",
    );
    automation.automation = vec![
        (24_000, "limiter.bypass", 1.0),
        (48_123, "limiter.bypass", 0.0),
        (72_000, "limiter.ceiling_db", -3.0),
        (96_001, "limiter.tp_oversampling", 1.0),
        (110_000, "limiter.input_db", 12.0),
        (120_000, "output.gain_db", 6.0),
        (144_000, "limiter.release_ms", 10.0),
        (150_000, "limiter.auto_release", 0.0),
        (168_000, "global.bypass", 1.0),
        (180_000, "global.bypass", 0.0),
    ];
    out.push(automation);
    out
}

/// Phase 4 cases (ADR 0006). É2: mid/side EQ bands (side low cut and
/// high shelf, stereo low shelf, mid bell) on stereo signals, a mono and
/// an anti-phase one (where mid and side bands must do nothing), and
/// band channels changed while running.
fn phase4_cases(signals: &[(&str, Signal)]) -> Vec<Case> {
    let by_name = |n: &str| signals.iter().find(|(s, _)| *s == n).expect("signal").1;
    let mut out = Vec::new();
    for sig in ["pink", "loud-master", "sweep", "left-only", "anti-phase"] {
        out.push(Case::new(&format!("{sig}/eq-ms"), by_name(sig), "eq-ms"));
    }
    out.push(Case::new("pink/eq-ms@96000", by_name("pink"), "eq-ms").at(96_000.0));
    let mut automation = Case::new(
        "loud-master/eq-ms-automation",
        by_name("loud-master"),
        "eq-ms",
    );
    automation.automation = vec![
        (24_000, "eq.band3.channel", 0.0),
        (48_123, "eq.band3.channel", 2.0),
        (72_000, "eq.band1.channel", 0.0),
        (96_001, "eq.band4.channel", 1.0),
        (120_000, "eq.band1.channel", 2.0),
    ];
    out.push(automation);
    // Dynamic EQ (É3).
    for sig in ["pink", "loud-master", "sweep", "left-only", "anti-phase"] {
        out.push(Case::new(&format!("{sig}/dyneq"), by_name(sig), "dyneq"));
    }
    out.push(Case::new("loud-master/dyneq@44100", by_name("loud-master"), "dyneq").at(44_100.0));
    let mut automation = Case::new(
        "loud-master/dyneq-automation",
        by_name("loud-master"),
        "dyneq",
    );
    automation.automation = vec![
        (12_000, "dyneq.band1.threshold_db", -40.0),
        (30_000, "dyneq.band2.mode", 1.0),
        (48_123, "dyneq.band3.type", 2.0),
        (60_000, "dyneq.bypass", 1.0),
        (72_000, "dyneq.bypass", 0.0),
        (84_000, "dyneq.band4.enabled", 0.0),
        (96_001, "chain.slot1", 2.0),
        (96_001, "chain.slot3", 0.0),
        (120_000, "dyneq.band2.freq_hz", 3000.0),
    ];
    out.push(automation);
    // Multiband compressor (É4).
    for sig in ["pink", "loud-master", "sweep", "left-only", "anti-phase"] {
        out.push(Case::new(
            &format!("{sig}/multiband"),
            by_name(sig),
            "multiband",
        ));
    }
    out.push(
        Case::new(
            "loud-master/multiband@44100",
            by_name("loud-master"),
            "multiband",
        )
        .at(44_100.0),
    );
    let mut automation = Case::new(
        "loud-master/multiband-automation",
        by_name("loud-master"),
        "multiband",
    );
    automation.automation = vec![
        (12_000, "mb.xover2_hz", 2000.0),
        (30_000, "mb.band_count", 0.0),
        (48_123, "mb.band2.solo", 1.0),
        (54_000, "mb.band2.solo", 0.0),
        (60_000, "mb.bypass", 1.0),
        (72_000, "mb.bypass", 0.0),
        (84_000, "mb.band1.bypass", 1.0),
        (90_000, "mb.detection", 0.0),
        (96_001, "chain.slot3", 3.0),
        (96_001, "chain.slot4", 2.0),
        (120_000, "mb.band_count", 1.0),
    ];
    out.push(automation);
    // Stereo imager (É5).
    for sig in ["pink", "loud-master", "sweep", "left-only", "anti-phase"] {
        out.push(Case::new(&format!("{sig}/imager"), by_name(sig), "imager"));
    }
    out.push(Case::new("loud-master/imager@44100", by_name("loud-master"), "imager").at(44_100.0));
    let mut automation = Case::new(
        "loud-master/imager-automation",
        by_name("loud-master"),
        "imager",
    );
    automation.automation = vec![
        (12_000, "imager.xover2_hz", 1000.0),
        (30_000, "imager.band4.width_pct", 0.0),
        (48_123, "imager.mono_bass", 0.0),
        (54_000, "imager.mono_freq_hz", 250.0),
        (60_000, "imager.bypass", 1.0),
        (72_000, "imager.bypass", 0.0),
        (84_000, "imager.band1.width_pct", 200.0),
        (96_001, "chain.slot3", 4.0),
        (96_001, "chain.slot6", 2.0),
        (120_000, "imager.mono_bass", 1.0),
    ];
    out.push(automation);
    // Exciter (É6).
    for sig in ["pink", "loud-master", "sweep", "left-only", "anti-phase"] {
        out.push(Case::new(
            &format!("{sig}/exciter"),
            by_name(sig),
            "exciter",
        ));
    }
    out.push(
        Case::new(
            "loud-master/exciter@44100",
            by_name("loud-master"),
            "exciter",
        )
        .at(44_100.0),
    );
    let mut automation = Case::new(
        "loud-master/exciter-automation",
        by_name("loud-master"),
        "exciter",
    );
    automation.automation = vec![
        (12_000, "exciter.drive_db", 18.0),
        (30_000, "exciter.character", 1.0),
        (48_123, "exciter.oversampling", 1.0),
        (54_000, "exciter.tone_hz", 800.0),
        (60_000, "exciter.bypass", 1.0),
        (72_000, "exciter.bypass", 0.0),
        (84_000, "exciter.mix_pct", 20.0),
        (90_000, "exciter.character", 3.0),
        (96_001, "chain.slot3", 5.0),
        (96_001, "chain.slot5", 2.0),
        (120_000, "exciter.oversampling", 0.0),
    ];
    out.push(automation);
    out
}
