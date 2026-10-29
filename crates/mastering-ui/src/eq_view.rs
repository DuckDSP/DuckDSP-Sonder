//! EQ graph: grid, response curves and one draggable node per band.

use std::sync::Arc;

use egui::{Align2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, Vec2, pos2, vec2};
use mastering_dsp::eq::eq_magnitude_db;
use mastering_protocol::{EQ_BAND_COUNT, EqBand, EqChannel, EqField, FilterType, ParamId, Slope};

use crate::controls;
use crate::paint::{fill_shape, glow, rounded, text, value, well};
use crate::scale::{self, GraphMap};
use crate::theme::{self, color, radius, size, space};
use crate::{ParamAccess, SpectrumView, UiState, read_bands, set_once};

/// Node grab radius, in points.
pub const NODE_RADIUS: f32 = 8.0;
const HIT_RADIUS: f32 = 11.0;

/// Band colours, the mock's.
pub(crate) use crate::mock::BAND_COLORS;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NodeDrag {
    band: usize,
    /// Pointer minus node at grab time, so the node does not jump.
    offset: Vec2,
    /// Whether gain is edited (not for low/high pass).
    gain: bool,
}

/// Curve computation count, zoom bits, selected band, EQ on.
pub(crate) type MeshKey = (u64, u32, usize, bool);

/// Curves for one set of inputs. Recomputed only when the key changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct CurveCache {
    key: Option<([EqBand; EQ_BAND_COUNT], u64, Rect)>,
    /// Response heard on the mid: stereo and mid bands (every band when
    /// none is mid or side).
    total: Vec<Pos2>,
    /// Response heard on the side, when a side band is on (empty
    /// otherwise).
    side: Vec<Pos2>,
    /// Each enabled band alone (empty when off).
    bands: Vec<Vec<Pos2>>,
    pub(crate) computations: u64,
    /// Band fills and the glowing total curve, tessellated: rebuilt when
    /// the curves, the zoom, the selection or the EQ bypass change.
    mesh: Option<(MeshKey, Arc<egui::Mesh>)>,
}

impl CurveCache {
    fn update(&mut self, map: &GraphMap, bands: &[EqBand; EQ_BAND_COUNT], sr: f64) {
        let key = (*bands, sr.to_bits(), map.rect);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.total = curve(map, &heard_on(bands, EqChannel::Mid), None, sr);
        self.side = if bands
            .iter()
            .any(|b| b.enabled && b.channel == EqChannel::Side)
        {
            curve(map, &heard_on(bands, EqChannel::Side), None, sr)
        } else {
            Vec::new()
        };
        self.bands = (0..EQ_BAND_COUNT)
            .map(|b| {
                if bands[b].enabled {
                    curve(map, bands, Some(b), sr)
                } else {
                    Vec::new()
                }
            })
            .collect();
        self.computations += 1;
    }

    fn mesh(
        &mut self,
        ctx: &egui::Context,
        zero: f32,
        selected: usize,
        eq_on: bool,
    ) -> (MeshKey, Arc<egui::Mesh>) {
        let key = (
            self.computations,
            ctx.pixels_per_point().to_bits(),
            selected,
            eq_on,
        );
        if let Some((k, m)) = &self.mesh
            && *k == key
        {
            return (key, Arc::clone(m));
        }
        let fade = if eq_on { 1.0 } else { 0.4 };
        let mut shapes = Vec::new();
        for (b, pts) in self.bands.iter().enumerate() {
            if pts.is_empty() {
                continue;
            }
            let c = BAND_COLORS[b];
            let k = if b == selected { 0.42 } else { 0.28 } * fade;
            shapes.push(fill_shape(
                pts,
                zero,
                c.gamma_multiply(k),
                c.gamma_multiply(0.04),
            ));
        }
        let c = if eq_on {
            color::TEXT
        } else {
            color::TEXT_FAINT
        };
        // The curve over one soft halo.
        shapes.push(Shape::line(
            self.total.clone(),
            Stroke::new(4.4_f32, c.gamma_multiply(0.16)),
        ));
        shapes.push(Shape::line(self.total.clone(), Stroke::new(2.0_f32, c)));
        if !self.side.is_empty() {
            shapes.extend(Shape::dashed_line(
                &self.side,
                Stroke::new(1.5_f32, color::SIDE.gamma_multiply(fade)),
                6.0,
                4.0,
            ));
        }
        let m = Arc::new(tessellate(ctx, shapes));
        self.mesh = Some((key, Arc::clone(&m)));
        (key, m)
    }
}

