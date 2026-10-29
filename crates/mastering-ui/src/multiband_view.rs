//! Multiband page (É9): the bands over the output spectrum, each with
//! its gain reduction hanging from the top, the crossovers as handles
//! to drag, then one column of controls per band.

use egui::{Align2, Color32, Painter, Rect, Sense, Stroke, pos2, vec2};
use mastering_protocol::{
    Detection, EngineState, MB_BANDS, MB_CROSSOVERS, MbBandCount, MbBandField, MbField,
    MultibandSettings, ParamId,
};

use crate::analysis::AnalysisView;
use crate::controls;
use crate::dyn_eq_view::segmented_param;
use crate::paint::{gradient_v, rounded, text, value, well};
use crate::scale::{self, GraphMap};
use crate::theme::{color, radius, size, space};
use crate::{ParamAccess, UiState, set_once};

pub const MB_COLORS: [Color32; MB_BANDS] = [
    Color32::from_rgb(0xFF, 0x8A, 0x3D),
    Color32::from_rgb(0xF5, 0xC5, 0x4B),
    Color32::from_rgb(0x5E, 0xD0, 0x8C),
    Color32::from_rgb(0x3D, 0xA9, 0xFF),
];
/// Gain-reduction scale of the bars, dB.
const GR_RANGE_DB: f32 = 12.0;

/// The multiband's settings as the host holds them.
#[must_use]
pub fn mb_settings(params: &dyn ParamAccess) -> MultibandSettings {
    let mut s = EngineState::default();
    for f in MbField::ALL {
        let id = ParamId::mb(f);
        s.set(id, params.get_plain(id));
    }
    for b in 0..MB_BANDS {
        for f in MbBandField::ALL {
            let id = ParamId::mb_band(b, f);
            s.set(id, params.get_plain(id));
        }
    }
    MultibandSettings::from_state(&s)
}

/// Height of `db` on the analyser's scale in `inner`.
fn spectrum_y(inner: Rect, db: f32) -> f32 {
    use crate::eq_view::{SPECTRUM_BOTTOM_DB, SPECTRUM_TOP_DB};
    let u = ((db - SPECTRUM_BOTTOM_DB) / (SPECTRUM_TOP_DB - SPECTRUM_BOTTOM_DB)).clamp(0.0, 1.0);
    inner.bottom() - u * inner.height()
}

