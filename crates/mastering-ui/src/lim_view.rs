//! Limiter page: level and gain-reduction history against the ceiling,
//! controls, and gain-reduction / true-peak readouts.

use egui::{Align2, Color32, Painter, Rect, Sense, Shape, Stroke, pos2, vec2};
use mastering_protocol::{LimiterField, ParamId, TpOversampling};

use crate::analysis::{AnalysisView, HISTORY_LEN};
use crate::controls;
use crate::paint::{dashed, fill_to, pill, rounded, text, time_axis, value, well, y_of};
use crate::panels::format_level;
use crate::theme::{color, radius, size, space};
use crate::{ParamAccess, UiState, set_once};

/// What the ceiling guarantees, shown on the ceiling and detection
/// controls (ADR 0004 §3.4).
pub const CEILING_NOTE: &str = "Ceiling guaranteed as a BS.1770 true peak (4× oversampled measurement). \
     8× detection catches more of the peaks between samples.";

/// How the release knob works with auto release on, and off.
pub const AUTO_RELEASE_NOTE: &str = "Auto release: short peaks (under 20 ms) recover \
     4× faster than this time; longer gain reduction recovers at this time. \
     Turning the knob moves both.";
pub const MANUAL_RELEASE_NOTE: &str = "Every gain reduction recovers at this time.";

/// Plot scale, dBFS, and gain-reduction span below the ceiling, dB.
const LO_DB: f32 = -24.0;
const HI_DB: f32 = 0.5;
const GR_RANGE_DB: f32 = 12.0;

pub(crate) fn page(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    ty: f32,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
) {
    let get = |f| params.get_plain(ParamId::limiter(f));
    let on = get(LimiterField::Bypass) < 0.5;
    let accent = if on {
        color::LIMITER
    } else {
        color::LIMITER.gamma_multiply(0.45)
    };
    let ceiling = get(LimiterField::Ceiling);

    // Header: fixed lookahead, true-peak detection.
    let la = text(
        p,
        pos2(r.right() - space::L, ty),
        Align2::RIGHT_CENTER,
        "Lookahead 2 ms",
        size::LABEL,
        color::TEXT_FAINT,
    );
    let names = TpOversampling::NAMES;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let tp = (get(LimiterField::TpOversampling).max(0.0).round() as usize).min(names.len() - 1);
    let chip = controls::dropdown(
        ui,
        p,
        params,
        ParamId::limiter(LimiterField::TpOversampling),
        pos2(la.left() - space::L, ty),
        Some("True peak"),
        names,
    );
    ui.interact(chip, ui.id().with("sonder-tp-note"), Sense::hover())
        .on_hover_text(CEILING_NOTE);

    let controls_h = 128.0;
    let plot = Rect::from_min_max(
        pos2(r.left() + space::L, ty + 28.0),
        pos2(
            r.right() - space::L - 40.0,
            r.bottom() - space::L - controls_h - space::M,
        ),
    );
    #[allow(clippy::cast_possible_truncation)]
    history(p, plot, analysis, ceiling as f32, accent);

    let row = Rect::from_min_max(
        pos2(r.left() + space::L, plot.bottom() + space::M),
        r.max - vec2(space::L, space::L),
    );
    rounded(p, row, radius::PANEL, color::BG, color::BORDER);
    let cy = row.center().y - 6.0;
    let step = 96.0;
    let knobs: [(&str, LimiterField, controls::Format<'_>); 3] = [
        ("Input", LimiterField::Input, &|v| format!("{v:+.1} dB")),
        ("Ceiling", LimiterField::Ceiling, &|v| {
            format!("{v:.1} dBTP")
        }),
        ("Release", LimiterField::Release, &|v| format!("{v:.0} ms")),
    ];
    let auto = get(LimiterField::AutoRelease) >= 0.5;
    for (i, (label, f, fmt)) in knobs.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let c = pos2(row.left() + 56.0 + step * i as f32, cy);
        let id = ParamId::limiter(f);
        let release = f == LimiterField::Release;
        text(
            p,
            c - vec2(0.0, 38.0),
            Align2::CENTER_CENTER,
            if release && auto {
                "Release (base)"
            } else {
                label
            },
            size::BODY,
            color::TEXT,
        );
        let k = controls::knob(ui, params, st, id, c, 22.0, accent, true);
        if f == LimiterField::Ceiling {
            k.on_hover_text(CEILING_NOTE);
        } else if release {
            k.on_hover_text(if auto {
                AUTO_RELEASE_NOTE
            } else {
                MANUAL_RELEASE_NOTE
            });
        }
        let vb = Rect::from_center_size(c + vec2(0.0, 40.0), vec2(86.0, 24.0));
        controls::value_box(ui, p, params, st, id, vb, true, fmt);
    }
    controls::paint_knobs(ui.ctx(), &p.with_clip_rect(row), st);

    let x = row.left() + 56.0 + step * 2.0 + 64.0;
    text(
        p,
        pos2(x, row.top() + 20.0),
        Align2::LEFT_CENTER,
        "Auto release",
        size::BODY,
        color::TEXT,
    );
    let ar = Rect::from_min_size(pos2(x, row.top() + 32.0), vec2(120.0, 30.0));
    st.lim_switches[0] = ar;
    if ui
        .interact(ar, ui.id().with("sonder-auto-release"), Sense::click())
        .clicked()
    {
        set_once(
            params,
            ParamId::limiter(LimiterField::AutoRelease),
            if auto { 0.0 } else { 1.0 },
        );
    }
    pill(p, ar, if auto { "On" } else { "Off" }, auto, accent);
    text(
        p,
        pos2(x, row.top() + 78.0),
        Align2::LEFT_CENTER,
        "Detection",
        size::BODY,
        color::TEXT,
    );
    let seg = Rect::from_min_size(pos2(x, row.top() + 90.0), vec2(120.0, 28.0));
    st.lim_switches[1] = seg;
    let labels = ["4×", "8×"];
    let resp = ui
        .interact(seg, ui.id().with("sonder-tp-seg"), Sense::click())
        .on_hover_text(CEILING_NOTE);
    if resp.clicked()
        && let Some(at) = resp.interact_pointer_pos()
    {
        let i = usize::from(at.x >= seg.center().x);
        if i != tp {
            #[allow(clippy::cast_precision_loss)]
            set_once(
                params,
                ParamId::limiter(LimiterField::TpOversampling),
                i as f64,
            );
        }
    }
    crate::paint::segmented(p, seg, &labels, tp, accent);

    readouts(
        p,
        Rect::from_min_max(pos2(x + 120.0 + space::XL, row.top()), row.max),
        analysis,
        accent,
    );
}

