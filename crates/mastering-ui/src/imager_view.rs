//! Imager page (É9): the width of each band as a bar (0 to 200 %), the
//! mono-bass zone, the correlation of each band, then a vectorscope of
//! the output, its correlation and the level lost in mono.

use egui::{Align2, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use mastering_protocol::{
    EngineState, IMAGER_BANDS, ImagerField, ImagerSettings, MB_CROSSOVERS, ParamId,
};

use crate::analysis::AnalysisView;
use crate::controls;
use crate::multiband_view::{band_edges, crossovers};
use crate::paint::{dashed, gradient_v, pill, rounded, text, value, well};
use crate::scale::GraphMap;
use crate::theme::{color, radius, size, space};
use crate::{ParamAccess, UiState, set_once};

/// Widest setting shown, %.
const WIDTH_MAX: f32 = 200.0;
/// Samples drawn in the vectorscope (the latest ones).
const SCOPE_POINTS: usize = 1024;

/// The imager's settings as the host holds them.
#[must_use]
pub fn imager_settings(params: &dyn ParamAccess) -> ImagerSettings {
    let mut s = EngineState::default();
    for f in ImagerField::ALL {
        let id = ParamId::imager(f);
        s.set(id, params.get_plain(id));
    }
    ImagerSettings::from_state(&s)
}

/// Correlation colour: green when safe, amber near 0, red below.
fn corr_color(v: f32) -> egui::Color32 {
    if v >= 0.3 {
        color::METER_OK
    } else if v >= 0.0 {
        color::METER_HOT
    } else {
        color::METER_OVER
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
    let s = imager_settings(params);
    let on = !s.bypass;
    let scope_w = 196.0;
    let controls_h = 110.0;
    let ctl = Rect::from_min_max(
        pos2(r.left() + space::L, r.bottom() - space::L - controls_h),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    let plot = Rect::from_min_max(
        pos2(r.left() + space::L + 44.0, ty + 28.0),
        pos2(
            r.right() - space::L - scope_w - space::L,
            ctl.top() - space::M - 22.0,
        ),
    );
    widths(ui, p, plot, params, analysis, st, &s, on);
    let scope = Rect::from_min_size(
        pos2(plot.right() + space::L, plot.top()),
        vec2(scope_w, scope_w),
    );
    vectorscope(p, scope, analysis);
    stereo_meters(p, scope, analysis);
    controls_row(ui, p, ctl, params, st, &s, on);
}

#[allow(clippy::too_many_arguments)]
fn widths(
    ui: &mut egui::Ui,
    p: &Painter,
    plot: Rect,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
    s: &ImagerSettings,
    on: bool,
) {
    well(p, plot);
    let map = GraphMap {
        rect: plot.shrink(1.0),
    };
    let inner = map.rect;
    st.graph = Some(map);
    let fade = if on { 1.0 } else { 0.4 };
    let accent = color::IMAGER.gamma_multiply(fade);
    let wy = |w: f32| inner.bottom() - (w / WIDTH_MAX).clamp(0.0, 1.0) * (inner.height() - 30.0);
    let clip = p.with_clip_rect(inner);
    let scale: Vec<(f32, String)> = [0.0_f32, 50.0, 100.0, 150.0, 200.0]
        .iter()
        .map(|&w| (wy(w), format!("{w:.0}%")))
        .collect();
    crate::multiband_view::freq_grid(p, plot, &map, &scale);
    // Mono bass: no side below its frequency.
    if s.mono_bass {
        let mono = Rect::from_min_max(inner.min, pos2(map.x(s.mono_freq_hz), inner.bottom()));
        let mclip = p.with_clip_rect(mono);
        mclip.rect_filled(mono, 0.0, accent.gamma_multiply(0.06));
        for k in 0..60 {
            #[allow(clippy::cast_precision_loss)]
            let x = mono.left() + k as f32 * 9.0 - 200.0;
            mclip.line_segment(
                [pos2(x, mono.bottom()), pos2(x + 200.0, mono.top())],
                Stroke::new(1.0_f32, accent.gamma_multiply(0.12)),
            );
        }
        if mono.width() > 40.0 {
            value(
                p,
                pos2(mono.center().x, inner.bottom() - 32.0),
                Align2::CENTER_CENTER,
                "MONO",
                size::CAPTION,
                accent,
            );
        }
    }
    let xovers = s.crossovers();
    for (b, (lo, hi)) in band_edges(xovers, IMAGER_BANDS).into_iter().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        let w = (s.width[b] * 100.0) as f32;
        let (x0, x1) = (map.x(lo), map.x(hi));
        let top = wy(w);
        let bar = Rect::from_min_max(pos2(x0 + 6.0, top), pos2(x1 - 6.0, inner.bottom()));
        gradient_v(
            &clip,
            bar,
            accent.gamma_multiply(0.45),
            accent.gamma_multiply(0.06),
        );
        clip.line_segment(
            [bar.left_top(), bar.right_top()],
            Stroke::new(2.5_f32, accent),
        );
        if bar.width() > 44.0 {
            let label_y = (top - 14.0)
                .max(inner.top() + 40.0)
                .min(inner.bottom() - 36.0);
            value(
                p,
                pos2(bar.center().x, label_y),
                Align2::CENTER_CENTER,
                &format!("{w:.0} %"),
                size::VALUE,
                color::TEXT,
            );
            let corr = analysis.meters.band_correlation[b];
            value(
                p,
                pos2(bar.center().x, inner.bottom() - 12.0),
                Align2::CENTER_CENTER,
                &format!("{corr:+.2}"),
                size::CAPTION,
                corr_color(corr).gamma_multiply(0.8),
            );
        }
    }
    dashed(
        &clip,
        wy(100.0),
        inner.left(),
        inner.right(),
        Stroke::new(1.0_f32, color::TEXT_FAINT),
    );
    let ids = [
        ParamId::imager(ImagerField::Xover1),
        ParamId::imager(ImagerField::Xover2),
        ParamId::imager(ImagerField::Xover3),
    ];
    debug_assert_eq!(ids.len(), MB_CROSSOVERS);
    crossovers(
        ui,
        p,
        params,
        st,
        &map,
        &ids,
        &xovers,
        &[color::IMAGER],
        true,
    );
}

/// Output samples as (side, mid) points, the latest [`SCOPE_POINTS`].
#[must_use]
pub fn scope_points(left: &[f32], right: &[f32], c: Pos2, radius: f32) -> Vec<Pos2> {
    let n = left.len().min(right.len());
    let start = n.saturating_sub(SCOPE_POINTS);
    left[start..n]
        .iter()
        .zip(&right[start..n])
        .map(|(&l, &r)| {
            // 45° rotation: mono up, side across; full scale at the rim.
            let (m, s) = ((l + r) * 0.5, (l - r) * 0.5);
            c + vec2(s.clamp(-1.0, 1.0) * radius, -m.clamp(-1.0, 1.0) * radius)
        })
        .collect()
}

fn vectorscope(p: &Painter, scope: Rect, a: &AnalysisView<'_>) {
    well(p, scope);
    let c = scope.center();
    let rr = scope.width() / 2.0 - 14.0;
    for (u, v) in [
        (vec2(0.0, -rr), vec2(0.0, rr)),
        (vec2(-rr, 0.0), vec2(rr, 0.0)),
    ] {
        p.line_segment([c + u, c + v], Stroke::new(1.0_f32, color::GRID_STRONG));
    }
    p.add(Shape::line(
        vec![
            c + vec2(0.0, -rr),
            c + vec2(rr, 0.0),
            c + vec2(0.0, rr),
            c + vec2(-rr, 0.0),
            c + vec2(0.0, -rr),
        ],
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
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    if let Some([l, r]) = a.scope {
        // One mesh of small squares: cheaper than a circle per sample.
        let col = color::IMAGER.gamma_multiply(0.5);
        let mut mesh = egui::Mesh::default();
        for q in scope_points(l, r, c, rr) {
            mesh.add_colored_rect(Rect::from_center_size(q, vec2(1.6, 1.6)), col);
        }
        p.with_clip_rect(scope.shrink(1.0)).add(Shape::mesh(mesh));
    }
}

fn stereo_meters(p: &Painter, scope: Rect, a: &AnalysisView<'_>) {
    let m = &a.meters;
    let cb = Rect::from_min_size(
        pos2(scope.left(), scope.bottom() + 28.0),
        vec2(scope.width(), 10.0),
    );
    text(
        p,
        pos2(cb.left(), cb.top() - 11.0),
        Align2::LEFT_CENTER,
        "Correlation",
        size::CAPTION,
        color::TEXT_DIM,
    );
    let cc = corr_color(m.correlation);
    value(
        p,
        pos2(cb.right(), cb.top() - 11.0),
        Align2::RIGHT_CENTER,
        &format!("{:+.2}", m.correlation),
        size::VALUE,
        cc,
    );
    rounded(p, cb, 3, color::WELL, color::BORDER);
    let xc = |v: f32| cb.left() + (v.clamp(-1.0, 1.0) + 1.0) / 2.0 * cb.width();
    let (a0, a1) = if m.correlation >= 0.0 {
        (xc(0.0), xc(m.correlation))
    } else {
        (xc(m.correlation), xc(0.0))
    };
    p.rect_filled(
        Rect::from_min_max(pos2(a0, cb.top() + 1.0), pos2(a1, cb.bottom() - 1.0)),
        2.0,
        cc,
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
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    let ml = cb.bottom() + 34.0;
    text(
        p,
        pos2(cb.left(), ml),
        Align2::LEFT_CENTER,
        "Mono loss",
        size::CAPTION,
        color::TEXT_DIM,
    );
    value(
        p,
        pos2(cb.right(), ml),
        Align2::RIGHT_CENTER,
        &format!("{:.1} dB", m.mono_loss_db),
        size::VALUE,
        if m.mono_loss_db > 3.0 {
            color::METER_HOT
        } else {
            color::TEXT
        },
    );
}

fn controls_row(
    ui: &mut egui::Ui,
    p: &Painter,
    ctl: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
    s: &ImagerSettings,
    on: bool,
) {
    rounded(p, ctl, radius::PANEL, color::WELL, color::BORDER);
    let accent = if on {
        color::IMAGER
    } else {
        color::IMAGER.gamma_multiply(0.45)
    };
    let cy = ctl.center().y - 4.0;
    let pct = |v: f64| format!("{v:.0} %");
    let step = 104.0;
    for (i, (label, f)) in [
        ("Low", ImagerField::Width1),
        ("Low mid", ImagerField::Width2),
        ("High mid", ImagerField::Width3),
        ("High", ImagerField::Width4),
    ]
    .into_iter()
    .enumerate()
    {
        #[allow(clippy::cast_precision_loss)]
        let kc = pos2(ctl.left() + 60.0 + step * i as f32, cy);
        let id = ParamId::imager(f);
        text(
            p,
            kc - vec2(0.0, 32.0),
            Align2::CENTER_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        );
        controls::knob(ui, params, st, id, kc, 17.0, accent, true);
        let vb = Rect::from_center_size(kc + vec2(0.0, 33.0), vec2(72.0, 20.0));
        controls::value_box(ui, p, params, st, id, vb, true, &pct);
    }
    let sep = ctl.left() + 60.0 + step * 3.5 + 6.0;
    p.line_segment(
        [pos2(sep, ctl.top() + 16.0), pos2(sep, ctl.bottom() - 16.0)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    let mb = Rect::from_min_size(pos2(sep + 24.0, cy - 15.0), vec2(118.0, 30.0));
    st.im_mono = mb;
    let resp = ui.interact(mb, ui.id().with("sonder-mono-bass"), Sense::click());
    if resp.clicked() {
        set_once(
            params,
            ParamId::imager(ImagerField::MonoBass),
            if s.mono_bass { 0.0 } else { 1.0 },
        );
    }
    pill(p, mb, "Mono bass", s.mono_bass, accent);
    let id = ParamId::imager(ImagerField::MonoFreq);
    let kc = pos2(mb.right() + 64.0, cy);
    text(
        p,
        kc - vec2(0.0, 32.0),
        Align2::CENTER_CENTER,
        "Below",
        size::LABEL,
        color::TEXT_DIM,
    );
    controls::knob(ui, params, st, id, kc, 17.0, accent, s.mono_bass);
    let vb = Rect::from_center_size(kc + vec2(0.0, 33.0), vec2(80.0, 20.0));
    controls::value_box(ui, p, params, st, id, vb, s.mono_bass, &|v| {
        crate::scale::format_hz(v)
    });
    controls::paint_knobs(ui.ctx(), &p.with_clip_rect(ctl), st);
}
