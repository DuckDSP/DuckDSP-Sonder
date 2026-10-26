//! Axes of the EQ graph: logarithmic frequency, linear gain, and how
//! values are written. Pure functions, unit tested.

use egui::{Rect, pos2};

pub const FREQ_MIN: f64 = 20.0;
pub const FREQ_MAX: f64 = 20_000.0;
/// Gain range shown on the graph: the band gain range (±18 dB) plus room
/// for the sum of several bands.
pub const GAIN_RANGE_DB: f64 = 24.0;

/// Frequencies with a vertical grid line. Labelled ones are listed in
/// [`FREQ_LABELS`].
pub const FREQ_GRID: [f64; 28] = [
    20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0, 200.0, 300.0, 400.0, 500.0, 600.0,
    700.0, 800.0, 900.0, 1_000.0, 2_000.0, 3_000.0, 4_000.0, 5_000.0, 6_000.0, 7_000.0, 8_000.0,
    9_000.0, 10_000.0, 20_000.0,
];
/// Labelled frequencies: 1-2-5 per decade, as on hardware EQs.
pub const FREQ_LABELS: [f64; 10] = [
    20.0, 50.0, 100.0, 200.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0, 20_000.0,
];
/// Labelled gains, in dB.
pub const GAIN_LABELS: [f64; 9] = [-24.0, -18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0, 24.0];

/// Position of `freq` across the graph, 0 at 20 Hz and 1 at 20 kHz.
#[must_use]
pub fn freq_to_unit(freq: f64) -> f64 {
    (freq.clamp(FREQ_MIN, FREQ_MAX) / FREQ_MIN).ln() / (FREQ_MAX / FREQ_MIN).ln()
}

/// Inverse of [`freq_to_unit`], clamped to the graph.
#[must_use]
pub fn unit_to_freq(u: f64) -> f64 {
    FREQ_MIN * (FREQ_MAX / FREQ_MIN).powf(u.clamp(0.0, 1.0))
}

/// Mapping between a screen rectangle and (frequency, gain).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphMap {
    pub rect: Rect,
}

impl GraphMap {
    #[must_use]
    pub fn x(&self, freq: f64) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let u = freq_to_unit(freq) as f32;
        self.rect.left() + u * self.rect.width()
    }

    #[must_use]
    pub fn y(&self, gain_db: f64) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let u = ((gain_db / GAIN_RANGE_DB).clamp(-1.0, 1.0) * 0.5 + 0.5) as f32;
        self.rect.bottom() - u * self.rect.height()
    }

    #[must_use]
    pub fn pos(&self, freq: f64, gain_db: f64) -> egui::Pos2 {
        pos2(self.x(freq), self.y(gain_db))
    }

    #[must_use]
    pub fn freq_at(&self, x: f32) -> f64 {
        unit_to_freq(f64::from((x - self.rect.left()) / self.rect.width()))
    }

    #[must_use]
    pub fn gain_at(&self, y: f32) -> f64 {
        let u = f64::from((self.rect.bottom() - y) / self.rect.height());
        ((u - 0.5) * 2.0 * GAIN_RANGE_DB).clamp(-GAIN_RANGE_DB, GAIN_RANGE_DB)
    }
}

/// "60 Hz", "632 Hz", "1.25 kHz", "10 kHz", "20 kHz".
#[must_use]
pub fn format_hz(freq: f64) -> String {
    if freq >= 9_995.0 {
        format!("{:.1} kHz", freq / 1000.0).replace(".0 kHz", " kHz")
    } else if freq >= 999.5 {
        let s = format!("{:.2}", freq / 1000.0);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        format!("{s} kHz")
    } else {
        format!("{freq:.0} Hz")
    }
}

/// A parameter value, precise enough to show any offset a drag can
/// leave: "80 Hz", "80.3 Hz", "1.003 kHz", "12.35 kHz". `format_hz` would
/// show 80.3 Hz as "80 Hz", which hid a mistyped value during the É8
/// null test.
#[must_use]
pub fn format_hz_value(freq: f64) -> String {
    let trim = |s: String| s.trim_end_matches('0').trim_end_matches('.').to_owned();
    if freq >= 9_995.0 {
        format!("{} kHz", trim(format!("{:.2}", freq / 1000.0)))
    } else if freq >= 999.95 {
        format!("{} kHz", trim(format!("{:.3}", freq / 1000.0)))
    } else {
        format!("{} Hz", trim(format!("{freq:.1}")))
    }
}

/// Short axis label: "20", "500", "1k", "20k".
#[must_use]
pub fn axis_label(freq: f64) -> String {
    if freq >= 1_000.0 {
        format!("{:.0}k", freq / 1000.0)
    } else {
        format!("{freq:.0}")
    }
}

/// Parse a frequency typed by the user: "1000", "1k", "1.5 kHz",
/// "2,5k", "60 hz". A comma or dot followed by exactly three digits and
/// no "k" is a thousands separator ("2,500" and "2.500" are 2500 Hz),
/// as in French and English number writing. `None` if it is not a
/// number.
#[must_use]
pub fn parse_hz(text: &str) -> Option<f64> {
    let t = text.trim().to_lowercase();
    let t = t.trim_end_matches("hz").trim();
    let (num, mult) = match t.strip_suffix('k') {
        Some(n) => (n.trim(), 1000.0),
        None => (t, 1.0),
    };
    let num = match num.split_once([',', '.']) {
        Some((int, frac))
            if mult == 1.0
                && !int.is_empty()
                && frac.len() == 3
                && frac.bytes().all(|b| b.is_ascii_digit()) =>
        {
            format!("{int}{frac}")
        }
        _ => num.replace(',', "."),
    };
    let v: f64 = num.parse().ok()?;
    v.is_finite().then_some(v * mult)
}
