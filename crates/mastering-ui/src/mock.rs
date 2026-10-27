//! Design mock of the phase 2 editor (ADR 0004, É9).
//!
//! The target layout at its base size of 1000 × 620 points: header,
//! module chain, the editor of the selected module (EQ, compressor or
//! limiter) and the meter column. Everything is drawn with the
//! [`theme`](crate::theme) tokens over fixed, made-up data, so the
//! captures can be reviewed before the panels exist (É10). The drawing
//! helpers here (knob, meter bar, history plot, transfer curve) are the
//! ones É10 wires to the parameters and the analysis.

use egui::epaint::PathStroke;
use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use mastering_protocol::{EQ_BAND_COUNT, EqBand, FilterType, Slope};

use crate::scale::{self, GraphMap};
use crate::theme::{color, label_font, radius, size, space, value_font};

/// Base layout size, in points.
pub const MOCK_W: f32 = 1000.0;
pub const MOCK_H: f32 = 620.0;

const HEADER_H: f32 = 44.0;
const CHAIN_H: f32 = 52.0;
const METERS_W: f32 = 196.0;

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
        let body = Rect::from_min_max(pos2(full.left(), chain.bottom()), full.max).shrink(space::M);
        let meters = Rect::from_min_max(pos2(body.right() - METERS_W, body.top()), body.max);
        let editor = Rect::from_min_max(body.min, pos2(meters.left() - space::M, body.bottom()));
        Self {
            header,
            chain,
            editor,
            meters,
        }
    }
}

/// Draw the whole mock into `ui`, which should be `MOCK_W × MOCK_H`
/// points (or the same size scaled by the zoom).
pub fn draw_mock(ui: &mut egui::Ui, page: MockPage) {
    let full = ui.max_rect();
    let p = ui.painter().clone();
    p.rect_filled(full, 0.0, color::BG);
    let l = MockLayout::new(full);
    header(&p, l.header);
    chain(&p, l.chain, page);
    panel(&p, l.editor);
    match page {
        MockPage::Eq => eq_editor(&p, l.editor),
        MockPage::Compressor => comp_editor(&p, l.editor),
        MockPage::Limiter => limiter_editor(&p, l.editor),
    }
    meters(&p, l.meters);
}

// --- Drawing helpers ------------------------------------------------------

fn text(p: &Painter, pos: Pos2, align: Align2, s: &str, size: f32, c: Color32) -> Rect {
    p.text(pos, align, s, label_font(size), c)
}

fn value(p: &Painter, pos: Pos2, align: Align2, s: &str, size: f32, c: Color32) -> Rect {
    p.text(pos, align, s, value_font(size), c)
}

/// Value on a small raised backdrop, readable over a plot.
fn badge(p: &Painter, pos: Pos2, align: Align2, s: &str, c: Color32) {
    let galley = p.layout_no_wrap(s.to_owned(), value_font(size::VALUE), c);
    let r = align.anchor_size(pos, galley.size() + vec2(12.0, 6.0));
    p.rect(
        r,
        CornerRadius::same(radius::CONTROL),
        color::RAISED,
        Stroke::new(1.0_f32, color::BORDER),
        egui::StrokeKind::Inside,
    );
    p.galley(r.min + vec2(6.0, 3.0), galley, c);
}

fn panel(p: &Painter, r: Rect) {
    p.rect(
        r,
        CornerRadius::same(radius::PANEL),
        color::PANEL,
        Stroke::new(1.0_f32, color::BORDER),
        egui::StrokeKind::Inside,
    );
}

fn well(p: &Painter, r: Rect) {
    p.rect(
        r,
        CornerRadius::same(radius::CONTROL),
        color::WELL,
        Stroke::new(1.0_f32, color::GRID_STRONG),
        egui::StrokeKind::Inside,
    );
}

/// A rounded button-like box with centred text. `on` lights it in
/// `accent`.
fn pill(p: &Painter, r: Rect, label: &str, on: bool, accent: Color32) {
    let (bg, fg, border) = if on {
        (
            accent.gamma_multiply(0.22),
            accent,
            accent.gamma_multiply(0.7),
        )
    } else {
        (color::RAISED, color::TEXT_DIM, color::BORDER)
    };
    p.rect(
        r,
        CornerRadius::same(radius::CONTROL),
        bg,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    text(p, r.center(), Align2::CENTER_CENTER, label, size::LABEL, fg);
}

/// Segmented control: one lit segment among `labels`.
fn segmented(p: &Painter, r: Rect, labels: &[&str], lit: usize, accent: Color32) {
    p.rect(
        r,
        CornerRadius::same(radius::CONTROL),
        color::WELL,
        Stroke::new(1.0_f32, color::BORDER),
        egui::StrokeKind::Inside,
    );
    let w = r.width() / labels.len() as f32;
    for (i, label) in labels.iter().enumerate() {
        let seg = Rect::from_min_size(pos2(r.left() + w * i as f32, r.top()), vec2(w, r.height()));
        if i == lit {
            p.rect_filled(
                seg.shrink(2.0),
                CornerRadius::same(radius::CONTROL - 1),
                accent.gamma_multiply(0.25),
            );
        }
        let c = if i == lit { accent } else { color::TEXT_FAINT };
        text(
            p,
            seg.center(),
            Align2::CENTER_CENTER,
            label,
            size::LABEL,
            c,
        );
    }
}

/// Power dot: filled in `accent` when on.
fn power(p: &Painter, c: Pos2, on: bool, accent: Color32) {
    if on {
        p.circle_filled(c, 4.5, accent);
        p.circle_stroke(c, 7.0, Stroke::new(1.0_f32, accent.gamma_multiply(0.35)));
    } else {
        p.circle_stroke(c, 4.5, Stroke::new(1.5_f32, color::TEXT_FAINT));
    }
}

/// Point on a knob arc: `t` in 0..1 over 270°, from the lower left.
fn arc_point(c: Pos2, r: f32, t: f32) -> Pos2 {
    let a = (135.0 + 270.0 * t).to_radians();
    c + vec2(a.cos(), a.sin()) * r
}

fn arc(p: &Painter, c: Pos2, r: f32, from: f32, to: f32, stroke: Stroke) {
    let (from, to) = (from.min(to), from.max(to));
    let n = ((to - from) * 48.0).ceil().max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| arc_point(c, r, from + (to - from) * i as f32 / n as f32))
        .collect();
    p.add(Shape::line(pts, stroke));
}

