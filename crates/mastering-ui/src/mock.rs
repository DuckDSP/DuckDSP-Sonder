//! Design mock of the phase 2 editor (ADR 0004, É9).
//!
//! The target layout at its base size of 1100 × 660 points: header,
//! module chain, the editor of the selected module (EQ, compressor or
//! limiter) and the meter column. Everything is drawn with the
//! [`theme`](crate::theme) tokens over fixed, made-up data, so the
//! captures can be reviewed before the panels exist (É10). The drawing
//! helpers here (knob, chips, meter bar, history plots, transfer curve)
//! are the ones É10 wires to the parameters and the analysis.
//!
//! Direction (Vincent, 27/10): FabFilter-like, airy, the graph first,
//! refined controls; one accent per module carried through its card,
//! its curves and its knobs.

use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use mastering_protocol::{EQ_BAND_COUNT, EqBand, FilterType, Slope};

use crate::paint::*;
use crate::scale::{self, GraphMap};
use crate::theme::{color, radius, size, space};

/// Base layout size, in points.
pub const MOCK_W: f32 = 1100.0;
pub const MOCK_H: f32 = 660.0;

const HEADER_H: f32 = 60.0;
const CHAIN_H: f32 = 64.0;
const METERS_W: f32 = 236.0;

/// The module shown in the editor area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockPage {
    Eq,
    Compressor,
    Limiter,
}

impl MockPage {
    pub const ALL: [Self; 3] = [Self::Eq, Self::Compressor, Self::Limiter];

    /// File-name friendly name.
    #[must_use]
    pub fn slug(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Compressor => "compressor",
            Self::Limiter => "limiter",
        }
    }
}

/// Main areas of the layout, for a window of `full`.
#[derive(Debug, Clone, Copy)]
pub struct MockLayout {
    pub header: Rect,
    pub chain: Rect,
    pub editor: Rect,
    pub meters: Rect,
}

impl MockLayout {
    #[must_use]
    pub fn new(full: Rect) -> Self {
        let header = Rect::from_min_size(full.min, vec2(full.width(), HEADER_H));
        let chain = Rect::from_min_size(
            pos2(full.left(), header.bottom()),
            vec2(full.width(), CHAIN_H),
        );
        let body = Rect::from_min_max(pos2(full.left(), chain.bottom()), full.max).shrink(space::L);
        let meters = Rect::from_min_max(pos2(body.right() - METERS_W, body.top()), body.max);
        let editor = Rect::from_min_max(body.min, pos2(meters.left() - space::L, body.bottom()));
        Self {
            header,
            chain,
            editor,
            meters,
        }
    }
}

/// Draw the whole mock into `ui`, which should be `MOCK_W × MOCK_H`
/// points (or the same size scaled by `zoom`, shown in the header).
pub fn draw_mock(ui: &mut egui::Ui, page: MockPage, zoom: f32) {
    let full = ui.max_rect();
    let p = ui.painter().clone();
    gradient_v(&p, full, color::BG, Color32::from_rgb(0x07, 0x0B, 0x11));
    let l = MockLayout::new(full);
    header(&p, l.header, zoom);
    chain(&p, l.chain, page);
    panel(&p, l.editor);
    match page {
        MockPage::Eq => eq_editor(&p, l.editor),
        MockPage::Compressor => comp_editor(&p, l.editor),
        MockPage::Limiter => limiter_editor(&p, l.editor),
    }
    meters(&p, l.meters);
}

/// History columns and their duration.
const HISTORY: usize = 420;
const HISTORY_S: f32 = 6.0;

/// Short-term peak level of a made-up mix, in dBFS, at time `t`
/// seconds: kick every 0.5 s, snare on the off-beat, a slow swell and
/// some column-to-column variation.
fn program_db(t: f32) -> f32 {
    let beat = t.rem_euclid(0.5);
    let kick = 15.0 * (-beat / 0.09).exp();
    let off = (t + 0.25).rem_euclid(0.5);
    let snare = if (t + 0.25).rem_euclid(1.0) < 0.5 {
        12.0 * (-off / 0.06).exp()
    } else {
        6.0 * (-off / 0.03).exp()
    };
    let swell = 2.0 * (t * 0.9).sin();
    let grain = 1.5 * ((t * 1_000.0).sin() * 43_758.545).fract();
    -24.0 + kick.max(snare) + swell + grain
}

/// Compressor static curve with a soft knee (dB in → dB out).
fn comp_curve(x: f32, threshold: f32, ratio: f32, knee: f32) -> f32 {
    let over = x - threshold;
    if 2.0 * over < -knee {
        x
    } else if 2.0 * over > knee {
        threshold + over / ratio
    } else {
        let k = over + knee / 2.0;
        x + (1.0 / ratio - 1.0) * k * k / (2.0 * knee)
    }
}

const COMP_THRESHOLD: f32 = -18.0;
const COMP_RATIO: f32 = 2.0;
const COMP_KNEE: f32 = 6.0;
const COMP_MAKEUP: f32 = 2.0;

/// Input level and gain reduction (dB, ≤ 0) per history column.
fn comp_history() -> Vec<(f32, f32)> {
    let dt = HISTORY_S / HISTORY as f32;
    let (att, rel) = ((-dt / 0.010).exp(), (-dt / 0.150).exp());
    let mut gr = 0.0_f32;
    (0..HISTORY)
        .map(|i| {
            let x = program_db(i as f32 * dt);
            let target = comp_curve(x, COMP_THRESHOLD, COMP_RATIO, COMP_KNEE) - x;
            let k = if target < gr { att } else { rel };
            gr = target + (gr - target) * k;
            (x, gr)
        })
        .collect()
}

const LIMIT_INPUT: f32 = 12.0;
const LIMIT_CEILING: f32 = -1.0;

