//! The MCP server (ADR 0005 É6): standard MCP over stdio, the tools of
//! cahier §8.2 mapped onto [`Session`]. Every answer is JSON text, so any
//! MCP client reads it (Claude Code, Codex, …); errors come back as tool
//! errors with a message that says what to do.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mastering_protocol::{
    ALL_PARAMS, EngineState, ModuleId, ParamChange, ParamId, ParamValue, api, catalog,
};
use rmcp::RoleServer;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, ErrorData, GetPromptRequestParams, GetPromptResponse,
    GetPromptResult, Implementation, ListPromptsResult, PaginatedRequestParams, Prompt,
    PromptMessage, Role, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ServerHandler, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::observations::{observe, observe_reference};
use crate::{
    AgentError, Author, ProposalId, Rationale, RationaleKind, RenderId, RenderRange, RenderRef,
    SUPPORTED_RATES, Session, SnapshotId, Summary,
};
use mastering_renderer::export::ExportFormat;

/// Rules for the agent (cahier §8.4), sent at initialization.
pub const INSTRUCTIONS: &str = "\
Sonder is an offline mastering engine: EQ, dynamic EQ, compressor, multiband compressor, \
imager (width per band, mono bass), exciter (saturation above a tone frequency), true-peak \
limiter and output gain; the slot order is a parameter. You drive it on a WAV file: open_session, analyze_audio, change parameters, render_preview, \
measure and compare, snapshot and restore. Rules:
1. Always separate what you MEASURED, what you SUPPOSE (technical hypothesis), what is a matter \
of TASTE (aesthetic proposal), and what you VERIFIED on a render. Every change needs a rationale \
and its kind (measurement, hypothesis, aesthetic, verified).
2. Never call a change better only because a metric improved. Louder reads as better: compare \
at equal loudness (compare_renders gives matched figures) and say so.
3. Be conservative and reversible: small moves, snapshot before a risky step, explain how to \
undo. The user decides: propose_changes, show the proposal, then apply_proposal or \
reject_proposal on their answer (revert_proposal undoes one). Use apply_parameter_changes \
directly only when the user asked for that exact change or let you iterate freely.
analyze_audio lists observations: fixed thresholds on measurements, with their source. They \
point at what to look at; they are not settings and not always defects.
4. Say what you are unsure of and the limits of the measurements (the ceiling is guaranteed per \
BS.1770 4x; content above 0.45 fs can peak higher between samples).
5. A reference is not a target. analyze_reference compares the source with reference tracks \
at equal loudness; its differences describe choices made on other music, in another \
arrangement. Use them to ask the user questions (\"the references have lows closer to mono: do \
you want that?\"), never to copy a curve, and say when the references disagree (wide spread).
6. Reach for the advanced modules only on a measured reason: a band that moves (band_dynamics, \
observation band_moves: dynamic EQ, multiband), lows wide in stereo (imager mono bass), a dull top that EQ cannot fix (exciter, \
little mix, it adds harmonics and aliasing).
7. Mode B (live_* tools): the plugin open in the user's host (Logic). live_connect first: the \
plugin records only from then on, so ask the user to play the passage after it, then \
live_analyze while it plays or right after (a stopped transport fills the window with silence; \
heed the warning; use 20 to 40 s, and to compare settings ask the user to loop the same \
passage: short windows change from one capture to the next), and live_get_parameters. live_compare_reference compares that passage with \
a reference without a bounce. live_apply_changes is a proposal: \
applied at once so the user hears it, shown in the plugin with your rationale; the user leaves \
changes out, compares before/after, then keeps or reverts it there. Make one only when the user \
turned on \"Agent control\" in the plugin; one proposal at a time (a new one replaces the one \
waiting). Before the next, call live_get_history to see what the user kept, left out or \
reverted, and build on that. To try settings offline first, live_pull_to_session, work in the \
session, then live_push_session.
Where it peaks: every analysis has peaks.bands (per band of BANDS: peak, RMS, crest, the 3 loudest moments with their time) and peaks.events (the 10 loudest true peaks, each with its time, the dominant band and every band's peak there). Use them to find the band and the moment at fault before reaching for a setting, then loop that passage. Gain reduction per module comes from live_get_meters (maxima since the previous call: read it while the passage plays).
Attack and release: live_list_instances and live_get_meters give the host tempo (tempo_bpm) \
when known; every analysis also estimates it (analysis.tempo: bpm and confidence, can land on \
half or double the felt tempo; prefer the host's). A release near a note value (quarter = 60000/BPM ms, eighth = half) recovers in \
time with the groove; a too-short release pumps against it. A starting point, to confirm by \
ear, never a rule.
Values are plain units (dB, Hz, ms, ratio, %); switches take true/false; choices take their \
name. get_engine_capabilities lists every parameter with its range and meaning.";

fn ok(value: &impl serde::Serialize) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string_pretty(value).expect("tool answers serialize"),
    )])
}

fn fail(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn agent_error(e: &AgentError) -> CallToolResult {
    match e {
        AgentError::Changes(errors) => {
            let list = serde_json::to_value(errors).unwrap_or(Value::Null);
            CallToolResult::error(vec![ContentBlock::text(format!(
                "nothing applied, every change was refused or the batch had an error:\n{}",
                serde_json::to_string_pretty(&list).unwrap_or_default()
            ))])
        }
        e => fail(e.to_string()),
    }
}

/// What a justification rests on (cahier §8.4).
#[derive(Debug, Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A measured fact.
    Measurement,
    /// A technical hypothesis.
    Hypothesis,
    /// A matter of taste.
    Aesthetic,
    /// Checked on a render.
    Verified,
}

