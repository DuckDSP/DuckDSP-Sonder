//! Design mock of the phase 4 editor (ADR 0006, É7).
//!
//! Same window and areas as the shipped editor (1100 × 660 points):
//! header, the chain of seven cards (six reorderable modules, then the
//! fixed limiter), the editor of the selected module and the meter
//! column. The four new panels (dynamic EQ, multiband, imager, exciter)
//! are drawn with the [`theme`](crate::theme) tokens over fixed, made-up
//! data, for Vincent's review before they are built (É8 to É10).
//!
//! Direction kept from phase 2 (Vincent, 27/10): FabFilter-like, airy,
//! the graph first; one accent per module through its card, curves and
//! knobs.

use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use mastering_protocol::{DynEqBand, DynEqMode, DynEqType, EqChannel, ExciterCharacter};

use crate::mock::{MockLayout, mock_spectrum_db};
use crate::paint::*;
use crate::scale::{self, GraphMap};
use crate::theme::{color, radius, size, space};

pub use crate::mock::{MOCK_H as MOCK4_H, MOCK_W as MOCK4_W};

/// The module shown in the editor area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mock4Page {
    DynamicEq,
    Multiband,
    Imager,
    Exciter,
}

impl Mock4Page {
    pub const ALL: [Self; 4] = [
        Self::DynamicEq,
        Self::Multiband,
        Self::Imager,
        Self::Exciter,
    ];

    /// File-name friendly name.
    #[must_use]
    pub fn slug(self) -> &'static str {
        match self {
            Self::DynamicEq => "dynamic-eq",
            Self::Multiband => "multiband",
            Self::Imager => "imager",
            Self::Exciter => "exciter",
        }
    }
}

/// Draw the whole mock into `ui`, which should be `MOCK_W × MOCK_H`
/// points (or the same size scaled by `zoom`, shown in the header).
pub fn draw_mock4(ui: &mut egui::Ui, page: Mock4Page, zoom: f32) {
    let full = ui.max_rect();
    let p = ui.painter().clone();
    gradient_v(&p, full, color::BG, Color32::from_rgb(0x07, 0x0B, 0x11));
    let l = MockLayout::new(full);
    header(&p, l.header, zoom);
    chain(&p, l.chain, Some(page));
    panel(&p, l.editor);
    match page {
        Mock4Page::DynamicEq => dyn_eq_editor(&p, l.editor),
        Mock4Page::Multiband => multiband_editor(&p, l.editor),
        Mock4Page::Imager => imager_editor(&p, l.editor),
        Mock4Page::Exciter => exciter_editor(&p, l.editor),
    }
    meters(&p, l.meters);
}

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
    let h = 34.0;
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

// --- Chain --------------------------------------------------------------------------

/// One card of the chain: page it opens (if a phase 4 panel), name,
/// summary, accent, on.
struct Card {
    page: Option<Mock4Page>,
    name: &'static str,
    sub: &'static str,
    accent: Color32,
    on: bool,
}

const CARDS: [Card; 7] = [
    Card {
        page: None,
        name: "EQ",
        sub: "5 bands",
        accent: color::EQ,
        on: true,
    },
    Card {
        page: Some(Mock4Page::DynamicEq),
        name: "DYN EQ",
        sub: "2 bands",
        accent: color::DYN_EQ,
        on: true,
    },
    Card {
        page: None,
        name: "COMP",
        sub: "GR 2.4",
        accent: color::COMP,
        on: true,
    },
    Card {
        page: Some(Mock4Page::Multiband),
        name: "MULTI",
        sub: "4 bands",
        accent: color::MULTIBAND,
        on: true,
    },
    Card {
        page: Some(Mock4Page::Exciter),
        name: "EXCITER",
        sub: "Tape 6 dB",
        accent: color::EXCITER,
        on: true,
    },
    Card {
        page: Some(Mock4Page::Imager),
        name: "IMAGER",
        sub: "Mono 120",
        accent: color::IMAGER,
        on: true,
    },
    Card {
        page: None,
        name: "LIMITER",
        sub: "-1.0 dBTP",
        accent: color::LIMITER,
        on: true,
    },
];

