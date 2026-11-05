//! Mode B (ADR 0007, É5): `sonder-mcp` driving a plugin instance through
//! the plugin's real bridge. A thread stands in for the host's audio
//! thread: it drains the bridge into the parameters, feeds the capture
//! rings and publishes, as `process` does.
#![cfg(unix)] // the bridge uses Unix sockets

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use mastering_analysis::share::MeterFrame;
use mastering_plugin::SonderParams;
use mastering_plugin::bridge::Server;
use mastering_protocol::ParamId;
use mastering_renderer::signal::{SignalKind, generate};
use mastering_renderer::write_wav_f32;
use serde_json::{Value, json};
use truce::prelude::EventList;

const SR: f64 = 48_000.0;

struct FakeHost {
    params: Arc<SonderParams>,
    stop: Arc<AtomicBool>,
    audio: Option<JoinHandle<()>>,
    server: Option<Server>,
}

impl FakeHost {
    fn start(dir: &Path) -> Self {
        let params = Arc::new(SonderParams::default());
        let server = Server::start(dir, &params.bridge).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (p, s) = (params.clone(), stop.clone());
        let audio = std::thread::spawn(move || {
            let noise = generate(SignalKind::Noise, SR, 480, -12.0);
            let mut events = EventList::with_capacity(256);
            while !s.load(Ordering::Acquire) {
                p.bridge.drain_into(&*p, &mut events);
                events.clear();
                if let Some(c) = p.bridge.capture() {
                    c.input.push(&noise.left, &noise.right);
                    c.output.push(&noise.left, &noise.right);
                }
                p.bridge
                    .publish(&p.to_state(), &MeterFrame::default(), true, SR);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Self {
            params,
            stop,
            audio: Some(audio),
            server: Some(server),
        }
    }

    fn value(&self, key: &str) -> f64 {
        self.params.to_state().get(ParamId::from_key(key).unwrap())
    }
}

impl Drop for FakeHost {
    fn drop(&mut self) {
        self.server.take();
        self.stop.store(true, Ordering::Release);
        if let Some(a) = self.audio.take() {
            let _ = a.join();
        }
    }
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Client {
    fn start(dir: &Path, bridge: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sonder-mcp"))
            .arg("--sessions-dir")
            .arg(dir.join("Sessions"))
            .arg("--presets-dir")
            .arg(dir.join("Presets"))
            .arg("--bridge-dir")
            .arg(bridge)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut c = Self {
            child,
            stdin,
            stdout,
            next: 1,
        };
        c.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "0"}}),
        );
        c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        c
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
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(id) {
                assert!(v.get("error").is_none(), "{method}: {v}");
                return v["result"].clone();
            }
        }
    }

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

    fn err(&mut self, name: &str, args: Value) -> String {
        let (err, v) = self.call(name, args);
        assert!(err, "{name} should fail: {v}");
        v.as_str().map_or_else(|| v.to_string(), str::to_string)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sonder-live-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn change(key: &str, value: Value) -> Value {
    json!({"changes": [{"key": key, "value": value}],
           "rationale": "test", "rationale_kind": "hypothesis"})
}

#[test]
fn an_agent_drives_the_plugin_in_the_host() {
    let dir = tmp("drive");
    let bridge = dir.join("bridge");
    let mut c = Client::start(&dir, &bridge);

    // Nothing open yet.
    assert_eq!(
        c.ok("live_list_instances", json!({}))["instances"],
        json!([])
    );
    assert!(
        c.err("live_connect", json!({}))
            .contains("no Sonder instance")
    );
    assert!(c.err("live_get_meters", json!({})).contains("live_connect"));

    let host = FakeHost::start(&bridge);
    let list = c.ok("live_list_instances", json!({}));
    assert_eq!(list["instances"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["instances"][0]["agent_control"], json!(false));
    let conn = c.ok("live_connect", json!({}));
    assert!(conn["note"].as_str().unwrap().contains("off"), "{conn}");

    // Reading works; writing waits for the user's consent in the plugin.
    c.ok("live_get_parameters", json!({"only_changed": true}));
    let refused = c.err(
        "live_apply_changes",
        change("limiter.ceiling_db", json!(-2.0)),
    );
    assert!(refused.contains("Agent control"), "{refused}");
    let before = host.value("limiter.ceiling_db");

    host.params.bridge.set_agent_control(true);
    // Out of range: refused by the protocol, nothing applied.
    c.err(
        "live_apply_changes",
        change("limiter.ceiling_db", json!(9.0)),
    );
    assert_eq!(host.value("limiter.ceiling_db"), before);
    let applied = c.ok(
        "live_apply_changes",
        change("limiter.ceiling_db", json!(-2.0)),
    );
    assert_eq!(applied["applied"][0]["new"], json!(-2.0), "{applied}");
    assert_eq!(host.value("limiter.ceiling_db"), -2.0);
    let changed = c.ok(
        "live_get_parameters",
        json!({"module": "limiter", "only_changed": true}),
    );
    assert!(
        changed.to_string().contains("limiter.ceiling_db"),
        "{changed}"
    );
    // The proposal waits for the user, with its rationale; the user
    // keeps it in the editor and the agent reads the decision.
    let h = c.ok("live_get_history", json!({}));
    let e = &h["entries"][0];
    assert_eq!(e["status"], json!("listening"), "{h}");
    assert!(e["rationale"].as_str().unwrap().contains("test"), "{h}");
    assert_eq!(
        h["entries"].as_array().unwrap().len(),
        1,
        "refusals leave no entry"
    );
    host.params.bridge.set_status(
        e["id"].as_u64().unwrap(),
        mastering_protocol::bridge::EntryStatus::Kept,
    );
    let h = c.ok("live_get_history", json!({}));
    assert_eq!(h["entries"][0]["status"], json!("kept"), "{h}");

    // Reference: none shared, then one loaded by the agent and read back.
    let r = c.ok("live_get_reference", json!({}));
    assert!(r["reference"].is_null(), "{r}");
    let wav = std::env::temp_dir().join(format!("sonder-live-ref-{}.wav", std::process::id()));
    let mut w = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for i in 0..96_000i32 {
        w.write_sample(((i % 120) * 150 - 9_000) as i16).unwrap();
    }
    w.finalize().unwrap();
    let r = c.ok(
        "live_set_reference",
        json!({"path": wav.display().to_string()}),
    );
    assert!(
        (r["reference"]["duration_s"].as_f64().unwrap() - 2.0).abs() < 1e-3,
        "{r}"
    );
    let r = c.ok("live_get_reference", json!({}));
    assert!(
        r["reference"]["name"]
            .as_str()
            .unwrap()
            .contains("sonder-live-ref"),
        "{r}"
    );
    // Compared with the passage played, the loaded reference by default.
    let cmp = c.ok("live_compare_reference", json!({"seconds": 0.5}));
    assert!(cmp["levels"].is_object(), "{cmp}");
    assert!(
        cmp["window"]["played_share"].as_f64().unwrap() > 0.9,
        "{cmp}"
    );
    assert!(cmp.get("warning").is_none(), "{cmp}");
    let r = c.ok("live_set_reference", json!({}));
    assert!(r["reference"].is_null(), "{r}");
    let none = c.err("live_compare_reference", json!({"seconds": 0.5}));
    assert!(none.contains("no reference"), "{none}");

    // Analysis of what the host played (the fake host plays noise),
    // asked for more than was recorded since the connect: it waits.
    let t = std::time::Instant::now();
    let a = c.ok("live_analyze", json!({"seconds": 1.0}));
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    assert_eq!(a["sample_rate"], json!(SR));
    assert!(a["analysis"]["levels"].is_object(), "{a}");
    assert!(a["observations"].is_array());
    assert!(a["window"]["played_seconds"].as_f64().unwrap() > 0.9, "{a}");
    let short = c.err("live_analyze", json!({"seconds": 600.0}));
    assert!(short.contains("at most"), "{short}");
    c.ok("live_get_meters", json!({}));

    // Session <-> plugin.
    let wav = dir.join("song.wav");
    write_wav_f32(
        &wav,
        &generate(SignalKind::Noise, SR, 48_000, -12.0),
        48_000,
    )
    .unwrap();
    c.ok("open_session", json!({"path": wav}));
    let sync = json!({"rationale": "start from the plugin", "rationale_kind": "measurement"});
    let pulled = c.ok("live_pull_to_session", sync.clone());
    assert_eq!(pulled["applied"].as_array().unwrap().len(), 1, "{pulled}");
    let again = c.ok("live_pull_to_session", sync.clone());
    assert_eq!(again["applied"], json!([]));
    c.ok(
        "set_parameter",
        json!({"key": "output.gain_db", "value": 1.5, "rationale": "x", "rationale_kind": "aesthetic"}),
    );
    let pushed = c.ok("live_push_session", sync);
    assert_eq!(pushed["applied"].as_array().unwrap().len(), 1, "{pushed}");
    assert_eq!(host.value("output.gain_db"), 1.5);
    assert_eq!(host.value("limiter.ceiling_db"), -2.0);

    // The plugin goes away: a clear error, then the connection is dropped.
    drop(host);
    assert!(!c.err("live_get_meters", json!({})).is_empty());
    assert!(c.err("live_get_meters", json!({})).contains("live_connect"));
}

#[test]
fn several_instances_must_be_named() {
    let dir = tmp("several");
    let bridge = dir.join("bridge");
    let a = FakeHost::start(&bridge);
    let _b = FakeHost::start(&bridge);
    let mut c = Client::start(&dir, &bridge);
    let list = c.ok("live_list_instances", json!({}));
    let ids: Vec<String> = list["instances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["instance"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(
        c.err("live_connect", json!({}))
            .contains("2 Sonder instances")
    );
    let conn = c.ok("live_connect", json!({"instance": ids[0]}));
    assert_eq!(conn["connected"]["instance"], json!(ids[0]));
    a.params.bridge.set_agent_control(true);
    _b.params.bridge.set_agent_control(true);
    c.ok("live_apply_changes", change("output.gain_db", json!(-3.0)));
    // Only the named instance changed.
    let (ga, gb) = (a.value("output.gain_db"), _b.value("output.gain_db"));
    assert!(
        (ga == -3.0) ^ (gb == -3.0),
        "exactly one instance changed: {ga} {gb}"
    );
}
