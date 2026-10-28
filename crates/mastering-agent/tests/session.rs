//! Sessions (ADR 0005 É5): renders equal to the offline renderer,
//! atomic changes, snapshots, history replay, resume, a changed source,
//! loudness-matched comparison, segments and the report.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use mastering_agent::{
    AgentError, Author, EventKind, Rationale, RationaleKind, RenderRange, RenderRef, Session,
};
use mastering_protocol::{EngineState, ParamChange};
use mastering_renderer::signal::{SignalKind, generate};
use mastering_renderer::{RenderOptions, StereoAudio, read_wav, render, write_wav_f32};

const SR: f64 = 48_000.0;

fn tmp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sonder-agent-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 12 s of noise, quiet for 6 s then 12 dB louder.
fn source(dir: &Path) -> PathBuf {
    let mut a = generate(SignalKind::Noise, SR, (12.0 * SR) as usize, -6.0);
    for ch in [&mut a.left, &mut a.right] {
        for v in &mut ch[..(6.0 * SR) as usize] {
            *v *= 0.25;
        }
    }
    let p = dir.join("song.wav");
    write_wav_f32(&p, &a, SR as u32).unwrap();
    p
}

fn why(text: &str) -> Option<Rationale> {
    Some(Rationale::new(RationaleKind::Hypothesis, text))
}

fn open() -> (PathBuf, PathBuf, Session) {
    let dir = tmp();
    let src = source(&dir);
    let s = Session::open(&src, &dir.join("sessions"), None).unwrap();
    (dir, src, s)
}

fn loud_settings() -> Vec<ParamChange> {
    vec![
        ParamChange::new("comp.bypass", false),
        ParamChange::new("comp.threshold_db", -24.0),
        ParamChange::new("limiter.bypass", false),
        ParamChange::new("limiter.input_db", 6.0),
        ParamChange::new("eq.band3.gain_db", 2.0),
    ]
}

#[test]
fn a_full_render_is_the_offline_renderer_bit_for_bit() {
    let (_d, src, mut s) = open();
    s.apply(&loud_settings(), why("test"), Author::Agent)
        .unwrap();
    let id = s.render(RenderRange::Full, Author::Agent).unwrap();
    let (got, sr) = read_wav(s.render_path(id).unwrap()).unwrap();
    assert_eq!(sr, SR);
    let (input, _) = read_wav(&src).unwrap();
    let want = render(&input, SR, s.state(), &RenderOptions::default());
    assert_eq!(got, want);
    assert!(s.dir().join("renders/r001.json").exists());
}

#[test]
fn refused_changes_apply_nothing_and_log_nothing() {
    let (_d, _s, mut s) = open();
    let before = *s.state();
    let events = s.history().unwrap().len();
    let bad = [
        ParamChange::new("comp.bypass", false),
        ParamChange::new("comp.ratio", 99.0),
    ];
    let e = s.apply(&bad, why("x"), Author::Agent).unwrap_err();
    assert!(matches!(&e, AgentError::Changes(v) if v.len() == 1), "{e}");
    assert!(e.to_string().contains("comp.ratio"));
    assert_eq!(*s.state(), before);
    assert_eq!(s.history().unwrap().len(), events);
    // The agent must say why; the user need not.
    let ok = [ParamChange::new("output.gain_db", -1.0)];
    assert!(matches!(
        s.apply(&ok, None, Author::Agent),
        Err(AgentError::Invalid(_))
    ));
    assert!(matches!(
        s.apply(&ok, why("  "), Author::Agent),
        Err(AgentError::Invalid(_))
    ));
    assert!(s.apply(&ok, None, Author::User).is_ok());
}