pub(crate) fn chain(p: &Painter, r: Rect, page: Option<Mock4Page>) {
    let y = r.center().y;
    let left = r.left() + space::XL;
    text(
        p,
        pos2(left, y),
        Align2::LEFT_CENTER,
        "IN",
        size::BODY,
        color::TEXT_DIM,
    );
    let out_w = 34.0;
    let x0 = left + 28.0;
    let x1 = r.right() - space::XL - out_w;
    let gap = 18.0;
    let card_w = (x1 - x0 - gap * 6.0) / 7.0;
    for (i, c) in CARDS.iter().enumerate() {
        let x = x0 + i as f32 * (card_w + gap);
        // The limiter is set apart: the reorderable section ends here.
        let card = Rect::from_min_size(pos2(x, y - 24.0), vec2(card_w, 48.0));
        let selected = page.is_some() && c.page == page;
        let rad = CornerRadius::same(radius::CONTROL + 2);
        if selected {
            gradient_v(
                p,
                card.shrink(1.0),
                c.accent.gamma_multiply(0.16),
                c.accent.gamma_multiply(0.04),
            );
            p.rect_stroke(
                card,
                rad,
                Stroke::new(1.5_f32, c.accent),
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
            Rect::from_min_size(card.min + vec2(1.0, 1.0), vec2(3.0, card.height() - 2.0)),
            CornerRadius {
                nw: radius::CONTROL + 1,
                sw: radius::CONTROL + 1,
                ne: 0,
                se: 0,
            },
            c.accent,
        );
        let dot = pos2(card.left() + 18.0, y - 8.0);
        if c.on {
            glow(p, dot, 4.5, c.accent);
            p.circle_filled(dot, 4.5, c.accent);
        }
        text(
            p,
            pos2(card.left() + 29.0, y - 8.0),
            Align2::LEFT_CENTER,
            c.name,
            size::LABEL,
            if selected {
                color::TEXT
            } else {
                color::TEXT_DIM
            },
        );
        value(
            p,
            pos2(card.left() + 11.0, y + 11.0),
            Align2::LEFT_CENTER,
            c.sub,
            size::CAPTION - 1.5,
            color::TEXT_FAINT,
        );
        if i < 6 {
            // Grip: drag a card onto another to swap them.
            for row in 0..3 {
                for col in 0..2 {
                    p.circle_filled(
                        pos2(
                            card.right() - 13.0 + col as f32 * 4.0,
                            y - 12.0 + row as f32 * 4.0,
                        ),
                        1.2,
                        color::TEXT_FAINT,
                    );
                }
            }
        }
        if i < 6 {
            let gx = card.right() + gap / 2.0;
            if i == 5 {
                // Between the reorderable section and the limiter.
                p.line_segment(
                    [pos2(gx, y - 20.0), pos2(gx, y + 20.0)],
                    Stroke::new(1.0_f32, color::GRID_STRONG),
                );
            } else {
                text(
                    p,
                    pos2(gx, y - 1.0),
                    Align2::CENTER_CENTER,
                    "›",
                    17.0,
                    color::TEXT_FAINT,
                );
            }
        }
    }
    text(
        p,
        pos2(r.right() - space::XL, y),
        Align2::RIGHT_CENTER,
        "OUT",
        size::BODY,
        color::TEXT_DIM,
    );
}

// --- Shared plot helpers --------------------------------------------------------------

/// Frequency grid and axis labels in `plot`; vertical labels from
/// `gains` (dB) mapped by `y`.
pub(crate) fn freq_grid(p: &Painter, plot: Rect, map: &GraphMap, gains: &[(f64, f32)], unit: &str) {
    let inner = map.rect;
    let clip = p.with_clip_rect(inner);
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
    for &(g, y) in gains {
        clip.line_segment(
            [pos2(inner.left(), y), pos2(inner.right(), y)],
            Stroke::new(
                1.0_f32,
                if g == 0.0 {
                    color::GRID_STRONG
                } else {
                    color::GRID
                },
            ),
        );
        let lab = if g > 0.0 {
            format!("+{g:.0}{unit}")
        } else {
            format!("{g:.0}{unit}")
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
}

/// Analyzer trace (made-up mix) behind a plot, −120..−20 dBFS.
pub(crate) fn spectrum(p: &Painter, map: &GraphMap, tilt: impl Fn(f64) -> f64, c: Color32) {
    let inner = map.rect;
    let clip = p.with_clip_rect(inner);
    let n = 300;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let f = scale::unit_to_freq(f64::from(i) / f64::from(n));
            let db = mock_spectrum_db(f) + tilt(f);
            let u = ((db + 120.0) / 100.0).clamp(0.0, 1.0) as f32;
            pos2(map.x(f), inner.bottom() - u * inner.height())
        })
        .collect();
    fill_to(
        &clip,
        &pts,
        inner.bottom(),
        c.gamma_multiply(0.16),
        c.gamma_multiply(0.02),
    );
    clip.add(Shape::line(
        pts,
        Stroke::new(1.0_f32, c.gamma_multiply(0.5)),
    ));
}

/// Rounded tag, filled in `accent` when lit.
pub(crate) fn tag(p: &Painter, r: Rect, label: &str, lit: bool, accent: Color32) {
    if lit {
        rounded(p, r, radius::CONTROL, accent.gamma_multiply(0.85), accent);
        text(
            p,
            r.center(),
            Align2::CENTER_CENTER,
            label,
            size::LABEL,
            color::BG,
        );
    } else {
        rounded(p, r, radius::CONTROL, color::RAISED, color::BORDER);
        text(
            p,
            r.center(),
            Align2::CENTER_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        );
    }
}

/// Small knob with its label above and value below, for dense rows.
fn small_knob(p: &Painter, c: Pos2, label: &str, val: &str, t: f32, accent: Color32) {
    text(
        p,
        c - vec2(0.0, 30.0),
        Align2::CENTER_CENTER,
        label,
        size::LABEL,
        color::TEXT_DIM,
    );
    knob(p, c, 16.0, t, false, accent);
    value(
        p,
        c + vec2(0.0, 29.0),
        Align2::CENTER_CENTER,
        val,
        size::VALUE,
        color::TEXT,
    );
}

/// Bottom area for the controls, the rest above for the graph.
fn split(r: Rect, top: f32, controls_h: f32) -> (Rect, Rect) {
    let controls = Rect::from_min_max(
        pos2(r.left() + space::L, r.bottom() - space::L - controls_h),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    let graph = Rect::from_min_max(
        pos2(r.left() + space::L + 38.0, top),
        pos2(r.right() - space::L, controls.top() - space::M - 22.0),
    );
    (graph, controls)
}

// --- Dynamic EQ -------------------------------------------------------------------

const DYN_COLORS: [Color32; 4] = [
    Color32::from_rgb(0x2C, 0xD5, 0xE8),
    Color32::from_rgb(0xFF, 0x7A, 0xA8),
    Color32::from_rgb(0x9B, 0x8C, 0xFF),
    Color32::from_rgb(0xF5, 0xC5, 0x4B),
];

fn dyn_bands() -> [DynEqBand; 4] {
    let band = |kind, freq_hz, q, threshold_db, range_db, mode, channel, enabled| DynEqBand {
        enabled,
        kind,
        freq_hz,
        q,
        threshold_db,
        ratio: 3.0,
        range_db,
        mode,
        attack_ms: 5.0,
        release_ms: 120.0,
        channel,
    };
    [
        band(
            DynEqType::LowShelf,
            110.0,
            0.7,
            -26.0,
            -4.0,
            DynEqMode::Above,
            EqChannel::Stereo,
            true,
        ),
        band(
            DynEqType::Bell,
            6_500.0,
            3.0,
            -34.0,
            -7.0,
            DynEqMode::Above,
            EqChannel::Mid,
            true,
        ),
        band(
            DynEqType::Bell,
            900.0,
            1.0,
            -40.0,
            4.0,
            DynEqMode::Below,
            EqChannel::Side,
            false,
        ),
        band(
            DynEqType::HighShelf,
            12_000.0,
            0.7,
            -30.0,
            3.0,
            DynEqMode::Below,
            EqChannel::Stereo,
            false,
        ),
    ]
}

/// Gain each band applies now (made-up program), dB.
const DYN_NOW: [f64; 4] = [-2.6, -5.1, 0.0, 0.0];

fn dyn_eq_editor(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "DYNAMIC EQ", color::DYN_EQ);
    let d = dropdown(p, pos2(r.right() - space::L, ty), Some("Range"), "±18 dB");
    dropdown(
        p,
        pos2(d.left() - space::S, ty),
        Some("Analyzer"),
        "Pre + Post",
    );
    let (plot, controls) = split(r, ty + 28.0, 128.0);
    well(p, plot);
    let inner = plot.shrink(1.0);
    let range = 18.0;
    let gy = |g: f64| inner.top() + ((range - g) / (2.0 * range)) as f32 * inner.height();
    let map = GraphMap { rect: inner };
    let gains: Vec<(f64, f32)> = [-18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0]
        .iter()
        .map(|&g| (g, gy(g)))
        .collect();
    freq_grid(p, plot, &map, &gains, "");
    spectrum(p, &map, |_| 0.0, color::TEXT_FAINT);
    let clip = p.with_clip_rect(inner);
    let bands = dyn_bands();
    let n = 300;
    let freq = |i: usize| scale::unit_to_freq(i as f64 / n as f64);
    for (b, band) in bands.iter().enumerate() {
        if !band.enabled {
            continue;
        }
        let c = DYN_COLORS[b];
        // Range: what the band does at most (dashed outline), and what it
        // does now (filled).
        let full: Vec<Pos2> = (0..=n)
            .map(|i| {
                let f = freq(i);
                pos2(
                    map.x(f),
                    gy(mastering_dsp::dyn_eq_band_response_db(
                        band,
                        48_000.0,
                        f,
                        band.range_db,
                    )),
                )
            })
            .collect();
        clip.extend(Shape::dashed_line(
            &full,
            Stroke::new(1.2_f32, c.gamma_multiply(0.7)),
            4.0,
            3.0,
        ));
        let now: Vec<Pos2> = (0..=n)
            .map(|i| {
                let f = freq(i);
                pos2(
                    map.x(f),
                    gy(mastering_dsp::dyn_eq_band_response_db(
                        band, 48_000.0, f, DYN_NOW[b],
                    )),
                )
            })
            .collect();
        fill_to(
            &clip,
            &now,
            gy(0.0),
            c.gamma_multiply(0.35),
            c.gamma_multiply(0.05),
        );
    }
    // Total curve now.
    let total: Vec<Pos2> = (0..=n)
        .map(|i| {
            let f = freq(i);
            let g: f64 = bands
                .iter()
                .zip(DYN_NOW)
                .filter(|(b, _)| b.enabled)
                .map(|(b, now)| mastering_dsp::dyn_eq_band_response_db(b, 48_000.0, f, now))
                .sum();
            pos2(map.x(f), gy(g))
        })
        .collect();
    glowing_line(&clip, total, 2.0, color::TEXT);
    // Nodes at the band's frequency, on its current gain; a ring shows
    // the range.
    for (b, band) in bands.iter().enumerate() {
        let c = DYN_COLORS[b];
        let x = map.x(band.freq_hz);
        let node = pos2(x, gy(DYN_NOW[b]));
        if band.enabled {
            let ring = pos2(x, gy(band.range_db));
            p.line_segment([node, ring], Stroke::new(1.5_f32, c.gamma_multiply(0.6)));
            p.circle_stroke(ring, 5.0, Stroke::new(1.5_f32, c));
            glow(p, node, 8.0, c);
            p.circle_filled(node, 8.0, c);
            if b == 1 {
                p.circle_stroke(node, 11.0, Stroke::new(1.5_f32, color::TEXT));
            }
        } else {
            p.circle_stroke(
                pos2(x, gy(0.0)),
                7.0,
                Stroke::new(1.5_f32, c.gamma_multiply(0.5)),
            );
        }
        // Channel letter for M/S bands.
        let letter = match band.channel {
            EqChannel::Mid => Some("M"),
            EqChannel::Side => Some("S"),
            EqChannel::Stereo => None,
        };
        if let Some(l) = letter {
            value(
                p,
                node + vec2(14.0, -14.0),
                Align2::CENTER_CENTER,
                l,
                size::CAPTION,
                c,
            );
        }
    }

    // Band chips.
    let chips = Rect::from_min_size(controls.min, vec2(controls.width(), 34.0));
    let names = ["1 Low shelf", "2 Bell · M", "3 Off", "4 Off"];
    let cw = (chips.width() - 3.0 * space::S) / 4.0;
    for (b, name) in names.iter().enumerate() {
        let cr = Rect::from_min_size(
            pos2(chips.left() + b as f32 * (cw + space::S), chips.top()),
            vec2(cw, chips.height()),
        );
        let selected = b == 1;
        let c = DYN_COLORS[b];
        if selected {
            rounded(p, cr, radius::CONTROL, c.gamma_multiply(0.14), c);
        } else {
            rounded(p, cr, radius::CONTROL, color::RAISED, color::BORDER);
        }
        let on = bands[b].enabled;
        text(
            p,
            pos2(cr.left() + space::M, cr.center().y),
            Align2::LEFT_CENTER,
            name,
            size::BODY,
            if on { color::TEXT } else { color::TEXT_FAINT },
        );
        if on {
            // Live gain of the band.
            value(
                p,
                pos2(cr.right() - space::M, cr.center().y),
                Align2::RIGHT_CENTER,
                &format!("{:+.1} dB", DYN_NOW[b]),
                size::VALUE,
                c,
            );
        }
    }
    // Selected band.
    let row = Rect::from_min_max(
        pos2(controls.left(), chips.bottom() + space::S),
        controls.max,
    );
    rounded(p, row, radius::PANEL, color::WELL, color::BORDER);
    let c = DYN_COLORS[1];
    let cy = row.center().y + 4.0;
    let seg_w = 150.0;
    let mode = Rect::from_min_size(
        pos2(row.left() + space::M, row.top() + 10.0),
        vec2(seg_w, 26.0),
    );
    segmented(p, mode, &["Above", "Below"], 0, c);
    let ch = Rect::from_min_size(pos2(mode.left(), mode.bottom() + 8.0), vec2(seg_w, 26.0));
    segmented(p, ch, &["St", "Mid", "Side"], 1, c);
    let knobs = [
        ("Freq", "6.50 kHz", 0.72),
        ("Q", "3.00", 0.55),
        ("Threshold", "-34 dB", 0.43),
        ("Ratio", "3.0:1", 0.35),
        ("Range", "-7.0 dB", 0.31),
        ("Attack", "5 ms", 0.4),
        ("Release", "120 ms", 0.45),
    ];
    let x0 = mode.right() + 40.0;
    let step = (row.right() - space::M - x0) / knobs.len() as f32;
    for (i, (l, v, t)) in knobs.iter().enumerate() {
        small_knob(p, pos2(x0 + step * (i as f32 + 0.5), cy), l, v, *t, c);
    }
}

// --- Multiband ----------------------------------------------------------------------

const MB_XOVER: [f64; 3] = [120.0, 1_000.0, 5_000.0];
const MB_GR: [f32; 4] = [3.2, 1.1, 2.0, 0.4];
const MB_COLORS: [Color32; 4] = [
    Color32::from_rgb(0xFF, 0x8A, 0x3D),
    Color32::from_rgb(0xF5, 0xC5, 0x4B),
    Color32::from_rgb(0x5E, 0xD0, 0x8C),
    Color32::from_rgb(0x3D, 0xA9, 0xFF),
];

fn band_edges() -> [(f64, f64); 4] {
    [
        (scale::FREQ_MIN, MB_XOVER[0]),
        (MB_XOVER[0], MB_XOVER[1]),
        (MB_XOVER[1], MB_XOVER[2]),
        (MB_XOVER[2], scale::FREQ_MAX),
    ]
}

/// Crossover handle: a vertical line through the plot, a grip on top
/// with the frequency.
fn crossover(p: &Painter, map: &GraphMap, f: f64, c: Color32) {
    let inner = map.rect;
    let x = map.x(f);
    p.line_segment(
        [pos2(x, inner.top()), pos2(x, inner.bottom())],
        Stroke::new(1.5_f32, c.gamma_multiply(0.8)),
    );
    let grip = Rect::from_center_size(pos2(x, inner.top() + 12.0), vec2(56.0, 20.0));
    rounded(
        p,
        grip,
        radius::CONTROL,
        color::RAISED,
        c.gamma_multiply(0.8),
    );
    value(
        p,
        grip.center(),
        Align2::CENTER_CENTER,
        &scale::format_hz(f),
        size::CAPTION - 1.5,
        color::TEXT,
    );
}

fn multiband_editor(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "MULTIBAND", color::MULTIBAND);
    let d = dropdown(p, pos2(r.right() - space::L, ty), Some("Detection"), "RMS");
    let seg = Rect::from_min_size(
        pos2(d.left() - space::S - 150.0, ty - 14.0),
        vec2(150.0, 28.0),
    );
    segmented(p, seg, &["3 bands", "4 bands"], 1, color::MULTIBAND);

    let (plot, controls) = split(r, ty + 28.0, 176.0);
    well(p, plot);
    let inner = plot.shrink(1.0);
    let map = GraphMap { rect: inner };
    let gy = |g: f32| inner.top() + 24.0 + g / 12.0 * (inner.height() - 30.0);
    let gains: Vec<(f64, f32)> = Vec::new();
    freq_grid(p, plot, &map, &gains, "");
    // Band tints and their gain reduction, hanging from the top.
    let clip = p.with_clip_rect(inner);
    for (b, (lo, hi)) in band_edges().into_iter().enumerate() {
        let c = MB_COLORS[b];
        let br = Rect::from_min_max(
            pos2(map.x(lo), inner.top()),
            pos2(map.x(hi), inner.bottom()),
        );
        clip.rect_filled(br, 0.0, c.gamma_multiply(0.05));
        let gr = Rect::from_min_max(
            pos2(br.left() + 10.0, inner.top() + 24.0),
            pos2(br.right() - 10.0, gy(MB_GR[b])),
        );
        gradient_v(
            &clip,
            gr,
            color::GAIN_REDUCTION.gamma_multiply(0.15),
            color::GAIN_REDUCTION.gamma_multiply(0.55),
        );
        clip.line_segment(
            [gr.left_bottom(), gr.right_bottom()],
            Stroke::new(2.0_f32, color::GAIN_REDUCTION),
        );
        value(
            p,
            pos2(br.center().x, gr.bottom() + 12.0),
            Align2::CENTER_CENTER,
            &format!("-{:.1} dB", MB_GR[b]),
            size::VALUE,
            color::GAIN_REDUCTION,
        );
    }
    spectrum(p, &map, |_| 0.0, color::MULTIBAND);
    for (i, f) in MB_XOVER.into_iter().enumerate() {
        crossover(p, &map, f, MB_COLORS[i + 1]);
    }
    value(
        p,
        pos2(inner.left() + 8.0, inner.bottom() - 10.0),
        Align2::LEFT_CENTER,
        "GR 0–12 dB",
        size::CAPTION - 1.5,
        color::TEXT_FAINT,
    );

    // One column per band.
    let cols = 4;
    let gap = space::S;
    let cw = (controls.width() - gap * (cols as f32 - 1.0)) / cols as f32;
    let names = ["LOW", "LOW MID", "HIGH MID", "HIGH"];
    let ranges = ["20–120 Hz", "120 Hz–1 kHz", "1–5 kHz", "5–20 kHz"];
    let settings = [
        ("-24", "3.0", "20", "200", "+1.0"),
        ("-28", "2.0", "10", "150", "0.0"),
        ("-26", "2.5", "5", "100", "0.0"),
        ("-32", "2.0", "1", "60", "+0.5"),
    ];
    for b in 0..cols {
        let c = MB_COLORS[b];
        let col = Rect::from_min_size(
            pos2(controls.left() + b as f32 * (cw + gap), controls.top()),
            vec2(cw, controls.height()),
        );
        rounded(p, col, radius::PANEL, color::WELL, color::BORDER);
        p.rect_filled(
            Rect::from_min_size(col.min + vec2(10.0, 0.0), vec2(cw - 20.0, 2.5)),
            1.0,
            c,
        );
        text(
            p,
            pos2(col.left() + space::M, col.top() + 18.0),
            Align2::LEFT_CENTER,
            names[b],
            size::LABEL,
            color::TEXT,
        );
        value(
            p,
            pos2(col.left() + space::M, col.top() + 36.0),
            Align2::LEFT_CENTER,
            ranges[b],
            size::CAPTION - 1.5,
            color::TEXT_FAINT,
        );
        // Solo and bypass.
        let s = Rect::from_min_size(pos2(col.right() - 58.0, col.top() + 9.0), vec2(22.0, 20.0));
        tag(p, s, "S", b == 3 && false, color::METER_HOT);
        let m = Rect::from_min_size(pos2(col.right() - 32.0, col.top() + 9.0), vec2(22.0, 20.0));
        tag(p, m, "B", false, color::TEXT_DIM);
        let (th, ra, at, re, mk) = settings[b];
        let ky = col.top() + 90.0;
        small_knob(
            p,
            pos2(col.left() + cw * 0.27, ky),
            "Thresh",
            &format!("{th} dB"),
            0.55,
            c,
        );
        small_knob(
            p,
            pos2(col.left() + cw * 0.73, ky),
            "Ratio",
            &format!("{ra}:1"),
            0.3,
            c,
        );
        let line = |y: f32, l: &str, v: String| {
            text(
                p,
                pos2(col.left() + space::M, y),
                Align2::LEFT_CENTER,
                l,
                size::CAPTION - 1.5,
                color::TEXT_FAINT,
            );
            value(
                p,
                pos2(col.right() - space::M, y),
                Align2::RIGHT_CENTER,
                &v,
                size::CAPTION - 1.5,
                color::TEXT_DIM,
            );
        };
        line(col.bottom() - 30.0, "Att / Rel", format!("{at} / {re} ms"));
        line(col.bottom() - 13.0, "Makeup", format!("{mk} dB"));
    }
}