/// Limiter input peak level and gain reduction per history column.
fn limiter_history() -> Vec<(f32, f32)> {
    let dt = HISTORY_S / HISTORY as f32;
    let rel = (-dt / 0.100).exp();
    let mut gr = 0.0_f32;
    (0..HISTORY)
        .map(|i| {
            let x = program_db(i as f32 * dt) + LIMIT_INPUT;
            let need = (LIMIT_CEILING - x).min(0.0);
            gr = if need < gr {
                need
            } else {
                need + (gr - need) * rel
            };
            (x, gr)
        })
        .collect()
}

// --- Header and chain ---------------------------------------------------------

fn header(p: &Painter, r: Rect, zoom: f32) {
    let y = r.center().y;
    let w = spaced(
        p,
        pos2(r.left() + space::XL, y),
        "SONDER",
        22.0,
        7.0,
        color::TEXT,
    );
    text(
        p,
        pos2(w.right() + space::L, y + 1.0),
        Align2::LEFT_CENTER,
        "DuckDSP",
        size::BODY,
        color::TEXT_FAINT,
    );

    // Preset browser.
    let preset = Rect::from_center_size(pos2(r.center().x - 110.0, y), vec2(260.0, 34.0));
    rounded(p, preset, radius::CONTROL, color::WELL, color::BORDER);
    for (x, s) in [(preset.left() + 18.0, "‹"), (preset.right() - 18.0, "›")] {
        text(
            p,
            pos2(x, y - 1.0),
            Align2::CENTER_CENTER,
            s,
            20.0,
            color::TEXT_DIM,
        );
    }
    text(
        p,
        preset.center(),
        Align2::CENTER_CENTER,
        "Master · Warm & Loud",
        15.0,
        color::TEXT,
    );
    let h = 34.0;
    let ab = Rect::from_min_size(pos2(preset.right() + space::M, y - h / 2.0), vec2(76.0, h));
    segmented(p, ab, &["A", "B"], 0, color::EQ);
    let mut x = ab.right() + space::S;
    for (label, w) in [("A→B", 52.0), ("Undo", 56.0), ("Redo", 56.0)] {
        let b = Rect::from_min_size(pos2(x, y - h / 2.0), vec2(w, h));
        pill(p, b, label, false, color::EQ);
        x = b.right() + space::S;
    }
    let zoom_r = Rect::from_min_size(
        pos2(r.right() - space::XL - 84.0, y - h / 2.0),
        vec2(84.0, h),
    );
    rounded(p, zoom_r, radius::CONTROL, color::RAISED, color::BORDER);
    text(
        p,
        pos2(zoom_r.left() + space::M, y),
        Align2::LEFT_CENTER,
        &format!("{:.0} %", zoom * 100.0),
        size::BODY,
        color::TEXT,
    );
    chevron(p, pos2(zoom_r.right() - space::M - 4.0, y), color::TEXT_DIM);
    let bypass = Rect::from_min_size(
        pos2(zoom_r.left() - space::S - 86.0, y - h / 2.0),
        vec2(86.0, h),
    );
    pill(p, bypass, "Bypass", false, color::METER_OVER);
}

fn gear(p: &Painter, c: Pos2, col: Color32) {
    for k in 0..8 {
        let a = std::f32::consts::TAU * k as f32 / 8.0;
        let d = vec2(a.cos(), a.sin());
        p.line_segment([c + d * 6.5, c + d * 9.0], Stroke::new(3.0_f32, col));
    }
    p.circle_stroke(c, 6.0, Stroke::new(2.2_f32, col));
}

fn chain(p: &Painter, r: Rect, page: MockPage) {
    let y = r.center().y;
    let cards = [
        (MockPage::Eq, "EQ", "5 of 8 bands", color::EQ),
        (
            MockPage::Compressor,
            "COMPRESSOR",
            "GR −2.4 dB",
            color::COMP,
        ),
        (MockPage::Limiter, "LIMITER", "GR −3.1 dB", color::LIMITER),
    ];
    let mut x = r.left() + space::XL;
    text(
        p,
        pos2(x, y),
        Align2::LEFT_CENTER,
        "IN",
        size::BODY,
        color::TEXT_DIM,
    );
    x += 30.0;
    for (i, (id, name, sub, accent)) in cards.into_iter().enumerate() {
        let card = Rect::from_min_size(pos2(x, y - 24.0), vec2(232.0, 48.0));
        let selected = id == page;
        let rad = CornerRadius::same(radius::CONTROL + 2);
        if selected {
            gradient_v(
                p,
                card.shrink(1.0),
                accent.gamma_multiply(0.16),
                accent.gamma_multiply(0.04),
            );
            p.rect_stroke(
                card,
                rad,
                Stroke::new(1.5_f32, accent),
                egui::StrokeKind::Inside,
            );
        } else {
            p.rect(
                card,
                rad,
                color::PANEL,
                Stroke::new(1.0_f32, color::BORDER),
                egui::StrokeKind::Inside,
            );
        }
        p.rect_filled(
            Rect::from_min_size(card.min + vec2(1.0, 1.0), vec2(4.0, card.height() - 2.0)),
            CornerRadius {
                nw: radius::CONTROL + 1,
                sw: radius::CONTROL + 1,
                ne: 0,
                se: 0,
            },
            accent,
        );
        power(p, pos2(card.left() + 26.0, y), true, accent);
        text(
            p,
            pos2(card.left() + 46.0, y - 8.0),
            Align2::LEFT_CENTER,
            name,
            size::BODY,
            if selected {
                color::TEXT
            } else {
                color::TEXT_DIM
            },
        );
        value(
            p,
            pos2(card.left() + 46.0, y + 10.0),
            Align2::LEFT_CENTER,
            sub,
            size::CAPTION,
            color::TEXT_FAINT,
        );
        if id == MockPage::Limiter {
            text(
                p,
                pos2(card.right() - 14.0, y),
                Align2::RIGHT_CENTER,
                "fixed",
                size::LABEL,
                color::TEXT_FAINT,
            );
        } else {
            // Drag handle: EQ and compressor swap places.
            for row in 0..3 {
                for col in 0..2 {
                    p.circle_filled(
                        pos2(
                            card.right() - 20.0 + col as f32 * 5.0,
                            y - 5.0 + row as f32 * 5.0,
                        ),
                        1.4,
                        color::TEXT_FAINT,
                    );
                }
            }
        }
        x = card.right();
        if i < 2 {
            text(
                p,
                pos2(x + 14.0, y - 1.0),
                Align2::CENTER_CENTER,
                "›",
                20.0,
                color::TEXT_FAINT,
            );
            x += 28.0;
        }
    }
    text(
        p,
        pos2(x + space::L, y),
        Align2::LEFT_CENTER,
        "OUT",
        size::BODY,
        color::TEXT_DIM,
    );
    gear(p, pos2(r.right() - space::XL - 9.0, y), color::TEXT_DIM);
    value(
        p,
        pos2(r.right() - space::XL - 34.0, y),
        Align2::RIGHT_CENTER,
        "48 kHz · Latency 2.0 ms",
        size::LABEL,
        color::TEXT_FAINT,
    );
}

