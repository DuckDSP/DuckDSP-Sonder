//! É8 host-validation tooling: test signals, null-test comparison,
//! reference state, and the sonder-signal / sonder-compare /
//! sonder-render --set command lines.

use std::path::PathBuf;
use std::process::Command;

use mastering_protocol::{EngineState, ParamId};
use mastering_renderer::compare::{best_lag, compare, compare_from, gain_to_db};
use mastering_renderer::signal::{SignalKind, db_to_gain, generate};
use mastering_renderer::{
    AutomationPoint, RenderOptions, StereoAudio, read_wav, render, write_wav_f32,
};

const SR: f64 = 48_000.0;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sonder-validation-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn peak(s: &[f32]) -> f64 {
    s.iter().fold(0.0f64, |m, x| m.max(f64::from(x.abs())))
}

#[test]
fn signals_are_deterministic_and_at_the_requested_peak() {
    let kinds = [
        SignalKind::Noise,
        SignalKind::Sine { freq_hz: 997.0 },
        SignalKind::Sweep {
            from_hz: 20.0,
            to_hz: 20_000.0,
        },
    ];
    for kind in kinds {
        let a = generate(kind, SR, 48_000, -12.0);
        assert_eq!(a, generate(kind, SR, 48_000, -12.0), "{kind:?}");
        assert_eq!(a.frames(), 48_000);
        for ch in [&a.left, &a.right] {
            let p = gain_to_db(peak(ch));
            assert!((-12.1..=-12.0).contains(&p), "{kind:?}: peak {p} dBFS");
        }
    }
    let noise = generate(SignalKind::Noise, SR, 1000, -12.0);
    assert_ne!(noise.left, noise.right, "noise channels are independent");
}

#[test]
fn sweep_rises_from_its_start_to_its_end_frequency() {
    let a = generate(
        SignalKind::Sweep {
            from_hz: 100.0,
            to_hz: 10_000.0,
        },
        SR,
        480_000,
        -6.0,
    );
    // Zero crossings in 0.1 s windows at both ends: about 2 per cycle.
    let crossings = |s: &[f32]| {
        s.windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count()
    };
    let start = crossings(&a.left[..4_800]) as f64 / 0.1 / 2.0;
    let end = crossings(&a.left[480_000 - 4_800..]) as f64 / 0.1 / 2.0;
    assert!((95.0..=115.0).contains(&start), "start {start} Hz");
    assert!((9_000.0..=10_100.0).contains(&end), "end {end} Hz");
}

#[test]
fn identical_files_null_completely() {
    let a = generate(SignalKind::Noise, SR, 10_000, -12.0);
    let c = compare(&a, &a.clone(), db_to_gain(-90.0));
    assert!(c.bit_exact);
    assert_eq!(c.peak, [0.0, 0.0]);
    assert_eq!(c.peak_db(), f64::NEG_INFINITY);
    assert_eq!(c.first_above, None);
    assert_eq!(c.compared, 10_000);
}

#[test]
fn residual_reports_level_position_and_extent() {
    let a = generate(SignalKind::Noise, SR, 10_000, -12.0);
    let mut b = a.clone();
    b.right[1234] += 0.01; // -40 dBFS
    b.left[5678] += 0.000_01; // -100 dBFS: below the threshold
    b.left[7000] += 0.001; // -60 dBFS
    let c = compare(&a, &b, db_to_gain(-90.0));
    assert!(!c.bit_exact);
    assert!((c.peak_db() + 40.0).abs() < 0.01, "{}", c.peak_db());
    assert_eq!(c.peak_at, Some((1234, 1)));
    assert_eq!(c.first_above, Some(1234));
    assert_eq!(c.last_above, Some(7000));
}

#[test]
fn skipped_frames_are_left_out_of_the_residual() {
    let a = generate(SignalKind::Noise, SR, 10_000, -12.0);
    let mut b = a.clone();
    b.left[10] += 0.1; // inside the skipped start
    b.right[2_000] += 0.001; // -60 dBFS, after it
    let c = compare_from(&a, &b, db_to_gain(-90.0), 960);
    assert_eq!(c.compared, 10_000 - 960);
    assert_eq!(c.peak_at, Some((2_000, 1)), "frame numbers stay absolute");
    assert!((c.peak_db() + 60.0).abs() < 0.01, "{}", c.peak_db());
    assert_eq!((c.first_above, c.last_above), (Some(2_000), Some(2_000)));

    b.right[2_000] = a.right[2_000];
    let c = compare_from(&a, &b, db_to_gain(-90.0), 960);
    assert!(c.bit_exact, "only the skipped start differs");
    assert!(!compare(&a, &b, db_to_gain(-90.0)).bit_exact);
    // Skipping past the end compares nothing.
    assert_eq!(compare_from(&a, &b, 0.0, 20_000).compared, 0);
}