/// Rotary control: label above, value below. `t` is the normalized
/// value; a bipolar knob fills from the centre.
fn knob(p: &Painter, c: Pos2, label: &str, val: &str, t: f32, bipolar: bool, accent: Color32) {
    const R: f32 = 19.0;
    text(
        p,
        c - vec2(0.0, R + 13.0),
        Align2::CENTER_CENTER,
        label,
        size::LABEL,
        color::TEXT_DIM,
    );
    arc(p, c, R, 0.0, 1.0, Stroke::new(3.0_f32, color::RAISED));
    let from = if bipolar { 0.5 } else { 0.0 };
    arc(p, c, R, from, t, Stroke::new(3.0_f32, accent));
    p.circle(
        c,
        R - 5.5,
        color::RAISED,
        Stroke::new(1.0_f32, color::GRID_STRONG),
    );
    p.line_segment(
        [arc_point(c, R - 13.0, t), arc_point(c, R - 6.5, t)],
        Stroke::new(2.0_f32, color::TEXT),
    );
    value(
        p,
        c + vec2(0.0, R + 12.0),
        Align2::CENTER_CENTER,
        val,
        size::VALUE,
        color::TEXT,
    );
}

/// Horizontal dashed line.
fn dashed(p: &Painter, y: f32, x0: f32, x1: f32, stroke: Stroke) {
    p.extend(Shape::dashed_line(
        &[pos2(x0, y), pos2(x1, y)],
        stroke,
        4.0,
        3.0,
    ));
}

/// Title row of an editor: accent bar, name, and right-aligned notes.
fn editor_title(p: &Painter, r: Rect, name: &str, accent: Color32, notes: &[&str]) -> f32 {
    let y = r.top() + 20.0;
    p.rect_filled(
        Rect::from_center_size(pos2(r.left() + space::M + 1.5, y), vec2(3.0, 14.0)),
        1.0,
        accent,
    );
    text(
        p,
        pos2(r.left() + space::M + 10.0, y),
        Align2::LEFT_CENTER,
        name,
        size::TITLE,
        color::TEXT,
    );
    let mut x = r.right() - space::M;
    for note in notes.iter().rev() {
        let t = text(
            p,
            pos2(x, y),
            Align2::RIGHT_CENTER,
            note,
            size::CAPTION,
            color::TEXT_FAINT,
        );
        x = t.left() - space::L;
    }
    y + 16.0
}

// --- Made-up program material -----------------------------------------------

/// History columns and their duration.
const HISTORY: usize = 360;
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

fn header(p: &Painter, r: Rect) {
    p.line_segment(
        [r.left_bottom(), r.right_bottom()],
        Stroke::new(1.0_f32, color::BORDER),
    );
    let y = r.center().y;
    let x = r.left() + space::L;
    let w = text(
        p,
        pos2(x, y),
        Align2::LEFT_CENTER,
        "SONDER",
        16.0,
        color::TEXT,
    );
    text(
        p,
        pos2(w.right() + space::S, y + 1.0),
        Align2::LEFT_CENTER,
        "DuckDSP",
        size::CAPTION,
        color::TEXT_FAINT,
    );

    // Preset browser, centred.
    let preset = Rect::from_center_size(pos2(r.center().x - 40.0, y), vec2(250.0, 26.0));
    p.rect(
        preset,
        CornerRadius::same(radius::CONTROL),
        color::WELL,
        Stroke::new(1.0_f32, color::BORDER),
        egui::StrokeKind::Inside,
    );
    text(
        p,
        pos2(preset.left() + space::M, y),
        Align2::LEFT_CENTER,
        "‹",
        size::TITLE,
        color::TEXT_FAINT,
    );
    text(
        p,
        pos2(preset.right() - space::M, y),
        Align2::RIGHT_CENTER,
        "›",
        size::TITLE,
        color::TEXT_FAINT,
    );
    text(
        p,
        preset.center(),
        Align2::CENTER_CENTER,
        "Master · Warm & Loud",
        size::BODY,
        color::TEXT,
    );
    let ab = Rect::from_min_size(pos2(preset.right() + space::S, y - 13.0), vec2(56.0, 26.0));
    segmented(p, ab, &["A", "B"], 0, color::EQ);
    let copy = Rect::from_min_size(pos2(ab.right() + space::XS, y - 13.0), vec2(40.0, 26.0));
    pill(p, copy, "A→B", false, color::EQ);
    let undo = Rect::from_min_size(pos2(copy.right() + space::M, y - 13.0), vec2(44.0, 26.0));
    pill(p, undo, "Undo", false, color::EQ);
    let redo = Rect::from_min_size(pos2(undo.right() + space::XS, y - 13.0), vec2(44.0, 26.0));
    pill(p, redo, "Redo", false, color::EQ);

    let zoom = Rect::from_min_size(
        pos2(r.right() - space::L - 52.0, y - 13.0),
        vec2(52.0, 26.0),
    );
    pill(p, zoom, "100 %", false, color::EQ);
    let bypass = Rect::from_min_size(
        pos2(zoom.left() - space::S - 64.0, y - 13.0),
        vec2(64.0, 26.0),
    );
    pill(p, bypass, "Bypass", false, color::METER_OVER);
}

