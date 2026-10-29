//! Dynamic EQ page (É8): each band's static shape at its full range
//! (dashed), the gain it applies now (filled, from the engine's meters)
//! and the sum of the bands; band chips, then the selected band's
//! controls. Curves come from the pure
//! `mastering_dsp::dyn_eq_band_response_db`.
//!
//! On the graph a band's handle sits at its frequency and its range:
//! dragging it sets both in one gesture, a double-click switches the
//! band on or off, a double-click on an empty spot switches on the
//! first band that is off, at that frequency.

use egui::{Align2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use mastering_dsp::dyn_eq_band_response_db;
use mastering_protocol::{
    DYN_EQ_BAND_COUNT, DynEqBand, DynEqField, DynEqMode, DynEqType, EqChannel, ParamId,
};

use crate::analysis::AnalysisView;
use crate::controls;
use crate::paint::{fill_to, glow, glowing_line, rounded, segmented, text, value};
use crate::scale::{self, GraphMap};
use crate::theme::{color, radius, size, space};
use crate::{ParamAccess, UiState, set_once};

/// Band colours, distinct from the EQ's.
pub const DYN_COLORS: [Color32; DYN_EQ_BAND_COUNT] = [
    Color32::from_rgb(0x2C, 0xD5, 0xE8),
    Color32::from_rgb(0xFF, 0x7A, 0xA8),
    Color32::from_rgb(0x9B, 0x8C, 0xFF),
    Color32::from_rgb(0xF5, 0xC5, 0x4B),
];

/// Points per curve.
const CURVE_POINTS: usize = 200;
const HANDLE_RADIUS: f32 = 7.0;
const HIT_RADIUS: f32 = 11.0;

/// Band `band` as the host holds it.
#[must_use]
pub fn read_dyn_band(params: &dyn ParamAccess, band: usize) -> DynEqBand {
    let mut s = mastering_protocol::EngineState::default();
    for f in DynEqField::ALL {
        let id = ParamId::dyn_eq(band, f);
        s.set(id, params.get_plain(id));
    }
    DynEqBand::from_state(&s, band)
}

/// Gain change a band applies now, signed like its range: the meters
/// carry its size.
#[must_use]
pub fn live_gain_db(band: &DynEqBand, meter_db: f32) -> f64 {
    if !band.enabled {
        return 0.0;
    }
    f64::from(meter_db).min(band.range_db.abs()) * band.range_db.signum()
}

/// Where a band's handle sits: its frequency, its range.
#[must_use]
pub fn handle_position(map: &GraphMap, band: &DynEqBand) -> Pos2 {
    map.pos(band.freq_hz, band.range_db)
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
    let bands: [DynEqBand; DYN_EQ_BAND_COUNT] = std::array::from_fn(|b| read_dyn_band(params, b));
    let live: [f64; DYN_EQ_BAND_COUNT] =
        std::array::from_fn(|b| live_gain_db(&bands[b], analysis.meters.dyn_eq_db[b]));
    let on = params.get_plain(ParamId::DYN_EQ_BYPASS) < 0.5;
    st.dyn_band = st.dyn_band.min(DYN_EQ_BAND_COUNT - 1);

    let controls_h = 128.0;
    let chips_h = 34.0;
    let gutter = 34.0;
    let plot = Rect::from_min_max(
        pos2(r.left() + space::L + gutter, ty + 28.0),
        pos2(
            r.right() - space::L,
            r.bottom() - space::L - controls_h - space::S - chips_h - space::M - 22.0,
        ),
    );
    graph(ui, p, plot, params, analysis, st, &bands, &live, on);
    let chips = Rect::from_min_size(
        pos2(r.left() + space::L, plot.bottom() + 22.0 + space::M),
        vec2(r.width() - 2.0 * space::L, chips_h),
    );
    band_chips(ui, p, chips, st, &bands, &live);
    let row = Rect::from_min_max(
        pos2(r.left() + space::L, chips.bottom() + space::S),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    band_controls(ui, p, row, params, st, &bands[st.dyn_band]);
}

#[allow(clippy::too_many_arguments)]
fn graph(
    ui: &mut egui::Ui,
    p: &Painter,
    plot: Rect,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
    bands: &[DynEqBand; DYN_EQ_BAND_COUNT],
    live: &[f64; DYN_EQ_BAND_COUNT],
    on: bool,
) {
    crate::paint::well(p, plot);
    let map = GraphMap {
        rect: plot.shrink(1.0),
    };
    let inner = map.rect;
    st.graph = Some(map);
    let resp = ui.interact(
        inner,
        ui.id().with("sonder-dyn-eq-graph"),
        Sense::click_and_drag(),
    );
    interact(ui, params, st, &map, bands, &resp);

    st.grid.update(ui.ctx(), p, plot, &map);
    if let Some(g) = &st.grid.mesh {
        p.add(Shape::mesh(std::sync::Arc::clone(g)));
    }
    st.grid.paint_labels(p);
    let clip = p.with_clip_rect(inner);
    if let Some(s) = &analysis.spectrum {
        crate::eq_view::draw_spectrum(&clip, &map, s);
    }
    let sr = st.curve_sample_rate;
    let fade = if on { 1.0 } else { 0.4 };
    let zero = map.y(0.0);
    #[allow(clippy::cast_precision_loss)]
    let freq = |i: usize| scale::unit_to_freq(i as f64 / CURVE_POINTS as f64);
    let mut total = [0.0_f64; CURVE_POINTS + 1];
    for (b, band) in bands.iter().enumerate() {
        if !band.enabled {
            continue;
        }
        let c = DYN_COLORS[b].gamma_multiply(fade);
        let mut full = Vec::with_capacity(CURVE_POINTS + 1);
        let mut now = Vec::with_capacity(CURVE_POINTS + 1);
        for (i, t) in total.iter_mut().enumerate() {
            let f = freq(i);
            let x = map.x(f);
            full.push(pos2(
                x,
                map.y(dyn_eq_band_response_db(band, sr, f, band.range_db)),
            ));
            let g = dyn_eq_band_response_db(band, sr, f, live[b]);
            *t += g;
            now.push(pos2(x, map.y(g)));
        }
        clip.extend(Shape::dashed_line(
            &full,
            Stroke::new(1.2_f32, c.gamma_multiply(0.7)),
            4.0,
            3.0,
        ));
        fill_to(
            &clip,
            &now,
            zero,
            c.gamma_multiply(0.35),
            c.gamma_multiply(0.05),
        );
    }
    let pts: Vec<Pos2> = total
        .iter()
        .enumerate()
        .map(|(i, &g)| pos2(map.x(freq(i)), map.y(g)))
        .collect();
    glowing_line(&clip, pts, 2.0, color::TEXT.gamma_multiply(fade));

    // Handles at the range, a dot at the gain applied now.
    for (b, band) in bands.iter().enumerate() {
        let c = DYN_COLORS[b].gamma_multiply(fade);
        let h = handle_position(&map, band);
        if band.enabled {
            let dot = map.pos(band.freq_hz, live[b]);
            clip.line_segment([dot, h], Stroke::new(1.5_f32, c.gamma_multiply(0.6)));
            clip.circle_filled(dot, 3.5, c);
            glow(&clip, h, HANDLE_RADIUS, c);
            clip.circle_filled(h, HANDLE_RADIUS, c);
            clip.circle_stroke(
                h,
                HANDLE_RADIUS,
                Stroke::new(1.5_f32, Color32::from_white_alpha(200)),
            );
        } else {
            clip.circle_stroke(
                h,
                HANDLE_RADIUS - 1.0,
                Stroke::new(1.5_f32, c.gamma_multiply(0.5)),
            );
        }
        if b == st.dyn_band {
            clip.circle_stroke(
                h,
                HANDLE_RADIUS + 5.0,
                Stroke::new(1.5_f32, c.gamma_multiply(0.8)),
            );
        }
        if band.enabled && band.channel != EqChannel::Stereo {
            text(
                &clip,
                h + vec2(0.0, -HANDLE_RADIUS - 9.0),
                Align2::CENTER_BOTTOM,
                crate::eq_view::channel_tag(band.channel),
                size::CAPTION,
                c,
            );
        }
    }
}

/// Band whose handle is under `pos`: the nearest within reach, enabled
/// bands first.
#[must_use]
pub fn dyn_hit_test(
    map: &GraphMap,
    bands: &[DynEqBand; DYN_EQ_BAND_COUNT],
    pos: Pos2,
) -> Option<usize> {
    let near = |only_on: bool| {
        bands
            .iter()
            .enumerate()
            .filter(|(_, b)| !only_on || b.enabled)
            .map(|(i, b)| (i, handle_position(map, b).distance(pos)))
            .filter(|&(_, d)| d <= HIT_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    near(true).or_else(|| near(false))
}

fn interact(
    ui: &egui::Ui,
    params: &dyn ParamAccess,
    st: &mut UiState,
    map: &GraphMap,
    bands: &[DynEqBand; DYN_EQ_BAND_COUNT],
    resp: &egui::Response,
) {
    let hit = resp
        .interact_pointer_pos()
        .or_else(|| resp.hover_pos())
        .and_then(|pos| dyn_hit_test(map, bands, pos));
    if resp.hovered() && hit.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    let ids = |b: usize| {
        [
            ParamId::dyn_eq(b, DynEqField::Freq),
            ParamId::dyn_eq(b, DynEqField::Range),
        ]
    };
    if resp.drag_started()
        && let Some(b) = ui
            .input(|i| i.pointer.press_origin())
            .and_then(|pos| dyn_hit_test(map, bands, pos))
    {
        st.dyn_band = b;
        st.dyn_drag = Some(b);
        for id in ids(b) {
            params.begin_edit(id);
        }
    }
    if resp.dragged()
        && let (Some(b), Some(pos)) = (st.dyn_drag, resp.interact_pointer_pos())
    {
        let [fid, rid] = ids(b);
        let pos = map.rect.clamp(pos);
        for (id, v) in [(fid, map.freq_at(pos.x)), (rid, map.gain_at(pos.y))] {
            let v = id.spec().kind.sanitize(v);
            if v != params.get_plain(id) {
                params.set_plain(id, v);
            }
        }
    }
    if resp.drag_stopped()
        && let Some(b) = st.dyn_drag.take()
    {
        for id in ids(b) {
            params.end_edit(id);
        }
    }
    if resp.double_clicked() {
        let pos = resp.interact_pointer_pos();
        match pos.and_then(|pos| dyn_hit_test(map, bands, pos)) {
            Some(b) => {
                st.dyn_band = b;
                let id = ParamId::dyn_eq(b, DynEqField::Enabled);
                set_once(params, id, if bands[b].enabled { 0.0 } else { 1.0 });
            }
            None => {
                if let (Some(pos), Some(b)) = (pos, bands.iter().position(|b| !b.enabled)) {
                    st.dyn_band = b;
                    let fid = ParamId::dyn_eq(b, DynEqField::Freq);
                    let eid = ParamId::dyn_eq(b, DynEqField::Enabled);
                    // One gesture: the band appears where it was asked.
                    params.begin_edit(fid);
                    params.begin_edit(eid);
                    params.set_plain(fid, fid.spec().kind.sanitize(map.freq_at(pos.x)));
                    params.set_plain(eid, 1.0);
                    params.end_edit(fid);
                    params.end_edit(eid);
                }
            }
        }
    } else if resp.clicked()
        && let Some(b) = hit
    {
        st.dyn_band = b;
    }
}

fn type_name(kind: DynEqType) -> &'static str {
    match kind {
        DynEqType::Bell => "Bell",
        DynEqType::LowShelf => "Low shelf",
        DynEqType::HighShelf => "High shelf",
    }
}

fn band_chips(
    ui: &egui::Ui,
    p: &Painter,
    row: Rect,
    st: &mut UiState,
    bands: &[DynEqBand; DYN_EQ_BAND_COUNT],
    live: &[f64; DYN_EQ_BAND_COUNT],
) {
    #[allow(clippy::cast_precision_loss)]
    let w = (row.width() - space::S * (DYN_EQ_BAND_COUNT - 1) as f32) / DYN_EQ_BAND_COUNT as f32;
    for (b, band) in bands.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let cr = Rect::from_min_size(
            pos2(row.left() + b as f32 * (w + space::S), row.top()),
            vec2(w, row.height()),
        );
        st.dyn_chips[b] = cr;
        let resp = ui.interact(cr, ui.id().with(("sonder-dyn-chip", b)), Sense::click());
        if resp.clicked() {
            st.dyn_band = b;
        }
        let c = DYN_COLORS[b];
        if b == st.dyn_band {
            rounded(p, cr, radius::CONTROL, c.gamma_multiply(0.14), c);
        } else {
            rounded(
                p,
                cr,
                radius::CONTROL,
                color::RAISED,
                if resp.hovered() {
                    color::GRID_STRONG
                } else {
                    color::BORDER
                },
            );
        }
        let name = if band.enabled {
            let tag = match band.channel {
                EqChannel::Stereo => String::new(),
                ch => format!(" · {}", crate::eq_view::channel_tag(ch)),
            };
            format!("{} {}{tag}", b + 1, type_name(band.kind))
        } else {
            format!("{} Off", b + 1)
        };
        text(
            p,
            pos2(cr.left() + space::M, cr.center().y),
            Align2::LEFT_CENTER,
            &name,
            size::BODY,
            if band.enabled {
                color::TEXT
            } else {
                color::TEXT_FAINT
            },
        );
        if band.enabled {
            value(
                p,
                pos2(cr.right() - space::M, cr.center().y),
                Align2::RIGHT_CENTER,
                &format!("{:+.1} dB", live[b]),
                size::VALUE,
                c,
            );
        }
    }
}

/// Segmented control bound to an enum parameter: a click on a segment
/// is one edit.
pub(crate) fn segmented_param(
    ui: &egui::Ui,
    p: &Painter,
    params: &dyn ParamAccess,
    id: ParamId,
    r: Rect,
    labels: &[&str],
    accent: Color32,
) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let lit = (params.get_plain(id).max(0.0).round() as usize).min(labels.len() - 1);
    segmented(p, r, labels, lit, accent);
    let resp = ui.interact(r, ui.id().with(("sonder-seg", id.index())), Sense::click());
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let i =
            (((pos.x - r.left()) / r.width() * labels.len() as f32) as usize).min(labels.len() - 1);
        if i != lit {
            #[allow(clippy::cast_precision_loss)]
            set_once(params, id, i as f64);
        }
    }
}

