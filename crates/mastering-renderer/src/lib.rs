//! Offline rendering (ADR 0002 §3.4).
//!
//! The renderer drives the same `Engine` as the plugin, through the same
//! entry point (`set_param`), and splits blocks at automation points the
//! way the plugin adapter does. That is what makes an offline render and
//! a host render of the same settings comparable sample for sample.

use std::fmt;
use std::path::Path;

pub mod compare;
pub mod export;
pub mod signal;

pub use mastering_analysis::full::AnalysisReport;
pub use mastering_analysis::report::Report;
use mastering_dsp::denormal::ScopedFlushToZero;
use mastering_engine::Engine;
use mastering_protocol::{EngineState, ParamId};

/// Two equal-length channels of f32 samples.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StereoAudio {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl StereoAudio {
    #[must_use]
    pub fn frames(&self) -> usize {
        self.left.len().min(self.right.len())
    }
}

/// A parameter change at a given frame (plain value).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutomationPoint {
    pub frame: u64,
    pub id: ParamId,
    pub plain: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    /// Largest block handed to the engine. Blocks are also cut at every
    /// automation point. 0 is treated as 1.
    pub block_size: usize,
    /// Changes applied in frame order; points at the same frame apply in
    /// the order given.
    pub automation: Vec<AutomationPoint>,
    /// Compensate the engine latency, as a host does: the input is
    /// followed by that many frames of silence and as many frames are
    /// dropped from the start of the output, so output frame `i` lines up
    /// with input frame `i`. Automation frames stay input frames. True by
    /// default; false returns the output as the engine produces it.
    pub compensate_latency: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            block_size: 512,
            automation: Vec::new(),
            compensate_latency: true,
        }
    }
}

/// Render `input` through a fresh engine set to `state` (snapped, no
/// ramp), applying `opts.automation`. The output has as many frames as
/// the input.
#[must_use]
pub fn render(
    input: &StereoAudio,
    sample_rate: f64,
    state: &EngineState,
    opts: &RenderOptions,
) -> StereoAudio {
    let _ftz = ScopedFlushToZero::new();
    let block = opts.block_size.max(1);
    let mut engine = Engine::new();
    engine.prepare(sample_rate, block);
    engine.apply_state(state, true);

    let frames = input.frames();
    let latency = if opts.compensate_latency {
        engine.latency_samples() as usize
    } else {
        0
    };
    let n = frames + latency;
    let padded = |x: &[f32]| -> Vec<f32> {
        let mut v = Vec::with_capacity(n);
        v.extend_from_slice(&x[..frames]);
        v.resize(n, 0.0);
        v
    };
    let mut out = StereoAudio {
        left: padded(&input.left),
        right: padded(&input.right),
    };
    let mut points = opts.automation.clone();
    points.sort_by_key(|p| p.frame); // stable: same-frame order kept
    let mut next = points.iter().peekable();

    let mut pos = 0usize;
    while pos < n {
        while let Some(p) = next.next_if(|p| p.frame <= pos as u64) {
            engine.set_param(p.id, p.plain);
        }
        let until_point = next
            .peek()
            .map_or(n, |p| usize::try_from(p.frame).unwrap_or(usize::MAX));
        let end = (pos + block).min(n).min(until_point);
        engine.process(&mut out.left[pos..end], &mut out.right[pos..end]);
        pos = end;
    }
    out.left.drain(..latency);
    out.right.drain(..latency);
    out
}

/// Measurement report of `audio` (ADR 0004 §3.3): the plugin's meters,
/// run over the whole signal.
#[must_use]
pub fn measure(audio: &StereoAudio, sample_rate: f64) -> Report {
    mastering_analysis::measure(&audio.left, &audio.right, sample_rate)
}

/// Whole-file analysis of `audio` (ADR 0005 É3): the measurement report
/// plus spectrum, bands, stereo image and sections. A mono file comes in
/// with the same samples on both sides, so it is analyzed as it plays on
/// a stereo bus.
#[must_use]
pub fn analyze(audio: &StereoAudio, sample_rate: f64) -> AnalysisReport {
    mastering_analysis::analyze(&audio.left, &audio.right, sample_rate)
}

