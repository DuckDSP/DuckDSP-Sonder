//! sonder-render IN.wav OUT.wav [--state STATE.json] [--block N]
//!
//! Renders IN through the Sonder engine and writes OUT as stereo float
//! 32-bit WAV at the input sample rate. Without --state, the engine runs
//! at its defaults (bit-exact pass-through).

use std::process::ExitCode;

use mastering_protocol::EngineState;
use mastering_renderer::{RenderOptions, read_wav, render, write_wav_f32};

const USAGE: &str = "usage: sonder-render IN.wav OUT.wav [--state STATE.json] [--block N]";

struct Args {
    input: String,
    output: String,
    state: Option<String>,
    block: usize,
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional = Vec::new();
    let mut state = None;
    let mut block = RenderOptions::default().block_size;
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
    Ok(Args {
        input,
        output,
        state,
        block,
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
    let (input, sr) = read_wav(&args.input).map_err(|e| format!("{}: {e}", args.input))?;
    let opts = RenderOptions {
        block_size: args.block,
        automation: Vec::new(),
    };
    let out = render(&input, sr, &state, &opts);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    write_wav_f32(&args.output, &out, sr as u32).map_err(|e| format!("{}: {e}", args.output))?;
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
