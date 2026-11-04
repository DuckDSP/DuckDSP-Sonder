//! Audio → UI transport (ADR 0004 §3.3): atomics only, no lock, no
//! allocation and no `unsafe` on either side.
//!
//! One [`AnalysisShared`] per plugin instance, carried by a `#[skip]`
//! field of the parameters so `process` and the editor see the same
//! object. The audio thread writes; the UI thread reads. The audio side
//! never waits for the UI and never fails: the rings overwrite their
//! oldest frames, and a reader that falls too far behind gets
//! [`ReadResult::Torn`] and skips a frame.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

/// Ring capacity in frames (2^17: 0.68 s at 192 kHz, 2.7 s at 48 kHz).
pub const RING_CAPACITY: usize = 1 << 17;
/// Largest block one [`StereoRing::push`] may write. The adapter pushes
/// per sub-block of at most `SCRATCH_FRAMES` (1024) frames.
pub const MAX_PUSH: usize = 1024;

/// An `f64` in an `AtomicU64`.
#[derive(Debug)]
pub struct AtomicF64Cell(AtomicU64);

impl AtomicF64Cell {
    #[must_use]
    pub fn new(v: f64) -> Self {
        Self(AtomicU64::new(v.to_bits()))
    }

    pub fn store(&self, v: f64) {
        self.0.store(v.to_bits(), Ordering::Release);
    }

    #[must_use]
    pub fn load(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Acquire))
    }
}

impl Default for AtomicF64Cell {
    fn default() -> Self {
        Self::new(0.0)
    }
}

/// Outcome of [`StereoRing::read_latest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadResult {
    /// The buffers hold the last frames written, oldest first, all from
    /// one contiguous stretch of the stream. `end` is the stream index
    /// one past the newest frame.
    Ok { end: u64 },
    /// Fewer frames than asked were ever written: nothing was copied.
    NotEnough { written: u64 },
    /// The writer overwrote part of the window while it was copied: the
    /// buffers are garbage, skip this frame.
    Torn,
}

/// Single-producer, single-consumer stereo ring that overwrites its
/// oldest frames. Samples are `f32` bits in `AtomicU32`s.
///
/// Protocol (seqlock, ADR 0004 §3.3, review B4):
/// - writer: `fence(Release)`, `Relaxed` stores of the samples at
///   `(w + i) mod C`, then `write_pos.store(w + n, Release)`, once per
///   push of `n ≤ MAX_PUSH` frames;
/// - reader: `w1 = write_pos.load(Acquire)`; `Relaxed` copy of
///   `[w1 − N, w1)`; `fence(Acquire)`; `w2 = write_pos.load(Relaxed)`.
///   While the copy ran, the writer may already have overwritten slots
///   of the push after `w2`, not yet published: frame `k` is only valid
///   if `k ≥ w2 + MAX_PUSH − C`. If the oldest frame copied is older,
///   the read is [`ReadResult::Torn`].
#[derive(Debug)]
pub struct StereoRing {
    left: Box<[AtomicU32]>,
    right: Box<[AtomicU32]>,
    write_pos: AtomicU64,
}

impl Default for StereoRing {
    fn default() -> Self {
        Self::new()
    }
}