// --- EQ ---------------------------------------------------------------------------

/// Band colours, distinct from one another on the dark plot.
pub const BAND_COLORS: [Color32; EQ_BAND_COUNT] = [
    Color32::from_rgb(0xF2, 0x4E, 0x6E),
    Color32::from_rgb(0xF5, 0xB0, 0x2E),
    Color32::from_rgb(0x4C, 0xD1, 0x6A),
    Color32::from_rgb(0x3D, 0xA9, 0xFF),
    Color32::from_rgb(0xB0, 0x6C, 0xFF),
    Color32::from_rgb(0x2E, 0xD3, 0xC4),
    Color32::from_rgb(0xFF, 0x7A, 0x45),
    Color32::from_rgb(0xE8, 0x6B, 0xD0),
];

fn mock_bands() -> [EqBand; EQ_BAND_COUNT] {
    let band = |kind, freq_hz, gain_db, q, slope| EqBand {
        enabled: true,
        kind,
        freq_hz,
        gain_db,
        q,
        slope,
        channel: mastering_protocol::EqChannel::Stereo,
    };
    let off = EqBand {
        enabled: false,
        ..band(FilterType::Bell, 1000.0, 0.0, 1.0, Slope::Db12)
    };
    [
        band(FilterType::HighPass, 30.0, 0.0, 0.71, Slope::Db12),
        band(FilterType::LowShelf, 160.0, 2.5, 0.71, Slope::Db12),
        band(FilterType::Bell, 600.0, -3.0, 1.2, Slope::Db12),
        band(FilterType::Bell, 3_800.0, 4.0, 0.9, Slope::Db12),
        band(FilterType::HighShelf, 13_000.0, -0.5, 0.71, Slope::Db12),
        off,
        off,
        off,
    ]
}

/// Long-term spectrum of a made-up mix, in dBFS, with some texture.
pub(crate) fn mock_spectrum_db(f: f64) -> f64 {
    let oct = (f / 1000.0).log2();
    let low = -7.0 * (-(f / 70.0).ln().powi(2) / 0.9).exp();
    let roll = if f < 30.0 {
        18.0 * (30.0 / f).log2()
    } else {
        0.0
    };
    let ripple = 1.6 * (oct * 5.1).sin() + 0.9 * (oct * 11.7 + 1.0).sin();
    let grain = 2.2 * ((f * 0.731).sin() * 43_758.545).fract() * (1.0 + oct.max(0.0) * 0.3);
    let top = if f > 16_000.0 {
        30.0 * (f / 16_000.0).log2()
    } else {
        0.0
    };
    -54.0 - 3.6 * oct - low - roll + ripple - grain - top
}

