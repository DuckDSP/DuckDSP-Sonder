use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use mastering_analysis::ReferenceComparison;
use mastering_analysis::full::AnalysisReport;
use mastering_protocol::{
    AppliedChange, EngineState, ParamChange, ParamId, Preset, apply_changes, diff,
};
use mastering_renderer::export::{ExportFormat, write_master};
use mastering_renderer::{RenderOptions, StereoAudio, read_wav_channels, render, write_wav_f32};
use serde::{Deserialize, Serialize};

use crate::compare::{self, Comparison, RenderRef};
use crate::error::{AgentError, io};
use crate::history::{self, Author, Event, EventKind, LoggedChange, Rationale};
use crate::time;

/// Sample rates the engine is specified for (cahier §3.1).
pub const SUPPORTED_RATES: [f64; 6] =
    [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];

/// Format of `session.json`.
const SESSION_FORMAT: u32 = 1;
/// Audio rendered before a segment and dropped, so that the compressor
/// and the limiter enter the segment settled.
pub(crate) const PRE_ROLL_S: f64 = 3.0;
/// Step of the loudest-segment search.
const LOUDEST_STEP_S: f64 = 0.5;

/// Where sessions go by default: `$SONDER_SESSIONS_DIR`, else
/// `~/Library/Application Support/DuckDSP/Sonder/Sessions` on macOS and
/// the platform's data folder elsewhere (ADR 0005 §5.3). `None` without
/// a home folder.
#[must_use]
pub fn default_root() -> Option<PathBuf> {
    env_dir("SONDER_SESSIONS_DIR").or_else(|| Some(data_dir()?.join("Sessions")))
}

/// Where Sonder's preset browser reads user presets (the same folder as
/// `mastering_ui::presets::default_user_dir`): `$SONDER_PRESETS_DIR`, else
/// `~/Library/Application Support/DuckDSP/Sonder/Presets` on macOS.
#[must_use]
pub fn default_presets_dir() -> Option<PathBuf> {
    env_dir("SONDER_PRESETS_DIR").or_else(|| Some(data_dir()?.join("Presets")))
}

pub(crate) fn env_dir(k: &str) -> Option<PathBuf> {
    std::env::var_os(k)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// `…/DuckDSP/Sonder` in the platform's data folder.
pub(crate) fn data_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        env_dir("HOME")?.join("Library/Application Support")
    } else if cfg!(windows) {
        env_dir("APPDATA")?
    } else {
        env_dir("XDG_DATA_HOME").or_else(|| env_dir("HOME").map(|h| h.join(".local/share")))?
    };
    Some(base.join("DuckDSP/Sonder"))
}

/// File name for a preset name, by the preset browser's rule
/// (`mastering_ui::presets::file_stem`): letters, digits, spaces, `-` and
/// `_` kept, anything else replaced, so a name cannot leave the folder.
fn preset_stem(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "preset".into() } else { s }
}

/// The source file as the session first read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceInfo {
    /// Absolute path.
    pub path: PathBuf,
    pub bytes: u64,
    /// FNV-1a 64 of the file's bytes, hex: detects an edited source.
    pub fingerprint: String,
    pub sample_rate: f64,
    pub channels: u16,
    pub frames: u64,
    pub duration_s: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SnapshotId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RenderId(pub u32);

