//! Reference track (phase 5, ADR 0007 É8).
//!
//! The editor (or the agent, over the bridge) loads a WAV file: decoded,
//! converted to the host's rate and measured on a background thread,
//! then handed to the audio thread through a wait-free queue. The audio
//! thread plays it in place of the mix while the user listens to it
//! (crossfaded, at the gain the editor sets: the mix's loudness by
//! default) and hands the track it lets go back through a second queue,
//! so it never frees memory. Nothing here locks on the audio thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_queue::ArrayQueue;
use mastering_ui::{RefStatus, RefSummary};

/// Crossfade between the mix and the reference, seconds.
pub const CROSSFADE_S: f64 = 0.02;

/// A reference as the audio thread plays it.
#[derive(Debug)]
pub struct RefTrack {
    pub path: PathBuf,
    /// Rate of `left` / `right` (the host's when loaded).
    pub rate: f64,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub summary: Arc<RefSummary>,
}

/// Decodes an audio file (WAV, AIFF, FLAC, MP3, AAC/ALAC in M4A) to
/// interleaved f32 samples: (samples, channels, rate).
fn decode(path: &Path) -> Result<(Vec<f32>, usize, u32), String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::TrackType;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::io::MediaSourceStream;

    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| err(&e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, Default::default(), Default::default())
        .map_err(|e| err(&e))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| err(&"no audio track"))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| err(&"no audio track"))?
        .clone();
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| err(&e))?;
    let mut rate = params.sample_rate.unwrap_or(0);
    let mut channels = params.channels.as_ref().map_or(0, |c| c.count());
    let mut samples = Vec::new();
    let mut chunk: Vec<f32> = Vec::new();
    while let Some(packet) = format.next_packet().map_err(|e| err(&e))? {
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = buf.spec();
                rate = spec.rate();
                channels = spec.channels().count();
                chunk.resize(buf.samples_interleaved(), 0.0);
                buf.copy_to_slice_interleaved(&mut chunk);
                samples.extend_from_slice(&chunk);
            }
            Err(Error::DecodeError(_)) => {}
            Err(e) => return Err(err(&e)),
        }
    }
    if rate == 0 || channels == 0 {
        return Err(err(&"unknown rate or channels"));
    }
    Ok((samples, channels, rate))
}

/// Decodes `path` (WAV, AIFF, FLAC, MP3, M4A; mono is doubled, channels
/// past two ignored), measures it at its own rate and converts it to
/// `rate` (its own when 0).
///
/// # Errors
/// Unreadable or unsupported file, or too short to measure.
pub fn load_track(path: &Path, rate: f64) -> Result<RefTrack, String> {
    let (samples, channels, file_rate) = decode(path)?;
    let frames = samples.len() / channels;
    let file_rate = f64::from(file_rate);
    let left: Vec<f32> = (0..frames).map(|i| samples[i * channels]).collect();
    let right: Vec<f32> = if channels > 1 {
        (0..frames).map(|i| samples[i * channels + 1]).collect()
    } else {
        left.clone()
    };
    drop(samples);
    let (freqs, spectrum_db) =
        mastering_analysis::spectrum::average_spectrum(&left, &right, file_rate)
            .ok_or_else(|| "the file is too short to measure".to_owned())?;
    let report = mastering_analysis::analyze(&left, &right, file_rate);
    let lv = &report.levels;
    let summary = RefSummary {
        name: path.file_stem().map_or_else(
            || path.display().to_string(),
            |s| s.to_string_lossy().into_owned(),
        ),
        #[allow(clippy::cast_precision_loss)]
        duration_s: frames as f64 / file_rate,
        file_rate,
        integrated_lufs: lv.integrated_lufs,
        loudness_range_lu: Some(lv.loudness_range_lu),
        true_peak_dbtp: lv.max_true_peak_dbtp,
        plr_db: lv.plr_db,
        correlation: report.stereo.correlation,
        freqs,
        spectrum_db,
        overview: overview(&left, &right, OVERVIEW_BINS),
    };
    let rate = if rate > 0.0 { rate } else { file_rate };
    let resample = |x: &[f32]| mastering_dsp::resample::resample(x, file_rate, rate);
    Ok(RefTrack {
        path: path.to_path_buf(),
        rate,
        left: resample(&left),
        right: resample(&right),
        summary: Arc::new(summary),
    })
}