// --- Imager ---------------------------------------------------------------------------

const IM_XOVER: [f64; 3] = [200.0, 2_000.0, 6_000.0];
const IM_WIDTH: [f32; 4] = [0.0, 90.0, 120.0, 150.0];
const IM_CORR: [f32; 4] = [0.98, 0.71, 0.42, 0.18];
const MONO_HZ: f64 = 120.0;

fn imager_editor(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "IMAGER", color::IMAGER);
    let scope_w = 196.0;
    let (graph, controls) = split(r, ty + 28.0, 110.0);
    let plot = Rect::from_min_max(
        graph.min,
        pos2(graph.right() - scope_w - space::L, graph.bottom()),
    );
    well(p, plot);
    let inner = plot.shrink(1.0);
    let map = GraphMap { rect: inner };
    let wy = |w: f32| inner.bottom() - w / 200.0 * (inner.height() - 30.0);
    let gains: Vec<(f64, f32)> = [0.0, 50.0, 100.0, 150.0, 200.0]
        .iter()
        .map(|&w| (w, wy(w as f32)))
        .collect();
    freq_grid(p, plot, &map, &gains, "%");
    let clip = p.with_clip_rect(inner);
    // Mono bass: no side below its frequency.
    let mono = Rect::from_min_max(inner.min, pos2(map.x(MONO_HZ), inner.bottom()));
    clip.rect_filled(mono, 0.0, color::IMAGER.gamma_multiply(0.06));
    for k in 0..40 {
        let x = mono.left() + k as f32 * 9.0 - 200.0;
        clip.line_segment(
            [pos2(x, mono.bottom()), pos2(x + 200.0, mono.top())],
            Stroke::new(1.0_f32, color::IMAGER.gamma_multiply(0.10)),
        );
    }
    value(
        p,
        pos2(mono.center().x, inner.center().y),
        Align2::CENTER_CENTER,
        "MONO",
        size::CAPTION - 1.5,
        color::IMAGER,
    );
    let mut edges = vec![scale::FREQ_MIN];
    edges.extend(IM_XOVER);
    edges.push(scale::FREQ_MAX);
    for b in 0..4 {
        let (x0, x1) = (map.x(edges[b]), map.x(edges[b + 1]));
        let top = wy(IM_WIDTH[b]);
        let bar = Rect::from_min_max(pos2(x0 + 6.0, top), pos2(x1 - 6.0, inner.bottom()));
        gradient_v(
            &clip,
            bar,
            color::IMAGER.gamma_multiply(0.45),
            color::IMAGER.gamma_multiply(0.06),
        );
        clip.line_segment(
            [bar.left_top(), bar.right_top()],
            Stroke::new(2.5_f32, color::IMAGER),
        );
        let label_y = (top - 14.0)
            .max(inner.top() + 40.0)
            .min(inner.bottom() - 36.0);
        value(
            p,
            pos2(bar.center().x, label_y),
            Align2::CENTER_CENTER,
            &format!("{:.0} %", IM_WIDTH[b]),
            size::VALUE,
            color::TEXT,
        );
        // Band correlation at the foot of the bar.
        value(
            p,
            pos2(bar.center().x, inner.bottom() - 12.0),
            Align2::CENTER_CENTER,
            &format!("corr {:+.2}", IM_CORR[b]),
            size::CAPTION - 1.5,
            color::TEXT_FAINT,
        );
    }
    dashed(
        &clip,
        wy(100.0),
        inner.left(),
        inner.right(),
        Stroke::new(1.0_f32, color::TEXT_FAINT),
    );
    for f in IM_XOVER {
        crossover(p, &map, f, color::IMAGER);
    }

    // Vectorscope, correlation, mono loss.
    let scope = Rect::from_min_size(
        pos2(plot.right() + space::L, plot.top()),
        vec2(scope_w, scope_w),
    );
    well(p, scope);
    let c = scope.center();
    let rr = scope_w / 2.0 - 14.0;
    for (a, b) in [
        (vec2(0.0, -rr), vec2(0.0, rr)),
        (vec2(-rr, 0.0), vec2(rr, 0.0)),
    ] {
        p.line_segment([c + a, c + b], Stroke::new(1.0_f32, color::GRID_STRONG));
    }
    let diamond = vec![
        c + vec2(0.0, -rr),
        c + vec2(rr, 0.0),
        c + vec2(0.0, rr),
        c + vec2(-rr, 0.0),
        c + vec2(0.0, -rr),
    ];
    p.add(Shape::line(
        diamond,
        Stroke::new(1.0_f32, color::GRID_STRONG),
    ));
    for (l, pos) in [
        ("M", c + vec2(0.0, -rr - 7.0)),
        ("L", c + vec2(-rr * 0.75, -rr * 0.75)),
        ("R", c + vec2(rr * 0.75, -rr * 0.75)),
    ] {
        value(
            p,
            pos,
            Align2::CENTER_CENTER,
            l,
            size::CAPTION - 1.5,
            color::TEXT_FAINT,
        );
    }
    // A cloud mostly along M, wider in the highs.
    let mut seed = 0x2545_f491_u32;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    for _ in 0..900 {
        let m = rnd() * 0.85;
        let s = rnd() * rnd().abs() * 0.38;
        let q = c + vec2(s * rr, -m * rr);
        p.circle_filled(q, 1.0, color::IMAGER.gamma_multiply(0.55));
    }
    // Correlation bar, −1..+1.
    let cb = Rect::from_min_size(
        pos2(scope.left(), scope.bottom() + 26.0),
        vec2(scope_w, 10.0),
    );
    text(
        p,
        pos2(cb.left(), cb.top() - 10.0),
        Align2::LEFT_CENTER,
        "Correlation",
        size::CAPTION - 1.5,
        color::TEXT_DIM,
    );
    value(
        p,
        pos2(cb.right(), cb.top() - 10.0),
        Align2::RIGHT_CENTER,
        "+0.64",
        size::VALUE,
        color::METER_OK,
    );
    rounded(p, cb, 3, color::WELL, color::BORDER);
    let xc = |v: f32| cb.left() + (v + 1.0) / 2.0 * cb.width();
    p.rect_filled(
        Rect::from_min_max(
            pos2(xc(0.0), cb.top() + 1.0),
            pos2(xc(0.64), cb.bottom() - 1.0),
        ),
        2.0,
        color::METER_OK,
    );
    p.line_segment(
        [
            pos2(xc(0.0), cb.top() - 2.0),
            pos2(xc(0.0), cb.bottom() + 2.0),
        ],
        Stroke::new(1.0_f32, color::TEXT_FAINT),
    );
    for (v, s) in [(-1.0, "-1"), (0.0, "0"), (1.0, "+1")] {
        value(
            p,
            pos2(xc(v), cb.bottom() + 10.0),
            Align2::CENTER_CENTER,
            s,
            size::CAPTION - 2.0,
            color::TEXT_FAINT,
        );
    }
    let ml = cb.bottom() + 34.0;
    text(
        p,
        pos2(cb.left(), ml),
        Align2::LEFT_CENTER,
        "Mono loss",
        size::CAPTION - 1.5,
        color::TEXT_DIM,
    );
    value(
        p,
        pos2(cb.right(), ml),
        Align2::RIGHT_CENTER,
        "0.8 dB",
        size::VALUE,
        color::TEXT,
    );

    // Controls.
    rounded(p, controls, radius::PANEL, color::WELL, color::BORDER);
    let cy = controls.center().y + 4.0;
    let knobs = [
        ("Low", "0 %", 0.0),
        ("Low mid", "90 %", 0.45),
        ("High mid", "120 %", 0.6),
        ("High", "150 %", 0.75),
    ];
    let step = 104.0;
    for (i, (l, v, t)) in knobs.iter().enumerate() {
        small_knob(
            p,
            pos2(controls.left() + 60.0 + step * i as f32, cy),
            l,
            v,
            *t,
            color::IMAGER,
        );
    }
    let sep = controls.left() + 60.0 + step * 3.5 + 6.0;
    p.line_segment(
        [
            pos2(sep, controls.top() + 16.0),
            pos2(sep, controls.bottom() - 16.0),
        ],
        Stroke::new(1.0_f32, color::BORDER),
    );
    let mb = Rect::from_min_size(pos2(sep + 24.0, cy - 30.0), vec2(118.0, 30.0));
    pill(p, mb, "Mono bass", true, color::IMAGER);
    small_knob(
        p,
        pos2(mb.right() + 64.0, cy),
        "Below",
        "120 Hz",
        0.65,
        color::IMAGER,
    );
}