/// Gain reduction now and its maximum over the history, and the output
/// true peak since the last reset.
fn readouts(p: &Painter, ro: Rect, a: &AnalysisView<'_>, accent: Color32) {
    let (now, max) = a.history.map_or((0.0, 0.0), |h| {
        let now = h.iter().last().map_or(0.0, |c| c.limiter_gr_db);
        let max = h.iter().fold(0.0_f32, |m, c| m.max(c.limiter_gr_db));
        (now, max)
    });
    let gr = |g: f32| {
        if g > 0.0 {
            format!("−{g:.1}")
        } else {
            "0.0".to_owned()
        }
    };
    let cells = [
        ("GR", gr(now), "dB", accent),
        ("GR max", gr(max), "dB", accent),
        (
            "Out TP",
            format_level(a.meters.true_peak_max_db),
            "dBTP",
            color::TEXT,
        ),
    ];
    #[allow(clippy::cast_precision_loss)]
    let w = ro.width() / cells.len() as f32;
    for (i, (label, v, unit, c)) in cells.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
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

/// Output level (filled), the level before limiting (output plus gain
/// reduction, in the module colour where it was taken down), the ceiling,
/// and the gain reduction hanging from the ceiling.
fn history(p: &Painter, r: Rect, a: &AnalysisView<'_>, ceiling: f32, accent: Color32) {
    well(p, r);
    let inner = r.shrink(1.0);
    for k in 1..6 {
        #[allow(clippy::cast_precision_loss)]
        let x = inner.left() + inner.width() * k as f32 / 6.0;
        p.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0_f32, color::GRID),
        );
    }
    for db in [-6.0, -12.0, -18.0] {
        let y = y_of(inner, db, LO_DB, HI_DB);
        p.line_segment(
            [pos2(inner.left(), y), pos2(inner.right(), y)],
            Stroke::new(1.0_f32, color::GRID),
        );
    }
    let ceil_y = y_of(inner, ceiling, LO_DB, HI_DB);
    let gr_y = |g: f32| ceil_y + (g / GR_RANGE_DB).clamp(0.0, 1.0) * (inner.bottom() - ceil_y);
    if let Some(h) = a.history {
        #[allow(clippy::cast_precision_loss)]
        let x_of = |i: usize| inner.left() + inner.width() * i as f32 / (HISTORY_LEN - 1) as f32;
        let lvl = |db: f32| y_of(inner, db.max(LO_DB), LO_DB, HI_DB);
        let (mut before, mut after, mut gr) = (
            Vec::with_capacity(HISTORY_LEN),
            Vec::with_capacity(HISTORY_LEN),
            Vec::with_capacity(HISTORY_LEN),
        );
        for (i, c) in h.iter().enumerate() {
            let x = x_of(i);
            after.push(pos2(x, lvl(c.output_db)));
            before.push(pos2(x, lvl(c.output_db + c.limiter_gr_db)));
            gr.push(pos2(x, gr_y(c.limiter_gr_db)));
        }
        fill_to(
            p,
            &before,
            inner.bottom(),
            accent.gamma_multiply(0.45),
            accent.gamma_multiply(0.10),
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
        fill_to(
            p,
            &gr,
            ceil_y,
            accent.gamma_multiply(0.35),
            accent.gamma_multiply(0.05),
        );
        p.add(Shape::line(gr, Stroke::new(1.8_f32, accent)));
    }
    dashed(
        p,
        ceil_y,
        inner.left(),
        inner.right(),
        Stroke::new(1.5_f32, accent),
    );
    for g in [0, 3, 6, 9, 12] {
        #[allow(clippy::cast_precision_loss)]
        let y = gr_y(g as f32);
        p.line_segment(
            [pos2(r.right(), y), pos2(r.right() + 5.0, y)],
            Stroke::new(1.0_f32, accent.gamma_multiply(0.6)),
        );
        value(
            p,
            pos2(r.right() + 9.0, y),
            Align2::LEFT_CENTER,
            &if g == 0 {
                "0".to_owned()
            } else {
                format!("−{g}")
            },
            size::CAPTION,
            accent,
        );
    }
    value(
        p,
        pos2(inner.right() - space::S, ceil_y + 4.0),
        Align2::RIGHT_TOP,
        &format!("ceiling {ceiling:.1} dBTP"),
        size::CAPTION,
        accent,
    );
    time_axis(p, inner.shrink2(vec2(space::S, 0.0)), inner.bottom() - 12.0);
}
