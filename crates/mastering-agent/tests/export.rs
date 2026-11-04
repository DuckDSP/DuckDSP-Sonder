//! Exports (ADR 0005 É8): the master in each format, the preset read back
//! by the plugin's browser and by `sonder-render`'s state loader.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use mastering_agent::{AgentError, Author, Session};
use mastering_protocol::{EngineState, ParamChange};
use mastering_renderer::export::ExportFormat;
use mastering_renderer::signal::{SignalKind, generate};
use mastering_renderer::{RenderOptions, read_wav, render, write_wav_f32};
use mastering_ui::presets::PresetLibrary;

const SR: f64 = 44_100.0;

fn session() -> (PathBuf, Session) {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sonder-agent-export-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("song.wav");
    write_wav_f32(
        &src,
        &generate(SignalKind::Noise, SR, 44_100 * 3, -6.0),
        44_100,
    )
    .unwrap();
    let mut s = Session::open(&src, &dir.join("sessions"), None).unwrap();
    s.apply(
        &[
            ParamChange::new("limiter.bypass", false),
            ParamChange::new("limiter.input_db", 4.0),
            ParamChange::new("eq.band3.gain_db", 1.5),
        ],
        None,
        Author::User,
    )
    .unwrap();
    (dir, s)
}

#[test]
fn masters_in_every_format() {
    let (dir, mut s) = session();
    let (input, _) = read_wav(dir.join("song.wav")).unwrap();
    let want = render(&input, SR, s.state(), &RenderOptions::default());

    let f = s
        .export_master(ExportFormat::Float32, Author::Agent)
        .unwrap();
    assert_eq!(
        read_wav(&f).unwrap().0,
        want,
        "float: the render, bit for bit"
    );

    for (fmt, bits) in [(ExportFormat::Pcm24, 24), (ExportFormat::Pcm16, 16)] {
        let a = s.export_master(fmt, Author::Agent).unwrap();
        let b = s.export_master(fmt, Author::Agent).unwrap();
        assert_ne!(a, b, "each export gets its own file");
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "reproducible"
        );
        assert_eq!(
            hound::WavReader::open(&a).unwrap().spec().bits_per_sample,
            bits
        );
        let got = read_wav(&a).unwrap().0;
        let lsb = 1.0 / f64::from(1u32 << (bits - 1));
        for (x, y) in want.left.iter().zip(&got.left) {
            assert!((f64::from(*x) - f64::from(*y)).abs() <= 1.6 * lsb);
        }
    }
    assert!(s.dir().join("exports").read_dir().unwrap().count() == 5);
    let text = std::fs::read_to_string(s.write_report().unwrap()).unwrap();
    assert!(text.contains("exported the master"));
}

#[test]
fn the_preset_loads_in_the_plugin_and_in_sonder_render() {
    let (dir, mut s) = session();
    let presets = dir.join("Presets");
    let p = s
        .export_preset(
            "Agent: loud & clear",
            "test",
            &presets,
            false,
            Author::Agent,
        )
        .unwrap();
    assert_eq!(
        p.parent().unwrap(),
        presets,
        "the name cannot leave the folder"
    );

    let mut lib = PresetLibrary::new(Some(presets.clone()));
    lib.scan();
    assert_eq!(lib.message(), None);
    let found = lib
        .user_presets()
        .iter()
        .find(|x| x.name == "Agent: loud & clear")
        .expect("listed by the browser");
    assert_eq!(found.state, *s.state());

    // sonder-render --state reads presets with EngineState::from_json.
    let json = std::fs::read_to_string(&p).unwrap();
    assert_eq!(EngineState::from_json(&json).unwrap().state, *s.state());

    // Same name: refused unless replace.
    assert!(matches!(
        s.export_preset("Agent: loud & clear", "", &presets, false, Author::Agent),
        Err(AgentError::Invalid(_))
    ));
    s.apply(
        &[ParamChange::new("output.gain_db", -1.0)],
        None,
        Author::User,
    )
    .unwrap();
    s.export_preset("Agent: loud & clear", "", &presets, true, Author::Agent)
        .unwrap();
    let json = std::fs::read_to_string(&p).unwrap();
    assert_eq!(EngineState::from_json(&json).unwrap().state, *s.state());
    assert!(
        s.export_preset("  ", "", &presets, true, Author::Agent)
            .is_err()
    );
}

#[test]
fn export_numbers_never_reuse_a_deleted_one() {
    let (_dir, mut s) = session();
    let a = s.export_master(ExportFormat::Pcm16, Author::Agent).unwrap();
    let b = s.export_master(ExportFormat::Pcm16, Author::Agent).unwrap();
    std::fs::remove_file(&a).unwrap();
    let c = s.export_master(ExportFormat::Pcm16, Author::Agent).unwrap();
    assert_ne!(c, b);
    assert!(
        c.to_string_lossy().contains("-master-003-"),
        "{}",
        c.display()
    );
    assert!(b.is_file());
}

#[test]
fn a_non_finite_render_is_not_exported() {
    let (dir, _) = session();
    let src = dir.join("nan.wav");
    let mut a = generate(SignalKind::Noise, SR, 44_100, -6.0);
    a.left[1000] = f32::NAN;
    write_wav_f32(&src, &a, 44_100).unwrap();
    let Ok(mut s) = Session::open(&src, &dir.join("sessions"), Some("nan")) else {
        return; // refused at the door: fine too
    };
    let e = s.export_master(ExportFormat::Pcm24, Author::Agent);
    assert!(matches!(e, Err(AgentError::Invalid(_))), "{e:?}");
    let exports = s.dir().join("exports");
    assert_eq!(std::fs::read_dir(&exports).map_or(0, |d| d.count()), 0);
}

/// One dither only (lot 3): an integer export ignores the plugin's dither
/// and dithers itself; a float export keeps the plugin's.
#[test]
fn an_integer_export_dithers_once() {
    let (_, mut plain) = session();
    let (dir, mut dithered) = session();
    dithered
        .apply(
            &[ParamChange::new("output.dither", 1.0)],
            None,
            Author::User,
        )
        .unwrap();
    for fmt in [ExportFormat::Pcm16, ExportFormat::Pcm24] {
        let a = plain.export_master(fmt, Author::Agent).unwrap();
        let b = dithered.export_master(fmt, Author::Agent).unwrap();
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "{fmt:?}: the plugin's dither left out"
        );
    }
    let (input, _) = read_wav(dir.join("song.wav")).unwrap();
    let f = dithered
        .export_master(ExportFormat::Float32, Author::Agent)
        .unwrap();
    let want = render(&input, SR, dithered.state(), &RenderOptions::default());
    assert_eq!(
        read_wav(&f).unwrap().0,
        want,
        "float: the plugin's dither kept"
    );
    for v in &want.left {
        let q = f64::from(*v) * 32_768.0;
        assert_eq!(q, q.round());
    }
}