#[test]
fn different_lengths_compare_the_common_part() {
    let a = generate(SignalKind::Noise, SR, 10_000, -12.0);
    let b = StereoAudio {
        left: a.left[..9_000].to_vec(),
        right: a.right[..9_000].to_vec(),
    };
    let c = compare(&a, &b, db_to_gain(-90.0));
    assert_eq!((c.frames_a, c.frames_b, c.compared), (10_000, 9_000, 9_000));
    assert!(!c.bit_exact, "a length difference is not bit-exact");
    assert_eq!(c.first_above, None);
}

#[test]
fn lag_is_found_in_both_directions() {
    let a = generate(SignalKind::Noise, SR, 30_000, -12.0);
    let delay = |s: &[f32], n: usize| {
        let mut v = vec![0.0; n];
        v.extend_from_slice(&s[..s.len() - n]);
        v
    };
    let late = StereoAudio {
        left: delay(&a.left, 37),
        right: delay(&a.right, 37),
    };
    assert_eq!(best_lag(&a, &late, 100, 8192), Some(37));
    assert_eq!(best_lag(&late, &a, 100, 8192), Some(-37));
    assert_eq!(best_lag(&a, &a, 100, 8192), Some(0));
    let silent = StereoAudio {
        left: vec![0.0; 1000],
        right: vec![0.0; 1000],
    };
    assert_eq!(best_lag(&silent, &a, 100, 8192), None);
}

/// The reference settings Vincent types into the plugin
/// (docs/phase1-logic-checklist.md). Bands are numbered from 1 there.
#[test]
fn reference_state_is_valid_and_as_documented() {
    let json = include_str!("../../mastering-tests/corpus/states/phase1-reference.json");
    let loaded = EngineState::from_json(json).unwrap();
    assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
    assert!(
        loaded.adjusted_keys.is_empty(),
        "{:?}",
        loaded.adjusted_keys
    );
    let get = |key: &str| loaded.state.get(ParamId::from_key(key).unwrap());
    assert_eq!(get("eq.band1.type"), 4.0, "band 1 High Pass");
    assert_eq!(get("eq.band1.slope"), 3.0, "band 1 24 dB/Oct");
    assert_eq!(get("eq.band1.freq_hz"), 80.0);
    assert_eq!(get("eq.band1.q"), std::f64::consts::FRAC_1_SQRT_2);
    assert_eq!(get("eq.band2.type"), 0.0, "band 2 Bell");
    assert_eq!(get("eq.band2.q"), 1.0);
    assert_eq!(get("eq.band3.type"), 2.0, "band 3 High Shelf");
    assert_eq!(get("eq.band4.enabled"), 0.0);
    assert_eq!(get("output.gain_db"), -3.0);
}