fn chain(p: &Painter, r: Rect, page: MockPage) {
    p.rect_filled(r, 0.0, color::BG);
    let y = r.center().y;
    let cards = [
        (MockPage::Eq, "EQ", "5 of 8 bands", color::EQ, true),
        (
            MockPage::Compressor,
            "COMPRESSOR",
            "GR −2.4 dB",
            color::COMP,
            true,
        ),
        (
            MockPage::Limiter,
            "LIMITER",
            "GR −3.1 dB",
            color::LIMITER,
            true,
        ),
    ];
    let mut x = r.left() + space::M;
    text(
        p,
        pos2(x, y),
        Align2::LEFT_CENTER,
        "IN",
        size::CAPTION,
        color::TEXT_FAINT,
    );
    x += 22.0;
    for (i, (id, name, sub, accent, on)) in cards.into_iter().enumerate() {
        let card = Rect::from_min_size(pos2(x, y - 17.0), vec2(178.0, 34.0));
        let selected = id == page;
        p.rect(
            card,
            CornerRadius::same(radius::CONTROL + 1),
            if selected {
                color::RAISED
            } else {
                color::PANEL
            },
            Stroke::new(
                1.0_f32,
                if selected {
                    accent.gamma_multiply(0.8)
                } else {
                    color::BORDER
                },
            ),
            egui::StrokeKind::Inside,
        );
        // Module colour on the left edge.
        p.rect_filled(
            Rect::from_min_size(card.min + vec2(1.0, 1.0), vec2(3.0, card.height() - 2.0)),
            CornerRadius {
                nw: radius::CONTROL,
                sw: radius::CONTROL,
                ne: 0,
                se: 0,
            },
            accent,
        );
        power(p, pos2(card.left() + 18.0, y), on, accent);
        text(
            p,
            pos2(card.left() + 32.0, y - 6.0),
            Align2::LEFT_CENTER,
            name,
            size::LABEL,
            if selected {
                color::TEXT
            } else {
                color::TEXT_DIM
            },
        );
        value(
            p,
            pos2(card.left() + 32.0, y + 7.5),
            Align2::LEFT_CENTER,
            sub,
            size::CAPTION,
            color::TEXT_FAINT,
        );
        if id == MockPage::Limiter {
            // Fixed at the end of the chain.
            text(
                p,
                pos2(card.right() - 10.0, y),
                Align2::RIGHT_CENTER,
                "fixed",
                size::CAPTION,
                color::TEXT_FAINT,
            );
        } else {
            // Drag handle: the EQ and the compressor swap places.
            for row in 0..3 {
                for col in 0..2 {
                    p.circle_filled(
                        pos2(
                            card.right() - 14.0 + col as f32 * 4.0,
                            y - 4.0 + row as f32 * 4.0,
                        ),
                        1.1,
                        color::TEXT_FAINT,
                    );
                }
            }
        }
        x = card.right();
        if i < 2 {
            text(
                p,
                pos2(x + 11.0, y),
                Align2::CENTER_CENTER,
                "›",
                size::TITLE,
                color::TEXT_FAINT,
            );
            x += 22.0;
        }
    }
    text(
        p,
        pos2(x + space::M, y),
        Align2::LEFT_CENTER,
        "OUT",
        size::CAPTION,
        color::TEXT_FAINT,
    );
    value(
        p,
        pos2(r.right() - space::L, y),
        Align2::RIGHT_CENTER,
        "48 kHz · latency 2.0 ms",
        size::CAPTION,
        color::TEXT_FAINT,
    );
}

// --- EQ ---------------------------------------------------------------------------

fn mock_bands() -> [EqBand; EQ_BAND_COUNT] {
    let band = |kind, freq_hz, gain_db, q, slope| EqBand {
        enabled: true,
        kind,
        freq_hz,
        gain_db,
        q,
        slope,
    };
    let off = EqBand {
        enabled: false,
        ..band(FilterType::Bell, 1000.0, 0.0, 1.0, Slope::Db12)
    };
    [
        band(FilterType::HighPass, 28.0, 0.0, 0.71, Slope::Db24),
        band(FilterType::LowShelf, 110.0, 2.0, 0.71, Slope::Db12),
        band(FilterType::Bell, 320.0, -2.5, 1.4, Slope::Db12),
        band(FilterType::Bell, 2_600.0, 1.5, 0.9, Slope::Db12),
        band(FilterType::HighShelf, 11_000.0, 2.5, 0.71, Slope::Db12),
        EqBand {
            freq_hz: 5_000.0,
            ..off
        },
        off,
        EqBand {
            freq_hz: 16_000.0,
            ..off
        },
    ]
}

/// Long-term spectrum of a made-up mix, in dBFS per band.
fn mock_spectrum_db(f: f64) -> f64 {
    let oct = (f / 1000.0).log2();
    let low = -6.0 * (-(f / 55.0).ln().powi(2) / 0.8).exp();
    let roll = if f < 30.0 {
        18.0 * (30.0 / f).log2()
    } else {
        0.0
    };
    let ripple = 1.6 * (oct * 5.1).sin() + 0.9 * (oct * 11.7 + 1.0).sin();
    -52.0 - 3.2 * oct - low - roll + ripple
        - if f > 16_000.0 {
            30.0 * (f / 16_000.0).log2()
        } else {
            0.0
        }
}

