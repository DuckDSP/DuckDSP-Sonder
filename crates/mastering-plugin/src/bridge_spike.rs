//! Phase 5 É1 spike (ADR 0007): can an instance loaded by Logic open a Unix
//! socket under `~/Library/Application Support/DuckDSP/Sonder/bridge/`?
//! Built only with `--features bridge-spike`; never on the audio thread.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Once;

static START: Once = Once::new();

fn bridge_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Application Support/DuckDSP/Sonder/bridge"))
}

/// Starts one listener per process; records the outcome in `spike.log`.
pub fn start() {
    START.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("sonder-bridge-spike".into())
            .spawn(run);
    });
}

fn log(dir: &Path, msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("spike.log"))
    {
        let _ = writeln!(
            f,
            "pid {} home {:?}: {msg}",
            std::process::id(),
            std::env::var_os("HOME")
        );
    }
}

fn run() {
    let Some(dir) = bridge_dir() else { return };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        // Also try /tmp so a sandbox denial is still visible.
        let _ = std::fs::write(
            format!("/tmp/sonder-spike-{}.txt", std::process::id()),
            format!("mkdir {dir:?}: {e}"),
        );
        return;
    }
    let path = dir.join(format!("{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => return log(&dir, &format!("bind {path:?} failed: {e}")),
    };
    log(&dir, &format!("listening on {path:?}"));
    for stream in listener.incoming().flatten() {
        let mut line = String::new();
        let mut reader = BufReader::new(&stream);
        let _ = reader.read_line(&mut line);
        let mut out = &stream;
        let _ = writeln!(
            out,
            "sonder pid {} got {:?}",
            std::process::id(),
            line.trim()
        );
    }
}