fn eq_editor(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "EQUALIZER", color::EQ);
    let m = more(p, pos2(r.right() - space::L, ty));
    let d = dropdown(p, pos2(m.left() - space::S, ty), Some("Range"), "±24 dB");
    dropdown(
        p,
        pos2(d.left() - space::S, ty),
        Some("Analyzer"),
        "Pre + Post",
    );

    let detail_h = 84.0;
    let pills_h = 38.0;
    let gutter = 34.0;
    let plot = Rect::from_min_max(
        pos2(r.left() + space::L + gutter, ty + 28.0),
        pos2(
            r.right() - space::L,
            r.bottom() - space::L - detail_h - space::M - pills_h - space::M - 22.0,
        ),
    );
    well(p, plot);
    let inner = plot.shrink(1.0);
    let map = GraphMap { rect: inner };
    let clip = p.with_clip_rect(inner);

    // Grid: decades a step stronger, the rest faint.
    for &f in &scale::FREQ_GRID {
        let decade = [100.0, 1_000.0, 10_000.0].contains(&f);
        let c = if decade {
            color::GRID_STRONG
        } else {
            color::GRID
        };
        let x = map.x(f);
        clip.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0_f32, c),
        );
    }
    for g in [-24.0, -18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0, 24.0] {
        let y = map.y(g);
        let c = if g == 0.0 {
            color::GRID_STRONG
        } else {
            color::GRID
        };
        clip.line_segment(
            [pos2(inner.left(), y), pos2(inner.right(), y)],
            Stroke::new(1.0_f32, c),
        );
        let lab = if g > 0.0 {
            format!("+{g:.0}")
        } else {
            format!("{g:.0}")
        };
        value(
            p,
            pos2(plot.left() - space::S, y),
            Align2::RIGHT_CENTER,
            &lab,
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    for &f in &scale::FREQ_LABELS {
        value(
            p,
            pos2(map.x(f), plot.bottom() + 12.0),
            Align2::CENTER_CENTER,
            &scale::axis_label(f),
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }

    // Spectrum before (grey) and after (module colour), −120..−20 dBFS.
    let bands = mock_bands();
    let spec_y = |db: f64| {
        let u = ((db + 120.0) / 100.0).clamp(0.0, 1.0) as f32;
        inner.bottom() - u * inner.height()
    };
    let n = 360;
    let freq = |i: usize| scale::unit_to_freq(i as f64 / n as f64);
    let eq_db = |f: f64| mastering_dsp::eq_magnitude_db(&bands, 48_000.0, f);
    let pre: Vec<Pos2> = (0..=n)
        .map(|i| pos2(map.x(freq(i)), spec_y(mock_spectrum_db(freq(i)))))
        .collect();
    let post: Vec<Pos2> = (0..=n)
        .map(|i| {
            let f = freq(i);
            pos2(map.x(f), spec_y(mock_spectrum_db(f) + eq_db(f)))
        })
        .collect();
    fill_to(
        &clip,
        &pre,
        inner.bottom(),
        Color32::from_rgba_premultiplied(24, 30, 40, 40),
        Color32::from_rgba_premultiplied(6, 8, 12, 16),
    );
    fill_to(
        &clip,
        &post,
        inner.bottom(),
        color::EQ.gamma_multiply(0.10),
        color::EQ.gamma_multiply(0.01),
    );
    clip.add(Shape::line(
        post,
        Stroke::new(1.0_f32, color::EQ.gamma_multiply(0.35)),
    ));

    // Each band's own contribution, filled in its colour.
    let zero = map.y(0.0);
    for (i, _) in bands.iter().enumerate().filter(|(_, b)| b.enabled) {
        let mut only = bands;
        for (k, b) in only.iter_mut().enumerate() {
            b.enabled &= k == i;
        }
        let pts: Vec<Pos2> = (0..=n)
            .map(|k| {
                let f = freq(k);
                map.pos(f, mastering_dsp::eq_magnitude_db(&only, 48_000.0, f))
            })
            .collect();
        let c = BAND_COLORS[i];
        fill_to(
            &clip,
            &pts,
            zero,
            c.gamma_multiply(0.32),
            c.gamma_multiply(0.04),
        );
    }
    let curve: Vec<Pos2> = (0..=n * 2)
        .map(|i| {
            let f = scale::unit_to_freq(i as f64 / (2 * n) as f64);
            map.pos(f, eq_db(f))
        })
        .collect();
    glowing_line(&clip, curve, 2.0, color::TEXT);

    // Nodes; the selected one gets a ring.
    let sel = 0;
    for (i, b) in bands.iter().enumerate().filter(|(_, b)| b.enabled) {
        let gain = if b.kind.uses_gain() { b.gain_db } else { 0.0 };
        let c = map.pos(b.freq_hz, gain);
        let col = BAND_COLORS[i];
        glow(&clip, c, 9.0, col);
        clip.circle_filled(c, 9.0, col);
        clip.circle_stroke(c, 9.0, Stroke::new(2.0_f32, Color32::from_white_alpha(200)));
        if i == sel {
            clip.circle_stroke(c, 14.0, Stroke::new(1.5_f32, col.gamma_multiply(0.8)));
        }
    }

    // Band selector.
    let row = Rect::from_min_size(
        pos2(r.left() + space::L, plot.bottom() + 22.0 + space::M),
        vec2(r.width() - 2.0 * space::L, pills_h),
    );
    let plus_w = 40.0;
    let w = (row.width() - plus_w - space::S * 7.0) / 7.0;
    for (i, b) in bands.iter().enumerate().take(7) {
        let pr = Rect::from_min_size(
            pos2(row.left() + i as f32 * (w + space::S), row.top()),
            vec2(w, pills_h),
        );
        let col = BAND_COLORS[i];
        if i == sel {
            rounded(p, pr, radius::CONTROL, col.gamma_multiply(0.14), col);
        } else {
            rounded(p, pr, radius::CONTROL, color::RAISED, color::BORDER);
        }
        let dot = pos2(pr.left() + 15.0, pr.center().y);
        if b.enabled {
            p.circle_filled(dot, 7.0, col);
            p.circle_stroke(
                dot,
                7.0,
                Stroke::new(1.0_f32, Color32::from_white_alpha(120)),
            );
        } else {
            p.circle_filled(dot, 7.0, color::GRID_STRONG);
        }
        let (num_c, fg) = if b.enabled {
            (color::TEXT_DIM, color::TEXT)
        } else {
            (color::TEXT_FAINT, color::TEXT_FAINT)
        };
        value(
            p,
            pos2(pr.left() + 28.0, pr.center().y),
            Align2::LEFT_CENTER,
            &format!("{}", i + 1),
            size::BODY,
            num_c,
        );
        text(
            p,
            pos2(pr.left() + 42.0, pr.center().y),
            Align2::LEFT_CENTER,
            if b.enabled {
                match FilterType::NAMES[b.kind as usize] {
                    "High Pass" => "Low cut",
                    "Low Pass" => "High cut",
                    "Low Shelf" => "Shelf",
                    "High Shelf" => "Shelf",
                    name => name,
                }
            } else {
                "Off"
            },
            size::BODY,
            fg,
        );
    }
    let plus = Rect::from_min_size(pos2(row.right() - plus_w, row.top()), vec2(plus_w, pills_h));
    rounded(p, plus, radius::CONTROL, color::RAISED, color::BORDER);
    text(
        p,
        plus.center(),
        Align2::CENTER_CENTER,
        "+",
        20.0,
        color::TEXT_DIM,
    );

    // Selected band's controls.
    let det = Rect::from_min_max(
        pos2(r.left() + space::L, row.bottom() + space::M),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    rounded(p, det, radius::PANEL, color::BG, color::BORDER);
    let col = BAND_COLORS[sel];
    let icon = Rect::from_min_size(
        det.left_top() + vec2(space::L, (det.height() - 56.0) / 2.0),
        vec2(56.0, 56.0),
    );
    rounded(
        p,
        icon,
        radius::CONTROL,
        col.gamma_multiply(0.12),
        col.gamma_multiply(0.7),
    );
    // High-pass shape.
    let pts: Vec<Pos2> = (0..=24)
        .map(|k| {
            let u = k as f32 / 24.0;
            let v = 1.0 - 1.0 / (1.0 + (u * 9.0 - 3.0).exp());
            pos2(
                icon.left() + 10.0 + u * 36.0,
                icon.bottom() - 12.0 - v * 30.0,
            )
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(2.0_f32, col)));
    let cy = det.center().y;
    text(
        p,
        pos2(icon.right() + space::L, cy - 11.0),
        Align2::LEFT_CENTER,
        "High Pass",
        16.0,
        color::TEXT,
    );
    value(
        p,
        pos2(icon.right() + space::L, cy + 12.0),
        Align2::LEFT_CENTER,
        "12 dB/oct",
        size::LABEL,
        color::TEXT_DIM,
    );
    chevron(p, pos2(icon.right() + 160.0, cy + 12.0), color::TEXT_DIM);
    let sep = icon.right() + 190.0;
    p.line_segment(
        [pos2(sep, det.top() + 14.0), pos2(sep, det.bottom() - 14.0)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    let groups = [
        ("FREQUENCY", "28 Hz", 0.13, false),
        ("Q", "0.71", 0.25, false),
        ("GAIN", "0.0 dB", 0.5, true),
    ];
    let gw = (det.right() - sep - space::L) / 3.0;
    for (k, (label, v, t, bipolar)) in groups.iter().enumerate() {
        let x0 = sep + space::L + k as f32 * gw;
        knob(p, pos2(x0 + 30.0, cy), 24.0, *t, *bipolar, col);
        text(
            p,
            pos2(x0 + 66.0, cy - 15.0),
            Align2::LEFT_CENTER,
            label,
            size::LABEL,
            color::TEXT_FAINT,
        );
        let vb = Rect::from_min_size(pos2(x0 + 66.0, cy - 2.0), vec2(gw - 90.0, 28.0));
        rounded(p, vb, radius::CONTROL, color::WELL, color::BORDER);
        value(
            p,
            vb.center(),
            Align2::CENTER_CENTER,
            v,
            size::BODY,
            color::TEXT,
        );
    }
}

// --- Compressor ---------------------------------------------------------------

fn comp_editor(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "COMPRESSOR", color::COMP);
    let m = more(p, pos2(r.right() - space::L, ty));
    let d = dropdown(p, pos2(m.left() - space::S, ty), None, "6 s");
    let d = dropdown(p, pos2(d.left() - space::S, ty), None, "Pre + Post");
    let s = Rect::from_min_max(
        pos2(d.left() - space::S - 122.0, ty - 15.0),
        pos2(d.left() - space::S, ty + 15.0),
    );
    rounded(p, s, radius::CONTROL, color::RAISED, color::BORDER);
    text(
        p,
        s.center(),
        Align2::CENTER_CENTER,
        "Stereo link 100 %",
        size::LABEL,
        color::TEXT,
    );
    dropdown(p, pos2(s.left() - space::S, ty), Some("Detection"), "RMS");

    let controls_h = 128.0;
    let area = Rect::from_min_max(
        pos2(r.left() + space::L, ty + 28.0),
        pos2(
            r.right() - space::L,
            r.bottom() - space::L - controls_h - space::M,
        ),
    );
    let side = area.height() - 34.0;
    let tc = Rect::from_min_size(area.min + vec2(40.0, 0.0), vec2(side, side));
    transfer_curve(p, tc);
    let hist = Rect::from_min_max(
        pos2(tc.right() + space::L, area.top()),
        pos2(area.right() - 34.0, tc.bottom()),
    );
    comp_history_plot(p, hist);

    // Controls.
    let row = Rect::from_min_max(
        pos2(r.left() + space::L, area.bottom() + space::M),
        r.max - vec2(space::L, space::L),
    );
    rounded(p, row, radius::PANEL, color::BG, color::BORDER);
    let cy = row.center().y - 6.0;
    let knobs: [(&str, &str, f32); 7] = [
        ("Threshold", "−18.0 dB", 0.7),
        ("Ratio", "2.0 : 1", 0.23),
        ("Knee", "6.0 dB", 0.25),
        ("Attack", "10.0 ms", 0.67),
        ("Release", "150 ms", 0.51),
        ("Makeup", "+2.0 dB", 2.0 / 24.0),
        ("Mix", "100 %", 1.0),
    ];
    let step = 84.0;
    for (i, (label, v, t)) in knobs.iter().enumerate() {
        let c = pos2(row.left() + 50.0 + step * i as f32, cy);
        labelled_knob(p, c, label, v, *t, color::COMP, 74.0);
    }
    let x = row.left() + 50.0 + step * 6.0 + 50.0;
    p.line_segment(
        [pos2(x, row.top() + 14.0), pos2(x, row.bottom() - 14.0)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    let x = x + space::L;
    let w = row.right() - space::L - x;
    text(
        p,
        pos2(x, row.top() + 20.0),
        Align2::LEFT_CENTER,
        "Detection",
        size::BODY,
        color::TEXT,
    );
    segmented(
        p,
        Rect::from_min_size(pos2(x, row.top() + 32.0), vec2(w, 30.0)),
        &["Peak", "RMS"],
        1,
        color::COMP,
    );
    text(
        p,
        pos2(x, row.top() + 78.0),
        Align2::LEFT_CENTER,
        "Sidechain HPF",
        size::BODY,
        color::TEXT,
    );
    pill(
        p,
        Rect::from_min_size(pos2(x, row.top() + 90.0), vec2(w, 28.0)),
        "On · 100 Hz",
        true,
        color::COMP,
    );
}

fn transfer_curve(p: &Painter, r: Rect) {
    well(p, r);
    let inner = r.shrink(1.0);
    let (lo, hi) = (-60.0_f32, 12.0_f32);
    let x_of = |db: f32| inner.left() + (db - lo) / (hi - lo) * inner.width();
    for db in (-60..=12).step_by(12) {
        let db = db as f32;
        let c = if db == 0.0 {
            color::GRID_STRONG
        } else {
            color::GRID
        };
        let y = y_of(inner, db, lo, hi);
        p.line_segment(
            [pos2(x_of(db), inner.top()), pos2(x_of(db), inner.bottom())],
            Stroke::new(1.0_f32, c),
        );
        p.line_segment(
            [pos2(inner.left(), y), pos2(inner.right(), y)],
            Stroke::new(1.0_f32, c),
        );
        let lab = if db > 0.0 {
            format!("+{db:.0}")
        } else {
            format!("{db:.0}")
        };
        value(
            p,
            pos2(x_of(db), r.bottom() + 12.0),
            Align2::CENTER_CENTER,
            &lab,
            size::CAPTION,
            color::TEXT_FAINT,
        );
        value(
            p,
            pos2(r.left() - space::S, y),
            Align2::RIGHT_CENTER,
            &lab,
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    text(
        p,
        pos2(r.center().x, r.bottom() + 27.0),
        Align2::CENTER_CENTER,
        "Input (dB)",
        size::LABEL,
        color::TEXT_FAINT,
    );
    let clip = p.with_clip_rect(inner);
    clip.extend(Shape::dashed_line(
        &[
            pos2(x_of(lo), y_of(inner, lo, lo, hi)),
            pos2(x_of(hi), y_of(inner, hi, lo, hi)),
        ],
        Stroke::new(1.0_f32, color::GRID_STRONG),
        4.0,
        4.0,
    ));
    let (k0, k1) = (
        COMP_THRESHOLD - COMP_KNEE / 2.0,
        COMP_THRESHOLD + COMP_KNEE / 2.0,
    );
    clip.rect_filled(
        Rect::from_x_y_ranges(x_of(k0)..=x_of(k1), inner.y_range()),
        0.0,
        color::COMP.gamma_multiply(0.07),
    );
    let tx = x_of(COMP_THRESHOLD);
    clip.extend(Shape::dashed_line(
        &[pos2(tx, inner.top()), pos2(tx, inner.bottom())],
        Stroke::new(1.0_f32, color::COMP.gamma_multiply(0.6)),
        3.0,
        3.0,
    ));
    let pts: Vec<Pos2> = (0..=300)
        .map(|i| {
            let x = lo + (hi - lo) * i as f32 / 300.0;
            let y = comp_curve(x, COMP_THRESHOLD, COMP_RATIO, COMP_KNEE) + COMP_MAKEUP;
            pos2(x_of(x), y_of(inner, y, lo, hi))
        })
        .collect();
    fill_to(
        &clip,
        &pts,
        inner.bottom(),
        color::COMP.gamma_multiply(0.14),
        color::COMP.gamma_multiply(0.01),
    );
    glowing_line(&clip, pts, 2.4, color::COMP);
    let level = -12.5;
    let out = comp_curve(level, COMP_THRESHOLD, COMP_RATIO, COMP_KNEE) + COMP_MAKEUP;
    let dot = pos2(x_of(level), y_of(inner, out, lo, hi));
    glow(&clip, dot, 7.0, color::COMP);
    clip.circle_filled(dot, 6.0, color::TEXT);
    clip.circle_stroke(dot, 6.0, Stroke::new(2.0_f32, color::COMP));
    value(
        p,
        inner.left_top() + vec2(10.0, 10.0),
        Align2::LEFT_TOP,
        "IN −12.5 dB   OUT −8.4 dB",
        size::LABEL,
        color::TEXT_DIM,
    );
}

/// Gain-reduction history: input level as a grey area from the bottom,
/// output as a line, gain reduction in the module colour from the top.
/// One scale only, gain reduction (0 to −12 dB), on the right.
fn comp_history_plot(p: &Painter, r: Rect) {
    well(p, r);
    let inner = r.shrink(1.0);
    let plot = Rect::from_min_max(inner.min + vec2(0.0, 28.0), inner.max);
    let data = comp_history();
    let x_of = |i: usize| plot.left() + plot.width() * i as f32 / (HISTORY - 1) as f32;
    for k in 1..6 {
        let x = plot.left() + plot.width() * k as f32 / 6.0;
        p.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0_f32, color::GRID),
        );
    }
    let level_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, _))| pos2(x_of(i), y_of(plot, x, -40.0, 0.0)))
        .collect();
    let out_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, g))| pos2(x_of(i), y_of(plot, x + g, -40.0, 0.0)))
        .collect();
    fill_to(
        p,
        &level_pts,
        plot.bottom(),
        Color32::from_rgba_premultiplied(60, 72, 92, 120),
        Color32::from_rgba_premultiplied(14, 18, 26, 40),
    );
    p.add(Shape::line(
        level_pts,
        Stroke::new(1.0_f32, color::TEXT_FAINT.gamma_multiply(0.8)),
    ));
    p.add(Shape::line(
        out_pts,
        Stroke::new(1.0_f32, color::TEXT_DIM.gamma_multiply(0.55)),
    ));
    let gr_y = |g: f32| plot.top() + (-g / 12.0).clamp(0.0, 1.0) * plot.height();
    let gr_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(_, g))| pos2(x_of(i), gr_y(g)))
        .collect();
    fill_to(
        p,
        &gr_pts,
        plot.top(),
        color::COMP.gamma_multiply(0.30),
        color::COMP.gamma_multiply(0.04),
    );
    glowing_line(p, gr_pts, 1.8, color::COMP);
    for g in [0, -3, -6, -9, -12] {
        let lab = if g == 0 {
            "0 dB".to_owned()
        } else {
            g.to_string()
        };
        value(
            p,
            pos2(r.right() + space::S, gr_y(g as f32)),
            Align2::LEFT_CENTER,
            &lab,
            size::CAPTION,
            color::COMP,
        );
    }
    time_axis(p, plot, r.bottom() + 12.0);
    // Legend.
    let mut x = inner.left() + space::M;
    let ly = inner.top() + 14.0;
    for (label, c) in [
        ("Gain reduction", color::COMP),
        ("Input level", color::TEXT_FAINT),
        ("Output level", color::TEXT_DIM),
    ] {
        p.line_segment([pos2(x, ly), pos2(x + 16.0, ly)], Stroke::new(3.0_f32, c));
        x = text(
            p,
            pos2(x + 22.0, ly),
            Align2::LEFT_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        )
        .right()
            + space::L;
    }
}