/// Shapes without text, tessellated into one mesh at the current zoom.
pub(crate) fn tessellate(ctx: &egui::Context, shapes: Vec<Shape>) -> egui::Mesh {
    let mut tess = egui::epaint::Tessellator::new(
        ctx.pixels_per_point(),
        ctx.tessellation_options(|o| *o),
        // No glyphs, so the font atlas size does not matter.
        [1, 1],
        Vec::new(),
    );
    let mut mesh = egui::Mesh::default();
    for s in shapes {
        tess.tessellate_shape(s, &mut mesh);
    }
    mesh
}

/// Where band `b`'s node sits: its frequency, and its gain (0 dB for
/// low/high pass, whose gain does not apply).
#[must_use]
pub fn node_position(map: &GraphMap, band: &EqBand) -> Pos2 {
    let gain = if band.kind.uses_gain() {
        band.gain_db
    } else {
        0.0
    };
    map.pos(band.freq_hz, gain)
}

/// Result of a pointer hit test on the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeHit {
    Band(usize),
    Background,
}

/// Node under `pointer`: the closest within the grab radius. The
/// selected band wins ties, so a stack of nodes stays usable; enabled
/// bands win over disabled ones.
#[must_use]
pub fn hit_test(
    map: &GraphMap,
    bands: &[EqBand; EQ_BAND_COUNT],
    selected: usize,
    pointer: Pos2,
) -> NodeHit {
    let mut best: Option<(usize, f32)> = None;
    for (b, band) in bands.iter().enumerate() {
        let d = node_position(map, band).distance(pointer);
        if d > HIT_RADIUS {
            continue;
        }
        // Prefer: selected, then enabled, then nearest.
        let rank =
            d - if b == selected { 100.0 } else { 0.0 } - if band.enabled { 50.0 } else { 0.0 };
        if best.is_none_or(|(_, r)| rank < r) {
            best = Some((b, rank));
        }
    }
    best.map_or(NodeHit::Background, |(b, _)| NodeHit::Band(b))
}

/// `bands` with only those a signal on `view` hears switched on: stereo
/// bands and the bands of that channel.
fn heard_on(bands: &[EqBand; EQ_BAND_COUNT], view: EqChannel) -> [EqBand; EQ_BAND_COUNT] {
    let mut out = *bands;
    for b in &mut out {
        b.enabled &= b.channel == EqChannel::Stereo || b.channel == view;
    }
    out
}

/// Letter shown by a band's node and number: none for stereo.
pub(crate) fn channel_tag(channel: EqChannel) -> &'static str {
    match channel {
        EqChannel::Stereo => "",
        EqChannel::Mid => "M",
        EqChannel::Side => "S",
    }
}

/// Sum of all enabled bands, or one band alone, along the graph width.
fn curve(
    map: &GraphMap,
    bands: &[EqBand; EQ_BAND_COUNT],
    only: Option<usize>,
    sr: f64,
) -> Vec<Pos2> {
    let mut sel = *bands;
    if let Some(o) = only {
        for (b, band) in sel.iter_mut().enumerate() {
            band.enabled = b == o;
        }
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (map.rect.width() / 4.0).max(16.0) as usize;
    (0..=n)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let f = scale::unit_to_freq(i as f64 / n as f64);
            let db = if sel.iter().any(|b| b.enabled) {
                eq_magnitude_db(&sel, sr, f)
            } else {
                0.0
            };
            // Within the gain range, inside the plot.
            map.pos(f, db.clamp(-scale::GAIN_RANGE_DB, scale::GAIN_RANGE_DB))
        })
        .collect()
}

