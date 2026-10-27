//! EQ graph: grid, response curves and one draggable node per band.

use egui::{Color32, Pos2, Sense, Stroke, Vec2};
use mastering_dsp::eq::eq_magnitude_db;
use mastering_protocol::{EQ_BAND_COUNT, EqBand, EqField, FilterType, ParamId};

use crate::scale::{self, GraphMap};
use crate::{ParamAccess, SpectrumView, UiState, read_bands, set_once};

/// Node grab radius, in points.
pub const NODE_RADIUS: f32 = 7.0;
const HIT_RADIUS: f32 = 11.0;

/// Band colours, also used by the band panel.
pub(crate) const BAND_COLORS: [Color32; EQ_BAND_COUNT] = [
    Color32::from_rgb(0xE5, 0x5B, 0x5B),
    Color32::from_rgb(0xE5, 0x9A, 0x4B),
    Color32::from_rgb(0xD9, 0xC8, 0x4A),
    Color32::from_rgb(0x7C, 0xC8, 0x5A),
    Color32::from_rgb(0x4B, 0xC0, 0xB0),
    Color32::from_rgb(0x55, 0x9C, 0xE5),
    Color32::from_rgb(0x8E, 0x7B, 0xE5),
    Color32::from_rgb(0xD0, 0x6E, 0xC8),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NodeDrag {
    band: usize,
    /// Pointer minus node at grab time, so the node does not jump.
    offset: Vec2,
    /// Whether gain is edited (not for low/high pass).
    gain: bool,
}

/// Curves for one set of inputs. Recomputed only when the key changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct CurveCache {
    key: Option<([EqBand; EQ_BAND_COUNT], usize, u64, egui::Rect)>,
    total: Vec<Pos2>,
    single: Vec<Pos2>,
    pub(crate) computations: u64,
}

impl CurveCache {
    fn update(
        &mut self,
        map: &GraphMap,
        bands: &[EqBand; EQ_BAND_COUNT],
        selected: usize,
        sr: f64,
    ) {
        let key = (*bands, selected, sr.to_bits(), map.rect);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.total = curve(map, bands, None, sr);
        self.single = if bands[selected].enabled {
            curve(map, bands, Some(selected), sr)
        } else {
            Vec::new()
        };
        self.computations += 1;
    }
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
    let n = (map.rect.width() / 2.0).max(16.0) as usize;
    (0..=n)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let f = scale::unit_to_freq(i as f64 / n as f64);
            let db = if sel.iter().any(|b| b.enabled) {
                eq_magnitude_db(&sel, sr, f)
            } else {
                0.0
            };
            map.pos(f, db.max(-scale::GAIN_RANGE_DB - 6.0))
        })
        .collect()
}

/// Spectrum scale: its own dB range, independent of the EQ gain axis
/// (display slope applied, so a mastered mix sits mid-height).
pub const SPECTRUM_TOP_DB: f32 = 0.0;
pub const SPECTRUM_BOTTOM_DB: f32 = -90.0;

/// Spectrum before (outline) and after (filled) the chain, behind the
/// EQ curves.
fn draw_spectrum(painter: &egui::Painter, map: &GraphMap, s: &SpectrumView<'_>) {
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
    let fill = Color32::from_rgba_unmultiplied(0x55, 0x9C, 0xE5, 40);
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
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(0x55, 0x9C, 0xE5, 150),
        ),
    ));
    painter.add(egui::Shape::line(
        pts(s.pre_db),
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(0xC8, 0xC8, 0xC8, 70),
        ),
    ));
}