fn eq_editor(p: &Painter, r: Rect) {
    let top = editor_title(
        p,
        r,
        "EQUALIZER",
        color::EQ,
        &["Analyzer: pre + post", "Range ±24 dB"],
    );
    let strip_h = 92.0;
    let plot = Rect::from_min_max(
        pos2(r.left() + space::M, top + space::S),
        pos2(r.right() - space::M, r.bottom() - strip_h - space::M),
    );
    well(p, plot);
    let inner = plot.shrink2(vec2(0.0, 1.0));
    let map = GraphMap { rect: inner };

    // Grid and axes.
    for &f in &scale::FREQ_GRID {
        let x = map.x(f);
        p.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0_f32, color::GRID),
        );
    }
    for &g in &scale::GAIN_LABELS {
        let y = map.y(g);
        let c = if g == 0.0 {
            color::GRID_STRONG
        } else {
            color::GRID
        };
        p.line_segment(
            [pos2(inner.left(), y), pos2(inner.right(), y)],
            Stroke::new(1.0_f32, c),
        );
        if g.abs() < 24.0 {
            value(
                p,
                pos2(inner.right() - 6.0, y - 1.0),
                Align2::RIGHT_BOTTOM,
                &format!("{g:+.0}").replace("+0", "0"),
                size::CAPTION,
                color::TEXT_FAINT,
            );
        }
    }
    for &f in &scale::FREQ_LABELS {
        value(
            p,
            pos2(map.x(f), inner.bottom() - 4.0),
            Align2::CENTER_BOTTOM,
            &scale::axis_label(f),
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }

    // Spectrum: −100..−20 dBFS over the plot height.
    let bands = mock_bands();
    let spec_y = |db: f64| {
        let u = ((db + 100.0) / 80.0).clamp(0.0, 1.0) as f32;
        inner.bottom() - u * inner.height()
    };
    let n = 220;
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
    fill_under(
        p,
        &pre,
        inner.bottom(),
        color::TEXT_FAINT.gamma_multiply(0.16),
    );
    fill_under(p, &post, inner.bottom(), color::EQ.gamma_multiply(0.10));
    p.add(Shape::line(
        post.clone(),
        Stroke::new(1.0_f32, color::EQ.gamma_multiply(0.45)),
    ));

    // Selected band's own response, then the sum.
    let sel = 2;
    let solo = {
        let mut only = bands;
        for (i, b) in only.iter_mut().enumerate() {
            b.enabled &= i == sel;
        }
        only
    };
    let sel_curve: Vec<Pos2> = (0..=n)
        .map(|i| {
            let f = freq(i);
            map.pos(f, mastering_dsp::eq_magnitude_db(&solo, 48_000.0, f))
        })
        .collect();
    fill_between_zero(
        p,
        &sel_curve,
        map.y(0.0),
        BAND_COLORS[sel].gamma_multiply(0.18),
    );
    let curve: Vec<Pos2> = (0..=n * 2)
        .map(|i| {
            let f = scale::unit_to_freq(i as f64 / (2 * n) as f64);
            map.pos(f, eq_db(f))
        })
        .collect();
    p.add(Shape::line(curve, Stroke::new(2.2_f32, color::TEXT)));

    // Band nodes.
    for (i, b) in bands.iter().enumerate().filter(|(_, b)| b.enabled) {
        let gain = if b.kind.uses_gain() { b.gain_db } else { 0.0 };
        let c = map.pos(b.freq_hz, gain);
        if i == sel {
            p.circle_filled(c, 11.0, BAND_COLORS[i].gamma_multiply(0.22));
        }
        p.circle(c, 7.5, BAND_COLORS[i], Stroke::new(1.5_f32, color::WELL));
        text(
            p,
            c,
            Align2::CENTER_CENTER,
            &format!("{}", i + 1),
            size::CAPTION,
            color::WELL,
        );
    }
    // Read-out next to the selected node.
    let b = bands[sel];
    let c = map.pos(b.freq_hz, b.gain_db);
    let tip = Rect::from_min_size(c + vec2(16.0, 8.0), vec2(128.0, 40.0));
    p.rect(
        tip,
        CornerRadius::same(radius::CONTROL),
        color::RAISED,
        Stroke::new(1.0_f32, color::BORDER),
        egui::StrokeKind::Inside,
    );
    value(
        p,
        tip.min + vec2(8.0, 7.0),
        Align2::LEFT_TOP,
        &format!("{}  {:+.1} dB", scale::format_hz(b.freq_hz), b.gain_db),
        size::VALUE,
        color::TEXT,
    );
    value(
        p,
        tip.min + vec2(8.0, 23.0),
        Align2::LEFT_TOP,
        &format!("Bell  Q {:.2}", b.q),
        size::CAPTION,
        color::TEXT_DIM,
    );

    // Band strip.
    let strip = Rect::from_min_max(
        pos2(r.left() + space::M, plot.bottom() + space::S),
        pos2(r.right() - space::M, r.bottom() - space::M),
    );
    let w = (strip.width() - space::XS * 7.0) / 8.0;
    for (i, b) in bands.iter().enumerate() {
        let tile = Rect::from_min_size(
            pos2(strip.left() + i as f32 * (w + space::XS), strip.top()),
            vec2(w, strip.height()),
        );
        band_tile(p, tile, i, b, i == sel);
    }
}

const BAND_COLORS: [Color32; EQ_BAND_COUNT] = crate::eq_view::BAND_COLORS;

fn band_tile(p: &Painter, r: Rect, i: usize, b: &EqBand, selected: bool) {
    let accent = BAND_COLORS[i];
    p.rect(
        r,
        CornerRadius::same(radius::CONTROL),
        if selected { color::RAISED } else { color::BG },
        Stroke::new(
            1.0_f32,
            if selected {
                accent.gamma_multiply(0.7)
            } else {
                color::BORDER
            },
        ),
        egui::StrokeKind::Inside,
    );
    let x = r.left() + space::S;
    let (num_c, line_c) = if b.enabled {
        (accent, color::TEXT)
    } else {
        (accent.gamma_multiply(0.4), color::TEXT_FAINT)
    };
    p.circle_filled(pos2(x + 6.0, r.top() + 14.0), 6.5, num_c);
    text(
        p,
        pos2(x + 6.0, r.top() + 14.0),
        Align2::CENTER_CENTER,
        &format!("{}", i + 1),
        size::CAPTION,
        color::WELL,
    );
    let kind = FilterType::NAMES[b.kind as usize];
    text(
        p,
        pos2(x + 18.0, r.top() + 14.0),
        Align2::LEFT_CENTER,
        if b.enabled { kind } else { "Off" },
        size::LABEL,
        if b.enabled {
            color::TEXT_DIM
        } else {
            color::TEXT_FAINT
        },
    );
    if !b.enabled {
        return;
    }
    let rows = [
        scale::format_hz(b.freq_hz),
        if b.kind.uses_gain() {
            format!("{:+.1} dB", b.gain_db)
        } else {
            "—".to_owned()
        },
        if b.kind.uses_slope() {
            Slope::NAMES[b.slope as usize].to_owned()
        } else {
            format!("Q {:.2}", b.q)
        },
    ];
    for (k, row) in rows.iter().enumerate() {
        value(
            p,
            pos2(x, r.top() + 34.0 + k as f32 * 16.0),
            Align2::LEFT_CENTER,
            row,
            size::VALUE,
            line_c,
        );
    }
}