#[test]
fn signal_cli_writes_the_library_signal() {
    let path = tmp("sweep.wav");
    let status = Command::new(env!("CARGO_BIN_EXE_sonder-signal"))
        .arg(&path)
        .args([
            "sweep",
            "--seconds",
            "0.5",
            "--rate",
            "44100",
            "--peak",
            "-6",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let (audio, sr) = read_wav(&path).unwrap();
    assert_eq!(sr, 44_100.0);
    let expected = generate(
        SignalKind::Sweep {
            from_hz: 20.0,
            to_hz: 20_000.0,
        },
        44_100.0,
        22_050,
        -6.0,
    );
    assert_eq!(audio, expected);
}

#[test]
fn signal_cli_rejects_bad_arguments() {
    let bin = env!("CARGO_BIN_EXE_sonder-signal");
    let out = tmp("bad.wav");
    let out = out.to_str().unwrap();
    let code = |args: &[&str]| Command::new(bin).args(args).output().unwrap().status.code();
    assert_eq!(code(&[]), Some(2));
    assert_eq!(code(&[out, "square"]), Some(2));
    assert_eq!(code(&[out, "sine", "--freq", "30000"]), Some(2));
    assert_eq!(code(&[out, "noise", "--peak", "3"]), Some(2));
    assert_eq!(code(&[out, "noise", "--rate", "0"]), Some(2));
    assert_eq!(code(&[out, "noise", "--seconds", "-1"]), Some(2));
}

#[test]
fn compare_cli_exit_code_follows_the_threshold() {
    let a = generate(SignalKind::Noise, SR, 4_800, -12.0);
    let mut b = a.clone();
    b.left[100] += 0.000_1; // -80 dBFS
    let (pa, pb) = (tmp("cmp-a.wav"), tmp("cmp-b.wav"));
    write_wav_f32(&pa, &a, 48_000).unwrap();
    write_wav_f32(&pb, &b, 48_000).unwrap();
    let bin = env!("CARGO_BIN_EXE_sonder-compare");
    let run = |b: &PathBuf, extra: &[&str]| {
        Command::new(bin)
            .arg(&pa)
            .arg(b)
            .args(extra)
            .output()
            .unwrap()
    };
    let same = run(&pa, &["--max-lag", "50"]);
    assert_eq!(same.status.code(), Some(0));
    let text = String::from_utf8_lossy(&same.stdout);
    assert!(
        text.contains("bit-exact") && text.contains("offset of B against A: 0 frames"),
        "{text}"
    );

    let differ = run(&pb, &[]);
    assert_eq!(
        differ.status.code(),
        Some(1),
        "-80 dBFS fails the -90 default"
    );
    assert!(String::from_utf8_lossy(&differ.stdout).contains("frame 100"));
    assert_eq!(run(&pb, &["--threshold", "-70"]).status.code(), Some(0));
    // Frame 100 is at 2.08 ms: skipping 3 ms passes, 2 ms does not.
    assert_eq!(run(&pb, &["--skip-ms", "3"]).status.code(), Some(0));
    assert_eq!(run(&pb, &["--skip-ms", "2"]).status.code(), Some(1));
    assert_eq!(run(&pb, &["--skip-ms", "-1"]).status.code(), Some(2));

    let other_rate = tmp("cmp-44k.wav");
    write_wav_f32(&other_rate, &a, 44_100).unwrap();
    assert_eq!(run(&other_rate, &[]).status.code(), Some(2));
}

#[test]
fn render_cli_set_matches_library_automation() {
    let input = generate(SignalKind::Noise, SR, 20_000, -12.0);
    let (in_path, out_path) = (tmp("set-in.wav"), tmp("set-out.wav"));
    write_wav_f32(&in_path, &input, 48_000).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_sonder-render"))
        .arg(&in_path)
        .arg(&out_path)
        .args([
            "--set",
            "5000:output.gain_db=-6",
            "--set",
            "12000:eq.bypass=1",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let (out, _) = read_wav(&out_path).unwrap();
    let opts = RenderOptions {
        automation: vec![
            AutomationPoint {
                frame: 5000,
                id: ParamId::OUTPUT_GAIN,
                plain: -6.0,
            },
            AutomationPoint {
                frame: 12_000,
                id: ParamId::EQ_BYPASS,
                plain: 1.0,
            },
        ],
        ..RenderOptions::default()
    };
    assert_eq!(out, render(&input, SR, &EngineState::default(), &opts));
    assert_eq!(
        out.left[..5000],
        input.left[..5000],
        "unchanged before the change"
    );
    assert_ne!(out.left[5000..5100], input.left[5000..5100]);
}

#[test]
fn render_cli_rejects_bad_set() {
    let bin = env!("CARGO_BIN_EXE_sonder-render");
    let code = |v: &str| {
        Command::new(bin)
            .args(["a.wav", "b.wav", "--set", v])
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(code("100"), Some(2));
    assert_eq!(code("x:output.gain_db=1"), Some(2));
    assert_eq!(code("100:no.such.param=1"), Some(2));
    assert_eq!(code("100:output.gain_db=abc"), Some(2));
}

/// AUv2 hosts store parameters as normalized f32: the values Logic
/// hands back are the reference values rounded through f32. The null
/// test threshold (-90 dBFS) must hold through that rounding, or a
/// correct plugin would fail it.
#[test]
fn f32_host_rounding_stays_under_the_null_threshold() {
    let json = include_str!("../../mastering-tests/corpus/states/phase1-reference.json");
    let reference = EngineState::from_json(json).unwrap().state;
    let mut rounded = EngineState::default();
    for id in ParamId::all() {
        let kind = id.spec().kind;
        #[allow(clippy::cast_possible_truncation)]
        let host = f64::from(kind.normalize(reference.get(id)) as f32);
        rounded.set(id, kind.denormalize(host));
    }
    let input = generate(SignalKind::Noise, SR, 96_000, -12.0);
    let a = render(&input, SR, &reference, &RenderOptions::default());
    let b = render(&input, SR, &rounded, &RenderOptions::default());
    let c = compare(&a, &b, db_to_gain(-90.0));
    println!("f32 rounding residual: {:.1} dBFS", c.peak_db());
    assert_eq!(c.first_above, None, "residual {:.1} dBFS", c.peak_db());
}
