//! Offline renderer: equivalence with the engine, block-size
//! independence, WAV round trips, CLI.

use std::path::PathBuf;
use std::process::Command;

use mastering_engine::Engine;
use mastering_protocol::{EngineState, EqField, FilterType, ParamId, Slope};
use mastering_renderer::{
    AutomationPoint, RenderError, RenderOptions, StereoAudio, read_wav, render, write_wav_f32,
};

const SR: f64 = 44_100.0;

fn signal(n: usize) -> StereoAudio {
    let mut seed = 0x9e37_79b9u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        f64::from(seed) / f64::from(u32::MAX) - 0.5
    };
    let mut a = StereoAudio::default();
    for i in 0..n {
        let t = i as f64 / SR;
        let s = 0.3 * (std::f64::consts::TAU * 80.0 * t).sin();
        a.left.push((s + 0.05 * noise()) as f32);
        a.right.push((0.5 * s + 0.05 * noise()) as f32);
    }
    a
}

fn state() -> EngineState {
    let mut s = EngineState::default();
    s.set(ParamId::eq(1, EqField::Enabled), 1.0);
    s.set(
        ParamId::eq(1, EqField::Type),
        FilterType::LowShelf as u32 as f64,
    );
    s.set(ParamId::eq(1, EqField::Freq), 120.0);
    s.set(ParamId::eq(1, EqField::Gain), 3.0);
    s.set(ParamId::eq(6, EqField::Enabled), 1.0);
    s.set(
        ParamId::eq(6, EqField::Type),
        FilterType::LowPass as u32 as f64,
    );
    s.set(ParamId::eq(6, EqField::Freq), 15_000.0);
    s.set(ParamId::eq(6, EqField::Slope), Slope::Db18 as u32 as f64);
    s.set(ParamId::OUTPUT_GAIN, -1.5);
    s
}

