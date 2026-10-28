//! sonder-render IN.wav OUT.wav [--state STATE.json] [--block N]
//!               [--set FRAME:KEY=VALUE]... [--report REPORT.json]
//!
//! Renders IN through the Sonder engine and writes OUT as stereo float
//! 32-bit WAV at the input sample rate. STATE is an engine state or a
//! preset (same JSON, with a name). Without --state, the engine runs
//! at its defaults (bit-exact pass-through). Each --set changes one
//! parameter (plain value) at a frame, as host automation would. With
//! --report, also writes the measurements of the input and the output
//! (`{"input": …, "output": …}`, the reports of sonder-measure --json;
//! a mono input is measured as one channel, the output is stereo).

use std::process::ExitCode;

use mastering_protocol::{EngineState, ParamId};
use mastering_renderer::{
    AutomationPoint, RenderOptions, measure, measure_file, read_wav_channels, render, write_wav_f32,
};

const USAGE: &str = "usage: sonder-render IN.wav OUT.wav [--state STATE.json] [--block N] \
                     [--set FRAME:KEY=VALUE]... [--report REPORT.json]";

struct Args {
    input: String,
    output: String,
    state: Option<String>,
    block: usize,
    automation: Vec<AutomationPoint>,
    report: Option<String>,
}

/// `FRAME:KEY=VALUE`, e.g. `192000:eq.band2.enabled=0`.
fn parse_set(v: &str) -> Result<AutomationPoint, String> {
    let bad = || format!("invalid --set {v}: expected FRAME:KEY=VALUE");
    let (frame, rest) = v.split_once(':').ok_or_else(bad)?;
    let (key, value) = rest.split_once('=').ok_or_else(bad)?;
    let frame = frame.parse().map_err(|_| bad())?;
    let id = ParamId::from_key(key).ok_or_else(|| format!("unknown parameter: {key}"))?;
    let plain = value
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(bad)?;
    Ok(AutomationPoint { frame, id, plain })
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional = Vec::new();
    let mut state = None;
    let mut block = RenderOptions::default().block_size;
    let mut automation = Vec::new();
    let mut report = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--state" => state = Some(it.next().ok_or("--state needs a file")?),
            "--block" => {
                let v = it.next().ok_or("--block needs a number")?;
                block = v
                    .parse()
                    .ok()
                    .filter(|&b| b > 0)
                    .ok_or_else(|| format!("invalid block size: {v}"))?;
            }
            "--report" => report = Some(it.next().ok_or("--report needs a file")?),
            "--set" => automation.push(parse_set(&it.next().ok_or("--set needs a value")?)?),
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            _ => positional.push(a),
        }
    }
    let [input, output]: [String; 2] = positional
        .try_into()
        .map_err(|_| "expected IN and OUT".to_string())?;
    if same_file(&input, &output) {
        return Err(format!(
            "OUT is the same file as IN ({input}): refusing to overwrite the input"
        ));
    }
    if let Some(r) = &report
        && (same_file(r, &input) || same_file(r, &output))
    {
        return Err(format!("REPORT is the same file as IN or OUT ({r})"));
    }
    Ok(Args {
        input,
        output,
        state,
        block,
        automation,
        report,
    })
}

/// Whether two paths name the same file: same text, or both exist and
/// resolve to the same place (symlinks, `./`, `..`).
fn same_file(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn run(args: &Args) -> Result<(), String> {
    let state = match &args.state {
        None => EngineState::default(),
        Some(path) => {
            let json = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let loaded = EngineState::from_json(&json).map_err(|e| format!("{path}: {e}"))?;
            for k in &loaded.unknown_keys {
                eprintln!("warning: {path}: unknown parameter ignored: {k}");
            }
            for k in &loaded.adjusted_keys {
                eprintln!("warning: {path}: value out of range, adjusted: {k}");
            }
            loaded.state
        }
    };
    let (input, sr, channels) =
        read_wav_channels(&args.input).map_err(|e| format!("{}: {e}", args.input))?;
    let opts = RenderOptions {
        block_size: args.block,
        automation: args.automation.clone(),
        ..RenderOptions::default()
    };
    let out = render(&input, sr, &state, &opts);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    write_wav_f32(&args.output, &out, sr as u32).map_err(|e| format!("{}: {e}", args.output))?;
    if let Some(path) = &args.report {
        let json = serde_json::json!({
            "input": measure_file(&input, sr, channels, false),
            "output": measure(&out, sr),
        });
        let text = serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?;
        std::fs::write(path, text + "\n").map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