// --- Limiter ---------------------------------------------------------------------

fn limiter_editor(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "LIMITER", color::LIMITER);
    let m = more(p, pos2(r.right() - space::L, ty));
    let d = dropdown(p, pos2(m.left() - space::S, ty), None, "Lookahead 2 ms");
    dropdown(p, pos2(d.left() - space::S, ty), None, "True peak · 4×");

    let controls_h = 128.0;
    let plot = Rect::from_min_max(
        pos2(r.left() + space::L, ty + 28.0),
        pos2(
            r.right() - space::L - 40.0,
            r.bottom() - space::L - controls_h - space::M,
        ),
    );
    limiter_plot(p, plot);

    let row = Rect::from_min_max(
        pos2(r.left() + space::L, plot.bottom() + space::M),
        r.max - vec2(space::L, space::L),
    );
    rounded(p, row, radius::PANEL, color::BG, color::BORDER);
    let cy = row.center().y - 6.0;
    let step = 96.0;
    for (i, (label, v, t)) in [
        ("Input", "+12.0 dB", 0.5),
        ("Ceiling", "−1.0 dBTP", 11.0 / 12.0),
        ("Release", "100 ms", 0.67),
    ]
    .iter()
    .enumerate()
    {
        let c = pos2(row.left() + 56.0 + step * i as f32, cy);
        labelled_knob(p, c, label, v, *t, color::LIMITER, 86.0);
    }
    let x = row.left() + 56.0 + step * 2.0 + 64.0;
    text(
        p,
        pos2(x, row.top() + 20.0),
        Align2::LEFT_CENTER,
        "Auto release",
        size::BODY,
        color::TEXT,
    );
    pill(
        p,
        Rect::from_min_size(pos2(x, row.top() + 32.0), vec2(120.0, 30.0)),
        "On",
        true,
        color::LIMITER,
    );
    text(
        p,
        pos2(x, row.top() + 78.0),
        Align2::LEFT_CENTER,
        "Detection",
        size::BODY,
        color::TEXT,
    );
    segmented(
        p,
        Rect::from_min_size(pos2(x, row.top() + 90.0), vec2(120.0, 28.0)),
        &["4×", "8×"],
        0,
        color::LIMITER,
    );

    let ro = Rect::from_min_max(pos2(x + 120.0 + space::XL, row.top()), row.max);
    let cells = [
        ("GR", "−3.1", "dB", color::LIMITER),
        ("GR max", "−6.8", "dB", color::LIMITER),
        ("Out TP", "−1.0", "dBTP", color::TEXT),
    ];
    let w = ro.width() / cells.len() as f32;
    for (i, (label, v, unit, c)) in cells.iter().enumerate() {
        let x0 = ro.left() + w * i as f32;
        p.line_segment(
            [pos2(x0, ro.top() + 16.0), pos2(x0, ro.bottom() - 16.0)],
            Stroke::new(1.0_f32, color::BORDER),
        );
        let cx = x0 + w / 2.0;
        text(
            p,
            pos2(cx, ro.top() + 24.0),
            Align2::CENTER_CENTER,
            label,
            size::BODY,
            color::TEXT_DIM,
        );
        value(
            p,
            pos2(cx, ro.center().y + 2.0),
            Align2::CENTER_CENTER,
            v,
            30.0,
            *c,
        );
        text(
            p,
            pos2(cx, ro.bottom() - 22.0),
            Align2::CENTER_CENTER,
            unit,
            size::LABEL,
            color::TEXT_FAINT,
        );
    }
}

