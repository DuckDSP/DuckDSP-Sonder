//! sonder-bench [--seconds S] [--rate HZ] [--block N]
//!
//! First CPU measurement (ADR 0002 É8): time spent in `Engine::process`
//! for a few fixed configurations, on 2-channel noise. Build with
//! `--release`. Reports nanoseconds per frame and the share of one core
//! needed in real time at the given rate.
//!
//! Since ADR 0004 É4 the engine always measures its output (true peak
//! 4× on both channels, loudness): every configuration includes it. The
//! analysis lines time its parts alone, the audio → editor transport
//! (two ring pushes and one meter publication per block) and, on the UI
//! thread, the two spectra of one editor frame.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use mastering_analysis::share::{MAX_PUSH, ReadResult};
use mastering_analysis::spectrum::fft_size_for;
use mastering_analysis::{AnalysisShared, LoudnessMeter, SpectrumAnalyzer};
use mastering_dsp::TruePeakDetector;
use mastering_dsp::denormal::ScopedFlushToZero;
use mastering_engine::Engine;
use mastering_protocol::{
    CompField, EngineState, EqField, FilterType, LimiterField, ParamId, Slope, TpOversampling,
};
use mastering_renderer::signal::{SignalKind, generate};

const USAGE: &str = "usage: sonder-bench [--seconds S] [--rate HZ] [--block N]";
const RUNS: usize = 3;

/// Turn on band `n` (0-based).
fn band(s: &mut EngineState, n: usize, kind: FilterType, freq: f64, gain: f64, q: f64) {
    s.set(ParamId::eq(n, EqField::Enabled), 1.0);
    s.set(ParamId::eq(n, EqField::Type), f64::from(kind as u32));
    s.set(ParamId::eq(n, EqField::Freq), freq);
    s.set(ParamId::eq(n, EqField::Gain), gain);
    s.set(ParamId::eq(n, EqField::Q), q);
}

/// The phase 1 reference settings, typed into the plugin for the Logic
/// null test.
fn reference() -> EngineState {
    let json = include_str!("../../../mastering-tests/corpus/states/phase1-reference.json");
    EngineState::from_json(json)
        .expect("reference state parses")
        .state
}

/// Worst static case: 8 bands on, both passes at 48 dB/oct.
fn all_bands() -> EngineState {
    let mut s = EngineState::default();
    band(&mut s, 0, FilterType::HighPass, 30.0, 0.0, 0.707);
    s.set(
        ParamId::eq(0, EqField::Slope),
        f64::from(Slope::Db48 as u32),
    );
    band(&mut s, 1, FilterType::LowShelf, 100.0, 2.0, 0.707);
    band(&mut s, 2, FilterType::Bell, 300.0, -2.0, 1.5);
    band(&mut s, 3, FilterType::Bell, 1000.0, 1.0, 0.8);
    band(&mut s, 4, FilterType::Bell, 3000.0, -1.5, 2.0);
    band(&mut s, 5, FilterType::Bell, 6000.0, 2.5, 1.0);
    band(&mut s, 6, FilterType::HighShelf, 10_000.0, 1.5, 0.707);
    band(&mut s, 7, FilterType::LowPass, 19_000.0, 0.0, 0.707);
    s.set(
        ParamId::eq(7, EqField::Slope),
        f64::from(Slope::Db48 as u32),
    );
    s
}

/// The compressor on, RMS detection with the sidechain filter: its
/// most expensive path.
fn with_compressor(mut s: EngineState) -> EngineState {
    for (f, v) in [
        (CompField::Bypass, 0.0),
        (CompField::Threshold, -24.0),
        (CompField::Detection, 1.0),
        (CompField::ScHpfOn, 1.0),
        (CompField::Mix, 80.0),
    ] {
        s.set(ParamId::comp(f), v);
    }
    s
}

