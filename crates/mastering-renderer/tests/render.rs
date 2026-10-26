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
