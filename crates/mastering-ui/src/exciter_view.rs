//! Exciter page (É10): the character's transfer curve at the current
//! drive (the DSP's own `curve` and level compensation), the spectrum
//! before and after the chain with the tone frequency as a handle to
//! drag (the saturated path starts above it), then the character,
//! drive, tone, mix, output and oversampling.

use egui::{Align2, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use mastering_dsp::exciter::{compensation, curve};
use mastering_protocol::{
    EngineState, ExciterCharacter, ExciterField, ExciterOversampling, ExciterSettings, ParamId,
};

use crate::analysis::AnalysisView;
use crate::controls;
use crate::dyn_eq_view::segmented_param;
use crate::multiband_view::{crossovers, freq_grid};
use crate::paint::{glowing_line, rounded, text, value, well};
use crate::scale::GraphMap;
use crate::theme::{color, radius, size, space};
use crate::{ParamAccess, UiState};

/// Points of the transfer curve.
const CURVE_POINTS: u32 = 200;

/// The exciter's settings as the host holds them.
#[must_use]
pub fn exciter_settings(params: &dyn ParamAccess) -> ExciterSettings {
    let mut s = EngineState::default();
    for f in ExciterField::ALL {
        let id = ParamId::exciter(f);
        s.set(id, params.get_plain(id));
    }
    ExciterSettings::from_state(&s)
}

/// Saturated path for an input `x` (−1..1, full scale): the curve at
/// the drive, brought back to the input's level by the compensation.
#[must_use]
pub fn saturated(character: ExciterCharacter, drive_db: f64, x: f64) -> f64 {
    let g = 10f64.powf(drive_db / 20.0);
    compensation(character, g) * curve(character, g * x)
}

/// One line on what a character does.
fn character_note(c: ExciterCharacter) -> &'static str {
    match c {
        ExciterCharacter::Tape => "Tape: soft, odd harmonics",
        ExciterCharacter::Tube => "Tube: soft, adds even harmonics",
        ExciterCharacter::WarmClip => "Warm clip: flat above 1.5, smooth knee",
        ExciterCharacter::HardClip => "Hard clip: brightest, most aliasing",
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
    let s = exciter_settings(params);
    let on = !s.bypass;
    let accent = if on {
        color::EXCITER
    } else {
        color::EXCITER.gamma_multiply(0.45)
    };

    // Header: oversampling.
    let os = Rect::from_min_size(
        pos2(r.right() - space::L - 150.0, ty - 14.0),
        vec2(150.0, 28.0),
    );
    st.ex_switches[1] = os;
    segmented_param(
        ui,
        p,
        params,
        ParamId::exciter(ExciterField::Oversampling),
        os,
        ExciterOversampling::NAMES,
        accent,
    );
    text(
        p,
        pos2(os.left() - space::S, ty),
        Align2::RIGHT_CENTER,
        "Oversampling",
        size::LABEL,
        color::TEXT_FAINT,
    );

    let controls_h = 124.0;
    let ctl = Rect::from_min_max(
        pos2(r.left() + space::L, r.bottom() - space::L - controls_h),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    let graph = Rect::from_min_max(
        pos2(r.left() + space::L + 34.0, ty + 28.0),
        pos2(r.right() - space::L, ctl.top() - space::M - 22.0),
    );
    let tw = graph.height();
    let tc = Rect::from_min_size(pos2(r.left() + space::L, graph.top()), vec2(tw, tw));
    transfer(p, tc, &s, accent);
    let plot = Rect::from_min_max(pos2(tc.right() + space::L + 34.0, graph.top()), graph.max);
    spectrum(ui, p, plot, params, analysis, st, &s, accent);
    controls_row(ui, p, ctl, params, st, &s, accent);
}

fn transfer(p: &Painter, r: Rect, s: &ExciterSettings, accent: egui::Color32) {
    well(p, r);
    let inner = r.shrink(1.0);
    #[allow(clippy::cast_possible_truncation)]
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
    let pts: Vec<Pos2> = (0..=CURVE_POINTS)
        .map(|i| {
            let x = -1.0 + 2.0 * f64::from(i) / f64::from(CURVE_POINTS);
            to(x, saturated(s.character, s.drive_db, x).clamp(-1.0, 1.0))
        })
        .collect();
    glowing_line(&p.with_clip_rect(inner), pts, 2.0, accent);
    value(
        p,
        pos2(inner.left() + 8.0, inner.top() + 12.0),
        Align2::LEFT_CENTER,
        "OUT",
        size::CAPTION,
        color::TEXT_FAINT,
    );
    value(
        p,
        pos2(inner.right() - 8.0, inner.bottom() - 12.0),
        Align2::RIGHT_CENTER,
        "IN",
        size::CAPTION,
        color::TEXT_FAINT,
    );
}

#[allow(clippy::too_many_arguments)]
fn spectrum(
    ui: &egui::Ui,
    p: &Painter,
    plot: Rect,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
    s: &ExciterSettings,
    accent: egui::Color32,
) {
    use crate::eq_view::{SPECTRUM_BOTTOM_DB, SPECTRUM_TOP_DB};
    well(p, plot);
    let map = GraphMap {
        rect: plot.shrink(1.0),
    };
    let inner = map.rect;
    st.graph = Some(map);
    let dy = |db: f32| {
        let u =
            ((db - SPECTRUM_BOTTOM_DB) / (SPECTRUM_TOP_DB - SPECTRUM_BOTTOM_DB)).clamp(0.0, 1.0);
        inner.bottom() - u * inner.height()
    };
    let scale: Vec<(f32, String)> = [0.0_f32, -20.0, -40.0, -60.0, -80.0]
        .iter()
        .map(|&d| (dy(d), format!("{d:.0}")))
        .collect();
    freq_grid(p, plot, &map, &scale);
    let clip = p.with_clip_rect(inner);
    // Where the saturated path is heard.
    clip.rect_filled(
        Rect::from_min_max(pos2(map.x(s.tone_hz), inner.top()), inner.max),
        0.0,
        accent.gamma_multiply(0.05),
    );
    if let Some(sp) = &analysis.spectrum {
        crate::eq_view::draw_spectrum(&clip, &map, sp);
    }
    crossovers(
        ui,
        p,
        params,
        st,
        &map,
        &[ParamId::exciter(ExciterField::Tone)],
        &[s.tone_hz],
        &[accent],
        true,
    );
}

fn controls_row(
    ui: &mut egui::Ui,
    p: &Painter,
    ctl: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
    s: &ExciterSettings,
    accent: egui::Color32,
) {
    rounded(p, ctl, radius::PANEL, color::WELL, color::BORDER);
    let cy = ctl.center().y - 4.0;
    let ch = Rect::from_min_size(pos2(ctl.left() + space::M, cy - 30.0), vec2(300.0, 30.0));
    st.ex_switches[0] = ch;
    segmented_param(
        ui,
        p,
        params,
        ParamId::exciter(ExciterField::Character),
        ch,
        &["Tape", "Tube", "Warm", "Hard"],
        accent,
    );
    text(
        p,
        pos2(ch.left() + 2.0, ch.bottom() + 20.0),
        Align2::LEFT_CENTER,
        character_note(s.character),
        size::CAPTION,
        color::TEXT_FAINT,
    );
    let db = |v: f64| format!("{v:.1} dB");
    let knobs: [(&str, ExciterField, controls::Format<'_>); 4] = [
        ("Drive", ExciterField::Drive, &db),
        ("Tone", ExciterField::Tone, &|v| crate::scale::format_hz(v)),
        ("Mix", ExciterField::Mix, &|v| format!("{v:.0} %")),
        ("Output", ExciterField::Output, &|v| format!("{v:+.1} dB")),
    ];
    let x0 = ch.right() + 40.0;
    #[allow(clippy::cast_precision_loss)]
    let step = (ctl.right() - space::M - x0) / knobs.len() as f32;
    for (i, (label, f, fmt)) in knobs.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let kc = pos2(x0 + step * (i as f32 + 0.5), cy);
        let id = ParamId::exciter(f);
        text(
            p,
            kc - vec2(0.0, 34.0),
            Align2::CENTER_CENTER,
            label,
            size::BODY,
            color::TEXT,
        );
        controls::knob(ui, params, st, id, kc, 20.0, accent, true);
        let vb = Rect::from_center_size(kc + vec2(0.0, 37.0), vec2(step - 16.0, 22.0));
        controls::value_box(ui, p, params, st, id, vb, true, fmt);
    }
    controls::paint_knobs(ui.ctx(), &p.with_clip_rect(ctl), st);
}
