//! Logic bridge, plugin side (phase 5, ADR 0007 §3 É3).
//!
//! Each instance listens on a Unix socket in the bridge folder and
//! answers the requests of `mastering_protocol::bridge`, one JSON line
//! each. The bridge threads never touch the engine:
//!
//! - reads come from [`BridgeShared`], which the audio thread fills each
//!   block (current values as atomics, its own meter cells);
//! - writes are validated off the audio thread (`apply_changes` on a copy
//!   of the current state, atomic), then queued as `(host id, plain)`
//!   pairs in a preallocated wait-free queue. `process` drains a bounded
//!   number per block: it writes them into the parameters and emits them
//!   as `ParamChange` output events, which truce forwards to the host
//!   off the audio thread (AU: its notifier thread sets the parameter and
//!   broadcasts the change, so Logic shows it and records automation).
//!
//! Writes are refused unless the user allowed agent control in this
//! instance (off by default, not saved). Read requests always work.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crossbeam_queue::ArrayQueue;
use mastering_analysis::share::{MeterCells, MeterFrame};
use mastering_protocol::{EngineState, PARAM_COUNT, ParamId};
use truce::prelude::*;

/// Changes waiting for the audio thread. A full state is `PARAM_COUNT`
/// changes; twice that leaves room for a second request in flight.
const QUEUE_CAPACITY: usize = 2 * PARAM_COUNT;

/// Changes handed to the host per block. Below truce's preallocated
/// output event list (256), so emitting never allocates.
pub const DRAIN_PER_BLOCK: usize = 64;

/// Shared between the audio thread and the bridge threads. Lock-free.
pub struct BridgeShared {
    /// Values the audio thread last read from the host (f64 bits).
    values: [AtomicU64; PARAM_COUNT],
    /// Readings since the bridge's last `get_meters`.
    pub meters: MeterCells,
    playing: AtomicBool,
    sample_rate: AtomicU64,
    pending: ArrayQueue<(u32, f64)>,
    /// Batches queued / batches fully handed to the audio thread.
    queued_gen: AtomicU64,
    drained_gen: AtomicU64,
    agent_control: AtomicBool,
}

impl Default for BridgeShared {
    fn default() -> Self {
        let state = EngineState::default();
        Self {
            values: std::array::from_fn(|i| AtomicU64::new(state.values()[i].to_bits())),
            meters: MeterCells::default(),
            playing: AtomicBool::new(false),
            sample_rate: AtomicU64::new(0f64.to_bits()),
            pending: ArrayQueue::new(QUEUE_CAPACITY),
            queued_gen: AtomicU64::new(0),
            drained_gen: AtomicU64::new(0),
            agent_control: AtomicBool::new(false),
        }
    }
}

impl std::fmt::Debug for BridgeShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeShared").finish_non_exhaustive()
    }
}

impl BridgeShared {
    // ---- audio thread -------------------------------------------------

    /// Hands up to [`DRAIN_PER_BLOCK`] queued changes to the parameters
    /// and to the host. Call before reading the parameters. Real-time
    /// safe: queue pops, atomic stores, pushes into a preallocated list.
    pub fn drain_into<Prm: Params>(&self, params: &Prm, out: &mut EventList) {
        let queued = self.queued_gen.load(Ordering::Acquire);
        for _ in 0..DRAIN_PER_BLOCK {
            let Some((id, plain)) = self.pending.pop() else {
                break;
            };
            params.set_plain(id, plain);
            out.push(Event::new(0, EventBody::ParamChange { id, value: plain }));
        }
        if self.pending.is_empty() {
            self.drained_gen.fetch_max(queued, Ordering::Release);
        }
    }

    /// Publishes what this block used. Real-time safe.
    pub fn publish(&self, state: &EngineState, meters: &MeterFrame, playing: bool, sr: f64) {
        for (cell, v) in self.values.iter().zip(state.values()) {
            cell.store(v.to_bits(), Ordering::Relaxed);
        }
        self.meters.publish(meters);
        self.playing.store(playing, Ordering::Relaxed);
        self.sample_rate.store(sr.to_bits(), Ordering::Relaxed);
    }

    // ---- editor -------------------------------------------------------

    pub fn agent_control(&self) -> bool {
        self.agent_control.load(Ordering::Relaxed)
    }

    pub fn set_agent_control(&self, on: bool) {
        self.agent_control.store(on, Ordering::Relaxed);
    }

    // ---- bridge threads -----------------------------------------------

