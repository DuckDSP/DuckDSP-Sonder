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

fn tmp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sonder-mcp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_generic_client_runs_a_whole_session() {
    let dir = tmp();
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
    for want in [
        "get_engine_capabilities",
        "open_session",
        "analyze_audio",
        "apply_parameter_changes",
        "render_preview",
        "compare_renders",
        "save_snapshot",
        "restore_snapshot",
        "get_processing_report",
    ] {
        assert!(names.contains(&want), "{want} missing from {names:?}");
    }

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

    let back = c.ok("restore_snapshot", json!({"snapshot_id": 1}));
    assert_eq!(back["changes"].as_array().unwrap().len(), 1, "{back}");
    let report = c.ok("get_processing_report", json!({}));
    assert!(
        report["markdown"]
            .as_str()
            .unwrap()
            .contains("test a pure gain")
    );
}