/// Filled area under a polyline down to `bottom`, as vertical quads
/// (egui fills only convex polygons).
fn fill_under(p: &Painter, pts: &[Pos2], bottom: f32, c: Color32) {
    let mut mesh = egui::Mesh::default();
    for w in pts.windows(2) {
        let i = mesh.vertices.len() as u32;
        for q in [w[0], w[1], pos2(w[1].x, bottom), pos2(w[0].x, bottom)] {
            mesh.colored_vertex(q, c);
        }
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    p.add(Shape::mesh(mesh));
}

/// Filled area between a curve and the 0 dB line.
fn fill_between_zero(p: &Painter, pts: &[Pos2], zero: f32, c: Color32) {
    fill_under(p, pts, zero, c);
}

// --- Compressor ---------------------------------------------------------------

/// Plot of `db` in `lo..=hi` on the vertical axis of `r` (top = `hi`).
fn y_of(r: Rect, db: f32, lo: f32, hi: f32) -> f32 {
    r.bottom() - ((db - lo) / (hi - lo)).clamp(0.0, 1.0) * r.height()
}

fn comp_editor(p: &Painter, r: Rect) {
    let top = editor_title(
        p,
        r,
        "COMPRESSOR",
        color::COMP,
        &["Detection: RMS", "Stereo link 100 %", "Before limiter"],
    );
    let controls_h = 112.0;
    let area = Rect::from_min_max(
        pos2(r.left() + space::M, top + space::S),
        pos2(r.right() - space::M, r.bottom() - controls_h),
    );
    // Transfer curve: a square on the left.
    let side = area.height();
    let tc = Rect::from_min_size(area.min, vec2(side, side));
    transfer_curve(p, tc);
    // Gain reduction history on the right.
    let hist = Rect::from_min_max(pos2(tc.right() + space::M, area.top()), area.max);
    comp_history_plot(p, hist);

    // Controls.
    let row = Rect::from_min_max(
        pos2(r.left() + space::M, area.bottom() + space::S),
        r.max - vec2(space::M, space::M),
    );
    let cy = row.center().y + 4.0;
    let knobs: [(&str, String, f32, bool); 7] = [
        (
            "Threshold",
            format!("{COMP_THRESHOLD:.1} dB"),
            1.0 - 18.0 / 60.0,
            false,
        ),
        ("Ratio", format!("{COMP_RATIO:.1}:1"), 0.23, false),
        ("Knee", format!("{COMP_KNEE:.1} dB"), 0.25, false),
        ("Attack", "10.0 ms".to_owned(), 0.67, false),
        ("Release", "150 ms".to_owned(), 0.51, false),
        ("Makeup", "+2.0 dB".to_owned(), 2.0 / 24.0, false),
        ("Mix", "100 %".to_owned(), 1.0, false),
    ];
    let step = 78.0;
    for (i, (label, val, t, bipolar)) in knobs.iter().enumerate() {
        let c = pos2(row.left() + 40.0 + step * i as f32, cy);
        knob(p, c, label, val, *t, *bipolar, color::COMP);
    }
    // Detector and sidechain on the right.
    let x = row.left() + 40.0 + step * 7.0 - 8.0;
    let right = row.right();
    let w = right - x;
    text(
        p,
        pos2(x, cy - 30.0),
        Align2::LEFT_CENTER,
        "Detection",
        size::LABEL,
        color::TEXT_DIM,
    );
    segmented(
        p,
        Rect::from_min_size(pos2(x, cy - 20.0), vec2(w, 22.0)),
        &["Peak", "RMS"],
        1,
        color::COMP,
    );
    text(
        p,
        pos2(x, cy + 14.0),
        Align2::LEFT_CENTER,
        "Sidechain HPF",
        size::LABEL,
        color::TEXT_DIM,
    );
    let sc = Rect::from_min_size(pos2(x, cy + 24.0), vec2(w, 22.0));
    pill(p, sc, "On · 100 Hz", true, color::COMP);
}

fn transfer_curve(p: &Painter, r: Rect) {
    well(p, r);
    let inner = r.shrink(1.0);
    let (lo, hi) = (-60.0_f32, 0.0_f32);
    let x_of = |db: f32| inner.left() + (db - lo) / (hi - lo) * inner.width();
    for db in (-54..0).step_by(6) {
        let db = db as f32;
        let c = if db == -18.0 || db == -36.0 {
            color::GRID_STRONG
        } else {
            color::GRID
        };
        p.line_segment(
            [pos2(x_of(db), inner.top()), pos2(x_of(db), inner.bottom())],
            Stroke::new(1.0_f32, c),
        );
        p.line_segment(
            [
                pos2(inner.left(), y_of(inner, db, lo, hi)),
                pos2(inner.right(), y_of(inner, db, lo, hi)),
            ],
            Stroke::new(1.0_f32, c),
        );
    }
    for db in [-48, -36, -24, -12] {
        value(
            p,
            pos2(x_of(db as f32), inner.bottom() - 4.0),
            Align2::CENTER_BOTTOM,
            &db.to_string(),
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    // Unity line, the knee region, the curve.
    p.extend(Shape::dashed_line(
        &[inner.left_bottom(), inner.right_top()],
        Stroke::new(1.0_f32, color::GRID_STRONG),
        4.0,
        4.0,
    ));
    let (k0, k1) = (
        COMP_THRESHOLD - COMP_KNEE / 2.0,
        COMP_THRESHOLD + COMP_KNEE / 2.0,
    );
    p.rect_filled(
        Rect::from_x_y_ranges(x_of(k0)..=x_of(k1), inner.y_range()),
        0.0,
        color::COMP.gamma_multiply(0.06),
    );
    let pts: Vec<Pos2> = (0..=240)
        .map(|i| {
            let x = lo + (hi - lo) * i as f32 / 240.0;
            let y = comp_curve(x, COMP_THRESHOLD, COMP_RATIO, COMP_KNEE) + 2.0;
            pos2(x_of(x), y_of(inner, y, lo, hi))
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(2.2_f32, color::COMP)));
    // Threshold marker.
    let tx = x_of(COMP_THRESHOLD);
    p.extend(Shape::dashed_line(
        &[pos2(tx, inner.top()), pos2(tx, inner.bottom())],
        Stroke::new(1.0_f32, color::COMP.gamma_multiply(0.6)),
        3.0,
        3.0,
    ));
    // Current level on the curve.
    let level = -12.5;
    let out = comp_curve(level, COMP_THRESHOLD, COMP_RATIO, COMP_KNEE) + 2.0;
    let dot = pos2(x_of(level), y_of(inner, out, lo, hi));
    p.circle_filled(dot, 8.0, color::COMP.gamma_multiply(0.25));
    p.circle_filled(dot, 4.0, color::TEXT);
    value(
        p,
        inner.left_top() + vec2(8.0, 8.0),
        Align2::LEFT_TOP,
        "IN −12.5  OUT −13.2",
        size::CAPTION,
        color::TEXT_DIM,
    );
}

/// Gain reduction history: input level as a grey area from the bottom,
/// gain reduction in the module colour from the top. 0 to −12 dB of GR
/// over the full height.
fn comp_history_plot(p: &Painter, r: Rect) {
    well(p, r);
    let inner = r.shrink(1.0);
    let scale_w = 34.0;
    let plot = Rect::from_min_max(inner.min, pos2(inner.right() - scale_w, inner.bottom()));
    let data = comp_history();
    let x_of = |i: usize| plot.left() + plot.width() * i as f32 / (HISTORY - 1) as f32;
    let level_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, _))| pos2(x_of(i), y_of(plot, x, -60.0, 0.0)))
        .collect();
    let out_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, g))| pos2(x_of(i), y_of(plot, x + g, -60.0, 0.0)))
        .collect();
    fill_under(
        p,
        &level_pts,
        plot.bottom(),
        color::TEXT_FAINT.gamma_multiply(0.14),
    );
    fill_under(
        p,
        &out_pts,
        plot.bottom(),
        color::TEXT_DIM.gamma_multiply(0.16),
    );
    p.add(Shape::line(
        out_pts,
        Stroke::new(1.0_f32, color::TEXT_DIM.gamma_multiply(0.6)),
    ));
    // Threshold.
    dashed(
        p,
        y_of(plot, COMP_THRESHOLD, -60.0, 0.0),
        plot.left(),
        plot.right(),
        Stroke::new(1.0_f32, color::COMP.gamma_multiply(0.5)),
    );
    let gr_y = |g: f32| plot.top() + (-g / 12.0).clamp(0.0, 1.0) * plot.height();
    let gr_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(_, g))| pos2(x_of(i), gr_y(g)))
        .collect();
    fill_above(
        p,
        &gr_pts,
        plot.top(),
        color::GAIN_REDUCTION.gamma_multiply(0.16),
    );
    p.add(Shape::line(
        gr_pts,
        Stroke::new(1.6_f32, color::GAIN_REDUCTION),
    ));
    // GR scale.
    for g in [0, -3, -6, -9, -12] {
        let y = gr_y(g as f32);
        p.line_segment(
            [pos2(plot.right(), y), pos2(plot.right() + 4.0, y)],
            Stroke::new(1.0_f32, color::GRID_STRONG),
        );
        let align = match g {
            0 => Align2::LEFT_TOP,
            -12 => Align2::LEFT_BOTTOM,
            _ => Align2::LEFT_CENTER,
        };
        value(
            p,
            pos2(plot.right() + 7.0, y),
            align,
            &g.to_string(),
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    text(
        p,
        plot.left_bottom() + vec2(8.0, -6.0),
        Align2::LEFT_BOTTOM,
        "6 s",
        size::CAPTION,
        color::TEXT_FAINT,
    );
    badge(
        p,
        plot.right_bottom() + vec2(-8.0, -8.0),
        Align2::RIGHT_BOTTOM,
        "GR −2.4 dB",
        color::GAIN_REDUCTION,
    );
}

/// Filled area between a curve and a line above it.
fn fill_above(p: &Painter, pts: &[Pos2], top: f32, c: Color32) {
    let mut mesh = egui::Mesh::default();
    for w in pts.windows(2) {
        let i = mesh.vertices.len() as u32;
        for q in [pos2(w[0].x, top), pos2(w[1].x, top), w[1], w[0]] {
            mesh.colored_vertex(q, c);
        }
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    p.add(Shape::mesh(mesh));
}

// --- Limiter ---------------------------------------------------------------------

fn limiter_editor(p: &Painter, r: Rect) {
    let top = editor_title(
        p,
        r,
        "LIMITER",
        color::LIMITER,
        &["True peak · BS.1770 4×", "Lookahead 2 ms"],
    );
    let controls_h = 112.0;
    let plot = Rect::from_min_max(
        pos2(r.left() + space::M, top + space::S),
        pos2(r.right() - space::M, r.bottom() - controls_h),
    );
    limiter_plot(p, plot);

    let row = Rect::from_min_max(
        pos2(r.left() + space::M, plot.bottom() + space::S),
        r.max - vec2(space::M, space::M),
    );
    let cy = row.center().y + 4.0;
    let step = 82.0;
    knob(
        p,
        pos2(row.left() + 40.0, cy),
        "Input",
        "+12.0 dB",
        12.0 / 24.0,
        false,
        color::LIMITER,
    );
    knob(
        p,
        pos2(row.left() + 40.0 + step, cy),
        "Ceiling",
        "−1.0 dBTP",
        11.0 / 12.0,
        false,
        color::LIMITER,
    );
    knob(
        p,
        pos2(row.left() + 40.0 + 2.0 * step, cy),
        "Release",
        "100 ms",
        0.67,
        false,
        color::LIMITER,
    );
    let x = row.left() + 40.0 + 2.0 * step + 52.0;
    text(
        p,
        pos2(x, cy - 30.0),
        Align2::LEFT_CENTER,
        "Auto release",
        size::LABEL,
        color::TEXT_DIM,
    );
    pill(
        p,
        Rect::from_min_size(pos2(x, cy - 20.0), vec2(96.0, 22.0)),
        "On",
        true,
        color::LIMITER,
    );
    text(
        p,
        pos2(x, cy + 14.0),
        Align2::LEFT_CENTER,
        "Detection",
        size::LABEL,
        color::TEXT_DIM,
    );
    segmented(
        p,
        Rect::from_min_size(pos2(x, cy + 24.0), vec2(96.0, 22.0)),
        &["4×", "8×"],
        0,
        color::LIMITER,
    );

    // Read-outs on the right.
    let ro = Rect::from_min_max(pos2(x + 96.0 + space::XL, row.top() + space::XS), row.max);
    let cells = [
        ("GR", "−3.1", "dB", color::GAIN_REDUCTION),
        ("GR max", "−6.8", "dB", color::GAIN_REDUCTION),
        ("Out TP", "−1.0", "dBTP", color::TEXT),
    ];
    let w = ro.width() / cells.len() as f32;
    for (i, (label, v, unit, c)) in cells.iter().enumerate() {
        let x0 = ro.left() + w * i as f32;
        if i > 0 {
            p.line_segment(
                [pos2(x0, ro.top() + 6.0), pos2(x0, ro.bottom() - 6.0)],
                Stroke::new(1.0_f32, color::BORDER),
            );
        }
        let cx = x0 + w / 2.0;
        text(
            p,
            pos2(cx, ro.top() + 14.0),
            Align2::CENTER_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        );
        value(
            p,
            pos2(cx, ro.center().y + 4.0),
            Align2::CENTER_CENTER,
            v,
            size::READOUT,
            *c,
        );
        text(
            p,
            pos2(cx, ro.bottom() - 12.0),
            Align2::CENTER_CENTER,
            unit,
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
}

/// Level history before (module colour) and after (grey) the limiter
/// on a −24..0 dBFS scale, the ceiling, and the gain reduction as a
/// line from the top (0 to −12 dB over the full height).
fn limiter_plot(p: &Painter, r: Rect) {
    well(p, r);
    let inner = r.shrink(1.0);
    let scale_w = 34.0;
    let plot = Rect::from_min_max(inner.min, pos2(inner.right() - scale_w, inner.bottom()));
    let data = limiter_history();
    let (lo, hi) = (-24.0, 0.0);
    let x_of = |i: usize| plot.left() + plot.width() * i as f32 / (HISTORY - 1) as f32;
    let before: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, _))| pos2(x_of(i), y_of(plot, x, lo, hi)))
        .collect();
    let after: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(x, g))| pos2(x_of(i), y_of(plot, x + g, lo, hi)))
        .collect();
    fill_under(
        p,
        &before,
        plot.bottom(),
        color::LIMITER.gamma_multiply(0.55),
    );
    // Opaque, so the module colour shows only where the limiter acted.
    fill_under(p, &after, plot.bottom(), color::RAISED);
    p.add(Shape::line(after, Stroke::new(1.0_f32, color::TEXT_DIM)));
    for db in [-6.0, -12.0, -18.0] {
        let y = y_of(plot, db, lo, hi);
        p.line_segment(
            [pos2(plot.left(), y), pos2(plot.right(), y)],
            Stroke::new(1.0_f32, color::GRID),
        );
        value(
            p,
            pos2(plot.left() + 6.0, y - 1.0),
            Align2::LEFT_BOTTOM,
            &format!("{db:.0}"),
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    let ceil_y = y_of(plot, LIMIT_CEILING, lo, hi);
    dashed(
        p,
        ceil_y,
        plot.left(),
        plot.right(),
        Stroke::new(1.0_f32, color::LIMITER),
    );
    let gr_y = |g: f32| plot.top() + (-g / 12.0).clamp(0.0, 1.0) * plot.height();
    let gr_pts: Vec<Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &(_, g))| pos2(x_of(i), gr_y(g)))
        .collect();
    fill_above(
        p,
        &gr_pts,
        plot.top(),
        color::GAIN_REDUCTION.gamma_multiply(0.12),
    );
    p.add(Shape::line(
        gr_pts,
        PathStroke::new(1.8_f32, color::GAIN_REDUCTION),
    ));
    for g in [0, -3, -6, -9, -12] {
        let y = gr_y(g as f32);
        p.line_segment(
            [pos2(plot.right(), y), pos2(plot.right() + 4.0, y)],
            Stroke::new(1.0_f32, color::GRID_STRONG),
        );
        let align = match g {
            0 => Align2::LEFT_TOP,
            -12 => Align2::LEFT_BOTTOM,
            _ => Align2::LEFT_CENTER,
        };
        value(
            p,
            pos2(plot.right() + 7.0, y),
            align,
            &g.to_string(),
            size::CAPTION,
            color::GAIN_REDUCTION.gamma_multiply(0.8),
        );
    }
    badge(
        p,
        plot.right_bottom() + vec2(-8.0, -8.0),
        Align2::RIGHT_BOTTOM,
        "ceiling −1.0 dBTP",
        color::LIMITER,
    );
    text(
        p,
        plot.left_bottom() + vec2(8.0, -6.0),
        Align2::LEFT_BOTTOM,
        "6 s",
        size::CAPTION,
        color::TEXT_FAINT,
    );
}