// --- Exciter --------------------------------------------------------------------------

const DRIVE_DB: f64 = 9.0;

fn exciter_editor(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "EXCITER", color::EXCITER);
    let os = Rect::from_min_size(
        pos2(r.right() - space::L - 150.0, ty - 14.0),
        vec2(150.0, 28.0),
    );
    segmented(p, os, &["1x", "2x", "4x"], 2, color::EXCITER);
    text(
        p,
        pos2(os.left() - space::S, ty),
        Align2::RIGHT_CENTER,
        "Oversampling",
        size::LABEL,
        color::TEXT_FAINT,
    );

    let (graph, controls) = split(r, ty + 28.0, 124.0);
    // Transfer curve on the left, added harmonics on the right.
    let tw = graph.height();
    let tc = Rect::from_min_size(graph.min, vec2(tw, tw));
    well(p, tc);
    let inner = tc.shrink(1.0);
    let to = |x: f64, y: f64| {
        pos2(
            inner.center().x + (x as f32) * inner.width() / 2.0,
            inner.center().y - (y as f32) * inner.height() / 2.0,
        )
    };
    for k in [-0.5, 0.0, 0.5] {
        let c = if k == 0.0 {
            color::GRID_STRONG
        } else {
            color::GRID
        };
        p.line_segment([to(k, -1.0), to(k, 1.0)], Stroke::new(1.0_f32, c));
        p.line_segment([to(-1.0, k), to(1.0, k)], Stroke::new(1.0_f32, c));
    }
    p.add(Shape::dashed_line(
        &[to(-1.0, -1.0), to(1.0, 1.0)],
        Stroke::new(1.0_f32, color::TEXT_FAINT),
        4.0,
        3.0,
    ));
    let g = 10f64.powf(DRIVE_DB / 20.0);
    let k = mastering_dsp::exciter::compensation(ExciterCharacter::Tape, g);
    let n = 200;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let x = -1.0 + 2.0 * f64::from(i) / f64::from(n);
            let y =
                (k * mastering_dsp::exciter::curve(ExciterCharacter::Tape, g * x)).clamp(-1.0, 1.0);
            to(x, y)
        })
        .collect();
    glowing_line(&p.with_clip_rect(inner), pts, 2.0, color::EXCITER);
    value(
        p,
        pos2(inner.left() + 8.0, inner.top() + 12.0),
        Align2::LEFT_CENTER,
        "OUT",
        size::CAPTION - 2.0,
        color::TEXT_FAINT,
    );
    value(
        p,
        pos2(inner.right() - 8.0, inner.bottom() - 12.0),
        Align2::RIGHT_CENTER,
        "IN",
        size::CAPTION - 2.0,
        color::TEXT_FAINT,
    );

    // Spectrum with the added harmonics above the tone frequency.
    let plot = Rect::from_min_max(pos2(tc.right() + space::L + 34.0, graph.top()), graph.max);
    well(p, plot);
    let inner = plot.shrink(1.0);
    let map = GraphMap { rect: inner };
    let dy = |db: f64| inner.top() + (-db / 100.0) as f32 * inner.height();
    let gains: Vec<(f64, f32)> = [0.0, -20.0, -40.0, -60.0, -80.0]
        .iter()
        .map(|&d| (d, dy(d)))
        .collect();
    freq_grid(p, plot, &map, &gains, "");
    let clip = p.with_clip_rect(inner);
    let tone = 3_000.0;
    let tx = map.x(tone);
    clip.rect_filled(
        Rect::from_min_max(pos2(tx, inner.top()), inner.max),
        0.0,
        color::EXCITER.gamma_multiply(0.05),
    );
    p.line_segment(
        [pos2(tx, inner.top()), pos2(tx, inner.bottom())],
        Stroke::new(1.5_f32, color::EXCITER.gamma_multiply(0.8)),
    );
    let grip = Rect::from_center_size(pos2(tx, inner.top() + 12.0), vec2(74.0, 20.0));
    rounded(p, grip, radius::CONTROL, color::RAISED, color::EXCITER);
    value(
        p,
        grip.center(),
        Align2::CENTER_CENTER,
        "Tone 3 kHz",
        size::CAPTION - 2.0,
        color::TEXT,
    );
    // Program spectrum: dry (grey) and with the exciter (accent above
    // the tone frequency).
    let n = 300;
    let line = |lift: &dyn Fn(f64) -> f64| -> Vec<Pos2> {
        (0..=n)
            .map(|i| {
                let f = scale::unit_to_freq(f64::from(i) / f64::from(n));
                pos2(
                    map.x(f),
                    dy((mock_spectrum_db(f) + 30.0 + lift(f)).min(0.0)),
                )
            })
            .collect()
    };
    let dry = line(&|_| 0.0);
    let wet = line(&|f: f64| {
        if f > tone {
            2.5 * (1.0 - (-(f / tone).ln() * 1.5).exp())
        } else {
            0.0
        }
    });
    fill_to(
        &clip,
        &wet,
        inner.bottom(),
        color::EXCITER.gamma_multiply(0.18),
        color::EXCITER.gamma_multiply(0.02),
    );
    clip.add(Shape::line(dry, Stroke::new(1.0_f32, color::TEXT_FAINT)));
    clip.add(Shape::line(wet, Stroke::new(1.5_f32, color::EXCITER)));
    value(
        p,
        pos2(inner.right() - 8.0, inner.bottom() - 12.0),
        Align2::RIGHT_CENTER,
        "THD 1.8 %",
        size::VALUE,
        color::TEXT_DIM,
    );

    // Controls.
    rounded(p, controls, radius::PANEL, color::WELL, color::BORDER);
    let cy = controls.center().y + 4.0;
    let ch = Rect::from_min_size(
        pos2(controls.left() + space::M, cy - 34.0),
        vec2(300.0, 30.0),
    );
    segmented(p, ch, &["Tape", "Tube", "Warm", "Hard"], 0, color::EXCITER);
    text(
        p,
        pos2(ch.left() + 2.0, ch.bottom() + 20.0),
        Align2::LEFT_CENTER,
        "Character: tanh, odd harmonics",
        size::CAPTION - 1.5,
        color::TEXT_FAINT,
    );
    let knobs = [
        ("Drive", "9.0 dB", 0.375),
        ("Tone", "3.0 kHz", 0.82),
        ("Mix", "60 %", 0.6),
        ("Output", "-1.0 dB", 0.46),
    ];
    let x0 = ch.right() + 60.0;
    let step = (controls.right() - space::M - x0) / knobs.len() as f32;
    for (i, (l, v, t)) in knobs.iter().enumerate() {
        small_knob(
            p,
            pos2(x0 + step * (i as f32 + 0.5), cy),
            l,
            v,
            *t,
            color::EXCITER,
        );
    }
}

