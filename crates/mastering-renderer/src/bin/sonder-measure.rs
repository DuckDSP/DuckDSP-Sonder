//! sonder-measure IN.wav [--json] [--dual-mono] [--full] [--reference REF.wav]...
//!
//! Measurement report of IN (ADR 0004 §3.3): integrated loudness, loudness
//! range, maximum momentary and short-term loudness (BS.1770-4, EBU R128),
//! true peak (4x), sample peak, RMS, crest factor, PLR, clipped samples
//! and the short-term loudness over time. Text by default, JSON with
//! --json. A mono file is measured as BS.1770 measures it (one channel);
//! --dual-mono measures it as it plays on a stereo bus instead (the same
//! signal on both channels, 3 LU louder).
//!
//! --full prints the whole-file analysis as JSON (ADR 0005 É3): the same
//! report under `levels`, plus the average spectrum, band energies, stereo
//! image and 3 s sections. A mono file is then analyzed as it plays on a
//! stereo bus.
//!
//! --reference REF.wav (repeatable) prints, as JSON, IN compared with the
//! references at equal loudness (phase 4 É11): deltas reference − IN of
//! the levels, spectrum, bands, stereo image and sections, averaged over
//! the references with their spread.

use std::process::ExitCode;

use mastering_analysis::compare_reference;
use mastering_renderer::{Report, analyze, measure_file, read_wav_channels};

const USAGE: &str =
    "usage: sonder-measure IN.wav [--json] [--dual-mono] [--full] [--reference REF.wav]...";

struct Args {
    input: String,
    json: bool,
    dual_mono: bool,
    full: bool,
    references: Vec<String>,
}

fn parse(it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional = Vec::new();
    let mut json = false;
    let mut dual_mono = false;
    let mut full = false;
    let mut references = Vec::new();
    let mut it = it;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--reference" => references.push(it.next().ok_or("--reference needs a file")?),
            "--json" => json = true,
            "--dual-mono" => dual_mono = true,
            "--full" => full = true,
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            _ => positional.push(a),
        }
    }
    let [input]: [String; 1] = positional
        .try_into()
        .map_err(|_| "expected IN".to_string())?;
    Ok(Args {
        input,
        json,
        dual_mono,
        full,
        references,
    })
}

fn level(x: Option<f64>, unit: &str) -> String {
    x.map_or_else(|| format!("-inf {unit}"), |v| format!("{v:.2} {unit}"))
}

fn text(r: &Report) -> String {
    let pair =
        |a: [Option<f64>; 2], unit: &str| format!("{} / {}", level(a[0], unit), level(a[1], unit));
    let mut s = String::new();
    s += &format!(
        "duration           {:.3} s ({} frames at {} Hz, {})\n",
        r.duration_s,
        r.frames,
        r.sample_rate,
        if r.channels == 1 { "mono" } else { "stereo" }
    );
    s += &format!("integrated         {}\n", level(r.integrated_lufs, "LUFS"));
    s += &format!("loudness range     {:.2} LU\n", r.loudness_range_lu);
    s += &format!(
        "max momentary      {}\n",
        level(r.max_momentary_lufs, "LUFS")
    );
    s += &format!(
        "max short-term     {}\n",
        level(r.max_short_term_lufs, "LUFS")
    );
    s += &format!(
        "true peak          {}  (L / R: {})\n",
        level(r.max_true_peak_dbtp, "dBTP"),
        pair(r.true_peak_dbtp, "dBTP")
    );
    s += &format!(
        "sample peak        {}  (L / R: {})\n",
        level(r.max_sample_peak_dbfs, "dBFS"),
        pair(r.sample_peak_dbfs, "dBFS")
    );
    s += &format!("RMS                {}\n", level(r.rms_dbfs, "dBFS"));
    s += &format!("crest factor       {}\n", level(r.crest_factor_db, "dB"));
    s += &format!("PLR                {}\n", level(r.plr_db, "dB"));
    s += &format!("clipped samples    {}\n", r.clipped_samples);
    if !r.short_term_series.is_empty() {
        s += "short-term (LUFS, per second from 3 s)\n";
        for p in &r.short_term_series {
            s += &format!(
                "  {:>8.1} s  {}\n",
                p.time_s,
                level(p.short_term_lufs, "").trim_end()
            );
        }
    }
    s
}

fn run(args: &Args) -> Result<(), String> {
    let (audio, sr, channels) =
        read_wav_channels(&args.input).map_err(|e| format!("{}: {e}", args.input))?;
    if !args.references.is_empty() {
        let mut refs = Vec::new();
        for r in &args.references {
            let (a, sr, _) = read_wav_channels(r).map_err(|e| format!("{r}: {e}"))?;
            refs.push(analyze(&a, sr));
        }
        let c = compare_reference(&analyze(&audio, sr), &refs);
        let json = serde_json::to_string_pretty(&c).map_err(|e| e.to_string())?;
        println!("{json}");
        return Ok(());
    }
    if args.full {
        let json = serde_json::to_string_pretty(&analyze(&audio, sr)).map_err(|e| e.to_string())?;
        println!("{json}");
        return Ok(());
    }
    let report = measure_file(&audio, sr, channels, args.dual_mono);
    if args.json {
        let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        println!("{json}");
    } else {
        print!("{}", text(&report));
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
