//! Run the non-regression corpus.
//!
//! sonder-corpus [--check]          compare with corpus/expected (default)
//! sonder-corpus --bless            record the current renders as expected
//! sonder-corpus --list             list the cases
//! sonder-corpus --write-wav DIR    write each case's input and output
//!
//! `--filter TEXT` keeps the cases whose name contains TEXT (not with
//! `--bless`, which rewrites the whole file). `--strict` (CI, Mac
//! validation) fails a case with no hash for this platform, so a
//! metrics-only pass cannot become permanent; so does the environment
//! variable `SONDER_CORPUS_STRICT`, as for `cargo test`.

use std::path::PathBuf;
use std::process::ExitCode;

use mastering_renderer::write_wav_f32;
use mastering_tests::fingerprint::{self, ExpectedFile, Verdict};
use mastering_tests::{Case, cases};

enum Mode {
    Check,
    Bless,
    List,
    WriteWav(PathBuf),
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: sonder-corpus [--check | --bless | --list | --write-wav DIR] [--filter TEXT] [--strict]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut mode = Mode::Check;
    let mut filter = None;
    // Same switch as the test suite (CI sets it).
    let mut strict = std::env::var_os("SONDER_CORPUS_STRICT").is_some();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--check" => mode = Mode::Check,
            "--bless" => mode = Mode::Bless,
            "--list" => mode = Mode::List,
            "--strict" => strict = true,
            "--write-wav" => match args.next() {
                Some(d) => mode = Mode::WriteWav(d.into()),
                None => return usage(),
            },
            "--filter" => match args.next() {
                Some(f) => filter = Some(f),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let all = cases();
    let selected: Vec<Case> = all
        .iter()
        .filter(|c| filter.as_ref().is_none_or(|f| c.name.contains(f.as_str())))
        .cloned()
        .collect();
    match mode {
        Mode::List => {
            for c in &selected {
                println!("{:40} {}", c.name, c.describe());
            }
            ExitCode::SUCCESS
        }
        Mode::WriteWav(dir) => write_wavs(&selected, &dir),
        Mode::Bless => {
            if filter.is_some() {
                eprintln!("--bless rewrites every case: no --filter");
                return ExitCode::from(2);
            }
            let old = ExpectedFile::load().ok();
            let fps = fingerprint::fingerprint_all(&all);
            let new = fingerprint::bless(old.as_ref(), &all, &fps, &fingerprint::platform());
            let changed = all
                .iter()
                .filter(|c| {
                    old.as_ref().and_then(|o| o.cases.get(&c.name)) != new.cases.get(&c.name)
                })
                .count();
            if let Err(e) = new.save() {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
            println!(
                "blessed {} cases for {} ({changed} changed): {}",
                all.len(),
                fingerprint::platform(),
                fingerprint::expected_path().display()
            );
            ExitCode::SUCCESS
        }
        Mode::Check => check(&selected, strict),
    }
}

fn check(selected: &[Case], strict: bool) -> ExitCode {
    let expected = match ExpectedFile::load() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let platform = fingerprint::platform();
    let fps = fingerprint::fingerprint_all(selected);
    let (mut failed, mut unhashed) = (0, 0);
    for (case, fp) in selected.iter().zip(&fps) {
        match fingerprint::check(case, expected.cases.get(&case.name), fp, &platform) {
            Verdict::Pass => println!("PASS     {}", case.name),
            Verdict::PassNoHash if strict => {
                failed += 1;
                println!(
                    "FAIL     {} (strict: no hash for {platform}, bless it)",
                    case.name
                );
            }
            Verdict::PassNoHash => {
                unhashed += 1;
                println!(
                    "PASS*    {} (metrics only: no hash for {platform})",
                    case.name
                );
            }
            Verdict::Fail(diffs) => {
                failed += 1;
                println!("FAIL     {}", case.name);
                for d in diffs {
                    println!("         {d}");
                }
            }
        }
    }
    println!(
        "{} cases, {failed} failed, {unhashed} without a {platform} hash",
        selected.len()
    );
    if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn write_wavs(selected: &[Case], dir: &std::path::Path) -> ExitCode {
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("{}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    for c in selected {
        let stem = c.name.replace(['/', '@'], "_");
        let input = c.input();
        let output = c.render();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let sr = c.sample_rate as u32;
        for (suffix, audio) in [("in", &input), ("out", &output)] {
            let path = dir.join(format!("{stem}.{suffix}.wav"));
            if let Err(e) = write_wav_f32(&path, audio, sr) {
                eprintln!("{}: {e}", path.display());
                return ExitCode::FAILURE;
            }
        }
        println!("{stem}");
    }
    ExitCode::SUCCESS
}