fn automation() -> Vec<AutomationPoint> {
    let p = |frame, id, plain| AutomationPoint { frame, id, plain };
    vec![
        p(30_000, ParamId::GLOBAL_BYPASS, 1.0),
        p(3_000, ParamId::eq(1, EqField::Gain), -4.0),
        p(3_000, ParamId::eq(1, EqField::Freq), 300.0),
        p(10_001, ParamId::EQ_BYPASS, 1.0),
        p(20_000, ParamId::EQ_BYPASS, 0.0),
        p(36_000, ParamId::GLOBAL_BYPASS, 0.0),
    ]
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sonder-render-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn render_equals_engine_called_directly() {
    let input = signal(44_100);
    let opts = RenderOptions {
        block_size: 4096,
        automation: automation(),
        // Compared with the engine as called directly, latency included.
        compensate_latency: false,
    };
    let out = render(&input, SR, &state(), &opts);

    let mut e = Engine::new();
    e.prepare(SR, 4096);
    e.apply_state(&state(), true);
    let mut pts = automation();
    pts.sort_by_key(|p| p.frame);
    let (mut l, mut r) = (input.left.clone(), input.right.clone());
    let mut cuts: Vec<usize> = pts.iter().map(|p| p.frame as usize).collect();
    cuts.push(l.len());
    let mut pos = 0;
    let mut i = 0;
    for cut in cuts {
        while i < pts.len() && pts[i].frame as usize <= pos {
            e.set_param(pts[i].id, pts[i].plain);
            i += 1;
        }
        while pos < cut {
            let end = (pos + 4096).min(cut);
            e.process(&mut l[pos..end], &mut r[pos..end]);
            pos = end;
        }
    }
    assert!(out.left == l && out.right == r);
}

#[test]
fn block_size_does_not_change_the_render() {
    let input = signal(44_100);
    let run = |block| {
        render(
            &input,
            SR,
            &state(),
            &RenderOptions {
                block_size: block,
                automation: automation(),
                ..RenderOptions::default()
            },
        )
    };
    let reference = run(4096);
    for block in [1, 64, 333, 1024] {
        assert!(run(block) == reference, "block {block}");
    }
    assert!(
        reference != input,
        "the settings must actually change the audio"
    );
}

#[test]
fn defaults_render_is_bit_exact() {
    let input = signal(10_000);
    let out = render(
        &input,
        SR,
        &EngineState::default(),
        &RenderOptions::default(),
    );
    assert_eq!(out, input);
}

#[test]
fn float_wav_round_trip_is_exact() {
    let audio = signal(5_000);
    let path = tmp("roundtrip.wav");
    write_wav_f32(&path, &audio, 96_000).unwrap();
    let (back, sr) = read_wav(&path).unwrap();
    assert_eq!(sr, 96_000.0);
    assert_eq!(back, audio);
}

#[test]
fn mono_int16_is_scaled_and_duplicated() {
    let path = tmp("mono16.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for v in [0i16, 16_384, -32_768, 32_767] {
        w.write_sample(v).unwrap();
    }
    w.finalize().unwrap();
    let (a, sr) = read_wav(&path).unwrap();
    assert_eq!(sr, 48_000.0);
    assert_eq!(a.left, vec![0.0, 0.5, -1.0, 32_767.0 / 32_768.0]);
    assert_eq!(a.left, a.right);
}

#[test]
fn more_than_two_channels_is_refused() {
    let path = tmp("quad.wav");
    let spec = hound::WavSpec {
        channels: 4,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for _ in 0..8 {
        w.write_sample(0.0f32).unwrap();
    }
    w.finalize().unwrap();
    assert!(matches!(
        read_wav(&path),
        Err(RenderError::TooManyChannels(4))
    ));
}

#[test]
fn cli_matches_library() {
    let input = signal(20_000);
    let (in_path, out_path, state_path) = (tmp("cli-in.wav"), tmp("cli-out.wav"), tmp("cli.json"));
    write_wav_f32(&in_path, &input, 44_100).unwrap();
    std::fs::write(&state_path, state().to_json()).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
        .args([&in_path, &out_path])
        .arg("--state")
        .arg(&state_path)
        .args(["--block", "100"])
        .status()
        .unwrap();
    assert!(status.success());

    let (out, sr) = read_wav(&out_path).unwrap();
    assert_eq!(sr, SR);
    let expected = render(&input, SR, &state(), &RenderOptions::default());
    assert_eq!(out, expected);
}

#[test]
fn cli_rejects_bad_arguments() {
    let bin = env!("CARGO_BIN_EXE_sonder-render");
    let code = |args: &[&str]| Command::new(bin).args(args).output().unwrap().status.code();
    assert_eq!(code(&[]), Some(2));
    assert_eq!(code(&["a.wav", "b.wav", "--block", "0"]), Some(2));
    assert_eq!(code(&["a.wav", "b.wav", "--bogus"]), Some(2));
    assert_eq!(code(&["/nonexistent/in.wav", "out.wav"]), Some(1));
}

#[test]
fn cli_refuses_to_overwrite_its_input() {
    let input = signal(1_000);
    let path = tmp("same.wav");
    write_wav_f32(&path, &input, 44_100).unwrap();
    let before = std::fs::read(&path).unwrap();
    let bin = env!("CARGO_BIN_EXE_sonder-render");

    let same = Command::new(bin).args([&path, &path]).output().unwrap();
    assert_eq!(same.status.code(), Some(2));
    // Another spelling of the same file is caught too.
    let dotted = path
        .parent()
        .unwrap()
        .join(".")
        .join(path.file_name().unwrap());
    let alias = Command::new(bin).arg(&path).arg(&dotted).output().unwrap();
    assert_eq!(alias.status.code(), Some(2));
    assert_eq!(std::fs::read(&path).unwrap(), before, "input untouched");
}

#[test]
fn zero_sample_rate_is_rejected_not_a_panic() {
    let path = tmp("sr0.wav");
    write_wav_f32(&path, &signal(100), 44_100).unwrap();
    // Patch the fmt chunk: sample rate at byte 24, byte rate at 28.
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[24..32].fill(0);
    std::fs::write(&path, &bytes).unwrap();

    assert!(matches!(
        read_wav(&path),
        Err(RenderError::InvalidSampleRate)
    ));
    assert!(matches!(
        write_wav_f32(tmp("never.wav"), &signal(10), 0),
        Err(RenderError::InvalidSampleRate)
    ));
    let out = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
        .arg(&path)
        .arg(tmp("sr0-out.wav"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "an error, not a panic (101)");
    assert!(!tmp("sr0-out.wav").exists());
}

#[test]
fn writes_are_atomic() {
    let dir = tmp("atomic");
    std::fs::create_dir_all(&dir).unwrap();
    let leftovers = |dir: &std::path::Path| {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count()
    };

    // Success: the file is complete and no temporary remains.
    let ok = dir.join("ok.wav");
    write_wav_f32(&ok, &signal(500), 48_000).unwrap();
    assert_eq!(read_wav(&ok).unwrap().0, signal(500));
    assert_eq!(leftovers(&dir), 0);

    // Failure at the final rename (target is a directory): the error is
    // reported, the target is untouched and no temporary remains.
    let blocked = dir.join("blocked.wav");
    std::fs::create_dir_all(&blocked).unwrap();
    assert!(write_wav_f32(&blocked, &signal(500), 48_000).is_err());
    assert!(blocked.is_dir());
    assert_eq!(leftovers(&dir), 0);
}

#[test]
fn cli_reports_state_errors_readably() {
    let (in_path, state_path) = (tmp("json-in.wav"), tmp("bad.json"));
    write_wav_f32(&in_path, &signal(100), 44_100).unwrap();
    std::fs::write(&state_path, "{ not json").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
        .arg(&in_path)
        .arg(tmp("json-out.wav"))
        .arg("--state")
        .arg(&state_path)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("invalid state file"), "{err}");
    assert!(!err.contains("Parse("), "Display, not Debug: {err}");
}

/// A preset file is a state with a name (ADR 0004 É11): the CLI renders
/// it exactly as the state it holds.
#[test]
fn cli_renders_a_preset_like_its_state() {
    let in_path = tmp("preset-in.wav");
    write_wav_f32(&in_path, &signal(4_000), 48_000).unwrap();
    let preset = mastering_protocol::Preset {
        name: "Test".into(),
        author: String::new(),
        description: String::new(),
        state: state(),
    };
    let (p_path, s_path) = (tmp("preset.json"), tmp("preset-state.json"));
    std::fs::write(&p_path, preset.to_json()).unwrap();
    std::fs::write(&s_path, state().to_json()).unwrap();
    let mut outs = Vec::new();
    for (file, out) in [
        (&p_path, tmp("preset-a.wav")),
        (&s_path, tmp("preset-b.wav")),
    ] {
        let st = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
            .arg(&in_path)
            .arg(&out)
            .arg("--state")
            .arg(file)
            .status()
            .unwrap();
        assert!(st.success());
        outs.push(read_wav(&out).unwrap().0);
    }
    assert_eq!(outs[0], outs[1]);
}

/// Latency compensation (ADR 0004 É7): with every module transparent the
/// output is the input, frame for frame, whatever the sample rate; with
/// compensation off it is the input delayed by the engine latency.
#[test]
fn latency_is_compensated_by_default() {
    for sr in [44_100.0, 96_000.0, 192_000.0] {
        let input = signal(10_000);
        let out = render(
            &input,
            sr,
            &EngineState::default(),
            &RenderOptions::default(),
        );
        assert_eq!(out, input, "{sr} Hz");

        let raw = render(
            &input,
            sr,
            &EngineState::default(),
            &RenderOptions {
                compensate_latency: false,
                ..RenderOptions::default()
            },
        );
        let mut e = Engine::new();
        e.prepare(sr, 512);
        let d = e.latency_samples() as usize;
        assert!(d > 0);
        assert_eq!(raw.left.len(), input.left.len());
        assert!(raw.left[..d].iter().all(|&v| v == 0.0));
        assert_eq!(raw.left[d..], input.left[..input.left.len() - d]);
    }
}

/// With the limiter on, the compensated output is aligned with the
/// input: a quiet impulse (not limited) comes out where it went in.
#[test]
fn limited_render_is_aligned_with_the_input() {
    let mut s = EngineState::default();
    s.set(
        ParamId::limiter(mastering_protocol::LimiterField::Bypass),
        0.0,
    );
    let mut input = StereoAudio {
        left: vec![0.0; 5_000],
        right: vec![0.0; 5_000],
    };
    input.left[1_234] = 0.25;
    let out = render(&input, SR, &s, &RenderOptions::default());
    assert_eq!(out.left.len(), 5_000);
    assert_eq!(out.left[1_234], 0.25);
}

/// Every factory preset of the editor renders with the CLI (phase 4
/// É11); the ones using the advanced modules really switch them on and
/// stay under their -1 dBTP ceiling.
#[test]
fn cli_renders_every_factory_preset() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mastering-ui/factory-presets");
    let in_path = tmp("factory-in.wav");
    let input = signal(48_000);
    write_wav_f32(&in_path, &input, 48_000).unwrap();
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert!(files.len() >= 8, "{files:?}");
    for file in files {
        let stem = file.file_stem().unwrap().to_string_lossy().to_string();
        let out_path = tmp(&format!("factory-{stem}.wav"));
        let st = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
            .arg(&in_path)
            .arg(&out_path)
            .arg("--state")
            .arg(&file)
            .status()
            .unwrap();
        assert!(st.success(), "{stem}");
        let out = read_wav(&out_path).unwrap().0;
        assert!(
            out.left.iter().chain(&out.right).all(|v| v.is_finite()),
            "{stem}"
        );
        let preset =
            mastering_protocol::Preset::from_json(&std::fs::read_to_string(&file).unwrap())
                .unwrap()
                .preset;
        let is = |key: &str, v: f64| {
            let id = ParamId::all().find(|id| id.spec().key == key).unwrap();
            preset.state.get(id) == v
        };
        let advanced = [
            ("dyneq.band1.enabled", 1.0),
            ("mb.bypass", 0.0),
            ("imager.bypass", 0.0),
            ("exciter.bypass", 0.0),
        ];
        if stem.as_str() >= "06" {
            assert!(
                advanced.iter().any(|&(k, v)| is(k, v)),
                "{stem} uses no advanced module"
            );
            let peak = out
                .left
                .iter()
                .chain(&out.right)
                .fold(0f32, |m, v| m.max(v.abs()));
            assert!(peak <= 10f32.powf(-1.0 / 20.0) + 1e-4, "{stem}: {peak}");
            assert_ne!(out, input, "{stem}");
        }
    }
}