#[test]
fn snapshots_restore_the_state_bit_for_bit_and_history_replays_to_it() {
    let (_d, _s, mut s) = open();
    s.apply(&loud_settings(), why("louder"), Author::Agent)
        .unwrap();
    let saved = *s.state();
    let id = s.snapshot("Loud v1", "first pass", Author::Agent).unwrap();
    s.apply(
        &[
            ParamChange::new("limiter.ceiling_db", -2.0),
            ParamChange::new("comp.ratio", 4.0),
        ],
        why("safer"),
        Author::Agent,
    )
    .unwrap();
    assert_ne!(*s.state(), saved);
    let changes = s.restore(id, None, Author::User).unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(*s.state(), saved);
    assert!(
        s.restore(id, None, Author::User).unwrap().is_empty(),
        "already there"
    );
    assert_eq!(s.replay_history().unwrap(), *s.state());
    let kinds: Vec<EventKind> = s.history().unwrap().iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::Open,
            EventKind::Apply,
            EventKind::Snapshot,
            EventKind::Apply,
            EventKind::Restore,
            EventKind::Restore
        ]
    );
    assert!(matches!(
        s.restore(mastering_agent::SnapshotId(9), None, Author::User),
        Err(AgentError::UnknownSnapshot(9))
    ));
}

#[test]
fn a_resumed_session_has_its_state_snapshots_renders_and_history() {
    let (_d, _s, mut s) = open();
    s.apply(&loud_settings(), why("louder"), Author::Agent)
        .unwrap();
    s.snapshot("A", "", Author::User).unwrap();
    let r = s
        .render(
            RenderRange::Segment {
                start_s: 6.0,
                length_s: 2.0,
            },
            Author::Agent,
        )
        .unwrap();
    let tp = s
        .analyze(RenderRef::Render(r))
        .unwrap()
        .levels
        .max_true_peak_dbtp;
    let dir = s.dir().to_path_buf();
    let state = *s.state();
    drop(s);

    let mut s = Session::resume(&dir).unwrap();
    assert_eq!(*s.state(), state);
    assert_eq!(s.snapshots().len(), 1);
    assert_eq!(s.renders().len(), 1);
    // Re-analyzed from the WAV: the same numbers.
    assert_eq!(
        s.analyze(RenderRef::Render(r))
            .unwrap()
            .levels
            .max_true_peak_dbtp,
        tp
    );
    let r2 = s.render(RenderRange::Full, Author::Agent).unwrap();
    assert_eq!(r2.0, 2);
    let seqs: Vec<u64> = s.history().unwrap().iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        (1..=seqs.len() as u64).collect::<Vec<_>>(),
        "sequence continues"
    );
}

#[test]
fn a_changed_source_is_refused() {
    let (_d, src, mut s) = open();
    let mut a = read_wav(&src).unwrap().0;
    a.left[1000] = 0.5;
    write_wav_f32(&src, &a, SR as u32).unwrap();
    assert!(matches!(
        s.render(RenderRange::Full, Author::Agent),
        Err(AgentError::SourceChanged(_))
    ));
    assert!(matches!(
        Session::resume(s.dir()),
        Err(AgentError::SourceChanged(_))
    ));
}

#[test]
fn comparison_at_equal_loudness_cancels_a_pure_gain_change() {
    let (_d, _s, mut s) = open();
    let r1 = s.render(RenderRange::Full, Author::Agent).unwrap();
    s.apply(
        &[ParamChange::new("output.gain_db", 3.0)],
        why("louder"),
        Author::Agent,
    )
    .unwrap();
    let r2 = s.render(RenderRange::Full, Author::Agent).unwrap();
    let c = s
        .compare(RenderRef::Render(r1), RenderRef::Render(r2), Author::Agent)
        .unwrap();
    let off = c.loudness_offset_db.unwrap();
    assert!((off - 3.0).abs() < 0.01, "{off}");
    for b in &c.bands {
        assert!((b.raw_db.unwrap() - 3.0).abs() < 0.01, "{b:?}");
        assert!(b.matched_db.unwrap().abs() < 0.01, "{b:?}");
    }
    for (f, d) in &c.octaves_matched_db {
        assert!(d.unwrap().abs() < 0.01, "{f} Hz: {d:?}");
    }
    assert!(c.same_range);
    assert!(!c.notes.is_empty(), "a loudness difference is pointed out");
    // The neutral render is the source itself.
    let c = s
        .compare(RenderRef::Source, RenderRef::Render(r1), Author::Agent)
        .unwrap();
    assert_eq!(c.loudness_offset_db, Some(0.0));
}