/// Slices of the timeline's overview.
pub const OVERVIEW_BINS: usize = 600;

/// Peak level of `bins` equal slices of the track.
fn overview(left: &[f32], right: &[f32], bins: usize) -> Vec<f32> {
    let n = left.len().min(right.len());
    if n == 0 {
        return Vec::new();
    }
    (0..bins)
        .map(|b| {
            let (a, z) = (
                b * n / bins,
                ((b + 1) * n / bins).max(b * n / bins + 1).min(n),
            );
            left[a..z]
                .iter()
                .zip(&right[a..z])
                .fold(0f32, |m, (l, r)| m.max(l.abs()).max(r.abs()))
                .min(1.0)
        })
        .collect()
}

/// No seek asked.
const NO_SEEK: u64 = u64::MAX;

/// Shared between the editor, the bridge threads and the audio thread.
#[derive(Debug)]
pub struct RefShared {
    /// The track loaded, for the editor and the bridge.
    current: Mutex<Option<Arc<RefTrack>>>,
    status: Mutex<RefStatus>,
    /// Loads asked for; a load still running when a newer one starts is
    /// dropped when it ends.
    generation: AtomicU64,
    /// Tracks for the audio thread (`None`: unload), and the ones it let
    /// go, freed here.
    to_audio: ArrayQueue<Option<Arc<RefTrack>>>,
    trash: ArrayQueue<Arc<RefTrack>>,
    listen: AtomicBool,
    /// Linear gain (f32 bits).
    gain: AtomicU32,
    shared: AtomicBool,
    /// Play position (frames), written by the audio thread.
    position: AtomicU64,
    /// Position the audio thread moves to (frames), `NO_SEEK` otherwise.
    seek: AtomicU64,
    /// Loop, frames: start and end (`end` 0: no loop).
    loop_start: AtomicU64,
    loop_end: AtomicU64,
}

