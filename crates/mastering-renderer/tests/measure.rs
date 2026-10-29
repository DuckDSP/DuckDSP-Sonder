//! sonder-measure and sonder-render --report: same numbers as the
//! library, valid JSON.

use std::path::PathBuf;
use std::process::Command;

use mastering_protocol::{EngineState, ParamId};
use mastering_renderer::{RenderOptions, StereoAudio, measure, render, write_wav_f32};

const SR: f64 = 48_000.0;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sonder-measure-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// 1 kHz stereo sine at -23 dBFS for 10 s: -23 LUFS (EBU Tech 3341 case 1).
fn sine() -> StereoAudio {
    let amp = 10f64.powf(-23.0 / 20.0);
    let x: Vec<f32> = (0..10 * 48_000)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let t = f64::from(i) / SR;
            (amp * (std::f64::consts::TAU * 1_000.0 * t).sin()) as f32
        })
        .collect();
    StereoAudio {
        left: x.clone(),
        right: x,
    }
}

fn json_of(r: &mastering_renderer::Report) -> serde_json::Value {
    serde_json::to_value(r).unwrap()
}

/// Equal JSON, numbers within 1e-9 (parsing text back may move the last
/// bit of an f64).
fn assert_same(got: &serde_json::Value, want: &serde_json::Value) {
    use serde_json::Value;
    match (got, want) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!((a - b).abs() <= 1e-9 * b.abs().max(1.0), "{a} vs {b}");
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len());
            a.iter().zip(b).for_each(|(x, y)| assert_same(x, y));
        }
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
            a.iter().for_each(|(k, x)| assert_same(x, &b[k]));
        }
        _ => assert_eq!(got, want),
    }
}

#[test]
fn measure_cli_prints_the_library_report() {
    let path = tmp("sine.wav");
    let audio = sine();
    write_wav_f32(&path, &audio, 48_000).unwrap();
    let want = measure(&audio, SR);
    assert!((want.integrated_lufs.unwrap() + 23.0).abs() < 0.1);

    let out = Command::new(env!("CARGO_BIN_EXE_sonder-measure"))
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(out.status.success());
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_same(&got, &json_of(&want));
    assert_eq!(got["short_term_series"].as_array().unwrap().len(), 8);

    let out = Command::new(env!("CARGO_BIN_EXE_sonder-measure"))
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("integrated         -22.99 LUFS"), "{text}");
    assert!(text.contains("clipped samples    0"), "{text}");
}

#[test]
fn measure_cli_full_prints_the_analysis() {
    let path = tmp("sine-full.wav");
    let audio = sine();
    write_wav_f32(&path, &audio, 48_000).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sonder-measure"))
        .arg(&path)
        .arg("--full")
        .output()
        .unwrap();
    assert!(out.status.success());
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(got["version"], 1);
    assert_same(&got["levels"], &json_of(&measure(&audio, SR)));
    assert_eq!(
        got["spectrum"]["freqs_hz"].as_array().unwrap().len(),
        got["spectrum"]["level_db"].as_array().unwrap().len()
    );
    assert_eq!(got["bands"].as_array().unwrap().len(), 5);
    assert!((got["stereo"]["correlation"].as_f64().unwrap() - 1.0).abs() < 1e-9);
}

#[test]
fn measure_cli_rejects_bad_arguments() {
    let bin = env!("CARGO_BIN_EXE_sonder-measure");
    let code = |args: &[&str]| Command::new(bin).args(args).output().unwrap().status.code();
    assert_eq!(code(&[]), Some(2));
    assert_eq!(code(&["a.wav", "b.wav"]), Some(2));
    assert_eq!(code(&["a.wav", "--bogus"]), Some(2));
    assert_eq!(code(&["/nonexistent/a.wav"]), Some(1));
}

#[test]
fn silence_reports_null_levels() {
    let path = tmp("silence.wav");
    let audio = StereoAudio {
        left: vec![0.0; 48_000],
        right: vec![0.0; 48_000],
    };
    write_wav_f32(&path, &audio, 48_000).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sonder-measure"))
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(out.status.success());
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(got["integrated_lufs"].is_null());
    assert!(got["max_true_peak_dbtp"].is_null());
    assert_eq!(got["loudness_range_lu"], 0.0);
}

#[test]
fn render_report_measures_input_and_output() {
    let (in_path, out_path, report_path) = (tmp("r-in.wav"), tmp("r-out.wav"), tmp("r.json"));
    let audio = sine();
    write_wav_f32(&in_path, &audio, 48_000).unwrap();
    let mut state = EngineState::default();
    state.set(ParamId::OUTPUT_GAIN, -6.0);
    let state_path = tmp("r-state.json");
    std::fs::write(&state_path, state.to_json()).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
        .args([&in_path, &out_path])
        .arg("--state")
        .arg(&state_path)
        .arg("--report")
        .arg(&report_path)
        .status()
        .unwrap();
    assert!(status.success());

    let got: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&report_path).unwrap()).unwrap();
    let rendered = render(&audio, SR, &state, &RenderOptions::default());
    assert_same(&got["input"], &json_of(&measure(&audio, SR)));
    assert_same(&got["output"], &json_of(&measure(&rendered, SR)));
    let (i, o) = (
        got["input"]["integrated_lufs"].as_f64().unwrap(),
        got["output"]["integrated_lufs"].as_f64().unwrap(),
    );
    assert!((o - i + 6.0).abs() < 0.01, "{i} -> {o}");

    // The report never overwrites the audio files.
    let same = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
        .args([&in_path, &out_path])
        .arg("--report")
        .arg(&in_path)
        .output()
        .unwrap();
    assert_eq!(same.status.code(), Some(2));
}

/// A mono file is measured as one channel (BS.1770); --dual-mono
/// measures it as it plays on a stereo bus, 3.01 LU louder.
#[test]
fn mono_file_is_measured_as_one_channel() {
    let path = tmp("mono.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for &v in &sine().left {
        w.write_sample(v).unwrap();
    }
    w.finalize().unwrap();
    let run = |extra: &[&str]| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_sonder-measure"))
            .arg(&path)
            .arg("--json")
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success());
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let mono = run(&[]);
    let dual = run(&["--dual-mono"]);
    assert_eq!(
        (mono["channels"].as_u64(), dual["channels"].as_u64()),
        (Some(1), Some(2))
    );
    let (m, d) = (
        mono["integrated_lufs"].as_f64().unwrap(),
        dual["integrated_lufs"].as_f64().unwrap(),
    );
    assert!((d + 23.0).abs() < 0.1, "{d}");
    assert!((d - m - 10.0 * 2f64.log10()).abs() < 1e-6, "{m} {d}");
}

#[test]
fn measure_cli_reference_compares_at_equal_loudness() {
    let (src, loud) = (tmp("ref-src.wav"), tmp("ref-loud.wav"));
    let audio = sine();
    write_wav_f32(&src, &audio, 48_000).unwrap();
    let g = 10f32.powf(6.0 / 20.0);
    let mut louder = audio.clone();
    louder
        .left
        .iter_mut()
        .chain(louder.right.iter_mut())
        .for_each(|v| *v *= g);
    write_wav_f32(&loud, &louder, 48_000).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sonder-measure"))
        .arg(&src)
        .args(["--reference".as_ref(), loud.as_os_str()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let i = got["levels"]["integrated_lu"].as_f64().unwrap();
    assert!((i - 6.0).abs() < 0.01, "{i}");
    for b in got["bands"].as_array().unwrap() {
        if let Some(m) = b["delta"]["mean"].as_f64() {
            assert!(m.abs() < 1e-3, "{b}");
        }
    }
}
