//! sonder-signal OUT.wav noise|sine|sweep [--seconds S] [--rate HZ]
//!               [--peak DBFS] [--freq HZ] [--from HZ] [--to HZ]
//!
//! Writes a deterministic stereo float 32-bit test signal (É8 host
//! validation). Defaults: 12 s at 48 kHz, peak -12 dBFS, sine 1 kHz,
//! sweep 20 Hz to 20 kHz.

use std::process::ExitCode;

use mastering_renderer::signal::{SignalKind, generate};
use mastering_renderer::write_wav_f32;

const USAGE: &str = "usage: sonder-signal OUT.wav noise|sine|sweep [--seconds S] [--rate HZ] \
                     [--peak DBFS] [--freq HZ] [--from HZ] [--to HZ]";

fn number(it: &mut impl Iterator<Item = String>, flag: &str) -> Result<f64, String> {
    let v = it.next().ok_or(format!("{flag} needs a number"))?;
    v.parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("{flag}: invalid number: {v}"))
}

fn run(mut it: impl Iterator<Item = String>) -> Result<(), String> {
    let mut positional = Vec::new();
    let (mut seconds, mut rate, mut peak) = (12.0, 48_000.0, -12.0);
    let (mut freq, mut from, mut to) = (1000.0, 20.0, 20_000.0);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--seconds" => seconds = number(&mut it, &a)?,
            "--rate" => rate = number(&mut it, &a)?,
            "--peak" => peak = number(&mut it, &a)?,
            "--freq" => freq = number(&mut it, &a)?,
            "--from" => from = number(&mut it, &a)?,
            "--to" => to = number(&mut it, &a)?,
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            _ => positional.push(a),
        }
    }
    let [out, kind]: [String; 2] = positional
        .try_into()
        .map_err(|_| "expected OUT and a signal kind".to_string())?;
    if !(1.0..=768_000.0).contains(&rate) || rate.fract() != 0.0 {
        return Err(format!("invalid sample rate: {rate}"));
    }
    if !(seconds > 0.0 && seconds <= 3600.0) {
        return Err(format!("invalid length: {seconds} s"));
    }
    if peak > 0.0 {
        return Err(format!("peak above 0 dBFS: {peak}"));
    }
    let nyquist = rate / 2.0;
    let audible = |f: f64| f > 0.0 && f < nyquist;
    let kind = match kind.as_str() {
        "noise" => SignalKind::Noise,
        "sine" if audible(freq) => SignalKind::Sine { freq_hz: freq },
        "sweep" if audible(from) && audible(to) && from != to => SignalKind::Sweep {
            from_hz: from,
            to_hz: to,
        },
        "sine" | "sweep" => return Err(format!("frequencies must be between 0 and {nyquist} Hz")),
        k => return Err(format!("unknown signal kind: {k}")),
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let frames = (seconds * rate).round() as usize;
    let audio = generate(kind, rate, frames, peak);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    write_wav_f32(&out, &audio, rate as u32).map_err(|e| format!("{out}: {e}"))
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
