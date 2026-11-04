//! Logic bridge protocol (phase 5, ADR 0007): messages exchanged between
//! an agent client (`sonder-mcp`) and a plugin instance over a local Unix
//! socket. One JSON object per line, in both directions; every request
//! carries an `id` that its response repeats.
//!
//! The plugin side applies changes as host gestures and never touches the
//! audio thread from the bridge; this module is plain data (feature
//! `serde`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{AppliedChange, ChangeError, ParamChange};
use crate::state::{EngineState, LoadedState, StateError};

/// Bumped on any incompatible change to the messages below.
pub const BRIDGE_PROTOCOL_VERSION: u32 = 1;

/// Folder (under the user's home) where instances announce themselves and
/// open their sockets.
pub const BRIDGE_DIR: &str = "Library/Application Support/DuckDSP/Sonder/bridge";

/// Who asked for a change; recorded in the plugin's history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    Agent,
    User,
}

/// Which side of the chain a capture records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tap {
    Input,
    Output,
}

/// Announcement file `<instance>.json` written next to `<instance>.sock`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstanceInfo {
    /// Stable for the life of the instance; names the socket. Not a pid:
    /// several instances share Logic's AU hosting process (É1).
    pub instance: String,
    /// Track or insert name when the host gives one.
    pub label: Option<String>,
    pub pid: u32,
    pub plugin_version: String,
    pub protocol: u32,
    pub param_schema: u32,
    pub sample_rate: f64,
    /// Whether the user allowed agent control in the editor (off by
    /// default, ADR 0007 §4 point 1). Read-only requests work either way.
    pub agent_control: bool,
    /// Transport playing, as of the last refresh (about once a second).
    #[serde(default)]
    pub playing: bool,
    /// Highest output sample peak over the last second, in dBFS; `None`
    /// when the instance is silent or not processing. With several
    /// instances (one per track, plus the master), it tells which ones
    /// carry the music.
    #[serde(default)]
    pub output_peak_dbfs: Option<f64>,
    /// Host tempo, BPM, when the host gives one (for attack and release
    /// in time with the music).
    #[serde(default)]
    pub tempo_bpm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub body: RequestBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RequestBody {
    /// First message on a connection; the plugin answers with its info or
    /// `UnsupportedProtocol`.
    Hello {
        protocol: u32,
        client: String,
    },
    GetState,
    /// Atomic, as [`crate::apply_changes`]: all or nothing.
    ApplyChanges {
        changes: Vec<ParamChange>,
        author: Author,
        /// Why, in a few sentences: shown to the user next to the
        /// changes (É7). Optional on the wire; the MCP tool requires it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rationale: Option<String>,
    },
    /// Replaces the whole state (restore of a snapshot, push of a session).
    SetState {
        state: Value,
        author: Author,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rationale: Option<String>,
    },
    GetMeters,
    /// What happened to the changes: the agent's proposals and what the
    /// user did with them (kept, reverted, some changes left out).
    GetHistory,
    /// The reference track loaded in the editor, if the user shared it
    /// with the agent (É8).
    GetReference,
    /// Loads a reference track (a WAV path on this machine) into the
    /// editor, shared with the agent; `None` unloads it. Answers once
    /// loaded and measured.
    SetReference {
        path: Option<String>,
    },
    /// Writes the last `seconds` of audio to a float WAV in the bridge
    /// folder and returns its path.
    Capture {
        tap: Tap,
        seconds: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
// One message per line, built and dropped at once: size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Outcome {
    Ok(ResponseBody),
    Err(BridgeError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResponseBody {
    Hello {
        info: InstanceInfo,
    },
    /// `state` is the JSON of [`EngineState::to_json`]; read it back with
    /// [`decode_state`].
    State {
        state: Value,
    },
    Applied {
        applied: Vec<Change>,
    },
    Meters {
        meters: LiveMeters,
    },
    Captured {
        path: String,
        sample_rate: f64,
        frames: u64,
    },
    History {
        /// Newest first.
        entries: Vec<HistoryEntry>,
    },
    Reference {
        reference: Option<ReferenceInfo>,
    },
}

/// A reference track in the editor (É8), as the agent sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferenceInfo {
    /// WAV file, to analyze in full (`analyze_reference`).
    pub path: String,
    pub name: String,
    pub duration_s: f64,
    /// Rate of the file (the plugin converts it to the host's).
    pub sample_rate: f64,
    pub integrated_lufs: Option<f64>,
    /// The user is listening to it instead of the mix.
    pub listening: bool,
}

/// Where a set of changes stands (É7). An agent's proposal is applied at
/// once so the user can hear it, and stays `Listening` until the user
/// keeps or reverts it in the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    /// Applied, waiting for the user's decision.
    Listening,
    /// The user kept it (only the changes still `on`).
    Kept,
    /// The user reverted it: every change is back to its old value.
    Reverted,
    /// A newer proposal came before a decision; its values stay.
    Replaced,
    /// Written by the user's side (`author: user`): nothing to decide.
    Applied,
}

/// One change of an entry, and whether the user left it in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryChange {
    #[serde(flatten)]
    pub change: Change,
    /// `false` when the user unticked it: the parameter is back to `old`.
    pub on: bool,
}

