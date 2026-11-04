//! Compressor page: transfer curve (the DSP's own steady-state
//! function), gain-reduction history and the module's controls.

use egui::{Align2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use mastering_dsp::compressor::transfer_db;
use mastering_protocol::{CompField, CompressorSettings, Detection, EngineState, ParamId};

use crate::analysis::{AnalysisView, HISTORY_LEN};
use crate::controls;
use crate::paint::{fill_to, glow, pill, rounded, text, time_axis, value, well, y_of};
use crate::theme::{color, radius, size, space};
use crate::{ParamAccess, UiState, set_once};

/// Transfer curve axes, dB.
pub const CURVE_LO_DB: f64 = -60.0;
pub const CURVE_HI_DB: f64 = 12.0;
/// Gain-reduction scale of the history, dB.
const GR_RANGE_DB: f32 = 12.0;
/// Level scale of the history, dBFS.
const LEVEL_LO_DB: f32 = -40.0;

/// The compressor's settings as the host holds them.
#[must_use]
pub fn settings(params: &dyn ParamAccess) -> CompressorSettings {
    let mut s = EngineState::default();
    for f in CompField::ALL {
        let id = ParamId::comp(f);
        s.set(id, params.get_plain(id));
    }
    for id in [ParamId::COMP_ADAPTIVE_RELEASE, ParamId::COMP_AUTO_GAIN] {
        s.set(id, params.get_plain(id));
    }
    CompressorSettings::from_state(&s)
}

/// Points of the transfer curve over `inner` (input on x, output on y,
/// both [`CURVE_LO_DB`]..[`CURVE_HI_DB`]).
#[must_use]
pub fn transfer_points(inner: Rect, s: &CompressorSettings, n: usize) -> Vec<Pos2> {
    let span = CURVE_HI_DB - CURVE_LO_DB;
    (0..=n)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let x = CURVE_LO_DB + span * i as f64 / n as f64;
            let y = transfer_db(x, s).clamp(CURVE_LO_DB, CURVE_HI_DB);
            #[allow(clippy::cast_possible_truncation)]
            pos2(
                inner.left() + ((x - CURVE_LO_DB) / span) as f32 * inner.width(),
                inner.bottom() - ((y - CURVE_LO_DB) / span) as f32 * inner.height(),
            )
        })
        .collect()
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
    let s = settings(params);
    let on = !s.bypass;
    let accent = if on {
        color::COMP
    } else {
        color::COMP.gamma_multiply(0.45)
    };

    // Header: detector and stereo link.
    let right = pos2(r.right() - space::L, ty);
    let link = Rect::from_min_max(right - vec2(76.0, 14.0), right + vec2(0.0, 14.0));
    controls::value_box(
        ui,
        p,
        params,
        st,
        ParamId::comp(CompField::StereoLink),
        link,
        true,
        &|v| format!("{v:.0} %"),
    );
    text(
        p,
        pos2(link.left() - space::S, ty),
        Align2::RIGHT_CENTER,
        "Stereo link",
        size::LABEL,
        color::TEXT_FAINT,
    );
    let cap_w = p
        .layout_no_wrap(
            "Stereo link".to_owned(),
            crate::theme::label_font(size::LABEL),
            color::TEXT,
        )
        .size()
        .x;
    controls::dropdown(
        ui,
        p,
        params,
        ParamId::comp(CompField::Detection),
        pos2(link.left() - space::S - cap_w - space::L, ty),
        Some("Detection"),
        Detection::NAMES,
    );

    let controls_h = 160.0;
    let area = Rect::from_min_max(
        pos2(r.left() + space::L, ty + 28.0),
        pos2(
            r.right() - space::L,
            r.bottom() - space::L - controls_h - space::M,
        ),
    );
    let side = area.height() - 34.0;
    let tc = Rect::from_min_size(area.min + vec2(40.0, 0.0), vec2(side, side));
    transfer(p, tc, &s, analysis, accent);
    let hist = Rect::from_min_max(
        pos2(tc.right() + space::XL + space::S, area.top()),
        pos2(area.right() - 34.0, tc.bottom()),
    );
    history(p, hist, analysis, accent);

    let row = Rect::from_min_max(
        pos2(r.left() + space::L, area.bottom() + space::M),
        r.max - vec2(space::L, space::L),
    );
    controls_row(ui, p, row, params, analysis, st, &s, accent);
}