impl StereoRing {
    /// Allocates `2 × RING_CAPACITY` cells (1 MiB). Off the audio thread.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(RING_CAPACITY)
    }

    /// A ring of `capacity` frames (a power of two, more than
    /// `2 × MAX_PUSH`). Smaller rings let tests lap the reader often.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(
            capacity.is_power_of_two() && capacity > 2 * MAX_PUSH,
            "ring capacity {capacity}"
        );
        let cells = || (0..capacity).map(|_| AtomicU32::new(0)).collect();
        Self {
            left: cells(),
            right: cells(),
            write_pos: AtomicU64::new(0),
        }
    }

    /// Capacity in frames.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.left.len()
    }

    /// Longest window [`read_latest`](Self::read_latest) accepts.
    #[must_use]
    pub fn max_window(&self) -> usize {
        self.capacity() - MAX_PUSH
    }

    /// Frames written since creation.
    #[must_use]
    pub fn written(&self) -> u64 {
        self.write_pos.load(Ordering::Acquire)
    }

    /// Audio thread. Wait-free; never fails. Writes at most
    /// [`MAX_PUSH`] frames: a longer block breaks the reader's validity
    /// bound, so debug builds assert and release builds drop the rest
    /// (the adapter never does it: it pushes per scratch chunk).
    pub fn push(&self, left: &[f32], right: &[f32]) {
        debug_assert!(
            left.len() <= MAX_PUSH && right.len() <= MAX_PUSH,
            "push of {} frames, more than MAX_PUSH",
            left.len().max(right.len())
        );
        let n = left.len().min(right.len()).min(MAX_PUSH);
        // Only this thread writes `write_pos`.
        let w = self.write_pos.load(Ordering::Relaxed);
        // Orders the previous push's `write_pos` store before this push's
        // sample stores: a reader that sees one of these samples, then
        // runs its acquire fence, also sees `write_pos ≥ w` (the seqlock
        // pairing that bounds what may be torn to one push).
        fence(Ordering::Release);
        self.store_frames(w, &left[..n], &right[..n]);
        self.write_pos.store(w + n as u64, Ordering::Release);
    }

    /// UI thread. Copies the last `out_l.len()` frames (both buffers the
    /// same length, at most [`max_window`](Self::max_window)).
    pub fn read_latest(&self, out_l: &mut [f32], out_r: &mut [f32]) -> ReadResult {
        let n = out_l.len().min(out_r.len());
        assert!(
            n <= self.max_window(),
            "window of {n} frames is longer than the ring can keep valid"
        );
        let w1 = self.write_pos.load(Ordering::Acquire);
        if w1 < n as u64 {
            return ReadResult::NotEnough { written: w1 };
        }
        self.copy_and_check(w1 - n as u64, &mut out_l[..n], &mut out_r[..n])
    }

    /// The sample stores of a push, not yet published.
    fn store_frames(&self, w: u64, left: &[f32], right: &[f32]) {
        let mask = self.capacity() - 1;
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let k = (w as usize + i) & mask;
            self.left[k].store(l.to_bits(), Ordering::Relaxed);
            self.right[k].store(r.to_bits(), Ordering::Relaxed);
        }
    }

    /// The reader after its first `write_pos` load: copies the frames
    /// from `start`, then decides whether the copy can be trusted.
    fn copy_and_check(&self, start: u64, out_l: &mut [f32], out_r: &mut [f32]) -> ReadResult {
        let cap = self.capacity();
        let n = out_l.len();
        for i in 0..n {
            #[allow(clippy::cast_possible_truncation)]
            let k = (start as usize + i) & (cap - 1);
            out_l[i] = f32::from_bits(self.left[k].load(Ordering::Relaxed));
            out_r[i] = f32::from_bits(self.right[k].load(Ordering::Relaxed));
        }
        fence(Ordering::Acquire);
        let w2 = self.write_pos.load(Ordering::Relaxed);
        // Oldest frame still guaranteed intact: everything at or past
        // w2 + MAX_PUSH − C (the push after w2 may be under way).
        if start + cap as u64 >= w2 + MAX_PUSH as u64 {
            ReadResult::Ok {
                end: start + n as u64,
            }
        } else {
            ReadResult::Torn
        }
    }
}