/// One request that changed the instance, as the editor shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Counts from 1 in this instance's life.
    pub id: u64,
    pub author: Author,
    /// Connected client's name (from its `hello`).
    pub client: String,
    pub rationale: Option<String>,
    pub status: EntryStatus,
    pub changes: Vec<EntryChange>,
    /// Seconds since the changes were applied.
    pub age_seconds: f64,
}

/// Owned form of [`AppliedChange`], so a client can read it back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub key: String,
    pub old: f64,
    pub new: f64,
    pub old_text: String,
    pub new_text: String,
}

impl From<&AppliedChange> for Change {
    fn from(c: &AppliedChange) -> Self {
        Self {
            key: c.key.to_string(),
            old: c.old,
            new: c.new,
            old_text: c.old_text.clone(),
            new_text: c.new_text.clone(),
        }
    }
}

/// Current readings of the instance (what the editor shows).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LiveMeters {
    pub lufs_momentary: f64,
    pub lufs_short_term: f64,
    pub lufs_integrated: f64,
    pub true_peak_dbtp: f64,
    pub limiter_gr_db: f64,
    pub correlation: f64,
    /// Transport playing, as far as the plugin knows.
    pub playing: bool,
    /// Host tempo, BPM, when the host gives one.
    #[serde(default)]
    pub tempo_bpm: Option<f64>,
    /// Compressor gain reduction, dB, maximum since the previous reading.
    #[serde(default)]
    pub comp_gr_db: f64,
    /// Multiband gain reduction per band (low to high), dB, maximum
    /// since the previous reading.
    #[serde(default)]
    pub multiband_gr_db: [f64; 4],
    /// Dynamic EQ gain change per band, dB, maximum since the previous
    /// reading.
    #[serde(default)]
    pub dyn_eq_db: [f64; 4],
    /// Global bypass on (`global.bypass`).
    #[serde(default)]
    pub bypassed: bool,
    /// Gain the level match puts on the chain output, dB (0 or below; 0
    /// when `global.bypass_match` is off).
    #[serde(default)]
    pub bypass_match_db: f64,
    /// Audio already recorded for `live_analyze`, seconds (output tap;
    /// silence included while the transport is stopped).
    #[serde(default)]
    pub captured_seconds: f64,
    /// Listening control on (ADR 0008), e.g. `delta:compressor`; `None`
    /// when the output is the master. Read only: the agent cannot set it.
    /// While one is on, the user hears something else than the master
    /// (meters and captures still read the master).
    #[serde(default)]
    pub listening: Option<String>,
    /// Channel matrix of the ear (ADR 0008): `mono`, `side` or `swap`;
    /// `None` in stereo. Read only. Meters and captures stay stereo.
    #[serde(default)]
    pub monitor: Option<String>,
    /// Live snapshot slot (ADR 0009): `A` to `D`. Read only.
    #[serde(default)]
    pub snapshot: Option<String>,
    /// The same readings on the plugin's input (before the chain), for
    /// the chain's gain at a glance.
    #[serde(default)]
    pub in_lufs_momentary: f64,
    #[serde(default)]
    pub in_lufs_short_term: f64,
    #[serde(default)]
    pub in_lufs_integrated: f64,
    #[serde(default)]
    pub in_true_peak_dbtp: f64,
    #[serde(default)]
    pub in_loudness_range_lu: f64,
    #[serde(default)]
    pub loudness_range_lu: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum BridgeError {
    UnsupportedProtocol {
        supported: u32,
    },
    /// A request other than `hello` before `hello`.
    NoHello,
    /// Write request while agent control is off in the editor.
    AgentControlDisabled,
    /// Refused changes, each as [`ChangeError`] JSON.
    Rejected {
        errors: Vec<Value>,
    },
    BadState {
        message: String,
    },
    BadRequest {
        message: String,
    },
    /// Not enough audio recorded yet, or more than the ring holds.
    CaptureUnavailable {
        available_seconds: f64,
    },
    Internal {
        message: String,
    },
}

