//! Mastering sessions driven by an agent (ADR 0005 É5, cahier §8).
//!
//! A [`Session`] works on one source WAV file and keeps everything it
//! produces in one folder:
//!
//! ```text
//! <root>/<name>/
//!   session.json             source (path, size, fingerprint), sample rate, current state
//!   history.jsonl            one event per line, append only
//!   snapshots/NNN-<name>.json
//!   renders/rNNN.wav, rNNN.json   render + its state and analysis
//!   proposals/NNN.json       proposals and their status
//!   exports/<name>-master-NNN-<format>.wav
//!   report.md                readable report, rewritten on demand
//! ```
//!
//! Rules (ADR 0005 §5):
//! - the source is never written, everything goes under the session
//!   folder;
//! - every change of state goes through [`mastering_protocol::apply_changes`]
//!   (validated, atomic) and is logged with its rationale and author;
//! - a render is the offline engine's output for the current state, the
//!   same bits as `sonder-render`;
//! - the source's fingerprint is checked before every render: a source
//!   edited behind the session's back is an error, not a silent mix.
//!
//! No MCP here: the `sonder-mcp` server (É6) maps its tools onto this API.

mod compare;
mod error;
mod history;
#[cfg(unix)]
pub mod live;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod observations;
mod report;
mod session;
mod time;

pub use compare::{BandDelta, Comparison, LevelDeltas, RenderRef, Summary};
pub use error::AgentError;
pub use history::{Author, Event, EventKind, Rationale, RationaleKind};
pub use session::{
    Proposal, ProposalId, ProposalStatus, RenderId, RenderInfo, RenderRange, SUPPORTED_RATES,
    Session, SnapshotId, SnapshotInfo, SourceInfo, default_presets_dir, default_root,
};