/// Report of a file read with [`read_wav_channels`]: a mono file
/// (`channels == 1`) is measured as one channel, as BS.1770 does, unless
/// `dual_mono` asks for it as it plays on a stereo bus (3 LU louder).
#[must_use]
pub fn measure_file(
    audio: &StereoAudio,
    sample_rate: f64,
    channels: u16,
    dual_mono: bool,
) -> Report {
    if channels == 1 && !dual_mono {
        mastering_analysis::measure_mono(&audio.left, sample_rate)
    } else {
        measure(audio, sample_rate)
    }
}

#[derive(Debug)]
pub enum RenderError {
    Wav(hound::Error),
    TooManyChannels(u16),
    UnsupportedFormat(String),
    /// A sample rate of 0 Hz: unusable, and hound panics writing it.
    InvalidSampleRate,
    Io(std::io::Error),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wav(e) => write!(f, "WAV: {e}"),
            Self::TooManyChannels(c) => {
                write!(f, "{c} channels: only mono and stereo are supported")
            }
            Self::UnsupportedFormat(s) => write!(f, "unsupported WAV format: {s}"),
            Self::InvalidSampleRate => write!(f, "invalid sample rate: 0 Hz"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<hound::Error> for RenderError {
    fn from(e: hound::Error) -> Self {
        Self::Wav(e)
    }
}

/// Read a mono or stereo WAV (PCM 8–32 bits or float 32). Mono is
/// duplicated to both channels. Returns the audio and its sample rate.
///
/// # Errors
/// I/O or format errors, more than two channels.
pub fn read_wav(path: impl AsRef<Path>) -> Result<(StereoAudio, f64), RenderError> {
    read_wav_channels(path).map(|(audio, sr, _)| (audio, sr))
}

/// [`read_wav`], plus the file's channel count (1 or 2).
///
/// # Errors
/// As [`read_wav`].
pub fn read_wav_channels(path: impl AsRef<Path>) -> Result<(StereoAudio, f64, u16), RenderError> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.channels == 0 || spec.channels > 2 {
        return Err(RenderError::TooManyChannels(spec.channels));
    }
    if spec.sample_rate == 0 {
        return Err(RenderError::InvalidSampleRate);
    }
    let samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => reader.samples::<f32>().collect::<Result<_, _>>()?,
        (hound::SampleFormat::Int, bits @ 8..=32) => {
            let scale = 1.0 / f64::from(1u32 << (bits - 1));
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| (f64::from(v) * scale) as f32))
                .collect::<Result<_, _>>()?
        }
        (fmt, bits) => {
            return Err(RenderError::UnsupportedFormat(format!(
                "{fmt:?} {bits} bits"
            )));
        }
    };
    let audio = if spec.channels == 1 {
        StereoAudio {
            left: samples.clone(),
            right: samples,
        }
    } else {
        StereoAudio {
            left: samples.iter().step_by(2).copied().collect(),
            right: samples.iter().skip(1).step_by(2).copied().collect(),
        }
    };
    Ok((audio, f64::from(spec.sample_rate), spec.channels))
}

/// Write a stereo float 32-bit WAV. No dithering (phase 1: float only).
///
/// The file is written next to `path` under a temporary name, then
/// renamed over it: a failed or interrupted render never leaves a partial
/// file at `path`, and an existing file there stays intact until the new
/// one is complete.
///
/// # Errors
/// I/O errors, or a sample rate of 0.
pub fn write_wav_f32(
    path: impl AsRef<Path>,
    audio: &StereoAudio,
    sample_rate: u32,
) -> Result<(), RenderError> {
    if sample_rate == 0 {
        return Err(RenderError::InvalidSampleRate);
    }
    let path = path.as_ref();
    let tmp = temp_path(path);
    let result = write_wav_to(&tmp, audio, sample_rate)
        .and_then(|()| std::fs::rename(&tmp, path).map_err(RenderError::Io));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Hidden sibling of `path`, unique to this process, so the rename stays
/// on one file system.
pub(crate) fn temp_path(path: &Path) -> std::path::PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| "out.wav".into(), |n| n.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

fn write_wav_to(path: &Path, audio: &StereoAudio, sample_rate: u32) -> Result<(), RenderError> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for i in 0..audio.frames() {
        w.write_sample(audio.left[i])?;
        w.write_sample(audio.right[i])?;
    }
    w.finalize()?;
    Ok(())
}
