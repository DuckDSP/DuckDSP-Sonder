//! Observations and the proposal flow (ADR 0005 É7).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use mastering_agent::observations::{Severity, observe};
use mastering_agent::{
    AgentError, Author, EventKind, ProposalId, ProposalStatus, Rationale, RationaleKind, RenderRef,
    Session,
};
use mastering_analysis::full::analyze;
use mastering_protocol::ParamChange;
use mastering_renderer::signal::{SignalKind, generate};
use mastering_renderer::{StereoAudio, write_wav_f32};

const SR: f64 = 48_000.0;

fn tmp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sonder-proposals-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ids(a: &StereoAudio, target: Option<f64>) -> Vec<&'static str> {
    observe(&analyze(&a.left, &a.right, SR), target)
        .iter()
        .map(|o| o.id)
        .collect()
}

fn noise(db: f64) -> StereoAudio {
    generate(SignalKind::Noise, SR, (8.0 * SR) as usize, db)
}

/// Pink noise (Kellet's filter on a fixed LCG), the same on both
/// channels, 16 s alternating 4 s loud / 4 s 10 dB down: no observation.
fn mono_pink() -> StereoAudio {
    let n = (16.0 * SR) as usize;
    let mut seed: u32 = 1;
    let mut b = [0.0f64; 7];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let w = f64::from(seed) / f64::from(u32::MAX) * 2.0 - 1.0;
        b[0] = 0.99886 * b[0] + w * 0.0555179;
        b[1] = 0.99332 * b[1] + w * 0.0750759;
        b[2] = 0.96900 * b[2] + w * 0.1538520;
        b[3] = 0.86650 * b[3] + w * 0.3104856;
        b[4] = 0.55000 * b[4] + w * 0.5329522;
        b[5] = -0.7616 * b[5] - w * 0.0168980;
        let p = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
        b[6] = w * 0.115926;
        let g = if (i / (4 * SR as usize)).is_multiple_of(2) {
            0.02
        } else {
            0.0063
        };
        out.push((p * g) as f32);
    }
    StereoAudio {
        left: out.clone(),
        right: out,
    }
}

#[test]
fn each_observation_has_a_trigger_and_a_non_trigger() {
    let calm = mono_pink();
    assert_eq!(ids(&calm, None), Vec::<&str>::new(), "calm mono pink");

    // True peak and clipping.
    let mut hot = calm.clone();
    for v in hot.left.iter_mut().chain(hot.right.iter_mut()) {
        *v = (*v * 60.0).clamp(-1.0, 1.0);
    }
    let got = ids(&hot, None);
    assert!(
        got.contains(&"true_peak_over") && got.contains(&"clipping"),
        "{got:?}"
    );

    // Mostly opposite phase (a full cancel is gated out): low correlation
    // and mono loss.
    let mut wide = calm.clone();
    for v in &mut wide.right {
        *v *= -0.5;
    }
    let got = ids(&wide, None);
    assert!(
        got.contains(&"low_correlation") && got.contains(&"mono_loss"),
        "{got:?}"
    );

    // White noise is +3 dB/oct over pink: bright. Steady: no loudness range.
    let mut white = generate(SignalKind::Noise, SR, (8.0 * SR) as usize, -20.0);
    white.right = white.left.clone();
    let got = ids(&white, None);
    assert!(
        got.contains(&"spectral_slope") && got.contains(&"low_loudness_range"),
        "{got:?}"
    );

    // Target: 1 LU tolerance.
    let a = analyze(&calm.left, &calm.right, SR);
    let i = a.levels.integrated_lufs.unwrap();
    assert!(observe(&a, Some(i + 0.5)).is_empty());
    let o = observe(&a, Some(i - 3.0));
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].id, "loudness_vs_target");
    assert_eq!(o[0].severity, Severity::Note);
}