/// The limiter on and limiting (noise at -12 dBFS, `input_db` in), with
/// 4× or 8× detection. +12 dB limits hard: the 8x detection then runs on
/// almost every sample. +4 dB limits the peaks only, as on a typical
/// master: the 8x bound skips most of them (ADR 0005 É2).
fn with_limiter(mut s: EngineState, x8: bool, input_db: f64) -> EngineState {
    for (f, v) in [
        (LimiterField::Bypass, 0.0),
        (LimiterField::Input, input_db),
        (LimiterField::TpOversampling, if x8 { 1.0 } else { 0.0 }),
    ] {
        s.set(ParamId::limiter(f), v);
    }
    s
}

struct Scenario {
    name: &'static str,
    state: EngineState,
    /// Move every band's frequency and gain every block, so the smoothed
    /// coefficients are recomputed on every sample (ramp path).
    automate: bool,
}

fn time_once(sc: &Scenario, input: &[Vec<f32>; 2], rate: f64, block: usize) -> Duration {
    let mut engine = Engine::new();
    engine.prepare(rate, block);
    engine.apply_state(&sc.state, true);
    let mut l = input[0].clone();
    let mut r = input[1].clone();
    let mut spent = Duration::ZERO;
    for (k, (lb, rb)) in l.chunks_mut(block).zip(r.chunks_mut(block)).enumerate() {
        let start = Instant::now();
        if sc.automate {
            let up = k % 2 == 0;
            for n in 0..8 {
                let base = sc.state.get(ParamId::eq(n, EqField::Freq));
                engine.set_param(
                    ParamId::eq(n, EqField::Freq),
                    base * if up { 1.1 } else { 0.9 },
                );
                engine.set_param(ParamId::eq(n, EqField::Gain), if up { 3.0 } else { -3.0 });
            }
        }
        engine.process(lb, rb);
        spent += start.elapsed();
    }
    std::hint::black_box((&l, &r));
    spent
}

/// The engine's output meters alone: true peak 4× per channel and
/// loudness.
fn time_meters(input: &[Vec<f32>; 2], rate: f64, block: usize) -> Duration {
    let mut tp = [
        TruePeakDetector::new(TpOversampling::X4),
        TruePeakDetector::new(TpOversampling::X4),
    ];
    let mut loudness = LoudnessMeter::new(rate);
    let mut peak = 0.0f32;
    let start = Instant::now();
    for (lb, rb) in input[0].chunks(block).zip(input[1].chunks(block)) {
        for (ch, x) in [lb, rb].into_iter().enumerate() {
            for &s in x {
                peak = peak.max(tp[ch].process_sample(s));
            }
        }
        loudness.process(lb, rb);
    }
    let t = start.elapsed();
    std::hint::black_box((peak, loudness.integrated_lufs()));
    t
}

/// Audio side of the editor transport, editor open.
fn time_transport(input: &[Vec<f32>; 2], block: usize) -> Duration {
    let shared = AnalysisShared::default();
    let mut engine = Engine::new();
    let start = Instant::now();
    for (lb, rb) in input[0].chunks(block).zip(input[1].chunks(block)) {
        for (l, r) in lb.chunks(MAX_PUSH).zip(rb.chunks(MAX_PUSH)) {
            shared.pre.push(l, r);
            shared.post.push(l, r);
        }
        shared.meters.publish(&engine.take_meters());
    }
    start.elapsed()
}

/// UI thread: one editor frame (two ring reads, two spectra), in µs.
fn time_spectrum_frame(input: &[Vec<f32>; 2], rate: f64) -> f64 {
    let shared = AnalysisShared::default();
    for (l, r) in input[0]
        .chunks(MAX_PUSH)
        .zip(input[1].chunks(MAX_PUSH))
        .take(64)
    {
        shared.pre.push(l, r);
        shared.post.push(l, r);
    }
    let n = fft_size_for(rate);
    let mut an = [
        SpectrumAnalyzer::new(n, rate),
        SpectrumAnalyzer::new(n, rate),
    ];
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    let frames = 600;
    let start = Instant::now();
    for _ in 0..frames {
        for (ring, a) in [&shared.pre, &shared.post].into_iter().zip(&mut an) {
            if let ReadResult::Ok { .. } = ring.read_latest(&mut l, &mut r) {
                a.update(&l, &r, 1.0 / 60.0);
            }
        }
    }
    std::hint::black_box(an[0].bins_db());
    start.elapsed().as_secs_f64() * 1e6 / f64::from(frames)
}

