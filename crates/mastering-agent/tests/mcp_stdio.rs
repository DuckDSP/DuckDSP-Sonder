//! The MCP server spoken to as any client would (ADR 0005 É6): raw
//! JSON-RPC lines on the binary's stdin / stdout, nothing specific to a
//! client. Initialize, list the tools, then open → analyze → apply →
//! render → compare → snapshot → restore → report.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use mastering_renderer::signal::{SignalKind, generate};
use mastering_renderer::write_wav_f32;
use serde_json::{Value, json};

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Client {
    fn start(sessions: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sonder-mcp"))
            .arg("--sessions-dir")
            .arg(sessions)
            .arg("--presets-dir")
            .arg(sessions.join("Presets"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next: 1,
        }
    }

    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "server closed"
            );
            let v: Value = serde_json::from_str(&line).expect("stdout carries JSON-RPC only");
            if v["id"] == json!(id) {
                assert!(v.get("error").is_none(), "{method}: {v}");
                return v["result"].clone();
            }
        }
    }

    /// Calls a tool; returns (is_error, the JSON or text it answered).
    fn call(&mut self, name: &str, args: Value) -> (bool, Value) {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        let text = r["content"][0]["text"].as_str().unwrap().to_string();
        let err = r["isError"].as_bool().unwrap_or(false);
        (
            err,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    fn ok(&mut self, name: &str, args: Value) -> Value {
        let (err, v) = self.call(name, args);
        assert!(!err, "{name} failed: {v}");
        v
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sonder-mcp-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// ADR 0005 §4.4 as built, sorted.
const TOOLS: [&str; 36] = [
    "analyze_audio",
    "analyze_reference",
    "apply_parameter_changes",
    "apply_proposal",
    "compare_renders",
    "delete_sessions",
    "export_master",
    "export_preset",
    "get_engine_capabilities",
    "get_mastering_state",
    "get_parameters",
    "get_processing_report",
    "list_modules",
    "list_sessions",
    "live_analyze",
    "live_apply_changes",
    "live_compare_reference",
    "live_connect",
    "live_get_history",
    "live_get_meters",
    "live_get_parameters",
    "live_get_reference",
    "live_list_instances",
    "live_pull_to_session",
    "live_push_session",
    "live_set_reference",
    "measure_render",
    "open_session",
    "propose_changes",
    "reject_proposal",
    "render_preview",
    "restore_snapshot",
    "resume_session",
    "revert_proposal",
    "save_snapshot",
    "set_parameter",
];

fn initialized(c: &mut Client) {
    c.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }),
    );
    c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
}

#[test]
fn sessions_stay_under_the_sessions_folder() {
    let dir = tmp("confine");
    let wav = dir.join("song.wav");
    write_wav_f32(
        &wav,
        &generate(SignalKind::Noise, 48_000.0, 48_000 * 2, -12.0),
        48_000,
    )
    .unwrap();
    let root = dir.join("sessions");
    let mut c = Client::start(&root);
    initialized(&mut c);

    // An extra argument is ignored, not obeyed.
    let open = c.ok(
        "open_session",
        json!({"path": wav, "sessions_dir": dir.join("outside")}),
    );
    let session = open["dir"].as_str().unwrap().to_string();
    assert!(
        std::fs::canonicalize(&session)
            .unwrap()
            .starts_with(std::fs::canonicalize(&root).unwrap())
    );
    assert!(!dir.join("outside").exists());
    // A name cannot climb out either.
    let o = c.ok(
        "open_session",
        json!({"path": wav, "name": "../../outside"}),
    );
    assert!(
        std::fs::canonicalize(o["dir"].as_str().unwrap())
            .unwrap()
            .starts_with(std::fs::canonicalize(&root).unwrap())
    );

    // Resume: only below the root.
    c.ok("resume_session", json!({"dir": session}));
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let copy = elsewhere.join("s");
    std::fs::create_dir_all(&copy).unwrap();
    for f in ["session.json", "history.jsonl"] {
        std::fs::copy(std::path::Path::new(&session).join(f), copy.join(f)).unwrap();
    }
    for bad in [
        copy.to_string_lossy().to_string(),
        format!("{}/../elsewhere/s", root.display()),
        root.to_string_lossy().to_string(),
        "/".to_string(),
    ] {
        let (err, v) = c.call("resume_session", json!({"dir": bad}));
        assert!(
            err && v.to_string().contains("not a session folder"),
            "{bad}: {v}"
        );
    }

    // Listing with sizes, then deleting: confirmed, under the root, not
    // the open session, never the source.
    let l = c.ok("list_sessions", json!({}));
    assert_eq!(l["sessions"].as_array().unwrap().len(), 2, "{l}");
    assert!(l["sessions"][0]["size_mb"].is_number(), "{l}");
    let other = o["dir"].as_str().unwrap().to_string();
    let (err, v) = c.call("delete_sessions", json!({"dirs": [other]}));
    assert!(err && v.to_string().contains("user_confirmed"), "{v}");
    for bad in [
        copy.to_string_lossy().to_string(),
        session.clone(),
        root.to_string_lossy().to_string(),
    ] {
        let (err, v) = c.call(
            "delete_sessions",
            json!({"dirs": [other, bad], "user_confirmed": true}),
        );
        assert!(err, "{bad}: {v}");
        assert!(
            std::path::Path::new(&other).exists(),
            "nothing deleted on a refusal"
        );
    }
    let d = c.ok(
        "delete_sessions",
        json!({"dirs": [other], "user_confirmed": true}),
    );
    assert_eq!(d["deleted"].as_array().unwrap().len(), 1, "{d}");
    assert!(!std::path::Path::new(&other).exists());
    assert!(std::path::Path::new(&session).exists() && wav.exists());
}

