//! sonder-bench [--seconds S] [--rate HZ] [--block N]
//!
//! First CPU measurement (ADR 0002 É8): time spent in `Engine::process`
//! for a few fixed configurations, on 2-channel noise. Build with
//! `--release`. Reports nanoseconds per frame and the share of one core
//! needed in real time at the given rate.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use mastering_dsp::denormal::ScopedFlushToZero;
use mastering_engine::Engine;
use mastering_protocol::{EngineState, EqField, FilterType, ParamId, Slope};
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
    let json = include_str!("../../../../docs/validation/phase1-reference.json");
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