/// Level history before and after the limiter (−24..0 dBFS), the
/// ceiling, and the gain reduction hanging from the ceiling in the
/// module colour. One scale only: gain reduction, on the right.
fn limiter_plot(p: &Painter, r: Rect) {
    well(p, r);
    let inner = r.shrink(1.0);
    let data = limiter_history();
    let (lo, hi) = (-24.0, 0.5);
    let x_of = |i: usize| inner.left() + inner.width() * i as f32 / (HISTORY - 1) as f32;
    for k in 1..6 {
        let x = inner.left() + inner.width() * k as f32 / 6.0;
        p.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0_f32, color::GRID),
        );
    }
    for db in [-6.0, -12.0, -18.0] {
        let y = y_of(inner, db, lo, hi);
        p.line_segment(
            [pos2(inner.left(), y), pos2(inner.right(), y)],
            Stroke::new(1.0_f32, color::GRID),
        );
    }
    let after: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, g))| pos2(x_of(i), y_of(inner, x + g, lo, hi)))
        .collect();
    let before: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, _))| pos2(x_of(i), y_of(inner, x, lo, hi)))
        .collect();
    // The input shows only where the limiter took it down.
    fill_to(
        p,
        &before,
        inner.bottom(),
        color::LIMITER.gamma_multiply(0.45),
        color::LIMITER.gamma_multiply(0.10),
    );
    fill_to(
        p,
        &after,
        inner.bottom(),
        Color32::from_rgb(0x2B, 0x38, 0x4C),
        Color32::from_rgb(0x10, 0x16, 0x20),
    );
    p.add(Shape::line(
        after,
        Stroke::new(1.2_f32, Color32::from_rgb(0xB8, 0xC4, 0xD6)),
    ));
    let ceil_y = y_of(inner, LIMIT_CEILING, lo, hi);
    dashed(
        p,
        ceil_y,
        inner.left(),
        inner.right(),
        Stroke::new(1.5_f32, color::LIMITER),
    );
    // Gain reduction: 0 to −12 dB from the ceiling down.
    let gr_y = |g: f32| ceil_y + (-g / 12.0).clamp(0.0, 1.0) * (inner.bottom() - ceil_y);
    let gr_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(_, g))| pos2(x_of(i), gr_y(g)))
        .collect();
    fill_to(
        p,
        &gr_pts,
        ceil_y,
        color::LIMITER.gamma_multiply(0.35),
        color::LIMITER.gamma_multiply(0.05),
    );
    glowing_line(p, gr_pts, 1.8, color::LIMITER);
    for g in [0, -3, -6, -9, -12] {
        let y = gr_y(g as f32);
        p.line_segment(
            [pos2(r.right(), y), pos2(r.right() + 5.0, y)],
            Stroke::new(1.0_f32, color::LIMITER.gamma_multiply(0.6)),
        );
        value(
            p,
            pos2(r.right() + 9.0, y),
            Align2::LEFT_CENTER,
            &g.to_string(),
            size::CAPTION,
            color::LIMITER,
        );
    }
    value(
        p,
        pos2(inner.right() - space::S, ceil_y + 4.0),
        Align2::RIGHT_TOP,
        "ceiling −1.0 dBTP",
        size::CAPTION,
        color::LIMITER,
    );
    time_axis(p, inner.shrink2(vec2(space::S, 0.0)), inner.bottom() - 12.0);
}