#[test]
fn segments_and_the_loudest_stretch() {
    let (_d, _s, mut s) = open();
    let r = s
        .render(RenderRange::Loudest { length_s: 4.0 }, Author::Agent)
        .unwrap();
    let info = s.render_info(r).unwrap().clone();
    assert!(
        info.start_s >= 6.0 - 1e-9,
        "the loud half: {}",
        info.start_s
    );
    assert!((info.length_s - 4.0).abs() < 1e-9);
    assert_eq!(
        read_wav(s.render_path(r).unwrap()).unwrap().0.frames(),
        (4.0 * SR) as usize
    );
    // The source side follows the render's range.
    let c = s
        .compare(RenderRef::Source, RenderRef::Render(r), Author::Agent)
        .unwrap();
    assert!(c.same_range);
    assert_eq!(c.loudness_offset_db, Some(0.0));
    // Past the end, or empty: refused.
    for bad in [
        RenderRange::Segment {
            start_s: 20.0,
            length_s: 1.0,
        },
        RenderRange::Segment {
            start_s: 1.0,
            length_s: 0.0,
        },
        RenderRange::Loudest { length_s: -1.0 },
    ] {
        assert!(
            matches!(s.render(bad, Author::Agent), Err(AgentError::Invalid(_))),
            "{bad:?}"
        );
    }
    // A segment running past the end stops at the end.
    let r = s
        .render(
            RenderRange::Segment {
                start_s: 11.0,
                length_s: 5.0,
            },
            Author::Agent,
        )
        .unwrap();
    assert!((s.render_info(r).unwrap().length_s - 1.0).abs() < 1e-9);
}

#[test]
fn the_report_tells_the_story() {
    let (_d, _s, mut s) = open();
    s.apply(
        &loud_settings(),
        why("more density in the chorus"),
        Author::Agent,
    )
    .unwrap();
    s.snapshot("Dense", "chorus", Author::Agent).unwrap();
    s.render(RenderRange::Loudest { length_s: 3.0 }, Author::Agent)
        .unwrap();
    let path = s.write_report().unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    for needle in [
        "## Current settings",
        "`limiter.input_db` | 6.0 dB",
        "| r001 |",
        "**Dense**",
        "more density in the chorus",
        "agent changed 5 parameter(s)",
    ] {
        assert!(text.contains(needle), "{needle} missing in\n{text}");
    }
}

#[test]
fn unsupported_rates_and_missing_files_are_refused() {
    let dir = tmp();
    let p = dir.join("22k.wav");
    write_wav_f32(
        &p,
        &StereoAudio {
            left: vec![0.0; 100],
            right: vec![0.0; 100],
        },
        22_050,
    )
    .unwrap();
    assert!(matches!(
        Session::open(&p, &dir, None),
        Err(AgentError::UnsupportedRate(_))
    ));
    assert!(matches!(
        Session::open(&dir.join("none.wav"), &dir, None),
        Err(AgentError::Io { .. })
    ));
    // The source is never written.
    let src = source(&dir);
    let before = std::fs::read(&src).unwrap();
    let mut s = Session::open(&src, &dir, Some("Name / with: odd chars")).unwrap();
    assert!(
        s.dir()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("name---with--odd-chars-")
    );
    s.render(RenderRange::Full, Author::Agent).unwrap();
    assert_eq!(std::fs::read(&src).unwrap(), before);
    assert_eq!(*s.state(), EngineState::default());
}

#[test]
fn a_tampered_render_path_is_refused_on_resume() {
    let (_d, _s, mut s) = open();
    s.render(RenderRange::Full, Author::Agent).unwrap();
    let dir = s.dir().to_path_buf();
    drop(s);
    let meta = dir.join("renders/r001.json");
    for bad in ["../../etc/passwd", "/etc/passwd", "renders/r002.wav"] {
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&meta).unwrap()).unwrap();
        v["file"] = bad.into();
        std::fs::write(&meta, v.to_string()).unwrap();
        assert!(
            matches!(Session::resume(&dir), Err(AgentError::Corrupt { .. })),
            "{bad}"
        );
    }
}