fn band_controls(
    ui: &mut egui::Ui,
    p: &Painter,
    row: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
    band: &DynEqBand,
) {
    let b = st.dyn_band;
    let c = DYN_COLORS[b];
    rounded(p, row, radius::PANEL, color::WELL, color::BORDER);
    let id = |f| ParamId::dyn_eq(b, f);

    // Left column: on/off, shape, mode, channel.
    let seg_w = 150.0;
    let x = row.left() + space::M;
    let on_r = Rect::from_min_size(pos2(x, row.top() + 10.0), vec2(46.0, 24.0));
    let on_resp = ui.interact(on_r, ui.id().with(("sonder-dyn-on", b)), Sense::click());
    st.dyn_switches[0] = on_r;
    if on_resp.clicked() {
        set_once(
            params,
            id(DynEqField::Enabled),
            if band.enabled { 0.0 } else { 1.0 },
        );
    }
    crate::paint::pill(
        p,
        on_r,
        if band.enabled { "On" } else { "Off" },
        band.enabled,
        c,
    );
    controls::dropdown(
        ui,
        p,
        params,
        id(DynEqField::Type),
        pos2(x + seg_w, on_r.center().y),
        None,
        DynEqType::NAMES,
    );
    let mode = Rect::from_min_size(pos2(x, on_r.bottom() + 8.0), vec2(seg_w, 26.0));
    st.dyn_switches[1] = mode;
    segmented_param(
        ui,
        p,
        params,
        id(DynEqField::Mode),
        mode,
        DynEqMode::NAMES,
        c,
    );
    let ch = Rect::from_min_size(pos2(x, mode.bottom() + 8.0), vec2(seg_w, 26.0));
    st.dyn_switches[2] = ch;
    segmented_param(
        ui,
        p,
        params,
        id(DynEqField::Channel),
        ch,
        &["St", "Mid", "Side"],
        c,
    );

    let db = |v: f64| format!("{v:.1} dB");
    let ms = |v: f64| {
        if v < 10.0 {
            format!("{v:.1} ms")
        } else {
            format!("{v:.0} ms")
        }
    };
    let knobs: [(&str, DynEqField, controls::Format<'_>); 7] = [
        ("Freq", DynEqField::Freq, &|v| scale::format_hz(v)),
        ("Q", DynEqField::Q, &|v| format!("{v:.2}")),
        ("Threshold", DynEqField::Threshold, &db),
        ("Ratio", DynEqField::Ratio, &|v| format!("{v:.1}:1")),
        ("Range", DynEqField::Range, &|v| format!("{v:+.1} dB")),
        ("Attack", DynEqField::Attack, &ms),
        ("Release", DynEqField::Release, &ms),
    ];
    let x0 = x + seg_w + 30.0;
    #[allow(clippy::cast_precision_loss)]
    let step = (row.right() - space::S - x0) / knobs.len() as f32;
    let cy = row.center().y - 4.0;
    for (i, (label, f, fmt)) in knobs.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let kc = pos2(x0 + step * (i as f32 + 0.5), cy);
        text(
            p,
            kc - vec2(0.0, 36.0),
            Align2::CENTER_CENTER,
            label,
            size::BODY,
            color::TEXT,
        );
        controls::knob(ui, params, st, id(f), kc, 20.0, c, true);
        let vb = Rect::from_center_size(kc + vec2(0.0, 38.0), vec2(step - 8.0, 22.0));
        controls::value_box(ui, p, params, st, id(f), vb, true, fmt);
    }
    controls::paint_knobs(ui.ctx(), &p.with_clip_rect(row), st);
}
