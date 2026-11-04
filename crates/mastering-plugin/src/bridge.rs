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
//! instance (off by default, saved with the project: [`BridgeCell`]).
//! Read requests always work.
//!
//! Every write is recorded in a journal the editor shows (É7): an
//! agent's changes are a proposal the user hears at once, then keeps
//! (all or some of its changes) or reverts. The journal is locked by the
//! bridge threads and the editor, never by the audio thread.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crossbeam_queue::ArrayQueue;
use mastering_analysis::share::{MeterCells, MeterFrame, StereoRing};
use mastering_protocol::bridge::{Author, Change, EntryChange, EntryStatus, HistoryEntry};
use mastering_protocol::{EngineState, PARAM_COUNT, ParamId};
use truce::core::custom_state::{PersistField, StateCursor, StateField};
use truce::prelude::*;

/// Entries kept in the journal; older ones are dropped.
pub const JOURNAL_LEN: usize = 64;

/// Changes waiting for the audio thread. A full state is `PARAM_COUNT`
/// changes; twice that leaves room for a second request in flight.
const QUEUE_CAPACITY: usize = 2 * PARAM_COUNT;

/// Changes handed to the host per block. Below truce's preallocated
/// output event list (256), so emitting never allocates.
pub const DRAIN_PER_BLOCK: usize = 64;

/// Frames each capture ring keeps (about 43 s at 48 kHz, 21 s at
/// 96 kHz); 16 MiB per ring.
pub const CAPTURE_FRAMES: usize = 1 << 21;

/// The chain's input and output, recorded continuously once an agent has
/// said hello to this instance (É4). Allocated then, off the audio
/// thread, so instances nobody connects to cost nothing.
#[derive(Debug)]
pub struct CaptureRings {
    pub input: StereoRing,
    pub output: StereoRing,
}

/// Shared between the audio thread and the bridge threads. Lock-free.
pub struct BridgeShared {
    capture: OnceLock<CaptureRings>,
    /// Values the audio thread last read from the host (f64 bits).
    values: [AtomicU64; PARAM_COUNT],
    /// Readings since the bridge's last `get_meters`.
    pub meters: MeterCells,
    playing: AtomicBool,
    sample_rate: AtomicU64,
    /// Host tempo, BPM (f64 bits); 0 when the host gives none.
    tempo: AtomicU64,
    pending: ArrayQueue<(u32, f64)>,
    /// Batches queued / batches fully handed to the audio thread.
    queued_gen: AtomicU64,
    drained_gen: AtomicU64,
    agent_control: AtomicBool,
    /// Live snapshot slot (0 to 3), as the editor last saved it.
    snapshot: std::sync::atomic::AtomicUsize,
    /// Output peak (linear, f32 bits) since the announcement's last
    /// refresh, and the dBFS value of the last full second.
    announce_peak: std::sync::atomic::AtomicU32,
    #[cfg_attr(not(unix), allow(dead_code))]
    last_peak_db: AtomicU64,
    /// Newest last, with the time each was applied.
    journal: Mutex<Vec<(Instant, HistoryEntry)>>,
    next_entry: AtomicU64,
    /// Open connections that said hello, and the last client's name and
    /// when it connected.
    connections: AtomicU32,
    client: Mutex<Option<(String, Instant)>>,
    /// The reference track (É8): loaded by the editor or the agent,
    /// played by the audio thread.
    pub reference: Arc<crate::reference::RefShared>,
}

impl Default for BridgeShared {
    fn default() -> Self {
        let state = EngineState::default();
        Self {
            capture: OnceLock::new(),
            values: std::array::from_fn(|i| AtomicU64::new(state.values()[i].to_bits())),
            meters: MeterCells::default(),
            playing: AtomicBool::new(false),
            sample_rate: AtomicU64::new(0f64.to_bits()),
            tempo: AtomicU64::new(0f64.to_bits()),
            pending: ArrayQueue::new(QUEUE_CAPACITY),
            queued_gen: AtomicU64::new(0),
            drained_gen: AtomicU64::new(0),
            agent_control: AtomicBool::new(false),
            snapshot: std::sync::atomic::AtomicUsize::new(0),
            announce_peak: std::sync::atomic::AtomicU32::new(0),
            last_peak_db: AtomicU64::new(f64::NAN.to_bits()),
            journal: Mutex::new(Vec::new()),
            next_entry: AtomicU64::new(1),
            connections: AtomicU32::new(0),
            client: Mutex::new(None),
            reference: Arc::default(),
        }
    }
}