#[test]
fn a_generic_client_runs_a_whole_session() {
    let dir = tmp("session");
    let wav = dir.join("song.wav");
    write_wav_f32(
        &wav,
        &generate(SignalKind::Noise, 48_000.0, 48_000 * 8, -12.0),
        48_000,
    )
    .unwrap();
    let mut c = Client::start(&dir.join("sessions"));

    let init = c.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }),
    );
    assert_eq!(init["serverInfo"]["name"], "sonder-mcp", "{init}");
    assert!(init["instructions"].as_str().unwrap().contains("MEASURED"));
    c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let tools = c.request("tools/list", json!({}));
    let names: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    // Mode B (live_*) needs Unix sockets: absent elsewhere.
    let expected: Vec<&str> = TOOLS
        .iter()
        .copied()
        .filter(|t| cfg!(unix) || !t.starts_with("live_"))
        .collect();
    assert_eq!(sorted, expected, "the tool list of ADR 0005 §4.4");
    for t in tools["tools"].as_array().unwrap() {
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        assert!(
            t["inputSchema"]
                .get("properties")
                .is_none_or(|p| p.get("sessions_dir").is_none()),
            "clients cannot pick the sessions folder: {t}"
        );
    }

    let prompts = c.request("prompts/list", json!({}));
    assert_eq!(prompts["prompts"][0]["name"], "sonder-guide", "{prompts}");
    let guide = c.request("prompts/get", json!({"name": "sonder-guide"}));
    let text = guide["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(
        text.contains("MEASURED") && text.contains("Workflow"),
        "{text}"
    );

    // Before a session: a tool error that says what to do.
    let (err, v) = c.call("render_preview", json!({}));
    assert!(err && v.as_str().unwrap().contains("open_session"), "{v}");

    let caps = c.ok("get_engine_capabilities", json!({}));
    assert!(caps.to_string().contains("limiter.ceiling_db"));

    let open = c.ok("open_session", json!({"path": wav}));
    assert!(open["dir"].as_str().unwrap().contains("sessions"));
    let a = c.ok("analyze_audio", json!({}));
    assert!(a["levels"]["integrated_lufs"].is_number(), "{a}");

    // Refused as a whole, with the reason.
    let (err, v) = c.call(
        "apply_parameter_changes",
        json!({
            "changes": [{"key": "comp.bypass", "value": false}, {"key": "comp.ratio", "value": 99}],
            "rationale": "x", "rationale_kind": "hypothesis"
        }),
    );
    assert!(err && v.to_string().contains("comp.ratio"), "{v}");

    let r1 = c.ok("render_preview", json!({"range": "full"}));
    c.ok("save_snapshot", json!({"name": "neutral"}));
    c.ok(
        "apply_parameter_changes",
        json!({
            "changes": [{"key": "output.gain_db", "value": 3.0}],
            "rationale": "test a pure gain", "rationale_kind": "hypothesis"
        }),
    );
    let r2 = c.ok("render_preview", json!({"range": "full"}));
    let cmp = c.ok(
        "compare_renders",
        json!({"a": r1["render_id"], "b": r2["render_id"]}),
    );
    let off = cmp["loudness_offset_db"].as_f64().unwrap();
    assert!((off - 3.0).abs() < 0.01, "{off}");

    // References: the source itself and its render 3 dB louder. At equal
    // loudness neither differs in balance; levels differ by 1.5 on average.
    let (err, v) = c.call("analyze_reference", json!({}));
    assert!(err && v.as_str().unwrap().contains("reference"), "{v}");
    let rf = c.ok(
        "analyze_reference",
        json!({"path": wav, "paths": [r2["file"]]}),
    );
    assert_eq!(rf["references"].as_array().unwrap().len(), 2, "{rf}");
    let i = rf["levels"]["integrated_lu"].as_f64().unwrap();
    assert!((i - 1.5).abs() < 0.01, "{i}");
    for b in rf["bands"].as_array().unwrap() {
        let m = b["delta"]["mean"].as_f64().unwrap();
        assert!(m.abs() < 0.01, "{b}");
    }
    assert!(rf["observations"].as_array().unwrap().is_empty(), "{rf}");
    assert!(rf["note"].as_str().unwrap().contains("not as settings"));

    let back = c.ok("restore_snapshot", json!({"snapshot_id": 1}));
    assert_eq!(back["changes"].as_array().unwrap().len(), 1, "{back}");
    // Observations come with the analysis; a target adds its distance.
    let a = c.ok(
        "analyze_audio",
        json!({"target_lufs": -40.0, "sections": false}),
    );
    let obs = a["observations"].as_array().unwrap();
    assert!(
        obs.iter().any(|o| o["id"] == "loudness_vs_target"),
        "{obs:?}"
    );

    // Proposal: pending until the user decides, then undone exactly.
    let before = c.ok("get_parameters", json!({"only_changed": true}));
    let p = c.ok(
        "propose_changes",
        json!({
            "changes": [{"key": "output.gain_db", "value": -1.5}],
            "rationale": "leave headroom", "rationale_kind": "aesthetic"
        }),
    );
    assert_eq!(p["status"], "pending");
    let id = p["proposal_id"].clone();
    assert_eq!(
        c.ok("get_parameters", json!({"only_changed": true})),
        before
    );
    c.ok("apply_proposal", json!({"proposal_id": id}));
    assert_ne!(
        c.ok("get_parameters", json!({"only_changed": true})),
        before
    );
    c.ok("revert_proposal", json!({"proposal_id": id}));
    assert_eq!(
        c.ok("get_parameters", json!({"only_changed": true})),
        before
    );
    let (err, _) = c.call("apply_proposal", json!({"proposal_id": id}));
    assert!(err, "a reverted proposal is not pending");
    let p2 = c.ok(
        "propose_changes",
        json!({
            "changes": [{"key": "output.gain_db", "value": 1.0}],
            "rationale": "a bit louder", "rationale_kind": "aesthetic"
        }),
    );
    c.ok(
        "reject_proposal",
        json!({"proposal_id": p2["proposal_id"], "reason": "too loud"}),
    );
    let state = c.ok("get_mastering_state", json!({}));
    assert_eq!(state["proposals"][1]["status"], "rejected", "{state}");

    // Exports: the master (dithered 24-bit by default) and the preset.
    let m = c.ok("export_master", json!({}));
    assert_eq!(m["bits"], 24, "{m}");
    assert!(std::path::Path::new(m["file"].as_str().unwrap()).is_file());
    let (err, _) = c.call("export_master", json!({"format": "8"}));
    assert!(err);
    let p = c.ok("export_preset", json!({"name": "Agent test"}));
    assert!(p["file"].as_str().unwrap().contains("Presets"), "{p}");

    let report = c.ok("get_processing_report", json!({}));
    assert!(
        report["markdown"]
            .as_str()
            .unwrap()
            .contains("test a pure gain")
    );
}