fn number(it: &mut impl Iterator<Item = String>, flag: &str) -> Result<f64, String> {
    let v = it.next().ok_or(format!("{flag} needs a number"))?;
    v.parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && *x > 0.0)
        .ok_or_else(|| format!("{flag}: invalid number: {v}"))
}

fn run(mut it: impl Iterator<Item = String>) -> Result<(), String> {
    let (mut seconds, mut rate, mut block) = (30.0, 48_000.0, 512.0);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--seconds" => seconds = number(&mut it, &a)?,
            "--rate" => rate = number(&mut it, &a)?,
            "--block" => block = number(&mut it, &a)?,
            "-h" | "--help" => return Err(String::new()),
            s => return Err(format!("unknown argument: {s}")),
        }
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (frames, block) = ((seconds * rate) as usize, block as usize);
    let audio = generate(SignalKind::Noise, rate, frames, -12.0);
    let input = [audio.left, audio.right];
    let _ftz = ScopedFlushToZero::new();

    let scenarios = [
        Scenario {
            name: "defaults (EQ off)",
            state: EngineState::default(),
            automate: false,
        },
        Scenario {
            name: "reference (3 bands)",
            state: reference(),
            automate: false,
        },
        Scenario {
            name: "8 bands, 48 dB/oct passes",
            state: all_bands(),
            automate: false,
        },
        Scenario {
            name: "8 bands, automated every block",
            state: all_bands(),
            automate: true,
        },
        Scenario {
            name: "8 bands + compressor (RMS)",
            state: with_compressor(all_bands()),
            automate: false,
        },
        Scenario {
            name: "8 bands + comp + limiter 4x",
            state: with_limiter(with_compressor(all_bands()), false, 12.0),
            automate: false,
        },
        Scenario {
            name: "8 bands + comp + limiter 8x",
            state: with_limiter(with_compressor(all_bands()), true, 12.0),
            automate: false,
        },
        Scenario {
            name: "  same, +4 dB in, limiter 4x",
            state: with_limiter(with_compressor(all_bands()), false, 4.0),
            automate: false,
        },
        Scenario {
            name: "  same, +4 dB in, limiter 8x",
            state: with_limiter(with_compressor(all_bands()), true, 4.0),
            automate: false,
        },
    ];
    println!("{frames} frames at {rate} Hz, blocks of {block}, best of {RUNS} runs");
    println!(
        "{:<34} {:>10} {:>12}",
        "configuration", "ns/frame", "% of a core"
    );
    for sc in &scenarios {
        let best = (0..RUNS)
            .map(|_| time_once(sc, &input, rate, block))
            .min()
            .unwrap_or_default();
        let ns_per_frame = best.as_secs_f64() * 1e9 / frames as f64;
        let core = best.as_secs_f64() / seconds * 100.0;
        println!("{:<34} {:>10.1} {:>11.3}%", sc.name, ns_per_frame, core);
    }
    let parts: [(&str, &dyn Fn() -> Duration); 2] = [
        ("analysis: meters alone", &|| {
            time_meters(&input, rate, block)
        }),
        ("analysis: transport (editor open)", &|| {
            time_transport(&input, block)
        }),
    ];
    for (name, time) in parts {
        let best = (0..RUNS).map(|_| time()).min().unwrap_or_default();
        let ns_per_frame = best.as_secs_f64() * 1e9 / frames as f64;
        let core = best.as_secs_f64() / seconds * 100.0;
        println!("{name:<34} {ns_per_frame:>10.1} {core:>11.3}%");
    }
    let us = (0..RUNS)
        .map(|_| time_spectrum_frame(&input, rate))
        .fold(f64::INFINITY, f64::min);
    println!(
        "UI: one editor frame, 2 spectra of {} points: {us:.0} µs ({:.2}% of a core at 60 frames/s)",
        fft_size_for(rate),
        us * 60.0 / 1e4
    );
    Ok(())
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