impl From<Kind> for RationaleKind {
    fn from(k: Kind) -> Self {
        match k {
            Kind::Measurement => Self::Measurement,
            Kind::Hypothesis => Self::Hypothesis,
            Kind::Aesthetic => Self::Aesthetic,
            Kind::Verified => Self::Verified,
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct OpenArgs {
    /// Path of the WAV file to master (44.1 to 192 kHz, mono or stereo). Never modified.
    pub path: String,
    /// Session name (default: the file name).
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ResumeArgs {
    /// Session folder, as open_session or list_sessions gave it.
    pub dir: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DeleteSessionsArgs {
    /// Session folders, as list_sessions gave them.
    pub dirs: Vec<String>,
    /// True only once the user agreed to delete exactly these folders.
    #[serde(default)]
    pub user_confirmed: bool,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct GetParamsArgs {
    /// Only this module: global, eq, compressor, limiter or output.
    #[serde(default)]
    pub module: Option<String>,
    /// Only parameters that differ from their default.
    #[serde(default)]
    pub only_changed: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Change {
    /// Parameter key, e.g. "eq.band3.gain_db".
    pub key: String,
    /// A number (plain units), true/false for switches, or a choice name.
    pub value: Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetArgs {
    pub key: String,
    /// A number (plain units), true/false for switches, or a choice name.
    pub value: Value,
    /// Why: what it rests on and what it should do.
    pub rationale: String,
    pub rationale_kind: Kind,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ApplyArgs {
    /// Applied together, all or nothing.
    pub changes: Vec<Change>,
    pub rationale: String,
    pub rationale_kind: Kind,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct TargetArgs {
    /// "source" (default) or a render id (a number).
    #[serde(default)]
    pub target: Option<Value>,
    /// Include the 3 s sections over time (default true).
    #[serde(default)]
    pub sections: Option<bool>,
    /// Integrated loudness target, LUFS, if the user chose one: adds an
    /// observation when the measure is more than 1 LU away.
    #[serde(default)]
    pub target_lufs: Option<f64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExportMasterArgs {
    /// "24" (default), "16" (both with TPDF dither) or "float" (32-bit, as rendered).
    #[serde(default)]
    pub format: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExportPresetArgs {
    /// Preset name, as the plugin's browser will show it.
    pub name: String,
    /// One line on what the preset does.
    #[serde(default)]
    pub description: String,
    /// Replace an existing preset of that name (default false).
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ProposalArgs {
    /// Proposal id, as propose_changes returned it.
    pub proposal_id: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RejectArgs {
    /// Proposal id, as propose_changes returned it.
    pub proposal_id: u32,
    /// The user's reason, if given.
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RenderArgs {
    /// "loudest" (default: the loudest stretch of length_s), "segment" (start_s, length_s) or "full".
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub start_s: Option<f64>,
    /// Default 30 s.
    #[serde(default)]
    pub length_s: Option<f64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MeasureArgs {
    pub render_id: u32,
    /// Include the 3 s sections over time (default true).
    #[serde(default)]
    pub sections: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CompareArgs {
    /// "source" or a render id.
    pub a: Value,
    /// "source" or a render id.
    pub b: Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SnapshotArgs {
    pub name: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RestoreArgs {
    pub snapshot_id: u32,
    #[serde(default)]
    pub rationale: Option<String>,
    #[serde(default)]
    pub rationale_kind: Option<Kind>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReferenceArgs {
    /// Path of one reference WAV.
    #[serde(default)]
    pub path: Option<String>,
    /// Paths of several reference WAVs (with or instead of `path`).
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LiveConnectArgs {
    /// Instance id from live_list_instances. Optional when only one is open.
    #[serde(default)]
    pub instance: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LiveSetReferenceArgs {
    /// Absolute path of a WAV file on this computer; omit to unload the
    /// reference.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LiveAnalyzeArgs {
    /// "output" (after Sonder, default) or "input" (what reaches Sonder).
    #[serde(default)]
    pub tap: Option<String>,
    /// Seconds of the most recent audio to analyze (default 20). Play the
    /// passage in the host first: only what was played is recorded.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// Include the 3 s sections (default false).
    #[serde(default)]
    pub sections: Option<bool>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LiveCompareReferenceArgs {
    /// Path of one reference WAV. Without any path, the reference loaded
    /// in the plugin.
    #[serde(default)]
    pub path: Option<String>,
    /// Paths of several reference WAVs (with or instead of `path`).
    #[serde(default)]
    pub paths: Vec<String>,
    /// "output" (default) or "input".
    #[serde(default)]
    pub tap: Option<String>,
    /// Seconds of the most recent audio (default 20).
    #[serde(default)]
    pub seconds: Option<f64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct LiveSyncArgs {
    /// Why (logged with the change).
    pub rationale: String,
    pub rationale_kind: Kind,
}

#[cfg(unix)]
fn parse_tap(t: Option<&str>) -> Result<mastering_protocol::bridge::Tap, CallToolResult> {
    use mastering_protocol::bridge::Tap;
    match t.map(str::to_ascii_lowercase).as_deref() {
        None | Some("output") => Ok(Tap::Output),
        Some("input") => Ok(Tap::Input),
        Some(t) => Err(fail(format!("tap \"{t}\": \"output\" or \"input\""))),
    }
}

#[cfg(unix)]
fn tap_name(t: mastering_protocol::bridge::Tap) -> &'static str {
    match t {
        mastering_protocol::bridge::Tap::Output => "output",
        mastering_protocol::bridge::Tap::Input => "input",
    }
}

/// Below this share of sounding blocks, a capture gets a warning.
#[cfg_attr(not(unix), allow(dead_code))]
const PLAYED_SHARE_WARN: f64 = 0.9;

/// How much of a captured window carried sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub sample_rate: f64,
    pub seconds: f64,
    pub played_seconds: f64,
}

impl Window {
    /// Blocks of 100 ms whose peak is above -70 dBFS count as played.
    #[must_use]
    pub fn of(l: &[f32], r: &[f32], sample_rate: f64) -> Self {
        const FLOOR: f32 = 3.162_278e-4; // -70 dBFS
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let block = ((sample_rate * 0.1).round() as usize).max(1);
        let n = l.len().min(r.len());
        let mut played = 0usize;
        let mut start = 0;
        while start < n {
            let end = (start + block).min(n);
            if l[start..end]
                .iter()
                .chain(&r[start..end])
                .any(|x| x.abs() > FLOOR)
            {
                played += end - start;
            }
            start = end;
        }
        #[allow(clippy::cast_precision_loss)]
        Self {
            sample_rate,
            seconds: n as f64 / sample_rate,
            played_seconds: played as f64 / sample_rate,
        }
    }

    #[must_use]
    pub fn share(&self) -> f64 {
        if self.seconds > 0.0 {
            self.played_seconds / self.seconds
        } else {
            0.0
        }
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn annotate(&self, v: &mut Value) {
        let share = self.share();
        v["window"] = json!({
            "seconds": self.seconds,
            "played_seconds": self.played_seconds,
            "played_share": share,
        });
        if self.seconds < crate::observations::SHORT_WINDOW_S {
            v["stability"] = json!(format!(
                "a {:.0} s window: loudness, range and spectrum follow the passage and change from one \
                 capture to the next. Use at least 20 s (30-40 s better), and to compare settings, \
                 ask the user to loop the same passage (cycle in Logic).",
                self.seconds
            ));
        }
        if share < PLAYED_SHARE_WARN {
            v["warning"] = json!(format!(
                "only {:.0} % of the {:.1} s analyzed carried sound (above -70 dBFS): the transport \
                 was probably stopped for part of it, which lowers loudness and skews the figures. \
                 Ask the user to play the passage and analyze again while it plays or right after.",
                share * 100.0,
                self.seconds
            ));
        }
    }
}

/// Captures `seconds` of `tap` and analyzes it.
#[cfg(unix)]
fn capture_report(
    c: &mut crate::live::LiveClient,
    tap: mastering_protocol::bridge::Tap,
    seconds: f64,
) -> Result<(mastering_analysis::full::AnalysisReport, Window), crate::live::LiveError> {
    let (path, _) = c.capture(tap, seconds)?;
    let (audio, sr, _) = mastering_renderer::read_wav_channels(&path)
        .map_err(|e| crate::live::LiveError::Protocol(format!("{}: {e}", path.display())))?;
    let window = Window::of(&audio.left, &audio.right, sr);
    Ok((
        mastering_analysis::analyze(&audio.left, &audio.right, sr),
        window,
    ))
}

/// Folders of `root` holding a session.
fn session_dirs(root: &std::path::Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join("session.json").is_file())
                .collect()
        })
        .unwrap_or_default()
}

/// Bytes of the files under `dir`, links not followed.
fn dir_bytes(dir: &std::path::Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .filter_map(|e| Some((e.path(), e.file_type().ok()?, e.metadata().ok()?)))
        .map(|(p, t, m)| if t.is_dir() { dir_bytes(&p) } else { m.len() })
        .sum()
}

#[allow(clippy::cast_precision_loss)]
fn mb(bytes: u64) -> f64 {
    (bytes as f64 / 1e5).round() / 10.0
}

fn param_value(v: &Value) -> Result<ParamValue, String> {
    match v {
        Value::Bool(b) => Ok(ParamValue::Bool(*b)),
        Value::Number(n) => n
            .as_f64()
            .map(ParamValue::Number)
            .ok_or_else(|| format!("{n} is not a usable number")),
        Value::String(s) => Ok(ParamValue::Choice(s.clone())),
        other => Err(format!(
            "{other} is not a number, true/false or a choice name"
        )),
    }
}

fn changes_of(given: Vec<Change>) -> Result<Vec<ParamChange>, CallToolResult> {
    given
        .into_iter()
        .map(|c| {
            param_value(&c.value)
                .map(|v| ParamChange::new(c.key.clone(), v))
                .map_err(|e| fail(format!("{}: {e}; nothing applied", c.key)))
        })
        .collect()
}

fn render_ref(v: Option<&Value>) -> Result<RenderRef, String> {
    match v {
        None => Ok(RenderRef::Source),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("source") => Ok(RenderRef::Source),
        Some(Value::String(s)) => s
            .trim_start_matches(['r', 'R'])
            .parse()
            .map(|n| RenderRef::Render(RenderId(n)))
            .map_err(|_| format!("\"{s}\": expected \"source\" or a render id")),
        Some(Value::Number(n)) => n
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(|n| RenderRef::Render(RenderId(n)))
            .ok_or_else(|| format!("{n}: expected a render id")),
        Some(other) => Err(format!("{other}: expected \"source\" or a render id")),
    }
}

fn param_rows(state: &EngineState, module: Option<ModuleId>, only_changed: bool) -> Vec<Value> {
    ParamId::all()
        .filter(|id| module.is_none_or(|m| id.spec().module == m))
        .filter(|id| !only_changed || state.get(*id) != id.spec().kind.default_plain())
        .map(|id| {
            let spec = id.spec();
            json!({
                "key": spec.key,
                "value": state.get(id),
                "text": api::format_value(spec, state.get(id)),
                "default": spec.kind.default_plain(),
            })
        })
        .collect()
}

fn module_by_key(key: &str) -> Option<ModuleId> {
    ModuleId::ALL.into_iter().find(|m| m.key() == key)
}

fn analysis_json(r: &mastering_analysis::full::AnalysisReport, sections: bool) -> Value {
    let mut v = serde_json::to_value(r).expect("analysis serializes");
    if let Some(levels) = v.get_mut("levels").and_then(Value::as_object_mut) {
        // The per-second series repeats what the sections say.
        levels.remove("short_term_series");
    }
    if !sections && let Some(o) = v.as_object_mut() {
        o.remove("sections");
    }
    v
}

/// The server: one session at a time.
#[derive(Clone)]
pub struct SonderServer {
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
    session: Arc<Mutex<Option<Session>>>,
    /// Connection to a plugin instance (mode B, ADR 0007).
    #[cfg(unix)]
    live: Arc<Mutex<Option<crate::live::LiveClient>>>,
    bridge_dir: Option<PathBuf>,
    sessions_dir: Option<PathBuf>,
    presets_dir: Option<PathBuf>,
}

impl SonderServer {
    /// `sessions_dir`: where sessions go (`None`: [`crate::default_root`]);
    /// `presets_dir`: where `export_preset` writes (`None`:
    /// [`crate::default_presets_dir`]). Fixed at launch, never chosen by
    /// the client.
    #[must_use]
    pub fn new(sessions_dir: Option<PathBuf>, presets_dir: Option<PathBuf>) -> Self {
        #[cfg(unix)]
        let tool_router = Self::tool_router() + Self::live_tool_router();
        #[cfg(not(unix))]
        let tool_router = Self::tool_router();
        Self {
            tool_router,
            session: Arc::new(Mutex::new(None)),
            #[cfg(unix)]
            live: Arc::new(Mutex::new(None)),
            bridge_dir: None,
            sessions_dir,
            presets_dir,
        }
    }

    /// Where plugin instances announce themselves (`None`:
    /// [`crate::live::default_bridge_dir`]).
    #[must_use]
    pub fn with_bridge_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.bridge_dir = dir;
        self
    }

    /// The sessions folder: `--sessions-dir`, else the default. Clients
    /// cannot choose another one: the server writes only under it.
    fn root(&self) -> Result<PathBuf, CallToolResult> {
        self.sessions_dir
            .clone()
            .or_else(crate::default_root)
            .ok_or_else(|| fail("no sessions folder: start sonder-mcp with --sessions-dir"))
    }

    /// Run `f` on the open session.
    fn with<T>(&self, f: impl FnOnce(&mut Session) -> Result<T, CallToolResult>) -> CallToolResult
    where
        T: serde::Serialize,
    {
        let mut guard = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_mut() {
            None => fail("no session open: call open_session (or resume_session) first"),
            Some(s) => match f(s) {
                Ok(v) => ok(&v),
                Err(e) => e,
            },
        }
    }

    fn session_summary(s: &Session) -> Value {
        json!({
            "dir": s.dir(),
            "name": s.name(),
            "created": s.created(),
            "source": s.source(),
            "snapshots": s.snapshots().iter().map(|x| json!({"id": x.id, "name": x.name, "note": x.note})).collect::<Vec<_>>(),
            "renders": s.renders().iter().map(|r| json!({
                "id": r.id, "range": r.range, "start_s": r.start_s, "length_s": r.length_s,
                "file": s.dir().join(&r.file), "snapshot": r.snapshot,
            })).collect::<Vec<_>>(),
        })
    }
}

impl SonderServer {
    // ---- mode B: the plugin open in a host (ADR 0007) -------------------

    #[cfg(unix)]
    fn bridge_dir(&self) -> Result<PathBuf, CallToolResult> {
        self.bridge_dir
            .clone()
            .or_else(crate::live::default_bridge_dir)
            .ok_or_else(|| fail("no bridge folder: set SONDER_BRIDGE_DIR"))
    }

    /// Run `f` on the live connection.
    #[cfg(unix)]
    fn with_live<T: serde::Serialize>(
        &self,
        f: impl FnOnce(&mut crate::live::LiveClient) -> Result<T, crate::live::LiveError>,
    ) -> CallToolResult {
        let mut guard = self
            .live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_mut() {
            None => fail("not connected to a plugin: call live_connect first"),
            Some(c) => match f(c) {
                Ok(v) => ok(&v),
                Err(e) => {
                    if matches!(
                        e,
                        crate::live::LiveError::Io(_) | crate::live::LiveError::Protocol(_)
                    ) {
                        // The instance went away: forget it.
                        *guard = None;
                    }
                    fail(e.to_string())
                }
            },
        }
    }
}

#[tool_router]
impl SonderServer {
    #[tool(
        description = "What the engine can do: modules, every parameter (key, range, unit, default, meaning), signal flow, supported sample rates, latency, limits of this version.",
        annotations(read_only_hint = true)
    )]
    fn get_engine_capabilities(&self) -> CallToolResult {
        let latency: Vec<Value> = SUPPORTED_RATES
            .iter()
            .map(|&sr| {
                let mut e = mastering_engine::Engine::new();
                e.prepare(sr, 512);
                json!({ "sample_rate": sr, "latency_samples": e.latency_samples() })
            })
            .collect();
        ok(&json!({
            "engine": "Sonder (DuckDSP)",
            "version": env!("CARGO_PKG_VERSION"),
            "catalog": catalog(),
            "sample_rates": SUPPORTED_RATES,
            "latency": latency,
            "audio_files": "WAV only (16/24/32-bit integer or 32-bit float), mono or stereo",
            "not_available_yet": ["linear-phase EQ", "exciter per band", "AUv3"],
        }))
    }

    #[tool(
        description = "The modules in signal order, whether each is on, and the order of EQ and compressor.",
        annotations(read_only_hint = true)
    )]
    fn list_modules(&self) -> CallToolResult {
        let guard = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = guard
            .as_ref()
            .map_or_else(EngineState::default, |s| *s.state());
        let order: Vec<&str> = mastering_protocol::chain_order(&state)
            .iter()
            .map(|m| m.name())
            .collect();
        let modules: Vec<Value> = ModuleId::ALL
            .iter()
            .map(|m| {
                let on = m
                    .bypass_key()
                    .and_then(ParamId::from_key)
                    .map(|id| state.get(id) < 0.5);
                json!({ "key": m.key(), "name": m.name(), "on": on, "description": m.description() })
            })
            .collect();
        ok(&json!({
            "session_open": guard.is_some(),
            "chain_order": order,
            "signal_flow": api::SIGNAL_FLOW,
            "modules": modules,
        }))
    }

    #[tool(
        description = "Current parameter values (plain units and readable text), optionally for one module or only those changed from default.",
        annotations(read_only_hint = true)
    )]
    fn get_parameters(&self, Parameters(a): Parameters<GetParamsArgs>) -> CallToolResult {
        let module = match a.module.as_deref() {
            None => None,
            Some(m) => match module_by_key(m) {
                Some(m) => Some(m),
                None => {
                    return fail(format!(
                        "unknown module {m}: global, eq, compressor, limiter or output"
                    ));
                }
            },
        };
        let guard = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = guard
            .as_ref()
            .map_or_else(EngineState::default, |s| *s.state());
        ok(&json!({
            "session_open": guard.is_some(),
            "parameters": param_rows(&state, module, a.only_changed),
        }))
    }

    #[tool(
        description = "The open session: source file, settings changed from default, snapshots, renders and their files.",
        annotations(read_only_hint = true)
    )]
    fn get_mastering_state(&self) -> CallToolResult {
        self.with(|s| {
            let mut v = Self::session_summary(s);
            v["changed_parameters"] = Value::Array(param_rows(s.state(), None, true));
            v["proposals"] = serde_json::to_value(s.proposals()).expect("proposals serialize");
            Ok(v)
        })
    }

    #[tool(
        description = "Open a new mastering session on a WAV file. The file is never modified; everything goes to a new session folder. Settings start neutral."
    )]
    fn open_session(&self, Parameters(a): Parameters<OpenArgs>) -> CallToolResult {
        let root = match self.root() {
            Ok(r) => r,
            Err(e) => return e,
        };
        match Session::open(std::path::Path::new(&a.path), &root, a.name.as_deref()) {
            Ok(s) => {
                let v = Self::session_summary(&s);
                *self
                    .session
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(s);
                ok(&v)
            }
            Err(e) => agent_error(&e),
        }
    }

    #[tool(
        description = "Reopen an earlier session folder, with its settings, snapshots, renders and history."
    )]
    fn resume_session(&self, Parameters(a): Parameters<ResumeArgs>) -> CallToolResult {
        let root = match self.root() {
            Ok(r) => r,
            Err(e) => return e,
        };
        // Only session folders under the sessions folder: a resumed
        // session writes into its folder.
        let inside = std::fs::canonicalize(&root)
            .ok()
            .zip(std::fs::canonicalize(&a.dir).ok())
            .is_some_and(|(r, d)| d != r && d.starts_with(&r));
        if !inside {
            return fail(format!(
                "{}: not a session folder under {} (see list_sessions)",
                a.dir,
                root.display()
            ));
        }
        match Session::resume(std::path::Path::new(&a.dir)) {
            Ok(s) => {
                let v = Self::session_summary(&s);
                *self
                    .session
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(s);
                ok(&v)
            }
            Err(e) => agent_error(&e),
        }
    }

    #[tool(
        description = "Session folders in the sessions folder, newest first, with their source file, creation date and size on disk (renders and exports take most of it). Nothing is ever deleted automatically: see delete_sessions.",
        annotations(read_only_hint = true)
    )]
    fn list_sessions(&self) -> CallToolResult {
        let root = match self.root() {
            Ok(r) => r,
            Err(e) => return e,
        };
        let mut dirs = session_dirs(&root);
        dirs.sort();
        dirs.reverse();
        let mut total = 0u64;
        let sessions: Vec<Value> = dirs
            .iter()
            .map(|d| {
                let bytes = dir_bytes(d);
                total += bytes;
                let file: Value = std::fs::read_to_string(d.join("session.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or(Value::Null);
                json!({
                    "dir": d,
                    "source": file["source"]["path"],
                    "created": file["created"],
                    "size_mb": mb(bytes),
                })
            })
            .collect();
        ok(&json!({ "sessions_dir": root, "total_mb": mb(total), "sessions": sessions }))
    }

    #[tool(
        description = "Delete session folders for good (settings, snapshots, renders, exports, history). Only after the user named or approved the exact list in the conversation: list them with list_sessions, show the list and sizes, and pass user_confirmed=true only on the user's yes. Source WAV files are never touched; the open session is refused. Exported masters inside a session go with it: warn the user."
    )]
    fn delete_sessions(&self, Parameters(a): Parameters<DeleteSessionsArgs>) -> CallToolResult {
        if !a.user_confirmed {
            return fail(
                "deleting cannot be undone: show the user the folders and their sizes, and call again with user_confirmed=true only once they agreed",
            );
        }
        let root = match self.root().and_then(|r| {
            std::fs::canonicalize(&r).map_err(|e| fail(format!("{}: {e}", r.display())))
        }) {
            Ok(r) => r,
            Err(e) => return e,
        };
        let open = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(|s| std::fs::canonicalize(s.dir()).ok());
        // Check every folder before deleting any.
        let mut targets = Vec::with_capacity(a.dirs.len());
        for given in &a.dirs {
            let Ok(d) = std::fs::canonicalize(given) else {
                return fail(format!("{given}: no such folder (see list_sessions)"));
            };
            if d.parent() != Some(root.as_path()) || !d.join("session.json").is_file() {
                return fail(format!(
                    "{given}: not a session folder directly under {} (see list_sessions)",
                    root.display()
                ));
            }
            if open.as_ref() == Some(&d) {
                return fail(format!("{given}: this session is open"));
            }
            targets.push(d);
        }
        let mut freed = 0u64;
        let mut deleted = Vec::new();
        for d in targets {
            let bytes = dir_bytes(&d);
            if let Err(e) = std::fs::remove_dir_all(&d) {
                return fail(format!(
                    "{}: {e} (deleted before it: {deleted:?})",
                    d.display()
                ));
            }
            freed += bytes;
            deleted.push(d);
        }
        ok(&json!({ "deleted": deleted, "freed_mb": mb(freed) }))
    }

    #[tool(
        description = "Change one parameter. Needs a rationale and its kind. Out-of-range values are refused, not clamped."
    )]
    fn set_parameter(&self, Parameters(a): Parameters<SetArgs>) -> CallToolResult {
        let value = match param_value(&a.value) {
            Ok(v) => v,
            Err(e) => return fail(format!("{}: {e}", a.key)),
        };
        let why = Rationale::new(a.rationale_kind.into(), a.rationale);
        self.with(|s| {
            s.apply(&[ParamChange::new(a.key, value)], Some(why), Author::Agent)
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Apply several parameter changes together, all or nothing, with one rationale and its kind. Returns old and new values."
    )]
    fn apply_parameter_changes(&self, Parameters(a): Parameters<ApplyArgs>) -> CallToolResult {
        let changes = match changes_of(a.changes) {
            Ok(c) => c,
            Err(e) => return e,
        };
        let why = Rationale::new(a.rationale_kind.into(), a.rationale);
        self.with(|s| {
            s.apply(&changes, Some(why), Author::Agent)
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Measure the source (default) or a render: loudness (integrated, short-term, LRA), true and sample peak, PLR, crest, clipping, average spectrum in 1/6-octave band powers (pink noise is flat), five band energies, stereo correlation (global and per band), mid/side, loudness lost in mono, and 3 s sections over time.",
        annotations(read_only_hint = true)
    )]
    fn analyze_audio(&self, Parameters(a): Parameters<TargetArgs>) -> CallToolResult {
        let target = match render_ref(a.target.as_ref()) {
            Ok(t) => t,
            Err(e) => return fail(e),
        };
        let sections = a.sections.unwrap_or(true);
        let target_lufs = a.target_lufs;
        self.with(|s| {
            s.analyze(target)
                .map(|r| {
                    let mut v = analysis_json(r, sections);
                    v["observations"] = serde_json::to_value(observe(r, target_lufs))
                        .expect("observations serialize");
                    v
                })
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Propose parameter changes to the user without applying them: checked now (refused if they could not apply), held as pending with the rationale and its kind. Present them to the user, then apply_proposal or reject_proposal on the user's answer."
    )]
    fn propose_changes(&self, Parameters(a): Parameters<ApplyArgs>) -> CallToolResult {
        let changes = match changes_of(a.changes) {
            Ok(c) => c,
            Err(e) => return e,
        };
        let why = Rationale::new(a.rationale_kind.into(), a.rationale);
        self.with(|s| {
            s.propose(&changes, why)
                .map(|id| json!({ "proposal_id": id, "status": "pending" }))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Apply a pending proposal, only after the user accepted it (logged as the user's decision). Returns old and new values."
    )]
    fn apply_proposal(&self, Parameters(a): Parameters<ProposalArgs>) -> CallToolResult {
        self.with(|s| {
            s.apply_proposal(ProposalId(a.proposal_id), Author::User)
                .map(|changes| json!({ "changes": changes }))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Reject a pending proposal on the user's answer, with their reason if given. Settings are not touched."
    )]
    fn reject_proposal(&self, Parameters(a): Parameters<RejectArgs>) -> CallToolResult {
        self.with(|s| {
            s.reject_proposal(ProposalId(a.proposal_id), a.reason.as_deref(), Author::User)
                .map(|()| json!({ "proposal_id": a.proposal_id, "status": "rejected" }))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Export the master: the whole file with the current settings, as 24-bit (default) or 16-bit WAV with TPDF dither, or 32-bit float without. Written in the session's exports folder; returns its path and measurements. Do it once the user is happy."
    )]
    fn export_master(&self, Parameters(a): Parameters<ExportMasterArgs>) -> CallToolResult {
        let format = match a.format.as_deref().unwrap_or("24") {
            "24" => ExportFormat::Pcm24,
            "16" => ExportFormat::Pcm16,
            "float" | "32" => ExportFormat::Float32,
            other => return fail(format!("format \"{other}\": 24, 16 or float")),
        };
        self.with(|s| {
            let path = s
                .export_master(format, Author::Agent)
                .map_err(|e| agent_error(&e))?;
            let (audio, sr) = mastering_renderer::read_wav(&path)
                .map_err(|e| fail(format!("{}: {e}", path.display())))?;
            let summary = Summary::of(&mastering_renderer::analyze(&audio, sr));
            Ok(json!({
                "file": path, "bits": format.bits(),
                "dither": if format == ExportFormat::Float32 { "none" } else { "TPDF, fixed seed" },
                "summary": summary,
            }))
        })
    }

    #[tool(
        description = "Save the current settings as a user preset in Sonder's preset folder, so the plugin in Logic loads them (its bounce then matches the export). Returns the file."
    )]
    fn export_preset(&self, Parameters(a): Parameters<ExportPresetArgs>) -> CallToolResult {
        let Some(dir) = self.presets_dir.clone().or_else(crate::default_presets_dir) else {
            return fail("no presets folder: start sonder-mcp with --presets-dir");
        };
        self.with(|s| {
            s.export_preset(&a.name, &a.description, &dir, a.replace, Author::Agent)
                .map(|file| json!({ "file": file, "name": a.name.trim() }))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Undo an applied proposal: its parameters go back exactly to their values before it. Refused if one of them changed since (then restore a snapshot)."
    )]
    fn revert_proposal(&self, Parameters(a): Parameters<ProposalArgs>) -> CallToolResult {
        self.with(|s| {
            s.revert_proposal(ProposalId(a.proposal_id), Author::User)
                .map(|changes| json!({ "changes": changes }))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Compare the whole source with one or several reference WAVs, at equal loudness: level deltas (loudness, LRA, PLR, crest, true peak), 1/6-octave spectrum and band deltas, stereo (correlation global and per band, side/mid, mono loss) and sections. Deltas are reference minus source; with several references, the mean and the spread (a wide spread: they disagree). Lists observations. A reference is not a target.",
        annotations(read_only_hint = true)
    )]
    fn analyze_reference(&self, Parameters(a): Parameters<ReferenceArgs>) -> CallToolResult {
        let paths: Vec<PathBuf> = a
            .path
            .into_iter()
            .chain(a.paths)
            .map(PathBuf::from)
            .collect();
        self.with(|s| {
            s.compare_reference(&paths, Author::Agent)
                .map(|c| {
                    let mut v = serde_json::to_value(&c).expect("comparison serializes");
                    v["observations"] = serde_json::to_value(observe_reference(&c))
                        .expect("observations serialize");
                    v["note"] = json!(
                        "a reference shows a choice made on other music: use the differences to ask questions, not as settings to copy"
                    );
                    v
                })
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Render the current settings: the loudest stretch (default 30 s), a segment, or the full file. Returns the render id, its WAV path and its main figures."
    )]
    fn render_preview(&self, Parameters(a): Parameters<RenderArgs>) -> CallToolResult {
        let length_s = a.length_s.unwrap_or(30.0);
        let range = match a.range.as_deref().unwrap_or("loudest") {
            "full" => RenderRange::Full,
            "loudest" => RenderRange::Loudest { length_s },
            "segment" => RenderRange::Segment {
                start_s: a.start_s.unwrap_or(0.0),
                length_s,
            },
            other => return fail(format!("range \"{other}\": full, loudest or segment")),
        };
        self.with(|s| {
            let id = s
                .render(range, Author::Agent)
                .map_err(|e| agent_error(&e))?;
            let info = s.render_info(id).expect("just rendered").clone();
            let summary = Summary::of(
                s.analyze(RenderRef::Render(id))
                    .map_err(|e| agent_error(&e))?,
            );
            Ok(json!({
                "render_id": id, "file": s.dir().join(&info.file),
                "start_s": info.start_s, "length_s": info.length_s,
                "summary": summary,
            }))
        })
    }

    #[tool(
        description = "Full measurements of a render (same content as analyze_audio).",
        annotations(read_only_hint = true)
    )]
    fn measure_render(&self, Parameters(a): Parameters<MeasureArgs>) -> CallToolResult {
        let sections = a.sections.unwrap_or(true);
        self.with(|s| {
            s.analyze(RenderRef::Render(RenderId(a.render_id)))
                .map(|r| analysis_json(r, sections))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "Compare b against a (each \"source\" or a render id): level differences, and band and octave differences at equal loudness. The source side follows the other side's range."
    )]
    fn compare_renders(&self, Parameters(a): Parameters<CompareArgs>) -> CallToolResult {
        let (ra, rb) = match (render_ref(Some(&a.a)), render_ref(Some(&a.b))) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => return fail(e),
        };
        self.with(|s| {
            s.compare(ra, rb, Author::Agent)
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(description = "Save the current settings under a name, to come back to them later.")]
    fn save_snapshot(&self, Parameters(a): Parameters<SnapshotArgs>) -> CallToolResult {
        self.with(|s| {
            s.snapshot(&a.name, &a.note, Author::Agent)
                .map(|id| json!({ "snapshot_id": id }))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(description = "Go back to a snapshot's settings. Returns what changed.")]
    fn restore_snapshot(&self, Parameters(a): Parameters<RestoreArgs>) -> CallToolResult {
        let why = a.rationale.map(|t| {
            Rationale::new(
                a.rationale_kind
                    .map_or(RationaleKind::Hypothesis, Into::into),
                t,
            )
        });
        self.with(|s| {
            s.restore(SnapshotId(a.snapshot_id), why, Author::Agent)
                .map(|changes| json!({ "changes": changes }))
                .map_err(|e| agent_error(&e))
        })
    }

    #[tool(
        description = "The session's report: settings, measurements of the source and every render, snapshots, and the history with each rationale. Also written to report.md in the session folder."
    )]
    fn get_processing_report(&self) -> CallToolResult {
        self.with(|s| {
            let path = s.write_report().map_err(|e| agent_error(&e))?;
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            Ok(json!({ "file": path, "markdown": text }))
        })
    }
}

/// Mode B tools (ADR 0007): Unix only, the bridge uses Unix sockets.
#[cfg(unix)]
#[tool_router(router = live_tool_router)]
impl SonderServer {
    #[tool(
        description = "Sonder instances open in a host (Logic): id, sample rate, whether the user allowed agent control, whether it plays and its output peak over the last second (refreshed about once a second). With one Sonder per track, the master is usually the loudest one playing: ask the user to play, then pick it, or ask which. Mode B: these tools act on the plugin while the user listens, not on a file.",
        annotations(read_only_hint = true)
    )]
    fn live_list_instances(&self) -> CallToolResult {
        let dir = match self.bridge_dir() {
            Ok(d) => d,
            Err(e) => return e,
        };
        let connected = self
            .live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|c| c.info().instance.clone());
        ok(&json!({
            "instances": crate::live::list_instances(&dir),
            "connected": connected,
        }))
    }

    #[tool(
        description = "Connect to a Sonder instance open in the host (the only one if no id is given). Starts recording its input and output for live_analyze."
    )]
    fn live_connect(&self, Parameters(a): Parameters<LiveConnectArgs>) -> CallToolResult {
        let dir = match self.bridge_dir() {
            Ok(d) => d,
            Err(e) => return e,
        };
        match crate::live::LiveClient::connect(&dir, a.instance.as_deref()) {
            Ok(c) => {
                let info = c.info().clone();
                *self
                    .live
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(c);
                ok(&json!({
                    "connected": info,
                    "note": if info.agent_control { "agent control is on: changes are allowed" }
                        else { "agent control is off: reading works; to change settings, ask the user to turn on \"Agent control\" in the plugin window" },
                }))
            }
            Err(e) => fail(e.to_string()),
        }
    }

    #[tool(
        description = "Current settings of the connected plugin instance (plain units and readable text), optionally for one module or only those changed from default.",
        annotations(read_only_hint = true)
    )]
    fn live_get_parameters(&self, Parameters(a): Parameters<GetParamsArgs>) -> CallToolResult {
        let module = match a.module.as_deref().map(|m| (m, module_by_key(m))) {
            None => None,
            Some((_, Some(m))) => Some(m),
            Some((m, None)) => return fail(format!("unknown module {m}")),
        };
        self.with_live(|c| {
            let state = c.state()?;
            Ok(json!({ "parameters": param_rows(&state, module, a.only_changed) }))
        })
    }

    #[tool(
        description = "Propose settings to the plugin in the host, all or nothing, with a rationale and its kind. Applied at once so the user hears them, and shown in the plugin with the rationale: the user keeps them (all or some), compares with before, or reverts. Only when the user allowed agent control in the plugin. live_get_history tells what the user decided."
    )]
    fn live_apply_changes(&self, Parameters(a): Parameters<ApplyArgs>) -> CallToolResult {
        let changes = match changes_of(a.changes) {
            Ok(c) => c,
            Err(e) => return e,
        };
        if a.rationale.trim().is_empty() {
            return fail("a rationale is required");
        }
        let kind = format!("{:?}", a.rationale_kind).to_lowercase();
        self.with_live(|c| {
            let why = format!("{} ({kind})", a.rationale.trim());
            let applied = c.apply(changes, mastering_protocol::bridge::Author::Agent, Some(why))?;
            Ok(json!({
                "applied": applied,
                "rationale": a.rationale,
                "rationale_kind": kind,
                "status": "listening: the user is hearing it and will keep or revert it in the plugin",
            }))
        })
    }

    #[tool(
        description = "Meters of the plugin in the host since the last call: momentary, short-term and integrated loudness, true peak, gain reduction (limiter, compressor, each multiband band, each dynamic EQ band: maxima since the last call), correlation, whether the transport plays, whether the global bypass is on and the level match gain on the chain output (global.bypass_match brings the chain down to the input loudness), and how many seconds are recorded for live_analyze (captured_seconds).",
        annotations(read_only_hint = true)
    )]
    fn live_get_meters(&self) -> CallToolResult {
        self.with_live(crate::live::LiveClient::meters)
    }

