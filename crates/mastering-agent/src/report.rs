//! `report.md`: the session for a human reader (cahier §6.3).

use std::fmt::Write;

use mastering_protocol::{EngineState, diff};

use crate::compare::{RenderRef, Summary};
use crate::error::AgentError;
use crate::history::{Author, EventKind};
use crate::session::Session;

fn num(x: Option<f64>, unit: &str) -> String {
    x.map_or_else(|| "–".to_string(), |v| format!("{v:.1} {unit}"))
}

pub(crate) fn markdown(s: &mut Session) -> Result<String, AgentError> {
    let mut out = String::new();
    let src = s.source().clone();
    let _ = writeln!(out, "# Sonder session: {}\n", s.name());
    let _ = writeln!(
        out,
        "Source: `{}` ({:.1} s, {} Hz, {} ch). Opened {}. Folder: `{}`.\n",
        src.path.display(),
        src.duration_s,
        src.sample_rate,
        src.channels,
        s.created(),
        s.dir().display()
    );

    let _ = writeln!(out, "## Current settings\n");
    let changed = diff(&EngineState::default(), s.state());
    if changed.is_empty() {
        let _ = writeln!(out, "All parameters at their defaults (neutral).\n");
    } else {
        let _ = writeln!(out, "| Parameter | Value |\n|---|---|");
        for c in &changed {
            let _ = writeln!(out, "| `{}` | {} |", c.key, c.new_text);
        }
        out.push('\n');
    }

    let _ = writeln!(out, "## Measurements\n");
    let _ = writeln!(
        out,
        "| | Range | Integrated | True peak | LRA | PLR | Correlation |\n|---|---|---|---|---|---|---|"
    );
    let mut rows = vec![(
        RenderRef::Source,
        "source".to_string(),
        "whole file".to_string(),
    )];
    for r in s.renders() {
        rows.push((
            RenderRef::Render(r.id),
            format!("r{:03}", r.id.0),
            format!("{:.1} s from {:.1} s", r.length_s, r.start_s),
        ));
    }
    for (r, name, range) in rows {
        let m = Summary::of(s.analyze(r)?);
        let _ = writeln!(
            out,
            "| {name} | {range} | {} | {} | {:.1} LU | {} | {} |",
            num(m.integrated_lufs, "LUFS"),
            num(m.true_peak_dbtp, "dBTP"),
            m.loudness_range_lu,
            num(m.plr_db, "dB"),
            m.correlation
                .map_or_else(|| "–".into(), |c| format!("{c:.2}")),
        );
    }
    out.push('\n');

    if !s.snapshots().is_empty() {
        let _ = writeln!(out, "## Snapshots\n");
        for snap in s.snapshots() {
            let _ = writeln!(
                out,
                "- {} **{}** ({}) {}",
                snap.id.0, snap.name, snap.created, snap.note
            );
        }
        out.push('\n');
    }

    let _ = writeln!(out, "## History\n");
    for e in s.history()? {
        let who = match e.author {
            Author::Agent => "agent",
            Author::User => "user",
        };
        let what = match e.kind {
            EventKind::Open => "opened the session".to_string(),
            EventKind::Apply => format!("changed {} parameter(s)", e.changes.len()),
            EventKind::Snapshot => "saved a snapshot".to_string(),
            EventKind::Restore => format!("restored a snapshot ({} change(s))", e.changes.len()),
            EventKind::Render => "rendered".to_string(),
            EventKind::Compare => "compared".to_string(),
            EventKind::Reference => "compared with reference(s)".to_string(),
            EventKind::Propose => "proposed changes".to_string(),
            EventKind::Reject => "rejected a proposal".to_string(),
            EventKind::Export => format!(
                "exported the {}",
                e.detail
                    .as_ref()
                    .and_then(|d| d.get("export"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("session")
            ),
            EventKind::Revert => format!("reverted a proposal ({} change(s))", e.changes.len()),
        };
        let _ = write!(out, "{}. {} — {who} {what}", e.seq, e.time);
        if let Some(d) = &e.detail {
            if let Some(name) = d.get("name").and_then(|v| v.as_str()) {
                let _ = write!(out, " \"{name}\"");
            }
            if let Some(id) = d.get("proposal") {
                let _ = write!(out, " #{id}");
            }
            if let Some(id) = d.get("render") {
                let _ = write!(out, " r{id:0>3}");
            }
        }
        out.push('\n');
        for c in &e.changes {
            let _ = writeln!(out, "   - `{}`: {} → {}", c.key, c.old, c.new);
        }
        if let Some(r) = &e.rationale {
            let _ = writeln!(out, "   - why ({:?}): {}", r.kind, r.text);
        }
    }
    Ok(out)
}