#[test]
fn proposals_wait_apply_reject_and_revert_bit_for_bit() {
    let dir = tmp();
    let src = dir.join("song.wav");
    write_wav_f32(&src, &noise(-12.0), SR as u32).unwrap();
    let mut s = Session::open(&src, &dir.join("sessions"), None).unwrap();
    s.apply(
        &[ParamChange::new("output.gain_db", -0.7)],
        None,
        Author::User,
    )
    .unwrap();
    let before = *s.state();
    let why = Rationale::new(RationaleKind::Measurement, "true peak is +0.4 dBTP");

    // Refused: nothing held, state intact.
    let bad = [
        ParamChange::new("limiter.bypass", false),
        ParamChange::new("limiter.ceiling_db", 5.0),
    ];
    assert!(matches!(
        s.propose(&bad, why.clone()),
        Err(AgentError::Changes(_))
    ));
    assert!(s.proposals().is_empty());

    let changes = [
        ParamChange::new("limiter.bypass", false),
        ParamChange::new("limiter.ceiling_db", -1.0),
        ParamChange::new("output.gain_db", -1.3),
    ];
    let p1 = s.propose(&changes, why.clone()).unwrap();
    assert_eq!(*s.state(), before, "a proposal changes nothing");
    let p2 = s.propose(&changes[..1], why.clone()).unwrap();
    s.reject_proposal(p2, Some("not now"), Author::User)
        .unwrap();
    assert_eq!(*s.state(), before);
    assert!(
        s.apply_proposal(p2, Author::User).is_err(),
        "rejected stays rejected"
    );

    let applied = s.apply_proposal(p1, Author::User).unwrap();
    assert!(applied.len() >= 2, "{applied:?}");
    assert_ne!(*s.state(), before);
    assert!(s.apply_proposal(p1, Author::User).is_err(), "applied once");
    let after = *s.state();

    let undone = s.revert_proposal(p1, Author::User).unwrap();
    let moved = applied
        .iter()
        .filter(|c| c.old.to_bits() != c.new.to_bits())
        .count();
    assert_eq!(undone.len(), moved);
    assert_eq!(*s.state(), before, "bit for bit");
    assert_eq!(s.replay_history().unwrap(), before);
    assert!(s.revert_proposal(p1, Author::User).is_err());

    // A revert refuses when a parameter moved since.
    let p3 = s.propose(&changes, why).unwrap();
    s.apply_proposal(p3, Author::User).unwrap();
    assert_eq!(*s.state(), after);
    s.apply(
        &[ParamChange::new("output.gain_db", -2.0)],
        None,
        Author::User,
    )
    .unwrap();
    assert!(matches!(
        s.revert_proposal(p3, Author::User),
        Err(AgentError::Invalid(_))
    ));
    assert!(matches!(
        s.apply_proposal(ProposalId(99), Author::User),
        Err(AgentError::UnknownProposal(99))
    ));

    let kinds: Vec<EventKind> = s.history().unwrap().iter().map(|e| e.kind).collect();
    assert!(kinds.contains(&EventKind::Propose));
    assert!(kinds.contains(&EventKind::Reject));
    assert!(kinds.contains(&EventKind::Revert));

    // Everything survives a resume.
    let state = *s.state();
    let d = s.dir().to_path_buf();
    drop(s);
    let mut s = Session::resume(&d).unwrap();
    assert_eq!(*s.state(), state);
    let st: Vec<ProposalStatus> = s.proposals().iter().map(|p| p.status).collect();
    assert_eq!(
        st,
        [
            ProposalStatus::Reverted,
            ProposalStatus::Rejected,
            ProposalStatus::Applied
        ]
    );
    assert_eq!(s.proposals()[1].reason.as_deref(), Some("not now"));
    let text = std::fs::read_to_string(s.write_report().unwrap()).unwrap();
    assert!(text.contains("reverted a proposal") && text.contains("true peak is +0.4 dBTP"));
    let _ = s.analyze(RenderRef::Source).unwrap();
}