pub(crate) fn graph(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    spectrum: Option<&SpectrumView<'_>>,
    st: &mut UiState,
) {
    let size = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    // Room for the axis labels.
    let map = GraphMap {
        rect: egui::Rect::from_min_max(
            rect.min + egui::vec2(30.0, 6.0),
            rect.max - egui::vec2(6.0, 18.0),
        ),
    };
    st.graph = Some(map);
    let bands = read_bands(params);
    let eq_on = params.get_plain(ParamId::EQ_BYPASS) < 0.5;

    interact(ui, params, st, &map, &bands, &resp);

    let painter = ui.painter_at(rect);
    let v = ui.visuals();
    painter.rect_filled(map.rect, 4.0, v.extreme_bg_color);
    let grid = Stroke::new(1.0_f32, v.faint_bg_color.gamma_multiply(2.0));
    let label_color = v.weak_text_color();
    let font = egui::FontId::proportional(crate::theme::size::CAPTION);
    let minor = Stroke::new(1.0_f32, v.faint_bg_color.gamma_multiply(1.2));
    for f in scale::FREQ_GRID {
        let x = map.x(f);
        let s = if scale::FREQ_LABELS.contains(&f) {
            grid
        } else {
            minor
        };
        painter.line_segment(
            [
                egui::pos2(x, map.rect.top()),
                egui::pos2(x, map.rect.bottom()),
            ],
            s,
        );
    }
    for f in scale::FREQ_LABELS {
        let x = map.x(f);
        let align = if f >= scale::FREQ_MAX {
            egui::Align2::RIGHT_TOP
        } else if f <= scale::FREQ_MIN {
            egui::Align2::LEFT_TOP
        } else {
            egui::Align2::CENTER_TOP
        };
        painter.text(
            egui::pos2(x, map.rect.bottom() + 3.0),
            align,
            scale::axis_label(f),
            font.clone(),
            label_color,
        );
    }
    for g in scale::GAIN_LABELS {
        let y = map.y(g);
        let s = if g == 0.0 {
            Stroke::new(1.0_f32, v.weak_text_color())
        } else {
            grid
        };
        painter.line_segment(
            [
                egui::pos2(map.rect.left(), y),
                egui::pos2(map.rect.right(), y),
            ],
            s,
        );
        painter.text(
            egui::pos2(map.rect.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{g:+.0}").replace("+0", "0"),
            font.clone(),
            label_color,
        );
    }

    let clip = painter.with_clip_rect(map.rect);
    if let Some(s) = spectrum {
        draw_spectrum(&clip, &map, s);
    }
    st.curves
        .update(&map, &bands, st.selected_band, st.curve_sample_rate);
    let sel = st.selected_band;
    if !st.curves.single.is_empty() {
        clip.add(egui::Shape::line(
            st.curves.single.clone(),
            Stroke::new(1.0_f32, BAND_COLORS[sel].gamma_multiply(0.7)),
        ));
    }
    let total_color = if eq_on {
        v.strong_text_color()
    } else {
        v.weak_text_color()
    };
    clip.add(egui::Shape::line(
        st.curves.total.clone(),
        Stroke::new(2.0_f32, total_color),
    ));

    for (b, band) in bands.iter().enumerate() {
        let p = node_position(&map, band);
        let c = BAND_COLORS[b];
        if band.enabled {
            painter.circle_filled(p, NODE_RADIUS, c);
        } else {
            painter.circle_stroke(
                p,
                NODE_RADIUS - 1.0,
                Stroke::new(1.0_f32, c.gamma_multiply(0.5)),
            );
        }
        if b == sel {
            painter.circle_stroke(
                p,
                NODE_RADIUS + 2.5,
                Stroke::new(1.5_f32, v.strong_text_color()),
            );
        }
        let text = if band.enabled {
            Color32::BLACK
        } else {
            c.gamma_multiply(0.6)
        };
        painter.text(
            p,
            egui::Align2::CENTER_CENTER,
            (b + 1).to_string(),
            egui::FontId::proportional(crate::theme::size::CAPTION),
            text,
        );
    }

    let now = ui.input(|i| i.time);
    if let Some((msg, until)) = &st.notice {
        if now < *until {
            painter.text(
                map.rect.center_top() + egui::vec2(0.0, 8.0),
                egui::Align2::CENTER_TOP,
                msg,
                egui::FontId::proportional(crate::theme::size::CAPTION),
                v.warn_fg_color,
            );
            ui.ctx().request_repaint();
        } else {
            st.notice = None;
        }
    }

    // Hover read-out: frequency and gain under the pointer.
    if let Some(p) = resp.hover_pos().filter(|p| map.rect.contains(*p)) {
        let txt = format!(
            "{}  {:+.1} dB",
            scale::format_hz(map.freq_at(p.x)),
            map.gain_at(p.y)
        );
        painter.text(
            map.rect.right_top() + egui::vec2(-6.0, 4.0),
            egui::Align2::RIGHT_TOP,
            txt,
            egui::FontId::proportional(crate::theme::size::CAPTION),
            v.text_color(),
        );
    }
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
                    st.notice = Some((
                            "Les 8 bandes sont actives : double-cliquez sur un point pour en couper une".into(),
                            until,
                        ));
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