/// Spectrum scale: its own dB range, independent of the EQ gain axis
/// (display slope applied, so a mastered mix sits mid-height).
pub const SPECTRUM_TOP_DB: f32 = 0.0;
pub const SPECTRUM_BOTTOM_DB: f32 = -90.0;

/// Spectrum before (outline) and after (filled) the chain, behind the
/// EQ curves.
pub(crate) fn draw_spectrum(painter: &egui::Painter, map: &GraphMap, s: &SpectrumView<'_>) {
    let rect = map.rect;
    let y = |db: f32| {
        let u =
            ((db - SPECTRUM_BOTTOM_DB) / (SPECTRUM_TOP_DB - SPECTRUM_BOTTOM_DB)).clamp(0.0, 1.0);
        rect.bottom() - u * rect.height()
    };
    let pts = |dbs: &[f32]| -> Vec<Pos2> {
        s.freqs
            .iter()
            .zip(dbs)
            .map(|(&f, &db)| egui::pos2(map.x(f64::from(f)), y(db)))
            .collect()
    };
    let post = pts(s.post_db);
    // Filled area under the curve: one quad per segment (the shape is not
    // convex, so not a polygon).
    let fill = color::EQ.gamma_multiply(0.08);
    let mut mesh = egui::Mesh::default();
    for p in &post {
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(*p, fill);
        mesh.colored_vertex(egui::pos2(p.x, rect.bottom()), fill);
        if i >= 2 {
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.add(egui::Shape::line(
        post,
        Stroke::new(1.0_f32, color::EQ.gamma_multiply(0.35)),
    ));
    painter.add(egui::Shape::line(
        pts(s.pre_db),
        Stroke::new(1.0_f32, color::TEXT_FAINT.gamma_multiply(0.5)),
    ));
}

/// Grid lines tessellated once into one mesh, and the axis labels laid
/// out once; rebuilt only when the plot rect or the zoom changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct GridCache {
    key: Option<(Rect, u32)>,
    pub(crate) mesh: Option<Arc<egui::Mesh>>,
    labels: Vec<(Pos2, Arc<egui::Galley>)>,
    pub(crate) builds: u64,
}

impl GridCache {
    pub(crate) fn update(&mut self, ctx: &egui::Context, p: &Painter, plot: Rect, map: &GraphMap) {
        let ppp = ctx.pixels_per_point();
        let key = (plot, ppp.to_bits());
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.builds += 1;
        let inner = map.rect;
        let line = |a: Pos2, b: Pos2, strong: bool| {
            Shape::line_segment(
                [a, b],
                Stroke::new(
                    1.0_f32,
                    if strong {
                        color::GRID_STRONG
                    } else {
                        color::GRID
                    },
                ),
            )
        };
        let mut shapes = Vec::new();
        for &f in &scale::FREQ_GRID {
            let x = map.x(f);
            let decade = [100.0, 1_000.0, 10_000.0].contains(&f);
            shapes.push(line(pos2(x, inner.top()), pos2(x, inner.bottom()), decade));
        }
        for g in scale::GAIN_LABELS {
            let y = map.y(g);
            shapes.push(line(
                pos2(inner.left(), y),
                pos2(inner.right(), y),
                g == 0.0,
            ));
        }
        self.mesh = Some(Arc::new(tessellate(ctx, shapes)));

        self.labels.clear();
        let font = theme::value_font(size::CAPTION);
        let mut label = |anchor: Pos2, align: Align2, s: String| {
            let g = p.layout_no_wrap(s, font.clone(), color::TEXT_FAINT);
            let at = align.anchor_size(anchor, g.size()).min;
            self.labels.push((at, g));
        };
        for g in scale::GAIN_LABELS {
            let s = if g > 0.0 {
                format!("+{g:.0}")
            } else {
                format!("{g:.0}")
            };
            label(
                pos2(plot.left() - space::S, map.y(g)),
                Align2::RIGHT_CENTER,
                s,
            );
        }
        for f in scale::FREQ_LABELS {
            let align = if f >= scale::FREQ_MAX {
                Align2::RIGHT_CENTER
            } else if f <= scale::FREQ_MIN {
                Align2::LEFT_CENTER
            } else {
                Align2::CENTER_CENTER
            };
            label(
                pos2(map.x(f), plot.bottom() + 12.0),
                align,
                scale::axis_label(f),
            );
        }
    }

    pub(crate) fn paint_labels(&self, p: &Painter) {
        for (at, g) in &self.labels {
            p.galley(*at, Arc::clone(g), color::TEXT_FAINT);
        }
    }
}

/// EQ page under the editor title (at `ty`): graph, band pills and the
/// selected band's controls.
pub(crate) fn page(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    ty: f32,
    params: &dyn ParamAccess,
    spectrum: Option<&SpectrumView<'_>>,
    st: &mut UiState,
) {
    // Header, as in the mock. Both are fixed for now (analyser before
    // and after the chain, ±24 dB gain axis), shown so the scale reads.
    let right = pos2(r.right() - space::L, ty);
    let d = crate::paint::dropdown(p, right, Some("Range"), "±24 dB");
    crate::paint::dropdown(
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
    graph(ui, p, plot, params, spectrum, st);
    let bands = read_bands(params);
    let row = Rect::from_min_size(
        pos2(r.left() + space::L, plot.bottom() + 22.0 + space::M),
        vec2(r.width() - 2.0 * space::L, pills_h),
    );
    pills(ui, p, row, params, st, &bands);
    let det = Rect::from_min_max(
        pos2(r.left() + space::L, row.bottom() + space::M),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    detail(ui, p, det, params, st, &bands);
}

fn graph(
    ui: &mut egui::Ui,
    p: &Painter,
    plot: Rect,
    params: &dyn ParamAccess,
    spectrum: Option<&SpectrumView<'_>>,
    st: &mut UiState,
) {
    well(p, plot);
    let map = GraphMap {
        rect: plot.shrink(1.0),
    };
    let inner = map.rect;
    st.graph = Some(map);
    let resp = ui.interact(
        inner,
        ui.id().with("sonder-eq-graph"),
        Sense::click_and_drag(),
    );
    let bands = read_bands(params);
    let eq_on = params.get_plain(ParamId::EQ_BYPASS) < 0.5;

    interact(ui, params, st, &map, &bands, &resp);

    st.grid.update(ui.ctx(), p, plot, &map);
    st.grid.paint_labels(p);
    let clip = p.with_clip_rect(inner);
    if let Some(s) = spectrum {
        draw_spectrum(&clip, &map, s);
    }
    st.curves.update(&map, &bands, st.curve_sample_rate);
    let zero = map.y(0.0);
    let fade = if eq_on { 1.0 } else { 0.4 };
    // Grid, band fills and curve: one cached mesh.
    let (curves_key, curves) = st.curves.mesh(ui.ctx(), zero, st.selected_band, eq_on);
    let key = (st.grid.builds, curves_key);
    let combined = match &st.graph_mesh {
        Some((k, m)) if *k == key => Arc::clone(m),
        _ => {
            let mut m = egui::Mesh::default();
            if let Some(g) = &st.grid.mesh {
                m.append_ref(g);
            }
            m.append_ref(&curves);
            let m = Arc::new(m);
            st.graph_mesh = Some((key, Arc::clone(&m)));
            m
        }
    };
    // Clipped to the plot, so it opens its own draw primitive: the
    // tessellator then takes the mesh as is instead of appending it to
    // the editor's vertices.
    clip.add(Shape::mesh(combined));

    let sel = st.selected_band;
    for (b, band) in bands.iter().enumerate() {
        let c = node_position(&map, band);
        let col = BAND_COLORS[b];
        if band.enabled {
            glow(&clip, c, NODE_RADIUS, col.gamma_multiply(fade));
            clip.circle_filled(c, NODE_RADIUS, col.gamma_multiply(fade));
            clip.circle_stroke(
                c,
                NODE_RADIUS,
                Stroke::new(1.5_f32, Color32::from_white_alpha(200)),
            );
        } else if b == sel {
            clip.circle_stroke(
                c,
                NODE_RADIUS - 1.0,
                Stroke::new(1.5_f32, col.gamma_multiply(0.6)),
            );
        }
        if b == sel {
            clip.circle_stroke(
                c,
                NODE_RADIUS + 5.0,
                Stroke::new(1.5_f32, col.gamma_multiply(0.8)),
            );
        }
        if band.enabled && band.channel != EqChannel::Stereo {
            text(
                &clip,
                c + vec2(0.0, -NODE_RADIUS - 9.0),
                Align2::CENTER_BOTTOM,
                channel_tag(band.channel),
                size::CAPTION,
                col.gamma_multiply(fade),
            );
        }
    }
    if bands
        .iter()
        .any(|b| b.enabled && b.channel != EqChannel::Stereo)
    {
        // Which line is which once the bands split mid and side.
        let at = inner.left_top() + vec2(space::M, space::S);
        let mid = value(
            p,
            at,
            Align2::LEFT_TOP,
            "— Mid",
            size::CAPTION,
            color::TEXT_DIM,
        );
        value(
            p,
            pos2(mid.right() + space::M, at.y),
            Align2::LEFT_TOP,
            "-- Side",
            size::CAPTION,
            color::SIDE,
        );
    }

    let now = ui.input(|i| i.time);
    if let Some((msg, until)) = &st.notice {
        if now < *until {
            text(
                p,
                inner.center_top() + vec2(0.0, space::M),
                Align2::CENTER_TOP,
                msg,
                size::LABEL,
                color::METER_HOT,
            );
            ui.ctx().request_repaint();
        } else {
            st.notice = None;
        }
    }

    // Hover read-out: frequency and gain under the pointer.
    if let Some(at) = resp.hover_pos().filter(|at| inner.contains(*at)) {
        value(
            p,
            inner.right_top() + vec2(-space::M, space::S),
            Align2::RIGHT_TOP,
            &format!(
                "{}  {:+.1} dB",
                scale::format_hz(map.freq_at(at.x)),
                map.gain_at(at.y)
            ),
            size::CAPTION,
            color::TEXT_DIM,
        );
    }
}

/// Short name for a pill.
fn short_name(kind: FilterType) -> &'static str {
    match kind {
        FilterType::Bell => "Bell",
        FilterType::LowShelf | FilterType::HighShelf => "Shelf",
        FilterType::LowPass => "High cut",
        FilterType::HighPass => "Low cut",
    }
}

/// One pill per band (click: select, double-click: on/off) and "+",
/// which turns on the first unused band as a bell at 1 kHz.
fn pills(
    ui: &mut egui::Ui,
    p: &Painter,
    row: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
    bands: &[EqBand; EQ_BAND_COUNT],
) {
    let plus_w = 40.0;
    #[allow(clippy::cast_precision_loss)]
    let n = EQ_BAND_COUNT as f32;
    let w = (row.width() - plus_w - space::S * n) / n;
    for (b, band) in bands.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let pr = Rect::from_min_size(
            pos2(row.left() + b as f32 * (w + space::S), row.top()),
            vec2(w, row.height()),
        );
        st.pills[b] = pr;
        let resp = ui.interact(pr, ui.id().with(("sonder-pill", b)), Sense::click());
        if resp.clicked() {
            st.selected_band = b;
        }
        if resp.double_clicked() {
            let id = ParamId::eq(b, EqField::Enabled);
            set_once(params, id, if band.enabled { 0.0 } else { 1.0 });
        }
        let col = BAND_COLORS[b];
        if b == st.selected_band {
            rounded(p, pr, radius::CONTROL, col.gamma_multiply(0.14), col);
        } else {
            rounded(
                p,
                pr,
                radius::CONTROL,
                color::RAISED,
                if resp.hovered() {
                    color::GRID_STRONG
                } else {
                    color::BORDER
                },
            );
        }
        // The band number in its colour stands for the dot: room for
        // "Low cut" at the narrowest pill.
        let (num_c, fg) = if band.enabled {
            (col, color::TEXT)
        } else {
            (color::TEXT_FAINT, color::TEXT_FAINT)
        };
        let num = value(
            p,
            pos2(pr.left() + space::M, pr.center().y),
            Align2::LEFT_CENTER,
            &format!("{}{}", b + 1, channel_tag(band.channel)),
            size::BODY,
            num_c,
        );
        // The name is left out when the pill is too narrow for it.
        let name = p.layout_no_wrap(
            if band.enabled {
                short_name(band.kind)
            } else {
                "Off"
            }
            .to_owned(),
            theme::label_font(size::BODY),
            fg,
        );
        let x = num.right() + 6.0;
        if x + name.size().x <= pr.right() - 2.0 {
            p.galley(pos2(x, pr.center().y - name.size().y / 2.0), name, fg);
        }
    }
    let plus = Rect::from_min_size(
        pos2(row.right() - plus_w, row.top()),
        vec2(plus_w, row.height()),
    );
    st.pills[EQ_BAND_COUNT] = plus;
    let resp = ui.interact(plus, ui.id().with("sonder-pill-add"), Sense::click());
    rounded(
        p,
        plus,
        radius::CONTROL,
        color::RAISED,
        if resp.hovered() {
            color::GRID_STRONG
        } else {
            color::BORDER
        },
    );
    text(
        p,
        plus.center(),
        Align2::CENTER_CENTER,
        "+",
        20.0,
        color::TEXT_DIM,
    );
    if resp.clicked() {
        if let Some(b) = bands.iter().position(|x| !x.enabled) {
            add_band(params, b, 1_000.0, 0.0);
            st.selected_band = b;
        } else {
            let until = ui.input(|i| i.time) + 2.5;
            st.notice = Some((ALL_BANDS_ON.into(), until));
        }
    }
}

const ALL_BANDS_ON: &str = "All 8 bands are in use: double-click a node to switch one off";

/// Selected band: on/off, shape icon, type and slope, and its
/// frequency, Q and gain knobs.
fn detail(
    ui: &mut egui::Ui,
    p: &Painter,
    det: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
    bands: &[EqBand; EQ_BAND_COUNT],
) {
    rounded(p, det, radius::PANEL, color::BG, color::BORDER);
    let b = st.selected_band;
    let band = bands[b];
    let col = BAND_COLORS[b];
    let dim = if band.enabled {
        col
    } else {
        col.gamma_multiply(0.45)
    };
    let icon = Rect::from_min_size(
        det.left_top() + vec2(space::L, (det.height() - 56.0) / 2.0),
        vec2(56.0, 56.0),
    );
    // The icon is the band's on/off switch.
    let resp = ui.interact(icon, ui.id().with(("sonder-band-on", b)), Sense::click());
    if resp.clicked() {
        let id = ParamId::eq(b, EqField::Enabled);
        set_once(params, id, if band.enabled { 0.0 } else { 1.0 });
    }
    rounded(
        p,
        icon,
        radius::CONTROL,
        dim.gamma_multiply(0.12),
        if resp.hovered() {
            col
        } else {
            dim.gamma_multiply(0.7)
        },
    );
    shape_icon(p, icon.shrink(8.0), &band, dim);

    let cy = det.center().y;
    let x = icon.right() + space::L;
    let names = FilterType::NAMES;
    let w = controls::chip_rect(p, Pos2::ZERO, None, names[band.kind as usize]).width();
    controls::dropdown(
        ui,
        p,
        params,
        ParamId::eq(b, EqField::Type),
        pos2(x + w, cy - 16.0),
        None,
        names,
    );
    // Second row: the slope (low/high pass), then the channel.
    let mut x2 = x;
    if band.kind.uses_slope() {
        let w = controls::chip_rect(p, Pos2::ZERO, None, Slope::NAMES[band.slope as usize]).width();
        controls::dropdown(
            ui,
            p,
            params,
            ParamId::eq(b, EqField::Slope),
            pos2(x + w, cy + 18.0),
            None,
            Slope::NAMES,
        );
        x2 += w + space::S;
    }
    let w =
        controls::chip_rect(p, Pos2::ZERO, None, EqChannel::NAMES[band.channel as usize]).width();
    controls::dropdown(
        ui,
        p,
        params,
        ParamId::eq(b, EqField::Channel),
        pos2(x2 + w, cy + 18.0),
        None,
        EqChannel::NAMES,
    );
    let sep = icon.right() + 190.0;
    p.line_segment(
        [pos2(sep, det.top() + 14.0), pos2(sep, det.bottom() - 14.0)],
        Stroke::new(1.0_f32, color::BORDER),
    );

    let fmt_hz = |v: f64| scale::format_hz(v);
    let fmt_q = |v: f64| format!("{v:.2}");
    let fmt_db = |v: f64| format!("{v:+.1} dB").replace("+0.0", "0.0");
    let groups: [(&str, EqField, bool, controls::Format<'_>); 3] = [
        ("FREQUENCY", EqField::Freq, true, &fmt_hz),
        ("Q", EqField::Q, !band.kind.uses_slope(), &fmt_q),
        ("GAIN", EqField::Gain, band.kind.uses_gain(), &fmt_db),
    ];
    let gw = (det.right() - sep - space::L) / 3.0;
    for (k, (label, field, enabled, fmt)) in groups.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let x0 = sep + space::L + k as f32 * gw;
        let id = ParamId::eq(b, field);
        controls::knob(ui, params, st, id, pos2(x0 + 30.0, cy), 24.0, dim, enabled);
        text(
            p,
            pos2(x0 + 66.0, cy - 15.0),
            Align2::LEFT_CENTER,
            label,
            size::LABEL,
            color::TEXT_FAINT,
        );
        let vb = Rect::from_min_size(pos2(x0 + 66.0, cy - 2.0), vec2(gw - 90.0, 28.0));
        controls::value_box(ui, p, params, st, id, vb, enabled, fmt);
    }
    controls::paint_knobs(ui.ctx(), &p.with_clip_rect(det), st);
}

/// The band's own response, drawn small in `r` (20 Hz–20 kHz, ±18 dB).
fn shape_icon(p: &Painter, r: Rect, band: &EqBand, col: Color32) {
    // Drawn at a frequency where each shape reads: mid-range for a bell,
    // low for a low shelf or cut, high for the others.
    let freq = match band.kind {
        FilterType::Bell => 1_000.0,
        FilterType::LowShelf | FilterType::HighPass => 150.0,
        FilterType::HighShelf | FilterType::LowPass => 5_000.0,
    };
    let mut one = [EqBand {
        enabled: false,
        freq_hz: freq,
        ..*band
    }; EQ_BAND_COUNT];
    one[0].enabled = true;
    if !one[0].kind.uses_gain() {
        one[0].gain_db = 0.0;
    } else if one[0].gain_db.abs() < 6.0 {
        // A flat band would draw a flat line: show its shape at +9 dB.
        one[0].gain_db = 9.0_f64.copysign(one[0].gain_db);
    }
    let n = 32;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let u = i as f64 / f64::from(n);
            let f = scale::unit_to_freq(u);
            let db = eq_magnitude_db(&one, 48_000.0, f).clamp(-18.0, 18.0);
            #[allow(clippy::cast_possible_truncation)]
            pos2(
                r.left() + u as f32 * r.width(),
                r.center().y - (db / 18.0) as f32 * r.height() * 0.5,
            )
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(2.0_f32, col)));
}