impl Default for RefShared {
    fn default() -> Self {
        Self {
            current: Mutex::new(None),
            status: Mutex::new(RefStatus::Idle),
            generation: AtomicU64::new(0),
            // The audio thread holds one track and pops every block: a
            // handful in flight is plenty, and the trash can always take
            // what it lets go (see `hand_over`).
            to_audio: ArrayQueue::new(4),
            trash: ArrayQueue::new(8),
            listen: AtomicBool::new(false),
            gain: AtomicU32::new(1.0f32.to_bits()),
            shared: AtomicBool::new(false),
            position: AtomicU64::new(0),
            seek: AtomicU64::new(NO_SEEK),
            loop_start: AtomicU64::new(0),
            loop_end: AtomicU64::new(0),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl RefShared {
    // ---- editor and bridge --------------------------------------------

    pub fn current(&self) -> Option<Arc<RefTrack>> {
        lock(&self.current).clone()
    }

    pub fn status(&self) -> RefStatus {
        lock(&self.status).clone()
    }

    pub fn listening(&self) -> bool {
        self.listen.load(Ordering::Relaxed)
    }

    pub fn set_listening(&self, on: bool) {
        self.listen.store(on, Ordering::Relaxed);
    }

    pub fn set_gain_db(&self, db: f32) {
        let g = 10f32.powf(db.clamp(-60.0, 40.0) / 20.0);
        self.gain.store(g.to_bits(), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }

    pub fn shared(&self) -> bool {
        self.shared.load(Ordering::Relaxed)
    }

    pub fn set_shared(&self, on: bool) {
        self.shared.store(on, Ordering::Relaxed);
    }

    /// Rate of the track loaded (frames per second), 0 without one.
    fn rate(&self) -> f64 {
        self.current().map_or(0.0, |t| t.rate)
    }

    pub fn position_s(&self) -> f64 {
        let rate = self.rate();
        if rate > 0.0 {
            #[allow(clippy::cast_precision_loss)]
            let f = self.position.load(Ordering::Relaxed) as f64;
            f / rate
        } else {
            0.0
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn frames(&self, s: f64) -> u64 {
        (s.max(0.0) * self.rate()).round() as u64
    }

    pub fn seek_s(&self, s: f64) {
        self.seek.store(self.frames(s), Ordering::Relaxed);
    }

    pub fn loop_s(&self) -> Option<(f64, f64)> {
        let (a, z) = (
            self.loop_start.load(Ordering::Relaxed),
            self.loop_end.load(Ordering::Relaxed),
        );
        let rate = self.rate();
        #[allow(clippy::cast_precision_loss)]
        (z > a && rate > 0.0).then(|| (a as f64 / rate, z as f64 / rate))
    }

    /// Plays `range` (seconds) in a loop, from its start; `None`: the
    /// whole track.
    pub fn set_loop_s(&self, range: Option<(f64, f64)>) {
        match range {
            Some((a, z)) if z > a => {
                let (a, z) = (self.frames(a), self.frames(z));
                self.loop_end.store(0, Ordering::Relaxed);
                self.loop_start.store(a, Ordering::Relaxed);
                self.loop_end.store(z, Ordering::Relaxed);
                self.seek.store(a, Ordering::Relaxed);
            }
            _ => self.loop_end.store(0, Ordering::Relaxed),
        }
    }

    /// Frees what the audio thread let go, then gives it `track`.
    fn hand_over(&self, track: Option<Arc<RefTrack>>) {
        while self.trash.pop().is_some() {}
        // Full only if the audio thread stopped popping (no processing):
        // the oldest waiting track is dropped here instead.
        let mut item = track;
        while let Err(back) = self.to_audio.push(item) {
            item = back;
            drop(self.to_audio.pop());
        }
    }

    /// Loads `path` on this thread, converted to `rate`, and makes it the
    /// reference. Ignored (an older load) when another started since.
    ///
    /// # Errors
    /// What [`load_track`] reports; the status says it too.
    pub fn load_now(&self, path: &Path, rate: f64) -> Result<Arc<RefTrack>, String> {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        *lock(&self.status) = RefStatus::Loading(name);
        let result = load_track(path, rate).map(Arc::new);
        if self.generation.load(Ordering::Acquire) != generation {
            return result;
        }
        match &result {
            Ok(track) => {
                self.loop_end.store(0, Ordering::Relaxed);
                *lock(&self.current) = Some(track.clone());
                self.hand_over(Some(track.clone()));
                *lock(&self.status) = RefStatus::Idle;
            }
            Err(e) => *lock(&self.status) = RefStatus::Failed(e.clone()),
        }
        result
    }

    /// [`load_now`](Self::load_now) on a background thread.
    pub fn load_in_background(self: &Arc<Self>, path: PathBuf, rate: f64) {
        let me = self.clone();
        let _ = std::thread::Builder::new()
            .name("sonder-reference".into())
            .spawn(move || {
                let _ = me.load_now(&path, rate);
            });
    }

    /// Shows `message` as the panel's error (a file that could not be
    /// chosen).
    pub fn fail(&self, message: String) {
        *lock(&self.status) = RefStatus::Failed(message);
    }

    pub fn unload(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        *lock(&self.current) = None;
        *lock(&self.status) = RefStatus::Idle;
        self.listen.store(false, Ordering::Relaxed);
        self.hand_over(None);
    }

    /// Reloads the track at the host's rate when it changed since the
    /// load (the editor calls this each frame; cheap otherwise).
    pub fn follow_rate(self: &Arc<Self>, rate: f64) {
        // Frees what the audio thread let go since the last load.
        while self.trash.pop().is_some() {}
        if rate <= 0.0 || matches!(self.status(), RefStatus::Loading(_)) {
            return;
        }
        if let Some(t) = self.current()
            && (t.rate - rate).abs() > 0.5
        {
            self.load_in_background(t.path.clone(), rate);
        }
    }
}

/// The audio thread's side: the track it plays, where, and how far the
/// crossfade is.
#[derive(Debug, Default)]
pub struct RefPlayer {
    track: Option<Arc<RefTrack>>,
    pos: usize,
    /// 0 = mix, 1 = reference.
    mix: f32,
}

impl RefPlayer {
    /// Replaces the mix in `l` / `r` by the reference while the user
    /// listens to it (crossfaded). The reference advances only while the
    /// transport plays, and is silent when it stops. Real-time safe: queue
    /// pops and pushes, no allocation, no free.
    pub fn process(&mut self, s: &RefShared, l: &mut [f32], r: &mut [f32], playing: bool, sr: f64) {
        while let Some(next) = s.to_audio.pop() {
            if let Some(old) = std::mem::replace(&mut self.track, next) {
                // Room is certain: the trash is emptied before each hand
                // over, and at most `to_audio`'s capacity plus one
                // tracks are let go in between.
                let _ = s.trash.push(old);
            }
            self.pos = 0;
        }
        let seek = s.seek.swap(NO_SEEK, Ordering::Relaxed);
        if seek != NO_SEEK {
            self.pos = usize::try_from(seek).unwrap_or(usize::MAX);
        }
        let target = if s.listening() && self.track.is_some() {
            1.0
        } else {
            0.0
        };
        if self.mix == 0.0 && target == 0.0 {
            s.position.store(self.pos as u64, Ordering::Relaxed);
            return;
        }
        #[allow(clippy::cast_possible_truncation)]
        let step = (1.0 / (CROSSFADE_S * sr.max(1.0))) as f32;
        let g = s.gain();
        let (rl, rr): (&[f32], &[f32]) = match &self.track {
            Some(t) => (&t.left, &t.right),
            None => (&[], &[]),
        };
        let len = rl.len().min(rr.len());
        // The loop, when one is set inside the track.
        let (ls, le) = (
            usize::try_from(s.loop_start.load(Ordering::Relaxed)).unwrap_or(0),
            usize::try_from(s.loop_end.load(Ordering::Relaxed)).unwrap_or(0),
        );
        let (ls, le) = if le > ls && ls < len {
            (ls, le.min(len))
        } else {
            (0, len)
        };
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            self.mix = if target > self.mix {
                (self.mix + step).min(target)
            } else {
                (self.mix - step).max(target)
            };
            let (x, y) = if playing && len > 0 {
                let i = if self.pos < ls || self.pos >= le {
                    ls
                } else {
                    self.pos
                };
                self.pos = if i + 1 >= le { ls } else { i + 1 };
                (rl[i] * g, rr[i] * g)
            } else {
                (0.0, 0.0)
            };
            *a += self.mix * (x - *a);
            *b += self.mix * (y - *b);
        }
        s.position.store(self.pos as u64, Ordering::Relaxed);
    }
}

/// One panel at a time.
static PANEL_OPEN: AtomicBool = AtomicBool::new(false);

/// Asks the user for an audio file with the system's open panel; `then`
/// gets the path when one is chosen. The panel opens on the main queue
/// once the editor's frame is over (never inside the click, never as a
/// nested modal loop: in the AU hosting service such a panel gets no
/// clicks), and answers through a completion handler.
pub fn choose_audio_file(then: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
    #[cfg(target_os = "macos")]
    {
        use std::cell::Cell;

        use block2::RcBlock;
        use dispatch2::DispatchQueue;
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
        use objc2_foundation::NSString;

        if PANEL_OPEN.swap(true, Ordering::AcqRel) {
            return;
        }
        DispatchQueue::main().exec_async(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                PANEL_OPEN.store(false, Ordering::Release);
                return;
            };
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(false);
            panel.setMessage(Some(&NSString::from_str(
                "Reference track (WAV, AIFF, FLAC, MP3, M4A)",
            )));
            let then = Cell::new(Some(then));
            let chosen = Cell::new(Some(panel.clone()));
            let handler = RcBlock::new(move |response: NSModalResponse| {
                let (Some(then), Some(panel)) = (then.take(), chosen.take()) else {
                    return;
                };
                PANEL_OPEN.store(false, Ordering::Release);
                if response != NSModalResponseOK {
                    return;
                }
                match panel.URL() {
                    Some(url) => {
                        // Sandboxed hosts hand a security-scoped URL; the
                        // file is read once, on the loading thread, and the
                        // access lasts the instance's life.
                        let _ = unsafe { url.startAccessingSecurityScopedResource() };
                        match url.path() {
                            Some(p) => then(Ok(PathBuf::from(p.to_string()))),
                            None => then(Err("the chosen item is not a file".into())),
                        }
                    }
                    None => then(Err("no file chosen".into())),
                }
            });
            panel.beginWithCompletionHandler(&handler);
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = then;
        PANEL_OPEN.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(dir: &Path, rate: u32, secs: f64, amp: f32) -> PathBuf {
        let path = dir.join(format!("ref-{rate}.wav"));
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (secs * f64::from(rate)) as usize;
        for i in 0..n {
            #[allow(clippy::cast_precision_loss)]
            let x = amp * (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin();
            w.write_sample(x).unwrap();
            w.write_sample(x).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("sonder-ref-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn load_converts_rate_and_measures() {
        let s = RefShared::default();
        let t = s
            .load_now(&wav(&dir(), 44_100, 3.0, 0.5), 48_000.0)
            .unwrap();
        assert!((t.rate - 48_000.0).abs() < 1e-9);
        assert!(
            (t.left.len() as f64 - 144_000.0).abs() < 50.0,
            "{}",
            t.left.len()
        );
        assert!((t.summary.file_rate - 44_100.0).abs() < 1e-9);
        assert!((t.summary.duration_s - 3.0).abs() < 1e-3);
        assert!(t.summary.integrated_lufs.is_some_and(f64::is_finite));
        assert!(matches!(s.status(), RefStatus::Idle));
        assert!(s.current().is_some());
        let bad = s.load_now(Path::new("/nonexistent.wav"), 48_000.0);
        assert!(bad.is_err());
        assert!(matches!(s.status(), RefStatus::Failed(_)));
    }

    #[test]
    fn player_crossfades_to_reference_and_back() {
        let sr = 48_000.0;
        let s = RefShared::default();
        s.load_now(&wav(&dir(), 48_000, 1.0, 0.5), sr).unwrap();
        let mut p = RefPlayer::default();
        let block = |p: &mut RefPlayer, playing| {
            let (mut l, mut r) = (vec![0.1f32; 512], vec![0.1f32; 512]);
            p.process(&s, &mut l, &mut r, playing, sr);
            (l, r)
        };
        // Not listening: the mix passes untouched.
        let (l, _) = block(&mut p, true);
        assert!(l.iter().all(|&x| x == 0.1));
        s.set_listening(true);
        s.set_gain_db(-6.0);
        for _ in 0..4 {
            block(&mut p, true);
        }
        // After the crossfade the output is the reference at the gain.
        let (l, r) = block(&mut p, true);
        let peak = l.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!((peak - 0.5 * 10f32.powf(-0.3)).abs() < 0.02, "{peak}");
        assert_eq!(l, r);
        // Transport stopped: silence, not the mix.
        let (l, _) = block(&mut p, false);
        assert!(l.iter().all(|&x| x == 0.0));
        s.set_listening(false);
        for _ in 0..4 {
            block(&mut p, true);
        }
        let (l, _) = block(&mut p, true);
        assert!(l.iter().all(|&x| x == 0.1));
        // Unloading while listening falls back to the mix too.
        s.set_listening(true);
        s.unload();
        assert!(!s.listening());
        for _ in 0..4 {
            block(&mut p, true);
        }
        assert!(block(&mut p, true).0.iter().all(|&x| x == 0.1));
    }
}