    #[tool(
        description = "Analyze the last seconds the host played through the plugin (output by default, or input), with the same measurements and observations as analyze_audio. Recording starts at live_connect: if less was recorded, it waits while the host plays (up to the seconds asked). Ask the user to play the passage, then analyze while it plays or right after: the window holds whatever the host processed, silence included. played_share tells how much of it carried sound; a warning comes with a mostly silent window.",
        annotations(read_only_hint = true)
    )]
    fn live_analyze(&self, Parameters(a): Parameters<LiveAnalyzeArgs>) -> CallToolResult {
        let tap = match parse_tap(a.tap.as_deref()) {
            Ok(t) => t,
            Err(e) => return e,
        };
        let seconds = a.seconds.unwrap_or(20.0);
        let sections = a.sections.unwrap_or(false);
        self.with_live(|c| {
            let (report, window) = capture_report(c, tap, seconds)?;
            let mut v = json!({
                "tap": tap_name(tap),
                "seconds": seconds,
                "sample_rate": window.sample_rate,
                "analysis": analysis_json(&report, sections),
                "observations": observe(&report, None),
            });
            window.annotate(&mut v);
            Ok(v)
        })
    }

    #[tool(
        description = "Compare the last seconds the host played through the plugin (output by default) with one or several reference WAVs, at equal loudness, like analyze_reference but without a session or a bounce. Without paths, uses the reference loaded in the plugin (REF panel). Same window rules as live_analyze: the deltas describe that passage, not the whole song.",
        annotations(read_only_hint = true)
    )]
    fn live_compare_reference(
        &self,
        Parameters(a): Parameters<LiveCompareReferenceArgs>,
    ) -> CallToolResult {
        let tap = match parse_tap(a.tap.as_deref()) {
            Ok(t) => t,
            Err(e) => return e,
        };
        let seconds = a.seconds.unwrap_or(20.0);
        self.with_live(|c| {
            let mut paths: Vec<PathBuf> =
                a.path.iter().chain(&a.paths).map(PathBuf::from).collect();
            if paths.is_empty() {
                match c.reference()? {
                    Some(r) => paths.push(PathBuf::from(r.path)),
                    None => {
                        return Err(crate::live::LiveError::NoInstance(
                            "no reference given and none loaded in the plugin: give a path, \
                             or ask the user to load one in the REF panel and share it"
                                .into(),
                        ));
                    }
                }
            }
            let mut refs = Vec::with_capacity(paths.len());
            for p in &paths {
                let (audio, sr, _) = mastering_renderer::read_wav_channels(p).map_err(|e| {
                    crate::live::LiveError::Protocol(format!("{}: {e}", p.display()))
                })?;
                refs.push(mastering_analysis::analyze(&audio.left, &audio.right, sr));
            }
            let (report, window) = capture_report(c, tap, seconds)?;
            let cmp = mastering_analysis::compare_reference(&report, &refs);
            let mut v = serde_json::to_value(&cmp).expect("comparison serializes");
            v["observations"] =
                serde_json::to_value(observe_reference(&cmp)).expect("observations serialize");
            v["references"] = json!(paths);
            v["tap"] = json!(tap_name(tap));
            v["seconds"] = json!(seconds);
            v["note"] = json!(
                "a reference shows a choice made on other music: use the differences to ask questions, not as settings to copy; the source side is only the passage played"
            );
            window.annotate(&mut v);
            Ok(v)
        })
    }

    #[tool(
        description = "Copy the plugin's current settings into the open session (logged with the rationale), to render and compare them offline."
    )]
    fn live_pull_to_session(&self, Parameters(a): Parameters<LiveSyncArgs>) -> CallToolResult {
        let live = {
            let mut guard = self
                .live
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_mut().map(crate::live::LiveClient::state) {
                None => return fail("not connected to a plugin: call live_connect first"),
                Some(Err(e)) => return fail(e.to_string()),
                Some(Ok(s)) => s,
            }
        };
        let why = Rationale::new(a.rationale_kind.into(), a.rationale);
        self.with(|s| {
            let changes: Vec<ParamChange> = api::diff(s.state(), &live)
                .iter()
                .map(|c| ParamChange::new(c.key, c.new))
                .collect();
            if changes.is_empty() {
                return Ok(json!({ "applied": [], "note": "the session already has the plugin's settings" }));
            }
            let applied = s.apply(&changes, Some(why), Author::Agent).map_err(|e| agent_error(&e))?;
            Ok(json!({ "applied": applied }))
        })
    }

    #[tool(
        description = "Send the open session's settings to the plugin in the host (only the differences travel). Needs agent control on in the plugin; the user hears the result at once."
    )]
    fn live_push_session(&self, Parameters(a): Parameters<LiveSyncArgs>) -> CallToolResult {
        if a.rationale.trim().is_empty() {
            return fail("a rationale is required");
        }
        let state = {
            let guard = self
                .session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_ref() {
                None => {
                    return fail("no session open: call open_session (or resume_session) first");
                }
                Some(s) => *s.state(),
            }
        };
        self.with_live(|c| {
            let applied = c.set_state(
                &state,
                mastering_protocol::bridge::Author::Agent,
                Some(a.rationale.trim().to_owned()),
            )?;
            Ok(json!({ "applied": applied, "rationale": a.rationale }))
        })
    }

    #[tool(
        description = "What happened to your proposals in the plugin, newest first: listening (the user has not decided), kept (with the changes the user left out: on=false), reverted, or replaced by a newer proposal; also the user's own changes made through the bridge. Check it before the next proposal.",
        annotations(read_only_hint = true)
    )]
    fn live_get_history(&self) -> CallToolResult {
        self.with_live(|c| Ok(json!({ "entries": c.history()? })))
    }

    #[tool(
        description = "The reference track loaded in the plugin, when the user shared it with you (Share button in the REF panel) or you loaded it: name, path, duration, rate, integrated loudness, and whether the user is listening to it. null otherwise. Use analyze_reference with its path to compare.",
        annotations(read_only_hint = true)
    )]
    fn live_get_reference(&self) -> CallToolResult {
        self.with_live(|c| Ok(json!({ "reference": c.reference()? })))
    }

    #[tool(
        description = "Load a WAV file as the plugin's reference track (the user then hears it with the REF button, level-matched), or unload it when path is omitted. Ask the user before replacing a reference they chose."
    )]
    fn live_set_reference(
        &self,
        Parameters(a): Parameters<LiveSetReferenceArgs>,
    ) -> CallToolResult {
        self.with_live(|c| Ok(json!({ "reference": c.set_reference(a.path)? })))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for SonderServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new("sonder-mcp", env!("CARGO_PKG_VERSION")))
        .with_instructions(INSTRUCTIONS)
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        Ok(ListPromptsResult::with_all_items(vec![Prompt::new(
            GUIDE,
            Some("How to master a WAV file with Sonder: the workflow and the rules."),
            None,
        )]))
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        if request.name != GUIDE {
            return Err(ErrorData::invalid_params(
                format!("unknown prompt {}", request.name),
                None,
            ));
        }
        Ok(GetPromptResult::new(vec![PromptMessage::new_text(
            Role::User,
            format!("{INSTRUCTIONS}\n\n{WORKFLOW}"),
        )])
        .with_description("Sonder mastering guide")
        .into())
    }
}

