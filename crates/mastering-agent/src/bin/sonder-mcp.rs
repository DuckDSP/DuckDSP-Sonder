//! sonder-mcp [--sessions-dir DIR] [--presets-dir DIR] [--bridge-dir DIR]
//!
//! MCP server for Sonder over stdio (ADR 0005 É6): any MCP client (Claude
//! Code, Codex, …) starts it and talks MCP on its stdin / stdout. Sessions
//! go to DIR, else `$SONDER_SESSIONS_DIR`, else the platform's data folder
//! (`~/Library/Application Support/DuckDSP/Sonder/Sessions` on macOS).
//! Presets go to the presets DIR, else `$SONDER_PRESETS_DIR`, else
//! Sonder's preset folder (`…/DuckDSP/Sonder/Presets`).
//! Plugin instances (mode B) are looked for in the bridge DIR, else
//! `$SONDER_BRIDGE_DIR`, else `…/DuckDSP/Sonder/bridge`.
//! Diagnostics go to stderr: stdout carries the protocol only.

use std::path::PathBuf;
use std::process::ExitCode;

use mastering_agent::mcp::SonderServer;
use rmcp::ServiceExt;
use rmcp::transport::stdio;

const USAGE: &str = "usage: sonder-mcp [--sessions-dir DIR] [--presets-dir DIR] [--bridge-dir DIR]";

type Dirs = (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>);

fn parse(mut it: impl Iterator<Item = String>) -> Result<Dirs, String> {
    let mut dir = None;
    let mut presets = None;
    let mut bridge = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sessions-dir" => {
                dir = Some(PathBuf::from(
                    it.next().ok_or("--sessions-dir needs a folder")?,
                ))
            }
            "--presets-dir" => {
                presets = Some(PathBuf::from(
                    it.next().ok_or("--presets-dir needs a folder")?,
                ));
            }
            "--bridge-dir" => {
                bridge = Some(PathBuf::from(
                    it.next().ok_or("--bridge-dir needs a folder")?,
                ));
            }
            "--version" => {
                eprintln!("sonder-mcp {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok((dir, presets, bridge))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let (dir, presets, bridge) = match parse(std::env::args().skip(1)) {
        Ok(d) => d,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let service = match SonderServer::new(dir, presets)
        .with_bridge_dir(bridge)
        .serve(stdio())
        .await
    {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sonder-mcp: {e}");
            return ExitCode::FAILURE;
        }
    };
    match service.waiting().await {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("sonder-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}