impl std::fmt::Debug for BridgeShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeShared").finish_non_exhaustive()
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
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
        let peak = meters.out_peak[0].max(meters.out_peak[1]);
        if peak.is_finite() && peak > 0.0 {
            // Non-negative f32 bits order like the values.
            self.announce_peak
                .fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
        self.playing.store(playing, Ordering::Relaxed);
        self.sample_rate.store(sr.to_bits(), Ordering::Relaxed);
    }

    /// The capture rings, once an agent asked for them. One atomic load.
    #[inline]
    pub fn capture(&self) -> Option<&CaptureRings> {
        self.capture.get()
    }

    // ---- editor -------------------------------------------------------

    pub fn agent_control(&self) -> bool {
        self.agent_control.load(Ordering::Relaxed)
    }

    pub fn set_agent_control(&self, on: bool) {
        self.agent_control.store(on, Ordering::Relaxed);
    }

    /// Live snapshot slot (ADR 0009), 0 to 3.
    pub fn snapshot(&self) -> usize {
        self.snapshot.load(Ordering::Relaxed)
    }

    pub fn set_snapshot(&self, slot: usize) {
        self.snapshot.store(slot, Ordering::Relaxed);
    }

    /// Connected client and for how long (seconds), while one is.
    pub fn client(&self) -> Option<(String, f64)> {
        if self.connections.load(Ordering::Acquire) == 0 {
            return None;
        }
        lock(&self.client)
            .as_ref()
            .map(|(n, t)| (n.clone(), t.elapsed().as_secs_f64()))
    }

    /// The journal, newest first.
    pub fn history(&self) -> Vec<HistoryEntry> {
        lock(&self.journal)
            .iter()
            .rev()
            .map(|(t, e)| HistoryEntry {
                age_seconds: t.elapsed().as_secs_f64(),
                ..e.clone()
            })
            .collect()
    }

    /// The user's decision on entry `id` (the editor has already set the
    /// parameters).
    pub fn set_status(&self, id: u64, status: EntryStatus) {
        if let Some((_, e)) = lock(&self.journal).iter_mut().find(|(_, e)| e.id == id) {
            e.status = status;
        }
    }

    /// Change `index` of entry `id` left in (`on`) or out.
    pub fn set_change_on(&self, id: u64, index: usize, on: bool) {
        if let Some(c) = lock(&self.journal)
            .iter_mut()
            .find(|(_, e)| e.id == id)
            .and_then(|(_, e)| e.changes.get_mut(index))
        {
            c.on = on;
        }
    }

    /// Records changes the bridge applied; returns the entry's id, or
    /// `None` when nothing changed (changes to the value already set are
    /// left out). An agent's entry waits for the user (`Listening`) and
    /// replaces the one still waiting, if any.
    pub fn record(
        &self,
        author: Author,
        client: &str,
        rationale: Option<String>,
        applied: &[Change],
    ) -> Option<u64> {
        let applied: Vec<&Change> = applied.iter().filter(|c| c.old != c.new).collect();
        if applied.is_empty() {
            return None;
        }
        let id = self.next_entry.fetch_add(1, Ordering::Relaxed);
        let status = match author {
            Author::Agent => EntryStatus::Listening,
            Author::User => EntryStatus::Applied,
        };
        let mut j = lock(&self.journal);
        if author == Author::Agent {
            for (_, e) in j.iter_mut() {
                if e.status == EntryStatus::Listening {
                    e.status = EntryStatus::Replaced;
                }
            }
        }
        if j.len() >= JOURNAL_LEN {
            j.remove(0);
        }
        j.push((
            Instant::now(),
            HistoryEntry {
                id,
                author,
                client: client.to_owned(),
                rationale,
                status,
                changes: applied
                    .iter()
                    .map(|&c| EntryChange {
                        change: c.clone(),
                        on: true,
                    })
                    .collect(),
                age_seconds: 0.0,
            },
        ));
        Some(id)
    }

    fn connected(&self, client: &str) {
        self.connections.fetch_add(1, Ordering::AcqRel);
        *lock(&self.client) = Some((client.to_owned(), Instant::now()));
    }

    fn disconnected(&self) {
        self.connections.fetch_sub(1, Ordering::AcqRel);
    }

    // ---- bridge threads -----------------------------------------------

    /// Starts recording (allocates the rings on first call).
    pub fn enable_capture(&self) -> &CaptureRings {
        self.capture.get_or_init(|| CaptureRings {
            input: StereoRing::with_capacity(CAPTURE_FRAMES),
            output: StereoRing::with_capacity(CAPTURE_FRAMES),
        })
    }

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

    /// Closes one second of the announcement's peak: returns it in dBFS
    /// (`None` when silent) and keeps it for [`Self::last_peak_db`].
    fn roll_peak(&self) -> Option<f64> {
        let lin = f32::from_bits(self.announce_peak.swap(0, Ordering::Relaxed));
        let db = (lin > 1e-6).then(|| (20.0 * f64::from(lin).log10() * 10.0).round() / 10.0);
        self.last_peak_db
            .store(db.unwrap_or(f64::NAN).to_bits(), Ordering::Relaxed);
        db
    }

    fn last_peak_db(&self) -> Option<f64> {
        let v = f64::from_bits(self.last_peak_db.load(Ordering::Relaxed));
        (!v.is_nan()).then_some(v)
    }

    pub fn playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    pub fn sample_rate(&self) -> f64 {
        f64::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }

    /// Records the host's tempo for this block. Real-time safe.
    pub fn set_tempo(&self, bpm: f64) {
        let bpm = if bpm.is_finite() && bpm > 0.0 {
            bpm
        } else {
            0.0
        };
        self.tempo.store(bpm.to_bits(), Ordering::Relaxed);
    }

    /// Host tempo, when it gives one.
    pub fn tempo(&self) -> Option<f64> {
        Some(f64::from_bits(self.tempo.load(Ordering::Relaxed))).filter(|&t| t > 0.0)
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

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The bridge as a field of the parameters: shared with the bridge
/// threads, and saved with the project for the one setting the user
/// makes there, agent control (persist key `bridge`, a `bool`).
#[derive(Debug, Default)]
pub struct BridgeCell(pub Arc<BridgeShared>);

impl std::ops::Deref for BridgeCell {
    type Target = Arc<BridgeShared>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PersistField for BridgeCell {
    fn persist_write(&self, buf: &mut Vec<u8>) {
        self.agent_control().write_field(buf);
    }
    fn persist_read(&self, cursor: &mut StateCursor) {
        if let Some(on) = bool::read_field(cursor) {
            self.set_agent_control(on);
        }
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
        Outcome, Request, RequestBody, Response, ResponseBody, Tap, decode_state, encode_state,
        from_line, to_line,
    };
    use mastering_protocol::{PARAM_SCHEMA_VERSION, apply_changes, diff, find_by_key};

    use mastering_analysis::share::ReadResult;

    use super::*;

    /// How long a write waits for the audio thread before answering.
    /// Without audio running, the changes still apply at the next block.
    const APPLY_WAIT: Duration = Duration::from_millis(500);
    const POLL: Duration = Duration::from_millis(50);
    const ANNOUNCE_EVERY: Duration = Duration::from_secs(1);

    /// `~/Library/Application Support/DuckDSP/Sonder/bridge`.
    pub fn bridge_root() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join(BRIDGE_DIR))
    }

    /// One instance's listener. Dropping it stops the threads and removes
    /// the socket and the announcement file.
    pub struct Server {
        stop: Arc<AtomicBool>,
        instance: String,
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
            for tap in ["input", "output"] {
                let _ = std::fs::remove_file(self.capture_path(tap));
            }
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
                instance,
                sock,
                announce,
                handle: Some(handle),
            })
        }

        fn capture_path(&self, tap: &str) -> PathBuf {
            self.announce
                .with_file_name(format!("{}-{tap}.wav", self.instance))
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
        fn capture_path(&self, tap: &str) -> PathBuf {
            self.announce
                .with_file_name(format!("{}-{tap}.wav", self.instance))
        }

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
                playing: s.playing(),
                output_peak_dbfs: s.last_peak_db(),
                tempo_bpm: s.tempo(),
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
        let mut last: Option<(bool, bool, u64, Option<i64>)> = None;
        let mut next_refresh = Instant::now();
        while !stop.load(Ordering::Acquire) {
            let Some(shared) = ctx.shared.upgrade() else {
                return;
            };
            // Once a second: keep the announcement in step with the
            // editor's switch, the transport, the sample rate and the
            // level (so a client can tell the instances apart), writing
            // the file only when something changed.
            if Instant::now() >= next_refresh {
                next_refresh += ANNOUNCE_EVERY;
                let peak = shared.roll_peak();
                #[allow(clippy::cast_possible_truncation)]
                let now = (
                    shared.agent_control(),
                    shared.playing(),
                    shared.sample_rate().to_bits(),
                    peak.map(|p| p.round() as i64),
                );
                if last != Some(now) {
                    last = Some(now);
                    ctx.write_announcement();
                }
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
        // The client's name once it said hello.
        let mut client: Option<String> = None;
        // Counted as connected from hello to the end of the connection.
        struct Conn<'a>(&'a Ctx, bool);
        impl Drop for Conn<'_> {
            fn drop(&mut self) {
                if self.1
                    && let Some(s) = self.0.shared.upgrade()
                {
                    s.disconnected();
                }
            }
        }
        let mut conn = Conn(ctx, false);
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
                    outcome: handle(ctx, &shared, &mut client, req.body),
                },
                Err(message) => Response {
                    id: 0,
                    outcome: Outcome::Err(BridgeError::BadRequest { message }),
                },
            };
            line.clear();
            if !conn.1
                && let Some(c) = &client
            {
                shared.connected(c);
                conn.1 = true;
            }
            if writeln!(out, "{}", to_line(&resp)).is_err() {
                return;
            }
        }
    }

    /// One request. Public to the crate for tests.
    fn handle(
        ctx: &Ctx,
        s: &BridgeShared,
        hello: &mut Option<String>,
        body: RequestBody,
    ) -> Outcome {
        use Outcome::{Err as E, Ok as K};
        if let RequestBody::Hello { protocol, client } = body {
            if protocol != BRIDGE_PROTOCOL_VERSION {
                return E(BridgeError::UnsupportedProtocol {
                    supported: BRIDGE_PROTOCOL_VERSION,
                });
            }
            *hello = Some(client);
            s.enable_capture();
            return K(ResponseBody::Hello { info: ctx.info(s) });
        }
        let Some(client) = hello.as_deref() else {
            return E(BridgeError::NoHello);
        };
        match body {
            RequestBody::Hello { .. } => unreachable!("handled above"),
            RequestBody::GetState => K(ResponseBody::State {
                state: encode_state(&s.current_state()),
            }),
            RequestBody::GetMeters => K(ResponseBody::Meters {
                meters: live_meters(s),
            }),
            RequestBody::GetHistory => K(ResponseBody::History {
                entries: s.history(),
            }),
            RequestBody::GetReference => K(ResponseBody::Reference {
                reference: reference_info(s),
            }),
            RequestBody::SetReference { path: None } => {
                s.reference.unload();
                K(ResponseBody::Reference { reference: None })
            }
            RequestBody::SetReference { path: Some(path) } => {
                match s.reference.load_now(Path::new(&path), s.sample_rate()) {
                    Ok(_) => {
                        // The agent chose it: it may read it back.
                        s.reference.set_shared(true);
                        K(ResponseBody::Reference {
                            reference: reference_info(s),
                        })
                    }
                    Err(message) => E(BridgeError::BadRequest { message }),
                }
            }
            RequestBody::Capture { tap, seconds } => capture(ctx, s, tap, seconds),
            RequestBody::ApplyChanges {
                changes,
                author,
                rationale,
            } => {
                if !s.agent_control() {
                    return E(BridgeError::AgentControlDisabled);
                }
                let mut target = s.current_state();
                match apply_changes(&mut target, &changes) {
                    Ok(applied) => write(s, &applied, author, client, rationale),
                    Err(errors) => E(BridgeError::rejected(&errors)),
                }
            }
            RequestBody::SetState {
                state,
                author,
                rationale,
            } => {
                if !s.agent_control() {
                    return E(BridgeError::AgentControlDisabled);
                }
                match decode_state(&state) {
                    Ok(loaded) => write(
                        s,
                        &diff(&s.current_state(), &loaded.state),
                        author,
                        client,
                        rationale,
                    ),
                    Err(e) => E(BridgeError::BadState {
                        message: e.to_string(),
                    }),
                }
            }
        }
    }

    /// The reference, when shared with the agent.
    fn reference_info(s: &BridgeShared) -> Option<mastering_protocol::bridge::ReferenceInfo> {
        let r = &s.reference;
        let t = r.current().filter(|_| r.shared())?;
        Some(mastering_protocol::bridge::ReferenceInfo {
            path: t.path.to_string_lossy().into_owned(),
            name: t.summary.name.clone(),
            duration_s: t.summary.duration_s,
            sample_rate: t.summary.file_rate,
            integrated_lufs: t.summary.integrated_lufs,
            listening: r.listening(),
        })
    }

    fn write(
        s: &BridgeShared,
        applied: &[mastering_protocol::AppliedChange],
        author: Author,
        client: &str,
        rationale: Option<String>,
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
        let applied: Vec<Change> = applied.iter().map(Change::from).collect();
        s.record(author, client, rationale, &applied);
        Outcome::Ok(ResponseBody::Applied { applied })
    }

    /// Copies the last `seconds` of a tap into
    /// `<bridge dir>/<instance>-<tap>.wav` (32-bit float, overwritten by
    /// the next capture of that tap).
    fn capture(ctx: &Ctx, s: &BridgeShared, tap: Tap, seconds: f64) -> Outcome {
        let sr = s.sample_rate();
        let rings = s.enable_capture();
        let ring = match tap {
            Tap::Input => &rings.input,
            Tap::Output => &rings.output,
        };
        if !(seconds.is_finite() && seconds > 0.0) || sr <= 0.0 {
            return Outcome::Err(BridgeError::BadRequest {
                message: format!("capture of {seconds} s at {sr} Hz"),
            });
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = (seconds * sr).round() as usize;
        #[allow(clippy::cast_precision_loss)]
        let available = |n: u64| n.min(ring.max_window() as u64) as f64 / sr;
        if frames > ring.max_window() {
            #[allow(clippy::cast_precision_loss)]
            let most = ring.max_window() as f64 / sr;
            return Outcome::Err(BridgeError::BadRequest {
                message: format!("a capture holds at most {most:.1} s at {sr} Hz"),
            });
        }
        let (mut l, mut r) = (vec![0f32; frames], vec![0f32; frames]);
        // A torn read means the writer lapped the copy; try again.
        let mut got = false;
        for _ in 0..4 {
            match ring.read_latest(&mut l, &mut r) {
                ReadResult::Ok { .. } => {
                    got = true;
                    break;
                }
                ReadResult::NotEnough { written } => {
                    return Outcome::Err(BridgeError::CaptureUnavailable {
                        available_seconds: available(written),
                    });
                }
                ReadResult::Torn => {}
            }
        }
        if !got {
            return Outcome::Err(BridgeError::Internal {
                message: "capture kept tearing".into(),
            });
        }
        let name = match tap {
            Tap::Input => "input",
            Tap::Output => "output",
        };
        let path = ctx.capture_path(name);
        match write_wav(&path, &l, &r, sr) {
            Ok(()) => Outcome::Ok(ResponseBody::Captured {
                path: path.to_string_lossy().into_owned(),
                sample_rate: sr,
                frames: frames as u64,
            }),
            Err(e) => Outcome::Err(BridgeError::Internal {
                message: format!("writing {}: {e}", path.display()),
            }),
        }
    }

    fn write_wav(path: &Path, l: &[f32], r: &[f32], sr: f64) -> Result<(), hound::Error> {
        let spec = hound::WavSpec {
            channels: 2,
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            sample_rate: sr.round() as u32,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let tmp = path.with_extension("wav.tmp");
        let mut w = hound::WavWriter::create(&tmp, spec)?;
        for (a, b) in l.iter().zip(r) {
            w.write_sample(*a)?;
            w.write_sample(*b)?;
        }
        w.finalize()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    fn db(lin: f32) -> f64 {
        if lin > 1e-6 {
            20.0 * f64::from(lin).log10()
        } else {
            -120.0
        }
    }

    fn live_meters(s: &BridgeShared) -> LiveMeters {
        let m = &s.meters.take();
        let sr = s.sample_rate();
        let out = &s.enable_capture().output;
        #[allow(clippy::cast_precision_loss)]
        let captured_seconds = if sr > 0.0 {
            out.written().min(out.max_window() as u64) as f64 / sr
        } else {
            0.0
        };
        let finite = |v: f32| if v.is_finite() { f64::from(v) } else { -120.0 };
        LiveMeters {
            lufs_momentary: finite(m.momentary_lufs),
            lufs_short_term: finite(m.short_term_lufs),
            lufs_integrated: finite(m.integrated_lufs),
            true_peak_dbtp: db(m.out_true_peak[0].max(m.out_true_peak[1])),
            limiter_gr_db: f64::from(m.limiter_gr_db),
            correlation: f64::from(m.correlation),
            playing: s.playing(),
            tempo_bpm: s.tempo(),
            comp_gr_db: f64::from(m.comp_gr_db),
            multiband_gr_db: m.mb_gr_db.map(f64::from),
            dyn_eq_db: m.dyn_eq_db.map(f64::from),
            bypassed: s.current_state().get(ParamId::GLOBAL_BYPASS) >= 0.5,
            bypass_match_db: f64::from(m.bypass_match_db),
            captured_seconds,
            listening: mastering_protocol::Listen::decode(m.listen).describe(),
            monitor: mastering_protocol::Monitor::decode(m.monitor)
                .describe()
                .map(str::to_owned),
            in_lufs_momentary: finite(m.in_momentary_lufs),
            in_lufs_short_term: finite(m.in_short_term_lufs),
            in_lufs_integrated: finite(m.in_integrated_lufs),
            in_true_peak_dbtp: db(m.in_true_peak[0].max(m.in_true_peak[1])),
            in_loudness_range_lu: f64::from(m.in_loudness_range_lu),
            loudness_range_lu: f64::from(m.loudness_range_lu),
            snapshot: mastering_protocol::SNAPSHOT_NAMES
                .get(s.snapshot())
                .map(|n| (*n).to_owned()),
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
                rationale: Some("More level, less overs".into()),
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
                rationale: None,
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

            // Journaled as a proposal the user hears, with its reasons;
            // refused requests left no entry.
            let Outcome::Ok(ResponseBody::History { entries }) =
                ask(&mut c, 8, RequestBody::GetHistory)
            else {
                panic!("history expected");
            };
            assert_eq!(entries.len(), 1);
            let e = &entries[0];
            assert_eq!(e.status, EntryStatus::Listening);
            assert_eq!(e.rationale.as_deref(), Some("More level, less overs"));
            assert_eq!(e.changes.len(), 2);
            assert!(e.changes.iter().all(|c| c.on));
            // Reference (É8): none, a bad path refused, then one loaded,
            // shared and read back, then unloaded.
            let Outcome::Ok(ResponseBody::Reference { reference: None }) =
                ask(&mut c, 9, RequestBody::GetReference)
            else {
                panic!("no reference expected");
            };
            let bad = RequestBody::SetReference {
                path: Some("/nonexistent.wav".into()),
            };
            assert!(matches!(
                ask(&mut c, 10, bad),
                Outcome::Err(BridgeError::BadRequest { .. })
            ));
            let wav =
                std::env::temp_dir().join(format!("sonder-bridge-ref-{}.wav", std::process::id()));
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 44_100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut w = hound::WavWriter::create(&wav, spec).unwrap();
            for i in 0..132_300i32 {
                w.write_sample(((i % 100) * 200 - 10_000) as i16).unwrap();
            }
            w.finalize().unwrap();
            let set = RequestBody::SetReference {
                path: Some(wav.display().to_string()),
            };
            let Outcome::Ok(ResponseBody::Reference {
                reference: Some(info),
            }) = ask(&mut c, 11, set)
            else {
                panic!("reference expected");
            };
            assert!((info.duration_s - 3.0).abs() < 1e-3);
            assert_eq!(info.sample_rate, 44_100.0);
            assert!(!info.listening);
            let Outcome::Ok(ResponseBody::Reference { reference: Some(_) }) =
                ask(&mut c, 12, RequestBody::GetReference)
            else {
                panic!("reference expected");
            };
            let Outcome::Ok(ResponseBody::Reference { reference: None }) =
                ask(&mut c, 13, RequestBody::SetReference { path: None })
            else {
                panic!("unloaded expected");
            };
            assert!(shared.reference.current().is_none());
            // The editor sees who is connected.
            let (name, _) = shared.client().expect("client connected");
            assert_eq!(name, e.client);
            drop(c);
            let start = Instant::now();
            while shared.client().is_some() && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(shared.client().is_none(), "gone with its connection");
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
            let mut hello_done = Some("test".to_owned());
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
                    rationale: None,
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
        fn journal_keeps_the_users_decisions() {
            let s = BridgeShared::default();
            let ch = |k: &str, old, new| Change {
                key: k.into(),
                old,
                new,
                old_text: String::new(),
                new_text: String::new(),
            };
            assert_eq!(
                s.record(Author::Agent, "a", None, &[]),
                None,
                "nothing changed"
            );
            assert_eq!(
                s.record(Author::Agent, "a", None, &[ch("output.gain_db", 1.0, 1.0)]),
                None,
                "a change to the value already set is not a proposal"
            );
            let first = s
                .record(
                    Author::Agent,
                    "a",
                    Some("one".into()),
                    &[ch("output.gain_db", 0.0, 1.0)],
                )
                .unwrap();
            let second = s
                .record(
                    Author::Agent,
                    "a",
                    Some("two".into()),
                    &[
                        ch("output.gain_db", 1.0, 2.0),
                        ch("limiter.ceiling_db", -1.0, -2.0),
                    ],
                )
                .unwrap();
            let user = s
                .record(Author::User, "a", None, &[ch("output.gain_db", 2.0, 0.0)])
                .unwrap();
            let h = s.history();
            assert_eq!(
                h.iter().map(|e| (e.id, e.status)).collect::<Vec<_>>(),
                [
                    (user, EntryStatus::Applied),
                    (second, EntryStatus::Listening),
                    (first, EntryStatus::Replaced),
                ],
                "newest first; a new proposal replaces the one waiting"
            );
            s.set_change_on(second, 1, false);
            s.set_status(second, EntryStatus::Kept);
            let e = s.history().into_iter().find(|e| e.id == second).unwrap();
            assert_eq!(e.status, EntryStatus::Kept);
            assert_eq!(
                e.changes.iter().map(|c| c.on).collect::<Vec<_>>(),
                [true, false]
            );
            // Bounded.
            for _ in 0..2 * JOURNAL_LEN {
                s.record(Author::User, "a", None, &[ch("output.gain_db", 0.0, 1.0)]);
            }
            assert_eq!(s.history().len(), JOURNAL_LEN);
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
        fn capture_writes_the_last_frames_bit_exact() {
            let dir = temp_dir("capture");
            let shared = Arc::new(BridgeShared::default());
            let server = Server::start(&dir, &shared).unwrap();
            let mut c = connect(&server);
            // Nothing before hello: no rings, the audio side skips them.
            assert!(shared.capture().is_none());
            assert!(matches!(ask(&mut c, 1, hello()), Outcome::Ok(_)));
            let rings = shared.capture().expect("hello starts the recording");
            shared.publish(
                &EngineState::default(),
                &MeterFrame::default(),
                true,
                1000.0,
            );

            // 3000 frames written in blocks, as process does.
            let signal: Vec<(f32, f32)> = (0..3000)
                .map(|i| (i as f32 * 1e-4, -(i as f32) * 1e-3))
                .collect();
            for chunk in signal.chunks(512) {
                let (l, r): (Vec<f32>, Vec<f32>) = chunk.iter().copied().unzip();
                rings.output.push(&l, &r);
                rings.input.push(&r, &l);
            }

            let cap = |tap, seconds| RequestBody::Capture { tap, seconds };
            let Outcome::Ok(ResponseBody::Captured {
                path,
                sample_rate,
                frames,
            }) = ask(&mut c, 2, cap(Tap::Output, 2.0))
            else {
                panic!("captured expected");
            };
            assert_eq!((sample_rate, frames), (1000.0, 2000));
            let mut reader = hound::WavReader::open(&path).unwrap();
            assert_eq!(reader.spec().channels, 2);
            let got: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
            let want: Vec<f32> = signal[1000..].iter().flat_map(|&(l, r)| [l, r]).collect();
            assert_eq!(got, want);
            // The input tap is its own ring and file.
            let Outcome::Ok(ResponseBody::Captured { path: p_in, .. }) =
                ask(&mut c, 3, cap(Tap::Input, 0.5))
            else {
                panic!("captured expected");
            };
            assert_ne!(p_in, path);

            // More than recorded, more than the ring holds, nonsense.
            assert_eq!(
                ask(&mut c, 4, cap(Tap::Output, 5.0)),
                Outcome::Err(BridgeError::CaptureUnavailable {
                    available_seconds: 3.0
                })
            );
            assert!(matches!(
                ask(&mut c, 5, cap(Tap::Output, 1e6)),
                Outcome::Err(BridgeError::BadRequest { .. })
            ));
            assert!(matches!(
                ask(&mut c, 6, cap(Tap::Output, -1.0)),
                Outcome::Err(BridgeError::BadRequest { .. })
            ));

            drop(server);
            assert!(!Path::new(&path).exists() && !Path::new(&p_in).exists());
        }

        #[test]
        fn the_announcement_follows_transport_and_level() {
            let dir = temp_dir("refresh");
            let shared = Arc::new(BridgeShared::default());
            let server = Server::start(&dir, &shared).unwrap();
            let json = server.socket_path().with_extension("json");
            let read =
                || -> InstanceInfo { from_line(&std::fs::read_to_string(&json).unwrap()).unwrap() };
            assert!(!read().playing && read().output_peak_dbfs.is_none());
            // Half full scale, playing, for a bit more than a refresh.
            let meters = MeterFrame {
                out_peak: [0.5, 0.25],
                ..MeterFrame::default()
            };
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(2500) {
                shared.publish(&EngineState::default(), &meters, true, 48_000.0);
                std::thread::sleep(Duration::from_millis(10));
            }
            let info = read();
            assert!(info.playing);
            assert_eq!(info.sample_rate, 48_000.0);
            assert_eq!(info.output_peak_dbfs, Some(-6.0));
            // Silence: the peak goes away at the next refresh.
            std::thread::sleep(Duration::from_millis(2200));
            assert_eq!(read().output_peak_dbfs, None);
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