/// Name of the prompt that carries the rules (ADR 0005 É6).
pub const GUIDE: &str = "sonder-guide";

const WORKFLOW: &str = "\
Workflow: open_session on the file; analyze_audio and read its observations; tell the user what \
you measured and what you suppose; save_snapshot; propose_changes with small moves and wait for \
the user; on yes, apply_proposal, render_preview and compare_renders against the source at \
equal loudness; report what you verified. Repeat. With references from the user, \
analyze_reference early and discuss the differences before any change. get_processing_report \
sums it up.";

/// Every parameter key, for tests.
#[must_use]
pub fn all_keys() -> Vec<&'static str> {
    ALL_PARAMS.iter().map(|p| p.key).collect()
}

#[cfg(test)]
mod window_tests {
    use super::Window;

    #[test]
    fn silence_counts_as_not_played() {
        let sr = 48_000.0;
        let mut l = vec![0.0f32; 48_000];
        for x in &mut l[..9_600] {
            *x = 0.1;
        }
        let r = vec![0.0f32; 48_000];
        let w = Window::of(&l, &r, sr);
        assert!((w.seconds - 1.0).abs() < 1e-9);
        assert!((w.share() - 0.2).abs() < 1e-9, "{w:?}");
        let mut v = serde_json::json!({});
        w.annotate(&mut v);
        assert!(v["warning"].as_str().unwrap().contains("20 %"), "{v}");
        let full = Window::of(&vec![0.1; 4_800], &vec![0.0; 4_800], sr);
        let mut v = serde_json::json!({});
        full.annotate(&mut v);
        assert!(v.get("warning").is_none(), "{v}");
    }
}