/// Frequency grid of `map` with its axis, and horizontal lines at the
/// heights of `scale`, labelled on the left of `plot`.
pub(crate) fn freq_grid(p: &Painter, plot: Rect, map: &GraphMap, scale: &[(f32, String)]) {
    let inner = map.rect;
    let clip = p.with_clip_rect(inner);
    for &f in &scale::FREQ_GRID {
        let decade = [100.0, 1_000.0, 10_000.0].contains(&f);
        let x = map.x(f);
        clip.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(
                1.0_f32,
                if decade {
                    color::GRID_STRONG
                } else {
                    color::GRID
                },
            ),
        );
    }
    for (y, label) in scale {
        clip.line_segment(
            [pos2(inner.left(), *y), pos2(inner.right(), *y)],
            Stroke::new(1.0_f32, color::GRID),
        );
        value(
            p,
            pos2(plot.left() - space::S, *y),
            Align2::RIGHT_CENTER,
            label,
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

/// Band edges in use, Hz: `count` bands from 20 Hz to 20 kHz.
#[must_use]
pub fn band_edges(xovers: [f64; MB_CROSSOVERS], count: usize) -> Vec<(f64, f64)> {
    let mut e = vec![scale::FREQ_MIN];
    e.extend_from_slice(&xovers[..count - 1]);
    e.push(scale::FREQ_MAX);
    e.windows(2).map(|w| (w[0], w[1])).collect()
}

/// Crossover handle rects on `map`: a grip at the top of each line.
#[must_use]
pub fn xover_grip(map: &GraphMap, f: f64) -> Rect {
    Rect::from_center_size(pos2(map.x(f), map.rect.top() + 12.0), vec2(60.0, 22.0))
}

/// Crossover lines and their grips; dragging a grip (or the line) moves
/// that crossover, one host gesture. `used` are the crossovers the
/// engine applies (spaced), `ids` the parameters.
#[allow(clippy::too_many_arguments)]
pub(crate) fn crossovers(
    ui: &egui::Ui,
    p: &Painter,
    params: &dyn ParamAccess,
    st: &mut UiState,
    map: &GraphMap,
    ids: &[ParamId],
    used: &[f64],
    colors: &[Color32],
    enabled: bool,
) {
    let inner = map.rect;
    for (i, (&id, &f)) in ids.iter().zip(used).enumerate() {
        let x = map.x(f);
        let grip = xover_grip(map, f);
        let hit = Rect::from_min_max(pos2(x - 6.0, inner.top()), pos2(x + 6.0, inner.bottom()))
            .union(grip);
        let resp = ui.interact(
            hit,
            ui.id().with(("sonder-xover", id.index())),
            if enabled {
                Sense::drag()
            } else {
                Sense::hover()
            },
        );
        st.controls.push((id, grip));
        if resp.drag_started() {
            params.begin_edit(id);
            st.xover_drag = Some(id);
        }
        if resp.dragged()
            && st.xover_drag == Some(id)
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let v = id
                .spec()
                .kind
                .sanitize(map.freq_at(pos.x.clamp(inner.left(), inner.right())));
            if v != params.get_plain(id) {
                params.set_plain(id, v);
            }
        }
        if resp.drag_stopped() && st.xover_drag == Some(id) {
            st.xover_drag = None;
            params.end_edit(id);
        }
        if (resp.hovered() || resp.dragged()) && enabled {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        let c = colors[i % colors.len()];
        let lit = resp.hovered() || resp.dragged();
        p.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(if lit { 2.0_f32 } else { 1.5 }, c.gamma_multiply(0.8)),
        );
        rounded(
            p,
            grip,
            radius::CONTROL,
            if lit { color::BORDER } else { color::RAISED },
            c.gamma_multiply(0.8),
        );
        value(
            p,
            grip.center(),
            Align2::CENTER_CENTER,
            &scale::format_hz(f),
            size::CAPTION,
            color::TEXT,
        );
    }
}

pub(crate) fn page(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    ty: f32,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
) {
    let s = mb_settings(params);
    let on = !s.bypass;
    let count = s.band_count.bands();

    // Header: detection, band count.
    let d = controls::dropdown(
        ui,
        p,
        params,
        ParamId::mb(MbField::Detection),
        pos2(r.right() - space::L, ty),
        Some("Detection"),
        Detection::NAMES,
    );
    let seg = Rect::from_min_size(
        pos2(d.left() - space::S - 150.0, ty - 14.0),
        vec2(150.0, 28.0),
    );
    st.mb_count = seg;
    segmented_param(
        ui,
        p,
        params,
        ParamId::mb(MbField::BandCount),
        seg,
        &["3 bands", "4 bands"],
        color::MULTIBAND,
    );
    debug_assert_eq!(MbBandCount::ALL.len(), 2);

    let controls_h = 176.0;
    let ctl = Rect::from_min_max(
        pos2(r.left() + space::L, r.bottom() - space::L - controls_h),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    let plot = Rect::from_min_max(
        pos2(r.left() + space::L + 34.0, ty + 28.0),
        pos2(r.right() - space::L, ctl.top() - space::M - 22.0),
    );
    graph(ui, p, plot, params, analysis, st, &s, on);
    columns(ui, &p.with_clip_rect(ctl), ctl, params, st, &s, on, count);
}

#[allow(clippy::too_many_arguments)]
fn graph(
    ui: &mut egui::Ui,
    p: &Painter,
    plot: Rect,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
    s: &MultibandSettings,
    on: bool,
) {
    well(p, plot);
    let map = GraphMap {
        rect: plot.shrink(1.0),
    };
    let inner = map.rect;
    st.graph = Some(map);
    // Vertical scale: the spectrum's, where the thresholds sit.
    let scale: Vec<(f32, String)> = [0.0_f32, -20.0, -40.0, -60.0, -80.0]
        .iter()
        .map(|&db| (spectrum_y(inner, db), format!("{db:.0}")))
        .collect();
    freq_grid(p, plot, &map, &scale);
    let clip = p.with_clip_rect(inner);
    if let Some(sp) = &analysis.spectrum {
        crate::eq_view::draw_spectrum(&clip, &map, sp);
    }
    let count = s.band_count.bands();
    let xovers = s.crossovers();
    let fade = if on { 1.0 } else { 0.4 };
    let gy =
        |g: f32| inner.top() + 30.0 + (g / GR_RANGE_DB).clamp(0.0, 1.0) * (inner.height() - 36.0);
    for (b, (lo, hi)) in band_edges(xovers, count).into_iter().enumerate() {
        let c = MB_COLORS[b].gamma_multiply(fade);
        let br = Rect::from_min_max(
            pos2(map.x(lo), inner.top()),
            pos2(map.x(hi), inner.bottom()),
        );
        clip.rect_filled(br, 0.0, c.gamma_multiply(0.05));
        let band = &s.bands[b];
        let gr = if on && !band.bypass {
            analysis.meters.mb_gr_db[b]
        } else {
            0.0
        };
        let bar = Rect::from_min_max(
            pos2(br.left() + 8.0, inner.top() + 30.0),
            pos2(br.right() - 8.0, gy(gr)),
        );
        if gr > 0.05 {
            gradient_v(
                &clip,
                bar,
                color::GAIN_REDUCTION.gamma_multiply(0.15),
                color::GAIN_REDUCTION.gamma_multiply(0.55),
            );
            clip.line_segment(
                [bar.left_bottom(), bar.right_bottom()],
                Stroke::new(2.0_f32, color::GAIN_REDUCTION),
            );
        }
        // Threshold of the band, on the same scale as the spectrum.
        #[allow(clippy::cast_possible_truncation)]
        let ty = spectrum_y(inner, band.threshold_db as f32);
        crate::paint::dashed(
            &clip,
            ty,
            br.left() + 4.0,
            br.right() - 4.0,
            Stroke::new(1.0_f32, c.gamma_multiply(0.8)),
        );
        if br.width() > 50.0 {
            value(
                &clip,
                pos2(br.center().x, gy(gr) + 12.0),
                Align2::CENTER_CENTER,
                &if band.bypass {
                    "bypass".to_owned()
                } else {
                    format!("-{gr:.1} dB")
                },
                size::VALUE,
                if band.bypass {
                    color::TEXT_FAINT
                } else {
                    color::GAIN_REDUCTION.gamma_multiply(fade)
                },
            );
        }
    }
    let ids = [
        ParamId::mb(MbField::Xover1),
        ParamId::mb(MbField::Xover2),
        ParamId::mb(MbField::Xover3),
    ];
    let n = count - 1;
    crossovers(
        ui,
        p,
        params,
        st,
        &map,
        &ids[..n],
        &xovers[..n],
        &MB_COLORS[1..],
        true,
    );
    value(
        p,
        pos2(inner.left() + 8.0, inner.bottom() - 10.0),
        Align2::LEFT_CENTER,
        "GR 0–12 dB",
        size::CAPTION,
        color::TEXT_FAINT,
    );
}

/// Rounded tag that toggles a boolean parameter, one edit per click.
#[allow(clippy::too_many_arguments)]
fn toggle_tag(
    ui: &egui::Ui,
    p: &Painter,
    params: &dyn ParamAccess,
    id: ParamId,
    r: Rect,
    label: &str,
    accent: Color32,
    enabled: bool,
) {
    let lit = params.get_plain(id) >= 0.5;
    let resp = ui.interact(
        r,
        ui.id().with(("sonder-tag", id.index())),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if resp.clicked() {
        set_once(params, id, if lit { 0.0 } else { 1.0 });
    }
    if lit {
        rounded(p, r, radius::CONTROL, accent.gamma_multiply(0.85), accent);
    } else {
        rounded(
            p,
            r,
            radius::CONTROL,
            color::RAISED,
            if resp.hovered() {
                color::GRID_STRONG
            } else {
                color::BORDER
            },
        );
    }
    text(
        p,
        r.center(),
        Align2::CENTER_CENTER,
        label,
        size::LABEL,
        if lit { color::BG } else { color::TEXT_DIM },
    );
}

#[allow(clippy::too_many_arguments)]
fn columns(
    ui: &mut egui::Ui,
    p: &Painter,
    ctl: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
    s: &MultibandSettings,
    on: bool,
    count: usize,
) {
    let gap = space::S;
    #[allow(clippy::cast_precision_loss)]
    let cw = (ctl.width() - gap * (MB_BANDS - 1) as f32) / MB_BANDS as f32;
    let names = ["LOW", "LOW MID", "HIGH MID", "HIGH"];
    let edges = band_edges(s.crossovers(), count);
    let ms = |v: f64| {
        if v < 10.0 {
            format!("{v:.1} ms")
        } else {
            format!("{v:.0} ms")
        }
    };
    for b in 0..MB_BANDS {
        let active = b < count;
        let c = if active && on {
            MB_COLORS[b]
        } else {
            MB_COLORS[b].gamma_multiply(0.45)
        };
        #[allow(clippy::cast_precision_loss)]
        let col = Rect::from_min_size(
            pos2(ctl.left() + b as f32 * (cw + gap), ctl.top()),
            vec2(cw, ctl.height()),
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
            if count == 3 && b == 2 {
                "HIGH"
            } else {
                names[b]
            },
            size::LABEL,
            if active {
                color::TEXT
            } else {
                color::TEXT_FAINT
            },
        );
        let range = edges.get(b).map_or_else(
            || "not used with 3 bands".to_owned(),
            |&(lo, hi)| format!("{}–{}", scale::axis_label(lo), scale::format_hz(hi)),
        );
        value(
            p,
            pos2(col.left() + space::M, col.top() + 36.0),
            Align2::LEFT_CENTER,
            &range,
            size::CAPTION,
            color::TEXT_FAINT,
        );
        let id = |f| ParamId::mb_band(b, f);
        let sr = Rect::from_min_size(pos2(col.right() - 58.0, col.top() + 9.0), vec2(22.0, 20.0));
        let br = Rect::from_min_size(pos2(col.right() - 32.0, col.top() + 9.0), vec2(22.0, 20.0));
        st.mb_tags[b] = [sr, br];
        toggle_tag(
            ui,
            p,
            params,
            id(MbBandField::Solo),
            sr,
            "S",
            color::METER_HOT,
            active,
        );
        toggle_tag(
            ui,
            p,
            params,
            id(MbBandField::Bypass),
            br,
            "B",
            color::TEXT_DIM,
            active,
        );

        let ky = col.top() + 78.0;
        for (k, (label, f, fmt)) in [
            (
                "Thresh",
                MbBandField::Threshold,
                &(|v: f64| format!("{v:.1} dB")) as controls::Format<'_>,
            ),
            ("Ratio", MbBandField::Ratio, &|v: f64| format!("{v:.1}:1")),
        ]
        .into_iter()
        .enumerate()
        {
            #[allow(clippy::cast_precision_loss)]
            let kc = pos2(col.left() + cw * (0.27 + 0.46 * k as f32), ky);
            text(
                p,
                kc - vec2(0.0, 26.0),
                Align2::CENTER_CENTER,
                label,
                size::LABEL,
                color::TEXT_DIM,
            );
            controls::knob(ui, params, st, id(f), kc, 15.0, c, active);
            let vb = Rect::from_center_size(kc + vec2(0.0, 28.0), vec2(cw * 0.42, 18.0));
            controls::value_box(ui, p, params, st, id(f), vb, active, fmt);
        }
        let rows: [(&str, MbBandField, controls::Format<'_>); 3] = [
            ("Attack", MbBandField::Attack, &ms),
            ("Release", MbBandField::Release, &ms),
            ("Makeup", MbBandField::Makeup, &|v| format!("{v:+.1} dB")),
        ];
        for (k, (label, f, fmt)) in rows.into_iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let y = col.top() + 128.0 + 16.0 * k as f32;
            text(
                p,
                pos2(col.left() + space::M, y),
                Align2::LEFT_CENTER,
                label,
                size::CAPTION,
                color::TEXT_FAINT,
            );
            let vb = Rect::from_min_max(
                pos2(col.right() - space::M - 74.0, y - 7.5),
                pos2(col.right() - space::M, y + 7.5),
            );
            controls::value_box(ui, p, params, st, id(f), vb, active, fmt);
        }
    }
    controls::paint_knobs(ui.ctx(), &p.with_clip_rect(ctl), st);
}
