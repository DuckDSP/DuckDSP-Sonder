//! Client side of the Logic bridge (ADR 0007, É5): talks to a Sonder
//! instance open in a host over its Unix socket
//! (`mastering_protocol::bridge`). No MCP here: `sonder-mcp` maps its
//! `live_*` tools onto [`LiveClient`].

use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use mastering_protocol::bridge::{
    Author, BRIDGE_PROTOCOL_VERSION, BridgeError, Change, HistoryEntry, InstanceInfo, LiveMeters,
    Outcome, ReferenceInfo, Request, RequestBody, Response, ResponseBody, Tap, decode_state,
    encode_state, from_line, to_line,
};
use mastering_protocol::{EngineState, ParamChange};

/// Where instances announce themselves: `$SONDER_BRIDGE_DIR`, else
/// `…/DuckDSP/Sonder/bridge` in the data folder (the plugin's folder on
/// macOS).
#[must_use]
pub fn default_bridge_dir() -> Option<PathBuf> {
    crate::session::env_dir("SONDER_BRIDGE_DIR")
        .or_else(|| Some(crate::session::data_dir()?.join("bridge")))
}

/// A request can wait for the audio thread (half a second) and a capture
/// writes a WAV: generous, but a dead instance still fails.
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum LiveError {
    /// No instance, or more than one and none named.
    NoInstance(String),
    Io(std::io::Error),
    /// The instance refused the request.
    Refused(BridgeError),
    /// An answer that does not fit the request.
    Protocol(String),
}

impl fmt::Display for LiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoInstance(m) | Self::Protocol(m) => f.write_str(m),
            Self::Io(e) => write!(f, "bridge connection: {e}"),
            Self::Refused(BridgeError::AgentControlDisabled) => f.write_str(
                "this Sonder instance does not allow agent control: ask the user to turn on \
                 \"Agent control\" in the plugin window",
            ),
            Self::Refused(e) => write!(
                f,
                "refused by the plugin: {}",
                serde_json::to_string(e).unwrap_or_default()
            ),
        }
    }
}

impl std::error::Error for LiveError {}

impl From<std::io::Error> for LiveError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Instances announced in `dir` whose socket answers, oldest file first.
/// Stale announcements (a host that crashed) are skipped.
#[must_use]
pub fn list_instances(dir: &Path) -> Vec<InstanceInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(std::time::SystemTime, InstanceInfo)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let info: InstanceInfo = from_line(&text).ok()?;
            let sock = dir.join(format!("{}.sock", info.instance));
            std::os::unix::net::UnixStream::connect(&sock).ok()?;
            let t = e.metadata().and_then(|m| m.modified()).ok()?;
            Some((t, info))
        })
        .collect();
    found.sort_by_key(|(t, _)| *t);
    found.into_iter().map(|(_, i)| i).collect()
}

/// One connection to one instance.
pub struct LiveClient {
    out: std::os::unix::net::UnixStream,
    reader: BufReader<std::os::unix::net::UnixStream>,
    next_id: u64,
    info: InstanceInfo,
}

impl LiveClient {
    /// Connects to `instance`, or to the only instance when `None`.
    ///
    /// # Errors
    /// No instance (or several and none named); I/O; refused hello.
    pub fn connect(dir: &Path, instance: Option<&str>) -> Result<Self, LiveError> {
        let all = list_instances(dir);
        let info = match instance {
            Some(id) => all.into_iter().find(|i| i.instance == id).ok_or_else(|| {
                LiveError::NoInstance(format!(
                    "no Sonder instance \"{id}\" is open: call live_list_instances"
                ))
            })?,
            None => match all.len() {
                0 => {
                    return Err(LiveError::NoInstance(
                        "no Sonder instance is open in a host (Logic): insert Sonder on a \
                         track, or check that the host runs"
                            .into(),
                    ));
                }
                1 => all.into_iter().next().expect("one instance"),
                n => {
                    return Err(LiveError::NoInstance(format!(
                        "{n} Sonder instances are open: name one (live_list_instances shows \
                         which play and their output peak; the master is usually the loudest \
                         playing one, ask the user if unsure)"
                    )));
                }
            },
        };
        let sock = dir.join(format!("{}.sock", info.instance));
        let out = std::os::unix::net::UnixStream::connect(sock)?;
        out.set_read_timeout(Some(TIMEOUT))?;
        let reader = BufReader::new(out.try_clone()?);
        let mut c = Self {
            out,
            reader,
            next_id: 1,
            info,
        };
        match c.call(RequestBody::Hello {
            protocol: BRIDGE_PROTOCOL_VERSION,
            client: format!("sonder-mcp {}", env!("CARGO_PKG_VERSION")),
        })? {
            ResponseBody::Hello { info } => c.info = info,
            other => return Err(unexpected(&other)),
        }
        Ok(c)
    }

    /// What the instance said in its hello.
    #[must_use]
    pub fn info(&self) -> &InstanceInfo {
        &self.info
    }