/// One reading of the engine's meters (ADR 0004 §3.3). Peaks are linear
/// and the maximum since the previous reading; loudness values are the
/// current ones. `-inf` (no value yet) is published as `f32::NEG_INFINITY`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterFrame {
    pub in_peak: [f32; 2],
    pub out_peak: [f32; 2],
    pub out_true_peak: [f32; 2],
    /// Gain reductions, positive dB (0 = none).
    pub comp_gr_db: f32,
    pub limiter_gr_db: f32,
    pub momentary_lufs: f32,
    pub short_term_lufs: f32,
    pub integrated_lufs: f32,
    pub loudness_range_lu: f32,
    /// Output samples at or above full scale.
    pub clipped_samples: u32,
    /// Output stereo correlation (−1 to 1, 1 for silence), whole band and
    /// in the 4 imager bands; current values (ADR 0006 §3.4).
    pub correlation: f32,
    pub band_correlation: [f32; 4],
    /// Level lost by summing the output to mono, positive dB.
    pub mono_loss_db: f32,
    /// Gain change of each dynamic EQ band at its largest, positive dB
    /// (its sign is the band's range: negative cuts, positive boosts).
    pub dyn_eq_db: [f32; 4],
    /// Gain reduction of each multiband band, positive dB (maximum).
    pub mb_gr_db: [f32; 4],
    /// Gain the level match puts on the chain output, dB (latest value;
    /// 0 or below; 0 when the match is off).
    pub bypass_match_db: f32,
    /// Listening control asked for ([`mastering_protocol::Listen::encode`]).
    pub listen: u32,
    /// Channel matrix of the ear ([`mastering_protocol::Monitor::encode`]).
    pub monitor: u32,
    /// Input true peak (linear, maximum) and loudness, measured like the
    /// output's (lot 2, Levels in/out side by side).
    pub in_true_peak: [f32; 2],
    pub in_momentary_lufs: f32,
    pub in_short_term_lufs: f32,
    pub in_integrated_lufs: f32,
    pub in_loudness_range_lu: f32,
}

impl Default for MeterFrame {
    fn default() -> Self {
        Self {
            in_peak: [0.0; 2],
            out_peak: [0.0; 2],
            out_true_peak: [0.0; 2],
            comp_gr_db: 0.0,
            limiter_gr_db: 0.0,
            momentary_lufs: f32::NEG_INFINITY,
            short_term_lufs: f32::NEG_INFINITY,
            integrated_lufs: f32::NEG_INFINITY,
            loudness_range_lu: 0.0,
            clipped_samples: 0,
            correlation: 1.0,
            band_correlation: [1.0; 4],
            mono_loss_db: 0.0,
            dyn_eq_db: [0.0; 4],
            mb_gr_db: [0.0; 4],
            bypass_match_db: 0.0,
            listen: 0,
            monitor: 0,
            in_true_peak: [0.0; 2],
            in_momentary_lufs: f32::NEG_INFINITY,
            in_short_term_lufs: f32::NEG_INFINITY,
            in_integrated_lufs: f32::NEG_INFINITY,
            in_loudness_range_lu: 0.0,
        }
    }
}

/// Bits of a non-negative `f32`, ordered like the values: `fetch_max` on
/// them is a float max. −0, NaN and negative values become +0.
fn peak_bits(x: f32) -> u32 {
    if x > 0.0 { x.to_bits() } else { 0 }
}

/// [`MeterFrame`] in atomics.
///
/// Peaks and gain reductions accumulate as "maximum since the last
/// [`take`](Self::take)" (`fetch_max` on the bits of a non-negative
/// `f32`), and `take` clears them with `swap(0)`. Loudness values are
/// plain stores. Each field is atomic, the frame as a whole is not: a
/// `take` racing a `publish` may mix two readings, which a meter display
/// does not notice.
#[derive(Debug, Default)]
pub struct MeterCells {
    peaks: [AtomicU32; 8],
    comp_gr: AtomicU32,
    limiter_gr: AtomicU32,
    momentary: AtomicU32,
    short_term: AtomicU32,
    integrated: AtomicU32,
    range: AtomicU32,
    /// Input momentary, short-term, integrated, range.
    in_loudness: [AtomicU32; 4],
    clipped: AtomicU32,
    /// Correlation, the 4 band correlations, mono loss.
    stereo: [AtomicU32; 6],
    dyn_eq: [AtomicU32; 4],
    mb_gr: [AtomicU32; 4],
    bypass_match: AtomicU32,
    listen: AtomicU32,
    monitor: AtomicU32,
    /// Whether loudness values were ever published (0 bits would read
    /// as 0 LUFS otherwise).
    loudness_valid: AtomicU32,
}