    /// Values of the last processed block.
    pub fn current_state(&self) -> EngineState {
        let mut s = EngineState::default();
        for id in ParamId::all() {
            s.set(
                id,
                f64::from_bits(self.values[id.index()].load(Ordering::Relaxed)),
            );
        }
        s
    }

    pub fn playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    pub fn sample_rate(&self) -> f64 {
        f64::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }

    /// Queues one batch; returns its generation, or `None` if the queue
    /// lacks room (nothing is queued then).
    pub fn queue(&self, changes: &[(u32, f64)]) -> Option<u64> {
        // Only the bridge's connection threads push; one batch at a time
        // keeps batches whole (the audio thread only pops, so the room
        // checked here can only grow before the pushes).
        static PUSH: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PUSH.lock().unwrap_or_else(|e| e.into_inner());
        if QUEUE_CAPACITY - self.pending.len() < changes.len() {
            return None;
        }
        for &c in changes {
            if self.pending.push(c).is_err() {
                return None;
            }
        }
        Some(self.queued_gen.fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// Whether the audio thread took every change up to `generation`.
    pub fn drained(&self, generation: u64) -> bool {
        self.drained_gen.load(Ordering::Acquire) >= generation
    }
}

#[cfg(unix)]
pub use server::{Server, bridge_root};

/// What `SonderParams` keeps alive: the listener where there is one.
#[cfg(unix)]
pub type ServerSlot = Server;
#[cfg(not(unix))]
pub struct ServerSlot;

#[cfg(unix)]
mod server {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Weak;
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, Instant};

    use mastering_protocol::bridge::{
        Author, BRIDGE_DIR, BRIDGE_PROTOCOL_VERSION, BridgeError, Change, InstanceInfo, LiveMeters,
        Outcome, Request, RequestBody, Response, ResponseBody, decode_state, encode_state,
        from_line, to_line,
    };
    use mastering_protocol::{PARAM_SCHEMA_VERSION, apply_changes, diff, find_by_key};

    use super::*;

    /// How long a write waits for the audio thread before answering.
    /// Without audio running, the changes still apply at the next block.
    const APPLY_WAIT: Duration = Duration::from_millis(500);
    const POLL: Duration = Duration::from_millis(50);

    /// `~/Library/Application Support/DuckDSP/Sonder/bridge`.
    pub fn bridge_root() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join(BRIDGE_DIR))
    }

    /// One instance's listener. Dropping it stops the threads and removes
    /// the socket and the announcement file.
    pub struct Server {
        stop: Arc<AtomicBool>,
        sock: PathBuf,
        announce: PathBuf,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            let _ = std::fs::remove_file(&self.sock);
            let _ = std::fs::remove_file(&self.announce);
        }
    }

    fn new_instance_id() -> String {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // Short, unique per process and time; not a pid alone (É1).
        format!(
            "{:x}-{n}-{:x}",
            std::process::id(),
            (t as u64) & 0xffff_ffff
        )
    }

    impl Server {
        /// Opens `<dir>/<instance>.sock` and writes `<instance>.json`.
        /// The threads keep only a weak reference: the instance's end
        /// (its parameters dropped) also ends them.
        pub fn start(dir: &Path, shared: &Arc<BridgeShared>) -> std::io::Result<Self> {
            std::fs::create_dir_all(dir)?;
            let instance = new_instance_id();
            let sock = dir.join(format!("{instance}.sock"));
            let announce = dir.join(format!("{instance}.json"));
            let _ = std::fs::remove_file(&sock);
            let listener = UnixListener::bind(&sock)?;
            listener.set_nonblocking(true)?;
            let ctx = Ctx {
                shared: Arc::downgrade(shared),
                instance: instance.clone(),
                announce: announce.clone(),
            };
            ctx.write_announcement();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_t = stop.clone();
            let handle = std::thread::Builder::new()
                .name("sonder-bridge".into())
                .spawn(move || accept_loop(&listener, &ctx, &stop_t))?;
            Ok(Self {
                stop,
                sock,
                announce,
                handle: Some(handle),
            })
        }

        pub fn socket_path(&self) -> &Path {
            &self.sock
        }
    }

    #[derive(Clone)]
    struct Ctx {
        shared: Weak<BridgeShared>,
        instance: String,
        announce: PathBuf,
    }

    impl Ctx {
        fn info(&self, s: &BridgeShared) -> InstanceInfo {
            InstanceInfo {
                instance: self.instance.clone(),
                label: None,
                pid: std::process::id(),
                plugin_version: env!("CARGO_PKG_VERSION").to_string(),
                protocol: BRIDGE_PROTOCOL_VERSION,
                param_schema: PARAM_SCHEMA_VERSION,
                sample_rate: s.sample_rate(),
                agent_control: s.agent_control(),
            }
        }

        fn write_announcement(&self) {
            if let Some(s) = self.shared.upgrade() {
                let tmp = self.announce.with_extension("json.tmp");
                if std::fs::write(&tmp, to_line(&self.info(&s))).is_ok() {
                    let _ = std::fs::rename(&tmp, &self.announce);
                }
            }
        }
    }

    fn accept_loop(listener: &UnixListener, ctx: &Ctx, stop: &Arc<AtomicBool>) {
        let mut last_control = None;
        while !stop.load(Ordering::Acquire) {
            let Some(shared) = ctx.shared.upgrade() else {
                return;
            };
            // Keep the announcement in step with the editor's switch.
            let control = shared.agent_control();
            if last_control != Some(control) {
                last_control = Some(control);
                ctx.write_announcement();
            }
            drop(shared);
            match listener.accept() {
                Ok((stream, _)) => {
                    let (ctx, stop) = (ctx.clone(), stop.clone());
                    let _ = std::thread::Builder::new()
                        .name("sonder-bridge-conn".into())
                        .spawn(move || serve(stream, &ctx, &stop));
                }
                Err(_) => std::thread::sleep(POLL),
            }
        }
    }

    fn serve(stream: UnixStream, ctx: &Ctx, stop: &AtomicBool) {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(POLL * 4));
        let Ok(mut out) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let mut said_hello = false;
        loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            match reader.read_line(&mut line) {
                Ok(0) => return,
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) => return,
            }
            let Some(shared) = ctx.shared.upgrade() else {
                return;
            };
            let resp = match from_line::<Request>(&line) {
                Ok(req) => Response {
                    id: req.id,
                    outcome: handle(ctx, &shared, &mut said_hello, req.body),
                },
                Err(message) => Response {
                    id: 0,
                    outcome: Outcome::Err(BridgeError::BadRequest { message }),
                },
            };
            line.clear();
            if writeln!(out, "{}", to_line(&resp)).is_err() {
                return;
            }
        }
    }

    /// One request. Public to the crate for tests.
    fn handle(ctx: &Ctx, s: &BridgeShared, said_hello: &mut bool, body: RequestBody) -> Outcome {
        use Outcome::{Err as E, Ok as K};
        if let RequestBody::Hello { protocol, .. } = body {
            if protocol != BRIDGE_PROTOCOL_VERSION {
                return E(BridgeError::UnsupportedProtocol {
                    supported: BRIDGE_PROTOCOL_VERSION,
                });
            }
            *said_hello = true;
            return K(ResponseBody::Hello { info: ctx.info(s) });
        }
        if !*said_hello {
            return E(BridgeError::NoHello);
        }
        match body {
            RequestBody::Hello { .. } => unreachable!("handled above"),
            RequestBody::GetState => K(ResponseBody::State {
                state: encode_state(&s.current_state()),
            }),
            RequestBody::GetMeters => K(ResponseBody::Meters {
                meters: live_meters(&s.meters.take(), s.playing()),
            }),
            RequestBody::Capture { .. } => E(BridgeError::CaptureUnavailable {
                available_seconds: 0.0,
            }),
            RequestBody::ApplyChanges { changes, author } => {
                if !s.agent_control() {
                    return E(BridgeError::AgentControlDisabled);
                }
                let mut target = s.current_state();
                match apply_changes(&mut target, &changes) {
                    Ok(applied) => write(s, &applied, author),
                    Err(errors) => E(BridgeError::rejected(&errors)),
                }
            }
            RequestBody::SetState { state, author } => {
                if !s.agent_control() {
                    return E(BridgeError::AgentControlDisabled);
                }
                match decode_state(&state) {
                    Ok(loaded) => write(s, &diff(&s.current_state(), &loaded.state), author),
                    Err(e) => E(BridgeError::BadState {
                        message: e.to_string(),
                    }),
                }
            }
        }
    }

    fn write(
        s: &BridgeShared,
        applied: &[mastering_protocol::AppliedChange],
        _author: Author,
    ) -> Outcome {
        let pairs: Vec<(u32, f64)> = applied
            .iter()
            .filter_map(|c| find_by_key(c.key).map(|spec| (spec.host_id, c.new)))
            .collect();
        let Some(generation) = s.queue(&pairs) else {
            return Outcome::Err(BridgeError::Internal {
                message: "too many changes waiting for the audio thread".into(),
            });
        };
        let start = Instant::now();
        while !s.drained(generation) && start.elapsed() < APPLY_WAIT {
            std::thread::sleep(Duration::from_millis(5));
        }
        Outcome::Ok(ResponseBody::Applied {
            applied: applied.iter().map(Change::from).collect(),
        })
    }

    fn db(lin: f32) -> f64 {
        if lin > 1e-6 {
            20.0 * f64::from(lin).log10()
        } else {
            -120.0
        }
    }

    fn live_meters(m: &MeterFrame, playing: bool) -> LiveMeters {
        let finite = |v: f32| if v.is_finite() { f64::from(v) } else { -120.0 };
        LiveMeters {
            lufs_momentary: finite(m.momentary_lufs),
            lufs_short_term: finite(m.short_term_lufs),
            lufs_integrated: finite(m.integrated_lufs),
            true_peak_dbtp: db(m.out_true_peak[0].max(m.out_true_peak[1])),
            limiter_gr_db: f64::from(m.limiter_gr_db),
            correlation: f64::from(m.correlation),
            playing,
        }
    }

    #[cfg(test)]
    mod tests {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        use mastering_protocol::ParamChange;
        use mastering_protocol::bridge::{Request, Response};

        use super::*;

        fn ask(
            conn: &mut (UnixStream, BufReader<UnixStream>),
            id: u64,
            body: RequestBody,
        ) -> Outcome {
            writeln!(conn.0, "{}", to_line(&Request { id, body })).unwrap();
            let mut line = String::new();
            conn.1.read_line(&mut line).unwrap();
            let resp: Response = from_line(&line).unwrap();
            assert_eq!(resp.id, id);
            resp.outcome
        }

        fn connect(server: &Server) -> (UnixStream, BufReader<UnixStream>) {
            let s = UnixStream::connect(server.socket_path()).unwrap();
            let r = BufReader::new(s.try_clone().unwrap());
            (s, r)
        }

        fn hello() -> RequestBody {
            RequestBody::Hello {
                protocol: BRIDGE_PROTOCOL_VERSION,
                client: "test".into(),
            }
        }

        /// Stands in for `process`: drains like the plugin does into a
        /// state, and publishes it back.
        fn fake_audio_block(shared: &BridgeShared, state: &mut EngineState) -> usize {
            let mut n = 0;
            for _ in 0..DRAIN_PER_BLOCK {
                let Some((id, v)) = shared.pending.pop() else {
                    break;
                };
                state.set(ParamId::from_host_id(id).unwrap(), v);
                n += 1;
            }
            if shared.pending.is_empty() {
                shared
                    .drained_gen
                    .fetch_max(shared.queued_gen.load(Ordering::Acquire), Ordering::Release);
            }
            shared.publish(state, &MeterFrame::default(), false, 48_000.0);
            n
        }

        fn temp_dir(name: &str) -> PathBuf {
            let d =
                std::env::temp_dir().join(format!("sonder-bridge-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            d
        }

        #[test]
        fn announces_itself_and_cleans_up() {
            let dir = temp_dir("announce");
            let shared = Arc::new(BridgeShared::default());
            let server = Server::start(&dir, &shared).unwrap();
            let sock = server.socket_path().to_path_buf();
            let json = sock.with_extension("json");
            let info: InstanceInfo = from_line(&std::fs::read_to_string(&json).unwrap()).unwrap();
            assert!(!info.agent_control, "off by default");
            assert_eq!(info.protocol, BRIDGE_PROTOCOL_VERSION);
            assert!(sock.ends_with(format!("{}.sock", info.instance)));
            drop(server);
            assert!(!sock.exists() && !json.exists());
        }

        #[test]
        fn hello_first_reads_always_writes_when_allowed() {
            let dir = temp_dir("rw");
            let shared = Arc::new(BridgeShared::default());
            let server = Server::start(&dir, &shared).unwrap();
            let mut c = connect(&server);

            assert_eq!(
                ask(&mut c, 1, RequestBody::GetState),
                Outcome::Err(BridgeError::NoHello)
            );
            let bad = RequestBody::Hello {
                protocol: 99,
                client: "x".into(),
            };
            assert!(matches!(
                ask(&mut c, 2, bad),
                Outcome::Err(BridgeError::UnsupportedProtocol { .. })
            ));
            assert!(matches!(
                ask(&mut c, 3, hello()),
                Outcome::Ok(ResponseBody::Hello { .. })
            ));

            let change = || RequestBody::ApplyChanges {
                changes: vec![
                    ParamChange::new("limiter.ceiling_db", -2.0),
                    ParamChange::new("output.gain_db", 1.5),
                ],
                author: Author::Agent,
            };
            // Off by default: refused, nothing queued.
            assert_eq!(
                ask(&mut c, 4, change()),
                Outcome::Err(BridgeError::AgentControlDisabled)
            );
            assert!(shared.pending.is_empty());

            // Rejected batches queue nothing either (atomic).
            shared.set_agent_control(true);
            let bad = RequestBody::ApplyChanges {
                changes: vec![
                    ParamChange::new("output.gain_db", 1.0),
                    ParamChange::new("limiter.ceiling_db", 99.0),
                ],
                author: Author::Agent,
            };
            assert!(matches!(
                ask(&mut c, 5, bad),
                Outcome::Err(BridgeError::Rejected { .. })
            ));
            assert!(shared.pending.is_empty());

            // Accepted: queued for the audio thread, then visible in the state.
            let Outcome::Ok(ResponseBody::Applied { applied }) = ask(&mut c, 6, change()) else {
                panic!("applied expected");
            };
            assert_eq!(applied.len(), 2);
            let mut audio = EngineState::default();
            assert_eq!(fake_audio_block(&shared, &mut audio), 2);
            let Outcome::Ok(ResponseBody::State { state }) = ask(&mut c, 7, RequestBody::GetState)
            else {
                panic!("state expected");
            };
            let got = decode_state(&state).unwrap().state;
            let key = |k| ParamId::from_key(k).unwrap();
            assert_eq!(got.get(key("limiter.ceiling_db")), -2.0);
            assert_eq!(got.get(key("output.gain_db")), 1.5);
        }

        #[test]
        fn set_state_sends_only_the_difference() {
            let shared = BridgeShared::default();
            shared.set_agent_control(true);
            let ctx = Ctx {
                shared: Weak::new(),
                instance: "t".into(),
                announce: PathBuf::new(),
            };
            let mut hello_done = true;
            let mut target = EngineState::default();
            apply_changes(&mut target, &[ParamChange::new("output.gain_db", -3.0)]).unwrap();
            let shared_arc = Arc::new(shared);
            // The write waits for the audio thread; run one beside it.
            let s2 = shared_arc.clone();
            let audio = std::thread::spawn(move || {
                let mut st = EngineState::default();
                let mut total = 0;
                for _ in 0..200 {
                    total += fake_audio_block(&s2, &mut st);
                    std::thread::sleep(Duration::from_millis(2));
                }
                (total, st)
            });
            let out = handle(
                &ctx,
                &shared_arc,
                &mut hello_done,
                RequestBody::SetState {
                    state: encode_state(&target),
                    author: Author::User,
                },
            );
            let Outcome::Ok(ResponseBody::Applied { applied }) = out else {
                panic!("applied expected: {out:?}");
            };
            assert_eq!(applied.len(), 1);
            let (total, st) = audio.join().unwrap();
            assert_eq!(total, 1);
            assert_eq!(st.values(), target.values());
        }

        #[test]
        fn a_full_state_drains_over_several_blocks() {
            let shared = BridgeShared::default();
            let pairs: Vec<(u32, f64)> = ParamId::all()
                .map(|id| (id.spec().host_id, id.spec().kind.default_plain()))
                .collect();
            assert_eq!(pairs.len(), PARAM_COUNT);
            let generation = shared.queue(&pairs).unwrap();
            let mut st = EngineState::default();
            let mut blocks = 0;
            while !shared.drained(generation) {
                assert!(fake_audio_block(&shared, &mut st) <= DRAIN_PER_BLOCK);
                blocks += 1;
            }
            assert_eq!(blocks, PARAM_COUNT.div_ceil(DRAIN_PER_BLOCK));
            // Room for two full states, not three.
            assert!(shared.queue(&pairs).is_some() && shared.queue(&pairs).is_some());
            assert!(shared.queue(&pairs).is_none());
        }

        #[test]
        fn garbage_gets_an_error_line() {
            let dir = temp_dir("garbage");
            let shared = Arc::new(BridgeShared::default());
            let server = Server::start(&dir, &shared).unwrap();
            let mut c = connect(&server);
            writeln!(c.0, "this is not json").unwrap();
            let mut line = String::new();
            c.1.read_line(&mut line).unwrap();
            let resp: Response = from_line(&line).unwrap();
            assert!(matches!(
                resp.outcome,
                Outcome::Err(BridgeError::BadRequest { .. })
            ));
            // The connection stays usable.
            assert!(matches!(ask(&mut c, 9, hello()), Outcome::Ok(_)));
        }
    }
}