fn transfer(p: &Painter, r: Rect, s: &CompressorSettings, a: &AnalysisView<'_>, accent: Color32) {
    well(p, r);
    let inner = r.shrink(1.0);
    #[allow(clippy::cast_possible_truncation)]
    let (lo, hi) = (CURVE_LO_DB as f32, CURVE_HI_DB as f32);
    let x_of = |db: f32| inner.left() + (db - lo) / (hi - lo) * inner.width();
    for db in (-60..=12).step_by(12) {
        #[allow(clippy::cast_precision_loss)]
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
    clip.line_segment(
        [
            pos2(x_of(lo), y_of(inner, lo, lo, hi)),
            pos2(x_of(hi), y_of(inner, hi, lo, hi)),
        ],
        Stroke::new(1.0_f32, color::GRID_STRONG),
    );
    #[allow(clippy::cast_possible_truncation)]
    let (t, k) = (s.threshold_db as f32, s.knee_db as f32);
    if k > 0.0 {
        clip.rect_filled(
            Rect::from_x_y_ranges(x_of(t - k / 2.0)..=x_of(t + k / 2.0), inner.y_range()),
            0.0,
            accent.gamma_multiply(0.07),
        );
    }
    clip.line_segment(
        [pos2(x_of(t), inner.top()), pos2(x_of(t), inner.bottom())],
        Stroke::new(1.0_f32, accent.gamma_multiply(0.6)),
    );
    let pts = transfer_points(inner, s, 144);
    fill_to(
        &clip,
        &pts,
        inner.bottom(),
        accent.gamma_multiply(0.14),
        accent.gamma_multiply(0.01),
    );
    clip.add(Shape::line(pts, Stroke::new(2.4_f32, accent)));

    // Where the signal sits: the input bar's level on the curve.
    let level = a.meters.in_db[0].max(a.meters.in_db[1]);
    if level.is_finite() && level > lo {
        let out = transfer_db(f64::from(level), s);
        #[allow(clippy::cast_possible_truncation)]
        let dot = pos2(x_of(level), y_of(inner, out as f32, lo, hi));
        glow(&clip, dot, 7.0, accent);
        clip.circle_filled(dot, 6.0, color::TEXT);
        clip.circle_stroke(dot, 6.0, Stroke::new(2.0_f32, accent));
        value(
            p,
            inner.left_top() + vec2(10.0, 10.0),
            Align2::LEFT_TOP,
            &format!("IN {level:.1} dB   OUT {out:.1} dB"),
            size::LABEL,
            color::TEXT_DIM,
        );
    }
}

/// Input level (grey area), output (line) and gain reduction (from the
/// top, module colour), over the last six seconds.
fn history(p: &Painter, r: Rect, a: &AnalysisView<'_>, accent: Color32) {
    well(p, r);
    let inner = r.shrink(1.0);
    let plot = Rect::from_min_max(inner.min + vec2(0.0, 28.0), inner.max);
    for k in 1..6 {
        #[allow(clippy::cast_precision_loss)]
        let x = plot.left() + plot.width() * k as f32 / 6.0;
        p.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0_f32, color::GRID),
        );
    }
    let gr_y = |g: f32| plot.top() + (g / GR_RANGE_DB).clamp(0.0, 1.0) * plot.height();
    if let Some(h) = a.history {
        #[allow(clippy::cast_precision_loss)]
        let x_of = |i: usize| plot.left() + plot.width() * i as f32 / (HISTORY_LEN - 1) as f32;
        let lvl = |db: f32| y_of(plot, db.max(LEVEL_LO_DB), LEVEL_LO_DB, 0.0);
        let (mut inp, mut out, mut gr) = (
            Vec::with_capacity(HISTORY_LEN),
            Vec::with_capacity(HISTORY_LEN),
            Vec::with_capacity(HISTORY_LEN),
        );
        for (i, c) in h.iter().enumerate() {
            inp.push(pos2(x_of(i), lvl(c.input_db)));
            out.push(pos2(x_of(i), lvl(c.output_db)));
            gr.push(pos2(x_of(i), gr_y(c.comp_gr_db)));
        }
        fill_to(
            p,
            &inp,
            plot.bottom(),
            Color32::from_rgba_premultiplied(60, 72, 92, 120),
            Color32::from_rgba_premultiplied(14, 18, 26, 40),
        );
        p.add(Shape::line(
            out,
            Stroke::new(1.0_f32, color::TEXT_DIM.gamma_multiply(0.55)),
        ));
        fill_to(
            p,
            &gr,
            plot.top(),
            accent.gamma_multiply(0.30),
            accent.gamma_multiply(0.04),
        );
        p.add(Shape::line(gr, Stroke::new(1.8_f32, accent)));
    }
    for g in [0, 3, 6, 9, 12] {
        let lab = if g == 0 {
            "0 dB".to_owned()
        } else {
            format!("−{g}")
        };
        #[allow(clippy::cast_precision_loss)]
        value(
            p,
            pos2(r.right() + space::S, gr_y(g as f32)),
            Align2::LEFT_CENTER,
            &lab,
            size::CAPTION,
            accent,
        );
    }
    time_axis(p, plot, r.bottom() + 12.0);
    let mut x = inner.left() + space::M;
    let ly = inner.top() + 14.0;
    for (label, c) in [
        ("Gain reduction", accent),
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

/// Learn's threshold (ADR 0010): the level the compressor's input
/// exceeds 20 % of the time over the history, rounded to 0.5 dB. `None`
/// without signal. A proposal only: the user applies it.
#[must_use]
pub fn learn_threshold(levels: impl Iterator<Item = f32>) -> Option<f64> {
    let mut v: Vec<f64> = levels
        .filter(|d| d.is_finite() && *d > LEVEL_LO_DB - 20.0)
        .map(f64::from)
        .collect();
    if v.len() < 8 {
        return None;
    }
    v.sort_by(f64::total_cmp);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let i = ((v.len() - 1) as f64 * 0.8).round() as usize;
    let spec = ParamId::comp(CompField::Threshold).spec();
    Some(spec.kind.sanitize((v[i] * 2.0).round() / 2.0))
}

/// Under Threshold, Release and Makeup: Learn, Adaptive, Auto.
#[allow(clippy::too_many_arguments)]
fn extras(
    ui: &mut egui::Ui,
    p: &Painter,
    row: Rect,
    y: f32,
    step: f32,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
    s: &CompressorSettings,
    accent: Color32,
) {
    let at =
        |i: f32| Rect::from_center_size(pos2(row.left() + 50.0 + step * i, y), vec2(74.0, 22.0));
    let (lr, ar, gr) = (at(0.0), at(4.0), at(5.0));
    st.comp_extra = [lr, ar, gr];

    // Learn: a first click proposes, a second applies.
    let label = match st.comp_learn {
        Some(t) => format!("→ {t:.1}"),
        None => "Learn".to_owned(),
    };
    let hint = if st.comp_learn.is_some() {
        "Clic : appliquer ce seuil. Clic droit : annuler"
    } else {
        "Proposer un seuil d'après le signal des dernières secondes (rien n'est appliqué sans un second clic)"
    };
    let resp = ui
        .interact(lr, ui.id().with("sonder-comp-learn"), Sense::click())
        .on_hover_text(hint);
    pill(p, lr, &label, st.comp_learn.is_some(), accent);
    if resp.secondary_clicked() {
        st.comp_learn = None;
    } else if resp.clicked() {
        match st.comp_learn.take() {
            Some(t) => set_once(params, ParamId::comp(CompField::Threshold), t),
            None => {
                st.comp_learn = analysis
                    .history
                    .and_then(|h| learn_threshold(h.iter().map(|c| c.input_db)));
            }
        }
    }

    for (r, id, on, name, hint) in [
        (
            ar,
            ParamId::COMP_ADAPTIVE_RELEASE,
            s.adaptive_release,
            "Adaptive",
            "Release adaptative : plus lente quand la réduction dure",
        ),
        (
            gr,
            ParamId::COMP_AUTO_GAIN,
            s.auto_gain,
            "Auto",
            "Gain automatique : compense la moitié de la réduction à 0 dBFS (seuil, ratio, knee)",
        ),
    ] {
        let resp = ui
            .interact(
                r,
                ui.id().with(("sonder-comp-extra", id.index())),
                Sense::click(),
            )
            .on_hover_text(hint);
        pill(p, r, name, on, accent);
        if resp.clicked() {
            set_once(params, id, if on { 0.0 } else { 1.0 });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn controls_row(
    ui: &mut egui::Ui,
    p: &Painter,
    row: Rect,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
    s: &CompressorSettings,
    accent: Color32,
) {
    rounded(p, row, radius::PANEL, color::BG, color::BORDER);
    let cy = row.top() + 58.0;
    let db = |v: f64| format!("{v:.1} dB");
    let ms = |v: f64| {
        if v < 10.0 {
            format!("{v:.1} ms")
        } else {
            format!("{v:.0} ms")
        }
    };
    let knobs: [(&str, CompField, controls::Format<'_>); 7] = [
        ("Threshold", CompField::Threshold, &db),
        ("Ratio", CompField::Ratio, &|v| format!("{v:.1} : 1")),
        ("Knee", CompField::Knee, &db),
        ("Attack", CompField::Attack, &ms),
        ("Release", CompField::Release, &ms),
        ("Makeup", CompField::Makeup, &|v| format!("{v:+.1} dB")),
        ("Mix", CompField::Mix, &|v| format!("{v:.0} %")),
    ];
    let step = 84.0;
    for (i, (label, f, fmt)) in knobs.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let c = pos2(row.left() + 50.0 + step * i as f32, cy);
        let id = ParamId::comp(f);
        text(
            p,
            c - vec2(0.0, 38.0),
            Align2::CENTER_CENTER,
            label,
            size::BODY,
            color::TEXT,
        );
        controls::knob(ui, params, st, id, c, 22.0, accent, true);
        let vb = Rect::from_center_size(c + vec2(0.0, 40.0), vec2(74.0, 24.0));
        controls::value_box(ui, p, params, st, id, vb, true, fmt);
    }
    controls::paint_knobs(ui.ctx(), &p.with_clip_rect(row), st);
    extras(ui, p, row, cy + 76.0, step, params, analysis, st, s, accent);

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
        "Sidechain HPF",
        size::BODY,
        color::TEXT,
    );
    // Hear: what the detector hears (ADR 0008), not a parameter.
    // Hear sits on the frequency row, apart from the On/Off switch.
    let hear_w = 56.0;
    let hr = Rect::from_min_size(pos2(x + w - hear_w, row.top() + 74.0), vec2(hear_w, 28.0));
    st.comp_hear = hr;
    let hearing = st.listen == mastering_protocol::Listen::Sidechain;
    let hear = ui
        .interact(hr, ui.id().with("sonder-sc-hear"), Sense::click())
        .on_hover_text("Écouter le sidechain : ce que le détecteur entend, filtre compris");
    pill(p, hr, "Hear", hearing, color::METER_HOT);
    if hear.clicked() {
        st.listen = if hearing {
            mastering_protocol::Listen::Off
        } else {
            mastering_protocol::Listen::Sidechain
        };
    }
    // Click: on/off, one edit.
    let pr = Rect::from_min_size(pos2(x, row.top() + 34.0), vec2(w, 30.0));
    let resp = ui.interact(pr, ui.id().with("sonder-sc-hpf"), Sense::click());
    st.comp_hpf = pr;
    if resp.clicked() {
        set_once(
            params,
            ParamId::comp(CompField::ScHpfOn),
            if s.sc_hpf_on { 0.0 } else { 1.0 },
        );
    }
    pill(
        p,
        pr,
        if s.sc_hpf_on { "On" } else { "Off" },
        s.sc_hpf_on,
        accent,
    );
    let fr = Rect::from_min_size(pos2(x, row.top() + 74.0), vec2(w - hear_w - space::S, 28.0));
    controls::value_box(
        ui,
        p,
        params,
        st,
        ParamId::comp(CompField::ScHpfFreq),
        fr,
        s.sc_hpf_on,
        &|v| crate::scale::format_hz(v),
    );
}

#[cfg(test)]
mod tests {
    use super::learn_threshold;

    #[test]
    fn learn_proposes_the_80th_percentile() {
        let levels = (0..100).map(|i| -40.0 + 0.3 * i as f32);
        // 80th of 100 values: index 79, -40 + 23.7 = -16.3, rounded -16.5.
        assert_eq!(learn_threshold(levels), Some(-16.5));
        assert_eq!(
            learn_threshold(std::iter::repeat_n(f32::NEG_INFINITY, 50)),
            None
        );
    }
}