impl MeterCells {
    /// Audio thread.
    pub fn publish(&self, f: &MeterFrame) {
        let peaks = [
            f.in_peak[0],
            f.in_peak[1],
            f.out_peak[0],
            f.out_peak[1],
            f.out_true_peak[0],
            f.out_true_peak[1],
            f.in_true_peak[0],
            f.in_true_peak[1],
        ];
        for (cell, v) in self.peaks.iter().zip(peaks) {
            cell.fetch_max(peak_bits(v), Ordering::Relaxed);
        }
        self.comp_gr
            .fetch_max(peak_bits(f.comp_gr_db), Ordering::Relaxed);
        self.limiter_gr
            .fetch_max(peak_bits(f.limiter_gr_db), Ordering::Relaxed);
        for (cell, v) in self.dyn_eq.iter().zip(f.dyn_eq_db) {
            cell.fetch_max(peak_bits(v), Ordering::Relaxed);
        }
        for (cell, v) in self.mb_gr.iter().zip(f.mb_gr_db) {
            cell.fetch_max(peak_bits(v), Ordering::Relaxed);
        }
        self.bypass_match
            .store(f.bypass_match_db.to_bits(), Ordering::Relaxed);
        self.listen.store(f.listen, Ordering::Relaxed);
        self.monitor.store(f.monitor, Ordering::Relaxed);
        self.momentary
            .store(f.momentary_lufs.to_bits(), Ordering::Relaxed);
        self.short_term
            .store(f.short_term_lufs.to_bits(), Ordering::Relaxed);
        self.integrated
            .store(f.integrated_lufs.to_bits(), Ordering::Relaxed);
        self.range
            .store(f.loudness_range_lu.to_bits(), Ordering::Relaxed);
        for (cell, v) in self.in_loudness.iter().zip([
            f.in_momentary_lufs,
            f.in_short_term_lufs,
            f.in_integrated_lufs,
            f.in_loudness_range_lu,
        ]) {
            cell.store(v.to_bits(), Ordering::Relaxed);
        }
        self.clipped.fetch_add(f.clipped_samples, Ordering::Relaxed);
        let stereo = [
            f.correlation,
            f.band_correlation[0],
            f.band_correlation[1],
            f.band_correlation[2],
            f.band_correlation[3],
            f.mono_loss_db,
        ];
        for (cell, v) in self.stereo.iter().zip(stereo) {
            cell.store(v.to_bits(), Ordering::Relaxed);
        }
        self.loudness_valid.store(1, Ordering::Release);
    }

    /// UI thread: the maxima since the previous call (then cleared) and
    /// the latest loudness values.
    pub fn take(&self) -> MeterFrame {
        let p: [f32; 8] =
            std::array::from_fn(|i| f32::from_bits(self.peaks[i].swap(0, Ordering::Relaxed)));
        let mut f = MeterFrame {
            in_peak: [p[0], p[1]],
            out_peak: [p[2], p[3]],
            out_true_peak: [p[4], p[5]],
            in_true_peak: [p[6], p[7]],
            comp_gr_db: f32::from_bits(self.comp_gr.swap(0, Ordering::Relaxed)),
            limiter_gr_db: f32::from_bits(self.limiter_gr.swap(0, Ordering::Relaxed)),
            clipped_samples: self.clipped.swap(0, Ordering::Relaxed),
            dyn_eq_db: std::array::from_fn(|i| {
                f32::from_bits(self.dyn_eq[i].swap(0, Ordering::Relaxed))
            }),
            mb_gr_db: std::array::from_fn(|i| {
                f32::from_bits(self.mb_gr[i].swap(0, Ordering::Relaxed))
            }),
            bypass_match_db: f32::from_bits(self.bypass_match.load(Ordering::Relaxed)),
            listen: self.listen.load(Ordering::Relaxed),
            monitor: self.monitor.load(Ordering::Relaxed),
            ..MeterFrame::default()
        };
        if self.loudness_valid.load(Ordering::Acquire) != 0 {
            let get = |c: &AtomicU32| f32::from_bits(c.load(Ordering::Relaxed));
            f.momentary_lufs = get(&self.momentary);
            f.short_term_lufs = get(&self.short_term);
            f.integrated_lufs = get(&self.integrated);
            f.loudness_range_lu = get(&self.range);
            let i: [f32; 4] = std::array::from_fn(|k| get(&self.in_loudness[k]));
            f.in_momentary_lufs = i[0];
            f.in_short_term_lufs = i[1];
            f.in_integrated_lufs = i[2];
            f.in_loudness_range_lu = i[3];
            let s: [f32; 6] = std::array::from_fn(|i| get(&self.stereo[i]));
            f.correlation = s[0];
            f.band_correlation = [s[1], s[2], s[3], s[4]];
            f.mono_loss_db = s[5];
        }
        f
    }
}