// --- Meter column --------------------------------------------------------------

fn meters(p: &Painter, r: Rect) {
    panel(p, r);
    let x0 = r.left() + space::L;
    let x1 = r.right() - space::L;
    // Tabs.
    let tab_y = r.top() + 30.0;
    let mid = r.center().x;
    text(
        p,
        pos2((x0 + mid) / 2.0, tab_y),
        Align2::CENTER_CENTER,
        "LEVELS",
        size::BODY,
        color::TEXT,
    );
    text(
        p,
        pos2((mid + x1) / 2.0, tab_y),
        Align2::CENTER_CENTER,
        "LOUDNESS",
        size::BODY,
        color::TEXT_FAINT,
    );
    p.line_segment(
        [pos2(x0, tab_y + 20.0), pos2(x1, tab_y + 20.0)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    p.line_segment(
        [pos2(x0, tab_y + 20.0), pos2(mid, tab_y + 20.0)],
        Stroke::new(2.5_f32, color::EQ),
    );

    // Bars: IN L R, scale, OUT L R.
    let bars_top = tab_y + 66.0;
    let bars_h = 190.0;
    let bw = 14.0;
    let col = |x: f32| Rect::from_min_size(pos2(x, bars_top), vec2(bw, bars_h));
    let in_x = x0 + 18.0;
    let out_x = x1 - 18.0 - 2.0 * bw - 4.0;
    let scale_x = (in_x + 2.0 * bw + 4.0 + out_x) / 2.0;
    meter_bar(p, col(in_x), -9.6, -6.8, 0.0);
    meter_bar(p, col(in_x + bw + 4.0), -10.4, -7.3, 0.0);
    meter_bar(p, col(out_x), -2.1, -1.0, 0.0);
    meter_bar(p, col(out_x + bw + 4.0), -2.6, -1.0, 0.0);
    let s = Rect::from_min_size(pos2(scale_x, bars_top + 1.0), vec2(0.0, bars_h - 2.0));
    for db in [0, -6, -12, -18, -24, -36, -48, -60] {
        value(
            p,
            pos2(scale_x, y_of(s, db as f32, METER_FLOOR, 0.0)),
            Align2::CENTER_CENTER,
            &db.to_string(),
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    for (x, label, peak, c) in [
        (in_x, "IN", "−6.8", color::TEXT),
        (out_x, "OUT", "−1.0", color::METER_HOT),
    ] {
        let cx = x + bw + 2.0;
        value(
            p,
            pos2(cx, bars_top - 16.0),
            Align2::CENTER_CENTER,
            peak,
            15.0,
            c,
        );
        text(
            p,
            pos2(cx, bars_top + bars_h + 16.0),
            Align2::CENTER_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        );
    }

    // Output gain, with a stepper.
    let gy = bars_top + bars_h + 52.0;
    text(
        p,
        pos2(x0, gy),
        Align2::LEFT_CENTER,
        "Output gain",
        size::BODY,
        color::TEXT,
    );
    let g = Rect::from_min_size(pos2(x1 - 92.0, gy - 15.0), vec2(92.0, 30.0));
    rounded(p, g, radius::CONTROL, color::WELL, color::BORDER);
    value(
        p,
        pos2(g.left() + space::M, gy),
        Align2::LEFT_CENTER,
        "0.0 dB",
        size::BODY,
        color::TEXT,
    );
    for (dy, s) in [(-4.0, -1.0), (4.0, 1.0)] {
        let c = pos2(g.right() - 14.0, gy + dy);
        p.add(Shape::line(
            vec![
                c + vec2(-3.5, -1.5 * s),
                c + vec2(0.0, 1.5 * s),
                c + vec2(3.5, -1.5 * s),
            ],
            Stroke::new(1.2_f32, color::TEXT_DIM),
        ));
    }

    // Loudness.
    let ly = gy + 30.0;
    p.line_segment(
        [pos2(x0, ly), pos2(x1, ly)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    text(
        p,
        pos2(x0, ly + 22.0),
        Align2::LEFT_CENTER,
        "LOUDNESS",
        size::LABEL,
        color::TEXT_DIM,
    );
    let big = value(
        p,
        pos2(x0, ly + 58.0),
        Align2::LEFT_CENTER,
        "−9.8",
        36.0,
        color::TEXT,
    );
    text(
        p,
        pos2(big.right() + space::S, ly + 62.0),
        Align2::LEFT_CENTER,
        "LUFS integrated",
        size::LABEL,
        color::TEXT_DIM,
    );
    let rows = [
        ("Short-term", "−9.4", "LUFS", color::TEXT),
        ("True peak", "−1.0", "dBTP", color::METER_HOT),
    ];
    for (k, (label, v, unit, c)) in rows.iter().enumerate() {
        let y = ly + 92.0 + k as f32 * 20.0;
        text(
            p,
            pos2(x0, y),
            Align2::LEFT_CENTER,
            label,
            size::BODY,
            color::TEXT_DIM,
        );
        value(
            p,
            pos2(x1 - 40.0, y),
            Align2::RIGHT_CENTER,
            v,
            size::BODY,
            *c,
        );
        text(
            p,
            pos2(x1, y),
            Align2::RIGHT_CENTER,
            unit,
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    let reset = Rect::from_min_max(pos2(x1 - 64.0, ly + 10.0), pos2(x1, ly + 34.0));
    pill(p, reset, "Reset", false, color::EQ);
}
