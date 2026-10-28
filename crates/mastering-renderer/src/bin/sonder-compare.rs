//! sonder-compare A.wav B.wav [--threshold DBFS] [--max-lag N] [--skip-ms MS]
//!
//! Null test: prints the residual B - A (peak, RMS, first and last frame
//! above the threshold). Exits 0 when the peak residual is below the
//! threshold (default -90 dBFS), 1 when it is not, 2 on usage or file
//! errors. With --max-lag, also reports the offset of B against A. With
//! --skip-ms, the first MS milliseconds are left out of the residual
//! (a bounce that starts from the host's previous state).

use std::process::ExitCode;

use mastering_renderer::compare::{best_lag, compare_from};
use mastering_renderer::read_wav;
use mastering_renderer::signal::db_to_gain;

const USAGE: &str = "usage: sonder-compare A.wav B.wav [--threshold DBFS] [--max-lag N] \
                     [--skip-ms MS]";

struct Args {
    a: String,
    b: String,
    threshold_db: f64,
    max_lag: usize,
    skip_ms: f64,
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional = Vec::new();
    let mut threshold_db = -90.0;
    let mut max_lag = 0;
    let mut skip_ms = 0.0;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--threshold" => {
                let v = it.next().ok_or("--threshold needs a level in dBFS")?;
                threshold_db = v
                    .parse()
                    .ok()
                    .filter(|x: &f64| x.is_finite())
                    .ok_or_else(|| format!("invalid threshold: {v}"))?;
            }
            "--max-lag" => {
                let v = it.next().ok_or("--max-lag needs a number of frames")?;
                max_lag = v.parse().map_err(|_| format!("invalid lag: {v}"))?;
            }
            "--skip-ms" => {
                let v = it.next().ok_or("--skip-ms needs a duration in ms")?;
                skip_ms = v
                    .parse()
                    .ok()
                    .filter(|x: &f64| x.is_finite() && *x >= 0.0)
                    .ok_or_else(|| format!("invalid duration: {v}"))?;
            }
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            _ => positional.push(a),
        }
    }
    let [a, b]: [String; 2] = positional
        .try_into()
        .map_err(|_| "expected A and B".to_string())?;
    Ok(Args {
        a,
        b,
        threshold_db,
        max_lag,
        skip_ms,
    })
}

fn db(x: f64) -> String {
    if x.is_finite() {
        format!("{x:.1} dBFS")
    } else {
        "silence".to_string()
    }
}

fn run(args: &Args) -> Result<bool, String> {
    let (a, sr_a) = read_wav(&args.a).map_err(|e| format!("{}: {e}", args.a))?;
    let (b, sr_b) = read_wav(&args.b).map_err(|e| format!("{}: {e}", args.b))?;
    if sr_a != sr_b {
        return Err(format!("sample rates differ: {sr_a} Hz and {sr_b} Hz"));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let skip = (args.skip_ms / 1000.0 * sr_a).round() as usize;
    let c = compare_from(&a, &b, db_to_gain(args.threshold_db), skip);
    let at = |f: usize| format!("frame {f} ({:.4} s)", f as f64 / sr_a);
    println!("A: {} ({} frames)", args.a, c.frames_a);
    println!("B: {} ({} frames)", args.b, c.frames_b);
    if skip > 0 {
        println!("skipped: the first {skip} frames ({} ms)", args.skip_ms);
    }
    if c.frames_a != c.frames_b {
        println!("lengths differ: compared the first {} frames", c.compared);
    }
    if c.bit_exact {
        println!("bit-exact");
    }
    println!(
        "residual peak: {} (L {}, R {})",
        db(c.peak_db()),
        db(20.0 * c.peak[0].log10()),
        db(20.0 * c.peak[1].log10())
    );
    if let Some((f, ch)) = c.peak_at {
        println!("  at {}, {}", at(f), ["left", "right"][ch]);
    }
    println!("residual RMS: {}", db(c.rms_db()));
    match (c.first_above, c.last_above) {
        (Some(first), Some(last)) => {
            println!("above {:.1} dBFS: from {}", args.threshold_db, at(first));
            println!("                  to {}", at(last));
        }
        _ => println!("nothing above {:.1} dBFS", args.threshold_db),
    }
    if args.max_lag > 0 {
        match best_lag(&a, &b, args.max_lag, 8192) {
            Some(lag) => println!("offset of B against A: {lag} frames"),
            None => println!("offset: A is silent, not measured"),
        }
    }
    let pass = c.compared > 0 && c.first_above.is_none();
    println!("{}", if pass { "PASS" } else { "FAIL" });
    Ok(pass)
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
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