/// UI → audio commands, as generation counters: the UI increments, the
/// audio thread compares with its own copy and acts once per increment.
#[derive(Debug, Default)]
pub struct CommandCells {
    reset_integrated: AtomicU32,
    /// Listening control (ADR 0008), [`mastering_protocol::Listen::encode`].
    /// Not saved: a new instance starts off.
    listen: AtomicU32,
    /// Channel matrix of the ear, [`mastering_protocol::Monitor::encode`].
    monitor: AtomicU32,
}

impl CommandCells {
    /// UI thread: ask for a channel matrix of the ear.
    pub fn set_monitor(&self, monitor: mastering_protocol::Monitor) {
        self.monitor.store(monitor.encode(), Ordering::Relaxed);
    }

    /// Either thread: the channel matrix asked for.
    #[must_use]
    pub fn monitor(&self) -> mastering_protocol::Monitor {
        mastering_protocol::Monitor::decode(self.monitor.load(Ordering::Relaxed))
    }

    /// UI thread: ask for a listening control.
    pub fn set_listen(&self, listen: mastering_protocol::Listen) {
        self.listen.store(listen.encode(), Ordering::Relaxed);
    }

    /// Either thread: the listening control asked for.
    #[must_use]
    pub fn listen(&self) -> mastering_protocol::Listen {
        mastering_protocol::Listen::decode(self.listen.load(Ordering::Relaxed))
    }

    /// UI thread: ask for the integrated loudness, the loudness range
    /// and the maxima to start over.
    pub fn request_reset_integrated(&self) {
        self.reset_integrated.fetch_add(1, Ordering::Release);
    }

    /// Audio thread: whether a reset was asked since `seen`, which is
    /// updated.
    pub fn take_reset_integrated(&self, seen: &mut u32) -> bool {
        let g = self.reset_integrated.load(Ordering::Acquire);
        if g == *seen {
            return false;
        }
        *seen = g;
        true
    }
}

/// Everything the audio thread shares with the editor.
#[derive(Debug)]
pub struct AnalysisShared {
    /// Sample rate of the running engine, written by the audio side on
    /// reset (0 before the first one).
    pub sample_rate: AtomicF64Cell,
    /// Editor heartbeat: the UI adds one per frame drawn. The audio
    /// thread writes the rings only while it moves (see [`FeedGate`]);
    /// meters are always published so the integrated loudness keeps
    /// counting.
    ui_frames: AtomicU32,
    /// Input of the chain (spectrum "before").
    pub pre: StereoRing,
    /// Output (spectrum "after").
    pub post: StereoRing,
    pub meters: MeterCells,
    pub commands: CommandCells,
}

impl Default for AnalysisShared {
    fn default() -> Self {
        Self {
            sample_rate: AtomicF64Cell::new(0.0),
            ui_frames: AtomicU32::new(0),
            pre: StereoRing::new(),
            post: StereoRing::new(),
            meters: MeterCells::default(),
            commands: CommandCells::default(),
        }
    }
}

impl AnalysisShared {
    /// UI thread, once per frame drawn.
    pub fn heartbeat(&self) {
        self.ui_frames.fetch_add(1, Ordering::Relaxed);
    }
}

/// How long the audio thread keeps feeding the rings after the last UI
/// frame, in seconds. Long enough for a UI that stalls for a moment, short
/// enough that a closed window costs nothing.
pub const FEED_TIMEOUT_S: f64 = 1.0;

