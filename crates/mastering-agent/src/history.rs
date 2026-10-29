//! The session's history: one JSON event per line, append only
//! (cahier §6.3 « historique des interventions », §8.4).

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use mastering_protocol::{AppliedChange, EngineState, ParamId};
use serde::{Deserialize, Serialize};

use crate::error::{AgentError, io};

/// Who asked for an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    Agent,
    User,
}

/// What a justification rests on (cahier §8.4): the agent must say
/// which of these it is giving.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RationaleKind {
    /// A measured fact ("true peak is +0.4 dBTP").
    Measurement,
    /// A technical hypothesis ("the low end is probably masking").
    Hypothesis,
    /// A matter of taste ("a little more air").
    Aesthetic,
    /// A result checked by measuring a render.
    Verified,
}

/// Why a change was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rationale {
    pub text: String,
    pub kind: RationaleKind,
}

impl Rationale {
    pub fn new(kind: RationaleKind, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Open,
    Apply,
    Snapshot,
    Restore,
    Render,
    Compare,
    /// Compared the source with reference tracks.
    Reference,
    Propose,
    Reject,
    Revert,
    Export,
}

/// One change as logged: plain values before and after.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoggedChange {
    pub key: String,
    pub old: f64,
    pub new: f64,
}

impl From<&AppliedChange> for LoggedChange {
    fn from(c: &AppliedChange) -> Self {
        Self {
            key: c.key.to_string(),
            old: c.old,
            new: c.new,
        }
    }
}

/// One line of `history.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// 1, 2, 3… in the order of the file.
    pub seq: u64,
    /// UTC, ISO 8601.
    pub time: String,
    pub author: Author,
    pub kind: EventKind,
    /// State changes this event made, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<LoggedChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<Rationale>,
    /// Kind-specific facts (snapshot id and name, render id and range,
    /// compared renders…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

pub(crate) fn append(path: &Path, event: &Event) -> Result<(), AgentError> {
    let mut line = serde_json::to_string(event).expect("events serialize");
    line.push('\n');
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(io(path))?;
    f.write_all(line.as_bytes()).map_err(io(path))?;
    f.sync_data().map_err(io(path))
}

pub(crate) fn read(path: &Path) -> Result<Vec<Event>, AgentError> {
    let f = std::fs::File::open(path).map_err(io(path))?;
    let mut out = Vec::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line.map_err(io(path))?;
        if line.trim().is_empty() {
            continue;
        }
        out.push(
            serde_json::from_str(&line).map_err(|e| AgentError::Corrupt {
                path: path.to_path_buf(),
                error: format!("line {}: {e}", i + 1),
            })?,
        );
    }
    Ok(out)
}

/// The state the history leads to: defaults, then every logged change
/// in order. Equal to the session's state when the log is complete.
pub(crate) fn replay(events: &[Event]) -> Result<EngineState, String> {
    let mut s = EngineState::default();
    for e in events {
        for c in &e.changes {
            let id = ParamId::from_key(&c.key)
                .ok_or_else(|| format!("event {}: unknown key {}", e.seq, c.key))?;
            s.set(id, c.new);
        }
    }
    Ok(s)
}