/// What part of the source a render covers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RenderRange {
    Full,
    Segment {
        start_s: f64,
        length_s: f64,
    },
    /// The loudest stretch of the source of this length (RMS energy,
    /// half-second steps): the usual place to judge a master.
    Loudest {
        length_s: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: SnapshotId,
    pub name: String,
    pub note: String,
    pub created: String,
    /// Plain values by key, as `EngineState::to_json` writes them.
    pub state: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderInfo {
    pub id: RenderId,
    pub range: RenderRange,
    /// Where the render starts in the source, and its length, seconds.
    pub start_s: f64,
    pub length_s: f64,
    pub created: String,
    /// The WAV, relative to the session folder.
    pub file: PathBuf,
    /// The state it was rendered with.
    pub state: serde_json::Value,
    /// Snapshot whose state it matched, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotId>,
}

#[derive(Serialize, Deserialize)]
struct SessionFile {
    format: u32,
    name: String,
    created: String,
    source: SourceInfo,
    state: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProposalId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// Waiting for the user's decision.
    Pending,
    Applied,
    Rejected,
    /// Applied, then undone.
    Reverted,
}

/// Changes the agent suggests, held until the user decides (ADR 0005 É7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: ProposalId,
    pub created: String,
    pub changes: Vec<ParamChange>,
    pub rationale: Rationale,
    pub status: ProposalStatus,
    /// What applying it changed (empty until applied).
    #[serde(default)]
    pub applied: Vec<LoggedChange>,
    /// Why it was rejected, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A mastering session: see the crate documentation.
pub struct Session {
    dir: PathBuf,
    name: String,
    created: String,
    source: SourceInfo,
    audio: StereoAudio,
    state: EngineState,
    seq: u64,
    snapshots: Vec<SnapshotInfo>,
    renders: Vec<RenderInfo>,
    proposals: Vec<Proposal>,
    /// Analyses by (render or source range), computed on demand.
    analyses: HashMap<AnalysisKey, AnalysisReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AnalysisKey {
    /// Source frames `start..end`.
    Source(u64, u64),
    Render(RenderId),
}

fn fnv64(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn state_value(s: &EngineState) -> serde_json::Value {
    serde_json::from_str(&s.to_json()).expect("state JSON is valid")
}

fn state_from(v: &serde_json::Value, path: &Path) -> Result<EngineState, AgentError> {
    EngineState::from_json(&v.to_string())
        .map(|l| l.state)
        .map_err(|e| AgentError::Corrupt {
            path: path.to_path_buf(),
            error: e.to_string(),
        })
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), AgentError> {
    let mut text = serde_json::to_string_pretty(value).expect("session files serialize");
    text.push('\n');
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(io(&tmp))?;
    fs::rename(&tmp, path).map_err(io(path))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, AgentError> {
    let text = fs::read_to_string(path).map_err(io(path))?;
    serde_json::from_str(&text).map_err(|e| AgentError::Corrupt {
        path: path.to_path_buf(),
        error: e.to_string(),
    })
}

fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "session".to_string()
    } else {
        s.chars().take(48).collect()
    }
}

fn read_source(path: &Path) -> Result<(SourceInfo, StereoAudio), AgentError> {
    let bytes = fs::read(path).map_err(io(path))?;
    let (audio, sr, channels) = read_wav_channels(path).map_err(|e| AgentError::Audio {
        path: path.to_path_buf(),
        error: e.to_string(),
    })?;
    if !SUPPORTED_RATES.contains(&sr) {
        return Err(AgentError::UnsupportedRate(sr));
    }
    let frames = audio.frames() as u64;
    #[allow(clippy::cast_precision_loss)]
    let info = SourceInfo {
        path: path.to_path_buf(),
        bytes: bytes.len() as u64,
        fingerprint: fnv64(&bytes),
        sample_rate: sr,
        channels,
        frames,
        duration_s: frames as f64 / sr,
    };
    Ok((info, audio))
}

impl Session {
    /// Open a new session on `source` (a WAV file), in a new folder under
    /// `root` named after `name` (or the file) and the time. The state
    /// starts at the engine defaults (everything neutral).
    ///
    /// # Errors
    /// Unreadable or unsupported source, or a folder that cannot be made.
    pub fn open(source: &Path, root: &Path, name: Option<&str>) -> Result<Self, AgentError> {
        let source = fs::canonicalize(source).map_err(io(source))?;
        let (info, audio) = read_source(&source)?;
        let now = time::now_s();
        let stem = name.map_or_else(
            || {
                source
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            },
            str::to_string,
        );
        let base = format!("{}-{}", slug(&stem), time::compact(now));
        fs::create_dir_all(root).map_err(io(root))?;
        let mut dir = root.join(&base);
        let mut n = 2;
        while dir.exists() {
            dir = root.join(format!("{base}-{n}"));
            n += 1;
        }
        for sub in ["", "snapshots", "renders", "proposals"] {
            fs::create_dir_all(dir.join(sub)).map_err(io(dir.join(sub)))?;
        }
        let mut s = Self {
            dir,
            name: stem,
            created: time::iso(now),
            source: info,
            audio,
            state: EngineState::default(),
            seq: 0,
            snapshots: Vec::new(),
            renders: Vec::new(),
            proposals: Vec::new(),
            analyses: HashMap::new(),
        };
        s.save()?;
        let detail = serde_json::json!({ "source": s.source });
        s.log(Author::User, EventKind::Open, &[], None, Some(detail))?;
        Ok(s)
    }

    /// Reopen a session folder. The source must be unchanged.
    ///
    /// # Errors
    /// Missing or corrupt session files, or a changed source.
    pub fn resume(dir: &Path) -> Result<Self, AgentError> {
        let dir = fs::canonicalize(dir).map_err(io(dir))?;
        let file_path = dir.join("session.json");
        let file: SessionFile = read_json(&file_path)?;
        if file.format != SESSION_FORMAT {
            return Err(AgentError::Corrupt {
                path: file_path,
                error: format!("session format {} (expected {SESSION_FORMAT})", file.format),
            });
        }
        let (info, audio) = read_source(&file.source.path)?;
        if info.fingerprint != file.source.fingerprint || info.bytes != file.source.bytes {
            return Err(AgentError::SourceChanged(file.source.path));
        }
        let state = state_from(&file.state, &file_path)?;
        let mut snapshots: Vec<SnapshotInfo> = Vec::new();
        let mut renders: Vec<RenderInfo> = Vec::new();
        for (sub, is_snapshot) in [("snapshots", true), ("renders", false)] {
            let d = dir.join(sub);
            let mut entries: Vec<PathBuf> = fs::read_dir(&d)
                .map_err(io(&d))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect();
            entries.sort();
            for p in entries {
                if is_snapshot {
                    snapshots.push(read_json(&p)?);
                } else {
                    let r: RenderInfo = read_json(&p)?;
                    // The file is joined to the session folder and handed
                    // out: only `renders/rNNN.wav` for its own id.
                    if r.file != Path::new(&format!("renders/r{:03}.wav", r.id.0)) {
                        return Err(AgentError::Corrupt {
                            path: p,
                            error: format!(
                                "render file {}: expected renders/r{:03}.wav",
                                r.file.display(),
                                r.id.0
                            ),
                        });
                    }
                    renders.push(r);
                }
            }
        }
        // Sessions from before É7 have no proposals folder.
        let pdir = dir.join("proposals");
        let mut proposals: Vec<Proposal> = Vec::new();
        if pdir.is_dir() {
            let mut entries: Vec<PathBuf> = fs::read_dir(&pdir)
                .map_err(io(&pdir))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect();
            entries.sort();
            for p in entries {
                proposals.push(read_json(&p)?);
            }
        }
        let seq = history::read(&dir.join("history.jsonl"))?
            .last()
            .map_or(0, |e| e.seq);
        Ok(Self {
            dir,
            name: file.name,
            created: file.created,
            source: info,
            audio,
            state,
            seq,
            snapshots,
            renders,
            proposals,
            analyses: HashMap::new(),
        })
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn created(&self) -> &str {
        &self.created
    }

    #[must_use]
    pub fn source(&self) -> &SourceInfo {
        &self.source
    }

    #[must_use]
    pub fn state(&self) -> &EngineState {
        &self.state
    }

    #[must_use]
    pub fn snapshots(&self) -> &[SnapshotInfo] {
        &self.snapshots
    }

    #[must_use]
    pub fn renders(&self) -> &[RenderInfo] {
        &self.renders
    }

    /// The whole history, oldest first.
    ///
    /// # Errors
    /// Unreadable `history.jsonl`.
    pub fn history(&self) -> Result<Vec<Event>, AgentError> {
        history::read(&self.dir.join("history.jsonl"))
    }

    /// The state the history replays to; equal to [`state`](Self::state)
    /// unless the log was tampered with.
    ///
    /// # Errors
    /// Unreadable history, or a key this build does not know.
    pub fn replay_history(&self) -> Result<EngineState, AgentError> {
        history::replay(&self.history()?).map_err(|error| AgentError::Corrupt {
            path: self.dir.join("history.jsonl"),
            error,
        })
    }

    /// Apply `changes`, all or nothing (see `mastering_protocol::apply_changes`),
    /// and log them with `why`. A change from the agent needs a rationale.
    ///
    /// # Errors
    /// [`AgentError::Changes`] with every refused change (nothing
    /// applied); an empty rationale; I/O.
    pub fn apply(
        &mut self,
        changes: &[ParamChange],
        why: Option<Rationale>,
        author: Author,
    ) -> Result<Vec<AppliedChange>, AgentError> {
        check_rationale(why.as_ref(), author)?;
        if changes.is_empty() {
            return Err(AgentError::Invalid("no changes given".into()));
        }
        let mut next = self.state;
        let applied = apply_changes(&mut next, changes).map_err(AgentError::Changes)?;
        self.state = next;
        self.save()?;
        self.log(author, EventKind::Apply, &applied, why, None)?;
        Ok(applied)
    }

    /// Save the current state under `name`.
    ///
    /// # Errors
    /// Empty name; I/O.
    pub fn snapshot(
        &mut self,
        name: &str,
        note: &str,
        author: Author,
    ) -> Result<SnapshotId, AgentError> {
        if name.trim().is_empty() {
            return Err(AgentError::Invalid("a snapshot needs a name".into()));
        }
        let id = SnapshotId(self.snapshots.last().map_or(1, |s| s.id.0 + 1));
        let info = SnapshotInfo {
            id,
            name: name.trim().to_string(),
            note: note.to_string(),
            created: time::iso(time::now_s()),
            state: state_value(&self.state),
        };
        let path = self
            .dir
            .join("snapshots")
            .join(format!("{:03}-{}.json", id.0, slug(name)));
        write_json(&path, &info)?;
        self.snapshots.push(info);
        let detail = serde_json::json!({ "snapshot": id, "name": name.trim(), "note": note });
        self.log(author, EventKind::Snapshot, &[], None, Some(detail))?;
        Ok(id)
    }

    /// Go back to snapshot `id`. Returns the changes this made (empty
    /// when the state already matched).
    ///
    /// # Errors
    /// Unknown snapshot; I/O.
    pub fn restore(
        &mut self,
        id: SnapshotId,
        why: Option<Rationale>,
        author: Author,
    ) -> Result<Vec<AppliedChange>, AgentError> {
        let snap = self
            .snapshots
            .iter()
            .find(|s| s.id == id)
            .ok_or(AgentError::UnknownSnapshot(id.0))?;
        let target = state_from(&snap.state, &self.dir.join("snapshots"))?;
        let changes = diff(&self.state, &target);
        let detail = serde_json::json!({ "snapshot": id, "name": snap.name });
        self.state = target;
        self.save()?;
        self.log(author, EventKind::Restore, &changes, why, Some(detail))?;
        Ok(changes)
    }

    #[must_use]
    pub fn proposals(&self) -> &[Proposal] {
        &self.proposals
    }

    /// Hold `changes` as a pending proposal: checked now (a proposal
    /// that could not apply is refused), the state is not touched.
    ///
    /// # Errors
    /// Refused changes; no changes; an empty rationale; I/O.
    pub fn propose(
        &mut self,
        changes: &[ParamChange],
        why: Rationale,
    ) -> Result<ProposalId, AgentError> {
        check_rationale(Some(&why), Author::Agent)?;
        if changes.is_empty() {
            return Err(AgentError::Invalid("no changes given".into()));
        }
        let mut trial = self.state;
        apply_changes(&mut trial, changes).map_err(AgentError::Changes)?;
        let id = ProposalId(self.proposals.last().map_or(1, |p| p.id.0 + 1));
        let p = Proposal {
            id,
            created: time::iso(time::now_s()),
            changes: changes.to_vec(),
            rationale: why.clone(),
            status: ProposalStatus::Pending,
            applied: Vec::new(),
            reason: None,
        };
        self.write_proposal(&p)?;
        let detail = serde_json::json!({ "proposal": id, "changes": changes });
        self.proposals.push(p);
        self.log(
            Author::Agent,
            EventKind::Propose,
            &[],
            Some(why),
            Some(detail),
        )?;
        Ok(id)
    }

    /// Apply a pending proposal, with its rationale.
    ///
    /// # Errors
    /// Unknown or not pending; I/O.
    pub fn apply_proposal(
        &mut self,
        id: ProposalId,
        author: Author,
    ) -> Result<Vec<AppliedChange>, AgentError> {
        let i = self.pending(id)?;
        let mut next = self.state;
        let applied =
            apply_changes(&mut next, &self.proposals[i].changes).map_err(AgentError::Changes)?;
        self.state = next;
        self.save()?;
        let p = &mut self.proposals[i];
        p.status = ProposalStatus::Applied;
        p.applied = applied.iter().map(LoggedChange::from).collect();
        let p = p.clone();
        self.write_proposal(&p)?;
        let detail = serde_json::json!({ "proposal": id });
        self.log(
            author,
            EventKind::Apply,
            &applied,
            Some(p.rationale),
            Some(detail),
        )?;
        Ok(applied)
    }

    /// Turn a pending proposal down; the state is not touched.
    ///
    /// # Errors
    /// Unknown or not pending; I/O.
    pub fn reject_proposal(
        &mut self,
        id: ProposalId,
        reason: Option<&str>,
        author: Author,
    ) -> Result<(), AgentError> {
        let i = self.pending(id)?;
        let p = &mut self.proposals[i];
        p.status = ProposalStatus::Rejected;
        p.reason = reason.map(str::to_string).filter(|r| !r.trim().is_empty());
        let p = p.clone();
        self.write_proposal(&p)?;
        let detail = serde_json::json!({ "proposal": id, "reason": p.reason });
        self.log(author, EventKind::Reject, &[], None, Some(detail))
    }

    /// Undo an applied proposal: its parameters go back to their values
    /// before it, bit for bit. Refused when one of them changed since
    /// (restore a snapshot instead).
    ///
    /// # Errors
    /// Unknown or not applied; parameters changed since; I/O.
    pub fn revert_proposal(
        &mut self,
        id: ProposalId,
        author: Author,
    ) -> Result<Vec<AppliedChange>, AgentError> {
        let i = self
            .proposals
            .iter()
            .position(|p| p.id == id)
            .ok_or(AgentError::UnknownProposal(id.0))?;
        let p = &self.proposals[i];
        if p.status != ProposalStatus::Applied {
            return Err(AgentError::Invalid(format!(
                "proposal {} is {:?}, only an applied one can be reverted",
                id.0, p.status
            )));
        }
        let mut next = self.state;
        for c in p.applied.iter().rev() {
            let pid = ParamId::from_key(&c.key).ok_or_else(|| {
                AgentError::Invalid(format!("unknown key {} in proposal {}", c.key, id.0))
            })?;
            if next.get(pid).to_bits() != c.new.to_bits() {
                return Err(AgentError::Invalid(format!(
                    "{} changed since proposal {} was applied: restore a snapshot instead",
                    c.key, id.0
                )));
            }
            next.set(pid, c.old);
        }
        let changes = diff(&self.state, &next);
        self.state = next;
        self.save()?;
        self.proposals[i].status = ProposalStatus::Reverted;
        let p = self.proposals[i].clone();
        self.write_proposal(&p)?;
        let detail = serde_json::json!({ "proposal": id });
        self.log(author, EventKind::Revert, &changes, None, Some(detail))?;
        Ok(changes)
    }

    fn pending(&self, id: ProposalId) -> Result<usize, AgentError> {
        let i = self
            .proposals
            .iter()
            .position(|p| p.id == id)
            .ok_or(AgentError::UnknownProposal(id.0))?;
        match self.proposals[i].status {
            ProposalStatus::Pending => Ok(i),
            s => Err(AgentError::Invalid(format!(
                "proposal {} is already {s:?}",
                id.0
            ))),
        }
    }

    fn write_proposal(&self, p: &Proposal) -> Result<(), AgentError> {
        write_json(
            &self
                .dir
                .join("proposals")
                .join(format!("{:03}.json", p.id.0)),
            p,
        )
    }

    /// Render the whole file with the current settings and write it as
    /// the master in `exports/` (see `mastering_renderer::export`: TPDF
    /// dither for 16 and 24 bits, none for float). Returns its path.
    ///
    /// # Errors
    /// A changed source; I/O.
    pub fn export_master(
        &mut self,
        format: ExportFormat,
        author: Author,
    ) -> Result<PathBuf, AgentError> {
        self.check_source()?;
        let sr = self.source.sample_rate;
        // One dither only: an integer export dithers itself, at its own
        // depth, so the plugin's dither is left out of its render. A
        // float export keeps the plugin's (it is the only one).
        let mut state = self.state;
        if format != ExportFormat::Float32 {
            state.set(mastering_protocol::ParamId::DITHER, 0.0);
        }
        let out = render(&self.audio, sr, &state, &RenderOptions::default());
        let dir = self.dir.join("exports");
        fs::create_dir_all(&dir).map_err(io(&dir))?;
        // A non-finite sample (NaN, inf) in the source is played as
        // silence by the engine; one in the render would be written as
        // silence. Either way the master would hide it: refuse.
        for (what, a) in [("source", &self.audio), ("render", &out)] {
            if let Some(i) = a.left.iter().chain(&a.right).position(|v| !v.is_finite()) {
                return Err(AgentError::Invalid(format!(
                    "the {what} has a non-finite sample (index {i}): nothing exported"
                )));
            }
        }
        // Next number after the highest one there, so deleting an old
        // export never makes a new one reuse a number.
        let n = fs::read_dir(&dir)
            .map_err(io(&dir))?
            .filter_map(|e| {
                let name = e.ok()?.file_name().to_string_lossy().into_owned();
                let (_, tail) = name.rsplit_once("-master-")?;
                tail.get(..3)?.parse::<u32>().ok()
            })
            .max()
            .unwrap_or(0)
            + 1;
        let kind = match format {
            ExportFormat::Float32 => "float".to_string(),
            f => format!("{}bit", f.bits()),
        };
        let path = dir.join(format!("{}-master-{n:03}-{kind}.wav", slug(&self.name)));
        // Reserve the name: an existing file is never overwritten.
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(io(&path))?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        write_master(&path, &out, sr as u32, format).map_err(|e| AgentError::Audio {
            path: path.clone(),
            error: e.to_string(),
        })?;
        let detail = serde_json::json!({
            "export": "master", "file": path, "bits": format.bits(),
            "dither": format != ExportFormat::Float32, "state": state_value(&self.state),
        });
        self.log(author, EventKind::Export, &[], None, Some(detail))?;
        Ok(path)
    }

    /// Write the current settings as a user preset named `name` in `dir`
    /// (Sonder's preset folder), readable by the plugin's browser and by
    /// `sonder-render --state`. An existing preset of that name is
    /// replaced only with `replace`.
    ///
    /// # Errors
    /// Empty name; the preset exists; I/O.
    pub fn export_preset(
        &mut self,
        name: &str,
        description: &str,
        dir: &Path,
        replace: bool,
        author: Author,
    ) -> Result<PathBuf, AgentError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AgentError::Invalid("a preset needs a name".into()));
        }
        fs::create_dir_all(dir).map_err(io(dir))?;
        let path = dir.join(format!("{}.json", preset_stem(name)));
        if path.exists() && !replace {
            return Err(AgentError::Invalid(format!(
                "a preset named {name} exists ({}): pass replace to overwrite it",
                path.display()
            )));
        }
        let preset = Preset {
            name: name.to_string(),
            author: "Sonder agent".to_string(),
            description: description.to_string(),
            state: self.state,
        };
        fs::write(&path, preset.to_json()).map_err(io(&path))?;
        let detail = serde_json::json!({ "export": "preset", "file": path, "name": name });
        self.log(author, EventKind::Export, &[], None, Some(detail))?;
        Ok(path)
    }

    /// Source frames covered by `range`, after checking it.
    fn frames_of(&self, range: RenderRange) -> Result<(usize, usize), AgentError> {
        let sr = self.source.sample_rate;
        let n = self.audio.frames();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let to_frames = |s: f64| (s * sr).round().max(0.0) as usize;
        match range {
            RenderRange::Full => Ok((0, n)),
            RenderRange::Segment { start_s, length_s } => {
                if !(start_s.is_finite() && length_s.is_finite())
                    || start_s < 0.0
                    || length_s <= 0.0
                {
                    return Err(AgentError::Invalid(
                        "a segment needs start_s >= 0 and length_s > 0".into(),
                    ));
                }
                let start = to_frames(start_s);
                if start >= n {
                    return Err(AgentError::Invalid(format!(
                        "the segment starts after the end of the file ({:.1} s)",
                        self.source.duration_s
                    )));
                }
                Ok((start, (start + to_frames(length_s)).min(n)))
            }
            RenderRange::Loudest { length_s } => {
                if !length_s.is_finite() || length_s <= 0.0 {
                    return Err(AgentError::Invalid("length_s must be > 0".into()));
                }
                let len = to_frames(length_s).max(1);
                if len >= n {
                    return Ok((0, n));
                }
                let step = to_frames(LOUDEST_STEP_S).max(1);
                // Energy per step, then the best run of steps.
                let energies: Vec<f64> = (0..n.div_ceil(step))
                    .map(|i| {
                        let (a, b) = (i * step, ((i + 1) * step).min(n));
                        (a..b)
                            .map(|j| {
                                let (l, r) = (
                                    f64::from(self.audio.left[j]),
                                    f64::from(self.audio.right[j]),
                                );
                                l * l + r * r
                            })
                            .sum()
                    })
                    .collect();
                let steps = len.div_ceil(step);
                let last_start = (n - len) / step;
                let mut best = (0usize, f64::MIN);
                for i in 0..=last_start {
                    let e: f64 = energies[i..(i + steps).min(energies.len())].iter().sum();
                    if e > best.1 {
                        best = (i, e);
                    }
                }
                let start = best.0 * step;
                Ok((start, start + len))
            }
        }
    }

    /// Check that the source on disk is still the one the session read.
    fn check_source(&self) -> Result<(), AgentError> {
        let p = &self.source.path;
        let bytes = fs::read(p).map_err(io(p))?;
        if bytes.len() as u64 != self.source.bytes || fnv64(&bytes) != self.source.fingerprint {
            return Err(AgentError::SourceChanged(p.clone()));
        }
        Ok(())
    }

    /// Render `range` of the source with the current state, write it to
    /// `renders/rNNN.wav` and log it. A segment is rendered with up to
    /// 3 s of the source before it (dropped), so the dynamics enter it
    /// settled; a full render is the same bits as `sonder-render`.
    ///
    /// # Errors
    /// Invalid range, changed source, I/O.
    pub fn render(&mut self, range: RenderRange, author: Author) -> Result<RenderId, AgentError> {
        self.check_source()?;
        let (start, end) = self.frames_of(range)?;
        let sr = self.source.sample_rate;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let pre = start.min((PRE_ROLL_S * sr) as usize);
        let input = StereoAudio {
            left: self.audio.left[start - pre..end].to_vec(),
            right: self.audio.right[start - pre..end].to_vec(),
        };
        let mut out = render(&input, sr, &self.state, &RenderOptions::default());
        out.left.drain(..pre);
        out.right.drain(..pre);

        let id = RenderId(self.renders.last().map_or(1, |r| r.id.0 + 1));
        let file = PathBuf::from("renders").join(format!("r{:03}.wav", id.0));
        let wav = self.dir.join(&file);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        write_wav_f32(&wav, &out, sr as u32).map_err(|e| AgentError::Audio {
            path: wav.clone(),
            error: e.to_string(),
        })?;
        let snapshot = self
            .snapshots
            .iter()
            .rev()
            .find(|s| state_from(&s.state, &wav).is_ok_and(|st| st == self.state))
            .map(|s| s.id);
        #[allow(clippy::cast_precision_loss)]
        let info = RenderInfo {
            id,
            range,
            start_s: start as f64 / sr,
            length_s: (end - start) as f64 / sr,
            created: time::iso(time::now_s()),
            file,
            state: state_value(&self.state),
            snapshot,
        };
        write_json(
            &self.dir.join("renders").join(format!("r{:03}.json", id.0)),
            &info,
        )?;
        let analysis = mastering_analysis::analyze(&out.left, &out.right, sr);
        self.analyses.insert(AnalysisKey::Render(id), analysis);
        let detail = serde_json::json!({
            "render": id, "range": range, "start_s": info.start_s, "length_s": info.length_s,
        });
        self.renders.push(info);
        self.log(author, EventKind::Render, &[], None, Some(detail))?;
        Ok(id)
    }

    #[must_use]
    pub fn render_info(&self, id: RenderId) -> Option<&RenderInfo> {
        self.renders.iter().find(|r| r.id == id)
    }

    /// Path of render `id`'s WAV.
    ///
    /// # Errors
    /// Unknown render.
    pub fn render_path(&self, id: RenderId) -> Result<PathBuf, AgentError> {
        self.render_info(id)
            .map(|r| self.dir.join(&r.file))
            .ok_or(AgentError::UnknownRender(id.0))
    }

    /// Frames of the source a reference stands for.
    pub(crate) fn key_of(
        &self,
        r: RenderRef,
        source_range: Option<(u64, u64)>,
    ) -> Result<AnalysisKey, AgentError> {
        match r {
            RenderRef::Source => {
                let (a, b) = source_range.unwrap_or((0, self.source.frames));
                Ok(AnalysisKey::Source(a, b))
            }
            RenderRef::Render(id) => {
                self.render_info(id)
                    .ok_or(AgentError::UnknownRender(id.0))?;
                Ok(AnalysisKey::Render(id))
            }
        }
    }

    /// Analysis of `key`, computed once.
    pub(crate) fn analysis_of(&mut self, key: AnalysisKey) -> Result<&AnalysisReport, AgentError> {
        if !self.analyses.contains_key(&key) {
            let sr = self.source.sample_rate;
            let report = match key {
                AnalysisKey::Source(a, b) => {
                    #[allow(clippy::cast_possible_truncation)]
                    let (a, b) = (a as usize, b as usize);
                    mastering_analysis::analyze(&self.audio.left[a..b], &self.audio.right[a..b], sr)
                }
                AnalysisKey::Render(id) => {
                    let path = self.render_path(id)?;
                    let (audio, _, _) =
                        read_wav_channels(&path).map_err(|e| AgentError::Audio {
                            path: path.clone(),
                            error: e.to_string(),
                        })?;
                    mastering_analysis::analyze(&audio.left, &audio.right, sr)
                }
            };
            self.analyses.insert(key, report);
        }
        Ok(&self.analyses[&key])
    }

    /// Analysis of the whole source, or of a render.
    ///
    /// # Errors
    /// Unknown render; unreadable render file.
    pub fn analyze(&mut self, r: RenderRef) -> Result<&AnalysisReport, AgentError> {
        let key = self.key_of(r, None)?;
        self.analysis_of(key)
    }

    /// Source frames a render covers.
    pub(crate) fn source_range_of(&self, id: RenderId) -> Option<(u64, u64)> {
        let r = self.render_info(id)?;
        let sr = self.source.sample_rate;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let a = (r.start_s * sr).round() as u64;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let len = (r.length_s * sr).round() as u64;
        Some((a, a + len))
    }

    /// Compare `b` against `a` (see [`Comparison`]), and log it. When one
    /// side is the source and the other a render of a segment, the source
    /// is measured over that same segment.
    ///
    /// # Errors
    /// Unknown render; unreadable render file; I/O.
    pub fn compare(
        &mut self,
        a: RenderRef,
        b: RenderRef,
        author: Author,
    ) -> Result<Comparison, AgentError> {
        let c = compare::compare(self, a, b)?;
        let detail = serde_json::json!({
            "a": a, "b": b,
            "loudness_offset_db": c.loudness_offset_db,
            "same_range": c.same_range,
        });
        self.log(author, EventKind::Compare, &[], None, Some(detail))?;
        Ok(c)
    }

    /// Compare the whole source with the reference WAV files (see
    /// [`ReferenceComparison`]), and log it. References may have any
    /// rate; a mono one is analyzed as it plays on a stereo bus.
    ///
    /// # Errors
    /// No reference; unreadable reference; I/O.
    pub fn compare_reference(
        &mut self,
        paths: &[PathBuf],
        author: Author,
    ) -> Result<ReferenceComparison, AgentError> {
        if paths.is_empty() {
            return Err(AgentError::Invalid("give at least one reference".into()));
        }
        let mut refs = Vec::with_capacity(paths.len());
        for p in paths {
            let (audio, sr, _) = read_wav_channels(p).map_err(|e| AgentError::Audio {
                path: p.clone(),
                error: e.to_string(),
            })?;
            refs.push(mastering_analysis::analyze(&audio.left, &audio.right, sr));
        }
        let source = self.analyze(RenderRef::Source)?;
        let c = mastering_analysis::compare_reference(source, &refs);
        let detail = serde_json::json!({
            "references": paths,
            "integrated_lu": c.levels.integrated_lu,
        });
        self.log(author, EventKind::Reference, &[], None, Some(detail))?;
        Ok(c)
    }

    /// Write `report.md` and return its path.
    ///
    /// # Errors
    /// I/O, unreadable history.
    pub fn write_report(&mut self) -> Result<PathBuf, AgentError> {
        let text = crate::report::markdown(self)?;
        let path = self.dir.join("report.md");
        fs::write(&path, text).map_err(io(&path))?;
        Ok(path)
    }

    fn save(&self) -> Result<(), AgentError> {
        let file = SessionFile {
            format: SESSION_FORMAT,
            name: self.name.clone(),
            created: self.created.clone(),
            source: self.source.clone(),
            state: state_value(&self.state),
        };
        write_json(&self.dir.join("session.json"), &file)
    }

    fn log(
        &mut self,
        author: Author,
        kind: EventKind,
        changes: &[AppliedChange],
        rationale: Option<Rationale>,
        detail: Option<serde_json::Value>,
    ) -> Result<(), AgentError> {
        self.seq += 1;
        let event = Event {
            seq: self.seq,
            time: time::iso(time::now_s()),
            author,
            kind,
            changes: changes.iter().map(LoggedChange::from).collect(),
            rationale,
            detail,
        };
        history::append(&self.dir.join("history.jsonl"), &event)
    }
}

fn check_rationale(why: Option<&Rationale>, author: Author) -> Result<(), AgentError> {
    match (why, author) {
        (Some(r), _) if r.text.trim().is_empty() => {
            Err(AgentError::Invalid("the rationale is empty".into()))
        }
        (None, Author::Agent) => Err(AgentError::Invalid(
            "a change by the agent needs a rationale (text and kind)".into(),
        )),
        _ => Ok(()),
    }
}