    fn call(&mut self, body: RequestBody) -> Result<ResponseBody, LiveError> {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.out, "{}", to_line(&Request { id, body }))?;
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err(LiveError::Protocol(
                "the instance closed the connection (plugin removed or host quit?)".into(),
            ));
        }
        let resp: Response = from_line(&line).map_err(LiveError::Protocol)?;
        if resp.id != id {
            return Err(LiveError::Protocol(format!(
                "answer to request {} received for {id}",
                resp.id
            )));
        }
        match resp.outcome {
            Outcome::Ok(body) => Ok(body),
            Outcome::Err(e) => Err(LiveError::Refused(e)),
        }
    }

    /// Current settings of the instance.
    ///
    /// # Errors
    /// I/O; a state that does not parse.
    pub fn state(&mut self) -> Result<EngineState, LiveError> {
        match self.call(RequestBody::GetState)? {
            ResponseBody::State { state } => decode_state(&state)
                .map(|l| l.state)
                .map_err(|e| LiveError::Protocol(e.to_string())),
            other => Err(unexpected(&other)),
        }
    }

    /// Applies `changes` (all or nothing) as the given author; the
    /// plugin shows `rationale` next to them.
    ///
    /// # Errors
    /// Agent control off; refused changes; I/O.
    pub fn apply(
        &mut self,
        changes: Vec<ParamChange>,
        author: Author,
        rationale: Option<String>,
    ) -> Result<Vec<Change>, LiveError> {
        match self.call(RequestBody::ApplyChanges {
            changes,
            author,
            rationale,
        })? {
            ResponseBody::Applied { applied } => Ok(applied),
            other => Err(unexpected(&other)),
        }
    }

    /// Replaces the instance's settings with `state` (only the
    /// differences travel).
    ///
    /// # Errors
    /// Agent control off; I/O.
    pub fn set_state(
        &mut self,
        state: &EngineState,
        author: Author,
        rationale: Option<String>,
    ) -> Result<Vec<Change>, LiveError> {
        match self.call(RequestBody::SetState {
            state: encode_state(state),
            author,
            rationale,
        })? {
            ResponseBody::Applied { applied } => Ok(applied),
            other => Err(unexpected(&other)),
        }
    }

    /// The instance's journal, newest first: proposals and what the user
    /// did with them.
    ///
    /// # Errors
    /// I/O.
    pub fn history(&mut self) -> Result<Vec<HistoryEntry>, LiveError> {
        match self.call(RequestBody::GetHistory)? {
            ResponseBody::History { entries } => Ok(entries),
            other => Err(unexpected(&other)),
        }
    }

    /// The reference track the user shared with the agent, if any.
    ///
    /// # Errors
    /// I/O.
    pub fn reference(&mut self) -> Result<Option<ReferenceInfo>, LiveError> {
        match self.call(RequestBody::GetReference)? {
            ResponseBody::Reference { reference } => Ok(reference),
            other => Err(unexpected(&other)),
        }
    }

    /// Loads a WAV file as the instance's reference (`None`: unloads it).
    ///
    /// # Errors
    /// I/O, or a file the plugin cannot read.
    pub fn set_reference(
        &mut self,
        path: Option<String>,
    ) -> Result<Option<ReferenceInfo>, LiveError> {
        match self.call(RequestBody::SetReference { path })? {
            ResponseBody::Reference { reference } => Ok(reference),
            other => Err(unexpected(&other)),
        }
    }

    /// Readings since the previous call.
    ///
    /// # Errors
    /// I/O.
    pub fn meters(&mut self) -> Result<LiveMeters, LiveError> {
        match self.call(RequestBody::GetMeters)? {
            ResponseBody::Meters { meters } => Ok(meters),
            other => Err(unexpected(&other)),
        }
    }

    /// The last `seconds` of a tap, as a WAV the plugin wrote; returns its
    /// path and sample rate.
    ///
    /// The plugin records only once a client said hello: right after
    /// `connect`, less than asked may be there. While the recording grows
    /// (the host plays), this waits for it, up to `seconds` plus a margin;
    /// it fails when nothing more arrives (transport stopped) or the ring
    /// cannot hold that much.
    ///
    /// # Errors
    /// Not enough audio recorded; I/O.
    pub fn capture(&mut self, tap: Tap, seconds: f64) -> Result<(PathBuf, f64), LiveError> {
        let deadline =
            std::time::Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, 120.0) + 3.0);
        let mut last_available = -1.0;
        loop {
            match self.call(RequestBody::Capture { tap, seconds }) {
                Ok(ResponseBody::Captured {
                    path, sample_rate, ..
                }) => return Ok((PathBuf::from(path), sample_rate)),
                Ok(other) => return Err(unexpected(&other)),
                Err(LiveError::Refused(BridgeError::CaptureUnavailable { available_seconds }))
                    if available_seconds > last_available
                        && std::time::Instant::now() < deadline =>
                {
                    last_available = available_seconds;
                    let missing = (seconds - available_seconds).max(0.0) + 0.1;
                    std::thread::sleep(Duration::from_secs_f64(missing.min(1.0)));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

fn unexpected(body: &ResponseBody) -> LiveError {
    LiveError::Protocol(format!(
        "unexpected answer: {}",
        serde_json::to_string(body).unwrap_or_default()
    ))
}