impl BridgeError {
    #[must_use]
    pub fn rejected(errors: &[ChangeError]) -> Self {
        Self::Rejected {
            errors: errors
                .iter()
                .map(|e| serde_json::to_value(e).expect("ChangeError serializes"))
                .collect(),
        }
    }
}

/// JSON value of a state, for [`RequestBody::SetState`] and
/// [`ResponseBody::State`].
#[must_use]
pub fn encode_state(state: &EngineState) -> Value {
    serde_json::from_str(&state.to_json()).expect("state JSON is valid")
}

/// Reads a state sent over the bridge (with the usual migrations).
pub fn decode_state(value: &Value) -> Result<LoadedState, StateError> {
    EngineState::from_json(&value.to_string())
}

/// One line on the wire (no trailing newline).
#[must_use]
pub fn to_line<T: Serialize>(msg: &T) -> String {
    serde_json::to_string(msg).expect("bridge message serializes")
}

/// Parses one line received on the wire.
pub fn from_line<'a, T: Deserialize<'a>>(line: &'a str) -> Result<T, String> {
    serde_json::from_str(line.trim_end()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::apply_changes;

    /// Meters from a plugin built before the module gain reductions and
    /// the bypass state still read, with those fields at zero.
    #[test]
    fn older_meters_still_parse() {
        let old = r#"{"lufs_momentary":-14,"lufs_short_term":-14,"lufs_integrated":-15,"true_peak_dbtp":-1,"limiter_gr_db":2,"correlation":0.8,"playing":true}"#;
        let m: LiveMeters = serde_json::from_str(old).unwrap();
        assert!(m.playing && !m.bypassed);
        assert_eq!(m.multiband_gr_db, [0.0; 4]);
        assert_eq!(m.captured_seconds, 0.0);
        let new = LiveMeters {
            comp_gr_db: 3.0,
            dyn_eq_db: [0.0, 1.5, 0.0, 0.0],
            bypassed: true,
            bypass_match_db: -4.0,
            captured_seconds: 12.5,
            snapshot: Some("C".into()),
            in_lufs_short_term: -18.0,
            in_true_peak_dbtp: -3.0,
            ..m
        };
        assert_eq!(round_trip(&new), new);
    }

    fn round_trip<T>(msg: &T) -> T
    where
        T: Serialize + for<'a> Deserialize<'a>,
    {
        let line = to_line(msg);
        assert!(!line.contains('\n'), "one message per line: {line}");
        from_line(&line).unwrap()
    }

    #[test]
    fn requests_round_trip() {
        let bodies = vec![
            RequestBody::Hello {
                protocol: BRIDGE_PROTOCOL_VERSION,
                client: "sonder-mcp".into(),
            },
            RequestBody::GetState,
            RequestBody::ApplyChanges {
                changes: vec![
                    ParamChange::new("limiter.ceiling_db", -1.0),
                    ParamChange::new("limiter.enabled", true),
                    ParamChange::new("eq.band1.type", "Bell"),
                ],
                author: Author::Agent,
                rationale: Some("why".into()),
            },
            RequestBody::SetState {
                state: encode_state(&EngineState::default()),
                author: Author::User,
                rationale: None,
            },
            RequestBody::GetMeters,
            RequestBody::GetHistory,
            RequestBody::GetReference,
            RequestBody::SetReference {
                path: Some("/tmp/ref.wav".into()),
            },
            RequestBody::Capture {
                tap: Tap::Output,
                seconds: 10.0,
            },
        ];
        for (i, body) in bodies.into_iter().enumerate() {
            let req = Request { id: i as u64, body };
            assert_eq!(round_trip(&req), req);
        }
    }

    #[test]
    fn wire_format_is_flat_and_tagged() {
        let line = to_line(&Request {
            id: 7,
            body: RequestBody::GetState,
        });
        assert_eq!(line, r#"{"id":7,"op":"get_state"}"#);
        let line = to_line(&Response {
            id: 7,
            outcome: Outcome::Err(BridgeError::AgentControlDisabled),
        });
        assert_eq!(line, r#"{"id":7,"err":{"error":"agent_control_disabled"}}"#);
        // A client of before É7 sends no rationale.
        let req: Request =
            from_line(r#"{"id":1,"op":"apply_changes","changes":[],"author":"agent"}"#).unwrap();
        assert!(matches!(
            req.body,
            RequestBody::ApplyChanges {
                rationale: None,
                ..
            }
        ));
    }

    #[test]
    fn responses_round_trip() {
        let mut state = EngineState::default();
        let applied =
            apply_changes(&mut state, &[ParamChange::new("limiter.ceiling_db", -2.0)]).unwrap();
        let info = InstanceInfo {
            instance: "a1b2c3".into(),
            label: Some("Stereo Out".into()),
            pid: 4242,
            plugin_version: "0.5.0".into(),
            protocol: BRIDGE_PROTOCOL_VERSION,
            param_schema: crate::PARAM_SCHEMA_VERSION,
            sample_rate: 48_000.0,
            agent_control: false,
            playing: true,
            output_peak_dbfs: Some(-3.5),
            tempo_bpm: Some(124.0),
        };
        let outcomes = vec![
            Outcome::Ok(ResponseBody::Hello { info }),
            Outcome::Ok(ResponseBody::State {
                state: encode_state(&state),
            }),
            Outcome::Ok(ResponseBody::Applied {
                applied: applied.iter().map(Change::from).collect(),
            }),
            Outcome::Ok(ResponseBody::Meters {
                meters: LiveMeters {
                    lufs_short_term: -9.5,
                    playing: true,
                    ..LiveMeters::default()
                },
            }),
            Outcome::Ok(ResponseBody::Captured {
                path: "/tmp/x.wav".into(),
                sample_rate: 48_000.0,
                frames: 480_000,
            }),
            Outcome::Ok(ResponseBody::History {
                entries: vec![HistoryEntry {
                    id: 3,
                    author: Author::Agent,
                    client: "sonder-mcp 0.5.0".into(),
                    rationale: Some("Lower ceiling".into()),
                    status: EntryStatus::Listening,
                    changes: applied
                        .iter()
                        .map(|c| EntryChange {
                            change: Change::from(c),
                            on: false,
                        })
                        .collect(),
                    age_seconds: 1.5,
                }],
            }),
            Outcome::Ok(ResponseBody::Reference {
                reference: Some(ReferenceInfo {
                    path: "/tmp/ref.wav".into(),
                    name: "ref".into(),
                    duration_s: 212.5,
                    sample_rate: 44_100.0,
                    integrated_lufs: Some(-8.9),
                    listening: false,
                }),
            }),
            Outcome::Err(BridgeError::UnsupportedProtocol { supported: 1 }),
            Outcome::Err(BridgeError::CaptureUnavailable {
                available_seconds: 3.5,
            }),
        ];
        for (i, outcome) in outcomes.into_iter().enumerate() {
            let resp = Response {
                id: i as u64,
                outcome,
            };
            assert_eq!(round_trip(&resp), resp);
        }
    }

    #[test]
    fn state_survives_the_bridge_bit_exact() {
        let mut state = EngineState::default();
        apply_changes(
            &mut state,
            &[
                ParamChange::new("limiter.ceiling_db", -0.3),
                ParamChange::new("output.gain_db", 1.25),
            ],
        )
        .unwrap();
        let resp = round_trip(&Response {
            id: 1,
            outcome: Outcome::Ok(ResponseBody::State {
                state: encode_state(&state),
            }),
        });
        let Outcome::Ok(ResponseBody::State { state: v }) = resp.outcome else {
            panic!("state expected");
        };
        let back = decode_state(&v).unwrap().state;
        assert_eq!(back.values(), state.values());
    }

    #[test]
    fn rejected_changes_keep_their_reason() {
        let mut state = EngineState::default();
        let errors =
            apply_changes(&mut state, &[ParamChange::new("no.such.key", 1.0)]).unwrap_err();
        let err = round_trip(&BridgeError::rejected(&errors));
        let BridgeError::Rejected { errors } = err else {
            panic!("rejected expected");
        };
        assert_eq!(errors[0]["error"], "unknown_key");
        assert_eq!(errors[0]["key"], "no.such.key");
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(from_line::<Request>("not json").is_err());
        assert!(from_line::<Request>(r#"{"id":1,"op":"launch_missiles"}"#).is_err());
        assert!(from_line::<Request>(r#"{"op":"get_state"}"#).is_err());
    }
}