/// Audio-thread side of the heartbeat: decides, once per block, whether
/// an editor is drawing.
///
/// truce-egui keeps the editor's UI closure alive between a window's
/// close and its next open, and has no close callback for it, so an
/// open/close count kept by the UI would never fall back to zero. A
/// heartbeat needs no callback: when the window is closed, frames stop.
#[derive(Debug, Clone)]
pub struct FeedGate {
    seen: u32,
    idle_samples: u64,
}

impl Default for FeedGate {
    /// Starts closed: no frame seen yet.
    fn default() -> Self {
        Self {
            seen: 0,
            idle_samples: u64::MAX,
        }
    }
}

impl FeedGate {
    /// Audio thread, once per block of `block_len` samples. One atomic
    /// load.
    pub fn should_feed(
        &mut self,
        shared: &AnalysisShared,
        block_len: usize,
        sample_rate: f64,
    ) -> bool {
        let f = shared.ui_frames.load(Ordering::Relaxed);
        if f == self.seen {
            self.idle_samples = self.idle_samples.saturating_add(block_len as u64);
        } else {
            self.seen = f;
            self.idle_samples = 0;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let timeout = (FEED_TIMEOUT_S * sample_rate) as u64;
        self.idle_samples <= timeout
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_returns_the_last_frames_in_order() {
        let r = StereoRing::new();
        let mut l = [0.0; 4];
        let mut rr = [0.0; 4];
        assert_eq!(
            r.read_latest(&mut l, &mut rr),
            ReadResult::NotEnough { written: 0 }
        );
        r.push(&[1.0, 2.0, 3.0], &[-1.0, -2.0, -3.0]);
        r.push(&[4.0, 5.0], &[-4.0, -5.0]);
        assert_eq!(r.read_latest(&mut l, &mut rr), ReadResult::Ok { end: 5 });
        assert_eq!(l, [2.0, 3.0, 4.0, 5.0]);
        assert_eq!(rr, [-2.0, -3.0, -4.0, -5.0]);
    }

    /// The interleaving the `MAX_PUSH` margin exists for, replayed step
    /// by step: the reader loads `w1`; the writer publishes until the
    /// window's oldest frames are almost a ring behind, then starts a
    /// push that overwrites them and has not published it when the
    /// reader checks `w2`. Without the margin the window passes.
    #[test]
    fn in_flight_push_over_the_window_is_torn() {
        let cap = 4096;
        let r = StereoRing::with_capacity(cap);
        let frame = |k: u64| k as f32;
        let block =
            |w: u64, n: usize| -> Vec<f32> { (0..n as u64).map(|i| frame(w + i)).collect() };
        let n = 2048;
        push_to_ring(&r, 3 * cap as u64);
        // Reader: w1 loaded, the window starts at `start`.
        let w1 = r.written();
        let start = w1 - n as u64;
        // Writer: published up to just under a ring past `start`...
        push_to_ring(&r, start + cap as u64 - 1);
        // ...and is midway through the next push, which lands on the
        // slots of `start - 1 ..`.
        let w = r.written();
        let b = block(w, 512);
        fence(Ordering::Release);
        r.store_frames(w, &b, &b);
        let (mut l, mut rr) = (vec![0.0; n], vec![0.0; n]);
        assert_eq!(r.copy_and_check(start, &mut l, &mut rr), ReadResult::Torn);
        assert_ne!(
            l[0],
            frame(start),
            "the scenario must really tear the window"
        );

        // One push before: the in-flight push stays clear of the window.
        let r = StereoRing::with_capacity(cap);
        push_to_ring(&r, 3 * cap as u64);
        let w1 = r.written();
        let start = w1 - n as u64;
        push_to_ring(&r, start + (cap - MAX_PUSH) as u64);
        let w = r.written();
        let b = block(w, MAX_PUSH);
        r.store_frames(w, &b, &b);
        assert_eq!(
            r.copy_and_check(start, &mut l, &mut rr),
            ReadResult::Ok { end: w1 }
        );
        assert!(
            l.iter()
                .enumerate()
                .all(|(i, &x)| x == frame(start + i as u64))
        );
    }

    fn push_to_ring(r: &StereoRing, end: u64) {
        while r.written() < end {
            let w = r.written();
            let n = (end - w).min(MAX_PUSH as u64) as usize;
            let b: Vec<f32> = (0..n as u64).map(|i| (w + i) as f32).collect();
            r.push(&b, &b);
        }
    }

    #[test]
    fn ring_wraps() {
        let r = StereoRing::new();
        let block: Vec<f32> = (0..MAX_PUSH).map(|i| i as f32).collect();
        for _ in 0..(RING_CAPACITY / MAX_PUSH + 3) {
            r.push(&block, &block);
        }
        let mut l = vec![0.0; 2 * MAX_PUSH];
        let mut rr = l.clone();
        assert!(matches!(
            r.read_latest(&mut l, &mut rr),
            ReadResult::Ok { .. }
        ));
        assert_eq!(&l[..MAX_PUSH], &block[..]);
        assert_eq!(&l[MAX_PUSH..], &block[..]);
    }

    #[test]
    fn meter_cells_keep_maxima_until_taken() {
        let m = MeterCells::default();
        assert_eq!(m.take(), MeterFrame::default());
        let mut f = MeterFrame {
            in_peak: [0.5, 0.25],
            out_peak: [-0.0, f32::NAN],
            out_true_peak: [1.2, 0.1],
            limiter_gr_db: 3.0,
            momentary_lufs: -14.0,
            integrated_lufs: -15.5,
            clipped_samples: 2,
            ..MeterFrame::default()
        };
        m.publish(&f);
        f.in_peak = [0.1, 0.75];
        f.limiter_gr_db = 1.0;
        f.momentary_lufs = -13.0;
        m.publish(&f);
        let got = m.take();
        assert_eq!(got.in_peak, [0.5, 0.75]);
        assert_eq!(got.out_peak, [0.0, 0.0]);
        assert_eq!(got.out_true_peak, [1.2, 0.1]);
        assert_eq!(got.limiter_gr_db, 3.0);
        assert_eq!(got.momentary_lufs, -13.0);
        assert_eq!(got.integrated_lufs, -15.5);
        assert_eq!(got.short_term_lufs, f32::NEG_INFINITY);
        assert_eq!(got.clipped_samples, 4);
        // Maxima cleared, loudness kept.
        let again = m.take();
        assert_eq!(again.in_peak, [0.0, 0.0]);
        assert_eq!(again.clipped_samples, 0);
        assert_eq!(again.integrated_lufs, -15.5);
    }

    #[test]
    fn commands_fire_once_per_request() {
        let c = CommandCells::default();
        let mut seen = 0;
        assert!(!c.take_reset_integrated(&mut seen));
        c.request_reset_integrated();
        c.request_reset_integrated();
        assert!(c.take_reset_integrated(&mut seen));
        assert!(!c.take_reset_integrated(&mut seen));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "more than MAX_PUSH")]
    fn push_longer_than_max_push_is_a_bug() {
        let r = StereoRing::with_capacity(4096);
        let x = vec![0.0; MAX_PUSH + 1];
        r.push(&x, &x);
    }

    #[test]
    fn rings_are_fed_while_the_ui_draws() {
        let s = AnalysisShared::default();
        let mut g = FeedGate::default();
        let sr = 48_000.0;
        assert!(!g.should_feed(&s, 512, sr), "no editor yet");
        s.heartbeat();
        assert!(g.should_feed(&s, 512, sr));
        // Frames stop (window closed): fed for one more second of audio.
        let mut fed = 0;
        while g.should_feed(&s, 512, sr) {
            fed += 512;
            assert!(fed < 60_000);
        }
        assert!((47_000..=48_640).contains(&fed), "{fed}");
        assert!(!g.should_feed(&s, 512, sr));
        // Reopened.
        s.heartbeat();
        assert!(g.should_feed(&s, 512, sr));
    }
}