/// Graph gestures. Drag a node: frequency and gain. Click: select.
/// Double-click a node: band on/off. Double-click the background: turn
/// on the first unused band there as a bell. Wheel over a node: Q.
fn interact(
    ui: &egui::Ui,
    params: &dyn ParamAccess,
    st: &mut UiState,
    map: &GraphMap,
    bands: &[EqBand; EQ_BAND_COUNT],
    resp: &egui::Response,
) {
    if resp.drag_started()
        && let Some(press) = ui.input(|i| i.pointer.press_origin())
        && let NodeHit::Band(b) = hit_test(map, bands, st.selected_band, press)
    {
        st.selected_band = b;
        let gain = bands[b].kind.uses_gain();
        st.node_drag = Some(NodeDrag {
            band: b,
            offset: press - node_position(map, &bands[b]),
            gain,
        });
        params.begin_edit(ParamId::eq(b, EqField::Freq));
        if gain {
            params.begin_edit(ParamId::eq(b, EqField::Gain));
        }
    }
    if resp.dragged()
        && let (Some(d), Some(p)) = (st.node_drag, resp.interact_pointer_pos())
    {
        let at = p - d.offset;
        set_if_changed(
            params,
            ParamId::eq(d.band, EqField::Freq),
            map.freq_at(at.x),
        );
        if d.gain {
            let gain = map.gain_at(at.y).clamp(-18.0, 18.0);
            set_if_changed(params, ParamId::eq(d.band, EqField::Gain), gain);
        }
    }
    if resp.drag_stopped()
        && let Some(d) = st.node_drag.take()
    {
        params.end_edit(ParamId::eq(d.band, EqField::Freq));
        if d.gain {
            params.end_edit(ParamId::eq(d.band, EqField::Gain));
        }
    }

    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    let hit = pointer.map(|p| hit_test(map, bands, st.selected_band, p));
    if resp.clicked()
        && let Some(NodeHit::Band(b)) = hit
    {
        st.selected_band = b;
    }
    if resp.double_clicked() {
        match hit {
            Some(NodeHit::Band(b)) => {
                let id = ParamId::eq(b, EqField::Enabled);
                set_once(params, id, if bands[b].enabled { 0.0 } else { 1.0 });
            }
            Some(NodeHit::Background) => match (pointer, bands.iter().position(|x| !x.enabled)) {
                (Some(p), Some(b)) => {
                    let gain = map.gain_at(p.y).clamp(-18.0, 18.0);
                    add_band(params, b, map.freq_at(p.x), gain);
                    st.selected_band = b;
                }
                (Some(_), None) => {
                    let until = ui.input(|i| i.time) + 2.5;
                    st.notice = Some((ALL_BANDS_ON.into(), until));
                }
                (None, _) => {}
            },
            None => {}
        }
    }
    if resp.hovered()
        && let Some(NodeHit::Band(b)) = hit
    {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 && !bands[b].kind.uses_slope() {
            let q = (bands[b].q * f64::from(scroll / 200.0).exp()).clamp(0.1, 18.0);
            set_once(params, ParamId::eq(b, EqField::Q), q);
        }
    }
}

fn set_if_changed(params: &dyn ParamAccess, id: ParamId, plain: f64) {
    if (params.get_plain(id) - plain).abs() > 1e-9 {
        params.set_plain(id, plain);
    }
}

fn add_band(params: &dyn ParamAccess, b: usize, freq: f64, gain: f64) {
    set_once(
        params,
        ParamId::eq(b, EqField::Type),
        FilterType::Bell as u32 as f64,
    );
    set_once(params, ParamId::eq(b, EqField::Freq), freq);
    set_once(params, ParamId::eq(b, EqField::Gain), gain);
    let q = ParamId::eq(b, EqField::Q);
    set_once(params, q, q.spec().kind.default_plain());
    set_once(params, ParamId::eq(b, EqField::Enabled), 1.0);
}
