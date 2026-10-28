//! Master export (ADR 0005 É8): TPDF dither at the theoretical level,
//! flat, unrelated to the signal, reproducible; float export untouched.

use mastering_renderer::export::{DITHER_SEED, ExportFormat, dithered, write_master};
use mastering_renderer::signal::{SignalKind, generate};
use mastering_renderer::{StereoAudio, read_wav};

const SR: f64 = 48_000.0;

fn error_lsb(x: &StereoAudio, bits: u16) -> (Vec<f64>, Vec<f64>) {
    let q = f64::from(1u32 << (bits - 1));
    let ints = dithered(x, bits, DITHER_SEED);
    let src: Vec<f64> = (0..x.frames())
        .flat_map(|i| [f64::from(x.left[i]), f64::from(x.right[i])])
        .collect();
    let err = ints
        .iter()
        .zip(&src)
        .map(|(&i, &s)| f64::from(i) - s * q)
        .collect();
    (err, src)
}

fn rms(v: &[f64]) -> f64 {
    (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt()
}

#[test]
fn the_dither_noise_is_the_theoretical_half_lsb_rms() {
    // Rounding (1/12) plus TPDF (2/12): 1/4 LSB², 0.5 LSB RMS, -6.02 dB.
    for bits in [16, 24] {
        for audio in [
            generate(SignalKind::Sine { freq_hz: 997.0 }, SR, 480_000, -20.0),
            StereoAudio {
                left: vec![0.0; 480_000],
                right: vec![0.0; 480_000],
            },
        ] {
            let (err, _) = error_lsb(&audio, bits);
            let db = 20.0 * (rms(&err) / 0.5).log10();
            assert!(db.abs() < 0.1, "{bits} bits: {db:+.3} dB from 0.5 LSB");
        }
    }
}

#[test]
fn the_dither_is_flat_and_unrelated_to_the_signal() {
    let audio = generate(SignalKind::Sine { freq_hz: 997.0 }, SR, 1 << 19, -20.0);
    let (err, src) = error_lsb(&audio, 16);
    // Correlation with the signal.
    let c = err.iter().zip(&src).map(|(e, s)| e * s).sum::<f64>()
        / (rms(&err) * rms(&src) * err.len() as f64);
    assert!(c.abs() < 0.01, "correlation {c}");
    // Flat: the first difference of white noise has twice its power;
    // lag-1 autocorrelation near 0.
    let ac =
        err.windows(3).map(|w| w[0] * w[2]).sum::<f64>() / (err.len() as f64 * rms(&err).powi(2));
    assert!(ac.abs() < 0.01, "same-channel lag-1 autocorrelation {ac}");
    // Low half against high half of the spectrum: a 2-tap sum and
    // difference split it; for white noise both carry the same power.
    let left: Vec<f64> = err.iter().step_by(2).copied().collect();
    let lo: Vec<f64> = left.windows(2).map(|w| w[0] + w[1]).collect();
    let hi: Vec<f64> = left.windows(2).map(|w| w[0] - w[1]).collect();
    let tilt = 20.0 * (rms(&lo) / rms(&hi)).log10();
    assert!(tilt.abs() < 0.1, "tilt {tilt:+.3} dB");
}

#[test]
fn exports_are_reproducible_and_float_is_untouched() {
    let dir = std::env::temp_dir().join(format!("sonder-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let audio = generate(SignalKind::Noise, SR, 48_000, -3.0);
    for (f, bits) in [(ExportFormat::Pcm16, 16), (ExportFormat::Pcm24, 24)] {
        let a = dir.join(format!("a{bits}.wav"));
        let b = dir.join(format!("b{bits}.wav"));
        write_master(&a, &audio, 48_000, f).unwrap();
        write_master(&b, &audio, 48_000, f).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
        let r = hound::WavReader::open(&a).unwrap();
        assert_eq!(r.spec().bits_per_sample, bits);
        let (back, sr) = read_wav(&a).unwrap();
        assert_eq!(sr, SR);
        let lsb = 1.0 / f64::from(1u32 << (bits - 1));
        for (x, y) in audio.left.iter().zip(&back.left) {
            assert!((f64::from(*x) - f64::from(*y)).abs() <= 1.6 * lsb);
        }
    }
    let p = dir.join("f.wav");
    write_master(&p, &audio, 48_000, ExportFormat::Float32).unwrap();
    assert_eq!(read_wav(&p).unwrap().0, audio);
}