// --- Meters ---------------------------------------------------------------------------

pub(crate) fn meters(p: &Painter, r: Rect) {
    panel(p, r);
    let x0 = r.left() + space::L;
    let x1 = r.right() - space::L;
    text(
        p,
        pos2(x0, r.top() + 26.0),
        Align2::LEFT_CENTER,
        "LEVELS",
        size::LABEL,
        color::TEXT_DIM,
    );
    let bars_top = r.top() + 70.0;
    let bars_h = 160.0;
    let bw = 12.0;
    let col = |x: f32| Rect::from_min_size(pos2(x, bars_top), vec2(bw, bars_h));
    let in_x = x0 + 18.0;
    let out_x = x1 - 18.0 - 2.0 * bw - 4.0;
    meter_bar(p, col(in_x), -9.6, -6.8, 0.0);
    meter_bar(p, col(in_x + bw + 4.0), -10.4, -7.3, 0.0);
    meter_bar(p, col(out_x), -2.1, -1.0, 0.0);
    meter_bar(p, col(out_x + bw + 4.0), -2.6, -1.0, 0.0);
    let scale_x = (in_x + 2.0 * bw + 4.0 + out_x) / 2.0;
    let s = Rect::from_min_size(pos2(scale_x, bars_top + 1.0), vec2(0.0, bars_h - 2.0));
    for db in [0, -6, -12, -24, -36, -48, -60] {
        value(
            p,
            pos2(scale_x, y_of(s, db as f32, METER_FLOOR, 0.0)),
            Align2::CENTER_CENTER,
            &db.to_string(),
            size::CAPTION - 1.5,
            color::TEXT_FAINT,
        );
    }
    for (x, label, peak, c) in [
        (in_x, "IN", "-6.8", color::TEXT),
        (out_x, "OUT", "-1.0", color::METER_HOT),
    ] {
        let cx = x + bw + 2.0;
        value(
            p,
            pos2(cx, bars_top - 14.0),
            Align2::CENTER_CENTER,
            peak,
            size::VALUE,
            c,
        );
        text(
            p,
            pos2(cx, bars_top + bars_h + 14.0),
            Align2::CENTER_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        );
    }
    let ly = bars_top + bars_h + 44.0;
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
    value(
        p,
        pos2(x0, ly + 58.0),
        Align2::LEFT_CENTER,
        "-9.8",
        size::READOUT,
        color::TEXT,
    );
    text(
        p,
        pos2(x0 + 70.0, ly + 62.0),
        Align2::LEFT_CENTER,
        "LUFS I",
        size::LABEL,
        color::TEXT_DIM,
    );
    let rows = [
        ("Short-term", "-9.1 LUFS"),
        ("Range", "5.2 LU"),
        ("True peak", "-1.0 dBTP"),
        ("Correlation", "+0.64"),
    ];
    for (i, (l, v)) in rows.iter().enumerate() {
        let y = ly + 92.0 + i as f32 * 19.0;
        text(
            p,
            pos2(x0, y),
            Align2::LEFT_CENTER,
            l,
            size::LABEL,
            color::TEXT,
        );
        value(
            p,
            pos2(x1, y),
            Align2::RIGHT_CENTER,
            v,
            size::LABEL,
            color::TEXT_DIM,
        );
    }
}