// --- Meter column --------------------------------------------------------------

const METER_FLOOR: f32 = -60.0;

/// Vertical level bar, `METER_FLOOR`..0 dBFS, with a peak-hold tick.
fn meter_bar(p: &Painter, r: Rect, db: f32, hold: f32) {
    p.rect_filled(r, CornerRadius::same(2), color::WELL);
    let y = |db: f32| y_of(r, db, METER_FLOOR, 0.0);
    let zones = [
        (METER_FLOOR, -6.0, color::METER_OK),
        (-6.0, -1.0, color::METER_HOT),
        (-1.0, 0.0, color::METER_OVER),
    ];
    for (lo, hi, c) in zones {
        if db <= lo {
            break;
        }
        let top = y(db.min(hi));
        p.rect_filled(
            Rect::from_min_max(pos2(r.left(), top), pos2(r.right(), y(lo))),
            0.0,
            c,
        );
    }
    let hy = y(hold);
    let hc = if hold > -1.0 {
        color::METER_OVER
    } else if hold > -6.0 {
        color::METER_HOT
    } else {
        color::METER_OK
    };
    p.line_segment(
        [pos2(r.left(), hy), pos2(r.right(), hy)],
        Stroke::new(2.0_f32, hc),
    );
}

fn meters(p: &Painter, r: Rect) {
    panel(p, r);
    let x0 = r.left() + space::M;
    let x1 = r.right() - space::M;
    text(
        p,
        pos2(x0, r.top() + 20.0),
        Align2::LEFT_CENTER,
        "LEVELS",
        size::LABEL,
        color::TEXT_DIM,
    );

    // Bars: IN L R, scale, OUT L R.
    let bars_top = r.top() + 52.0;
    let bars_h = 170.0;
    let bw = 11.0;
    let col = |x: f32| Rect::from_min_size(pos2(x, bars_top), vec2(bw, bars_h));
    let in_x = x0 + 14.0;
    let out_x = x1 - 14.0 - 2.0 * bw - 3.0;
    let scale_x = (in_x + 2.0 * bw + 3.0 + out_x) / 2.0;
    meter_bar(p, col(in_x), -9.6, -6.8);
    meter_bar(p, col(in_x + bw + 3.0), -10.4, -7.3);
    meter_bar(p, col(out_x), -2.1, -1.0);
    meter_bar(p, col(out_x + bw + 3.0), -2.6, -1.0);
    let s = Rect::from_min_size(pos2(scale_x, bars_top), vec2(0.0, bars_h));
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
        (in_x, "IN", "−6.8", color::TEXT_DIM),
        (out_x, "OUT", "−1.0", color::METER_HOT),
    ] {
        let cx = x + bw + 1.5;
        value(
            p,
            pos2(cx, bars_top - 12.0),
            Align2::CENTER_CENTER,
            peak,
            size::VALUE,
            c,
        );
        text(
            p,
            pos2(cx, bars_top + bars_h + 12.0),
            Align2::CENTER_CENTER,
            label,
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }

    // Output gain.
    let gy = bars_top + bars_h + 36.0;
    text(
        p,
        pos2(x0, gy),
        Align2::LEFT_CENTER,
        "Output gain",
        size::LABEL,
        color::TEXT_DIM,
    );
    let g = Rect::from_min_size(pos2(x1 - 70.0, gy - 11.0), vec2(70.0, 22.0));
    p.rect(
        g,
        CornerRadius::same(radius::CONTROL),
        color::WELL,
        Stroke::new(1.0_f32, color::BORDER),
        egui::StrokeKind::Inside,
    );
    value(
        p,
        g.center(),
        Align2::CENTER_CENTER,
        "0.0 dB",
        size::VALUE,
        color::TEXT,
    );

    // Loudness.
    let ly = gy + 26.0;
    p.line_segment(
        [pos2(x0, ly), pos2(x1, ly)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    text(
        p,
        pos2(x0, ly + 18.0),
        Align2::LEFT_CENTER,
        "LOUDNESS",
        size::LABEL,
        color::TEXT_DIM,
    );
    let big = value(
        p,
        pos2(x0, ly + 50.0),
        Align2::LEFT_CENTER,
        "−9.8",
        size::READOUT + 6.0,
        color::TEXT,
    );
    text(
        p,
        pos2(big.right() + 6.0, ly + 54.0),
        Align2::LEFT_CENTER,
        "LUFS integrated",
        size::CAPTION,
        color::TEXT_FAINT,
    );
    let rows = [
        ("Momentary", "−8.7", "LUFS", color::TEXT),
        ("Short-term", "−9.4", "LUFS", color::TEXT),
        ("Range", "4.2", "LU", color::TEXT),
        ("True peak", "−1.0", "dBTP", color::METER_HOT),
    ];
    for (k, (label, v, unit, c)) in rows.iter().enumerate() {
        let y = ly + 82.0 + k as f32 * 20.0;
        text(
            p,
            pos2(x0, y),
            Align2::LEFT_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        );
        value(
            p,
            pos2(x1 - 34.0, y),
            Align2::RIGHT_CENTER,
            v,
            size::VALUE + 1.0,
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
    let reset = Rect::from_min_max(
        pos2(x0, r.bottom() - space::M - 24.0),
        pos2(x1, r.bottom() - space::M),
    );
    pill(p, reset, "Reset meters", false, color::EQ);
}
