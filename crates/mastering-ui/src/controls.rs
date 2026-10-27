//! Interactive controls in the editor's style, bound to parameters:
//! knob, value box, drop-down chip. Every gesture is a host edit
//! (`begin_edit` at press, `end_edit` at release); a click, a menu
//! choice or a double-click is one edit on its own.

use std::sync::Arc;

use egui::{Align2, Color32, Painter, Pos2, Rect, Sense, pos2, vec2};
use mastering_protocol::{ParamId, ParamKind};

use crate::paint::{chevron, knob_shapes, rounded, text, value};
use crate::theme::{color, radius, size, space};
use crate::{ParamAccess, UiState, set_once};

/// What a knob's mesh depends on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct KnobKey {
    id: ParamId,
    c: Pos2,
    r: f32,
    t: f32,
    bipolar: bool,
    col: Color32,
}

/// The knobs drawn this frame, cached as one tessellated mesh.
#[derive(Debug, Clone, Default)]
pub(crate) struct Knobs {
    frame: Vec<KnobKey>,
    built: Vec<KnobKey>,
    ppp: f32,
    mesh: Option<Arc<egui::Mesh>>,
    pub(crate) builds: u64,
}

impl Knobs {
    pub(crate) fn begin_frame(&mut self) {
        self.frame.clear();
    }

    fn push(&mut self, k: KnobKey) {
        self.frame.push(k);
    }
}

/// Paints every knob of this frame as one mesh, tessellated again only
/// when one of them, or the zoom, changed.
pub(crate) fn paint_knobs(ctx: &egui::Context, p: &Painter, st: &mut UiState) {
    let k = &mut st.knobs;
    let ppp = ctx.pixels_per_point();
    if k.mesh.is_none() || k.frame != k.built || k.ppp != ppp {
        let mut shapes = Vec::new();
        for n in &k.frame {
            shapes.extend(knob_shapes(n.c, n.r, n.t, n.bipolar, n.col));
        }
        k.mesh = Some(Arc::new(crate::eq_view::tessellate(ctx, shapes)));
        k.built.clone_from(&k.frame);
        k.ppp = ppp;
        k.builds += 1;
    }
    if let Some(m) = &k.mesh {
        p.add(egui::Shape::mesh(Arc::clone(m)));
    }
}

/// Knob travel for the whole range, in points of vertical drag.
pub const KNOB_TRAVEL: f32 = 200.0;
/// Wheel step, as a fraction of the range.
const WHEEL_STEP: f64 = 0.01;

/// Knob and its value box under one label, bound to `id`. Drag the
/// knob or the box vertically (up = more), wheel for fine steps,
/// double-click for the default. `fmt` formats the plain value.
#[allow(clippy::too_many_arguments)]
pub(crate) fn knob(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    st: &mut UiState,
    id: ParamId,
    c: Pos2,
    r: f32,
    accent: Color32,
    enabled: bool,
) -> egui::Response {
    let kind = id.spec().kind;
    let plain = params.get_plain(id);
    let norm = kind.normalize(plain);
    let area = Rect::from_center_size(c, vec2(2.0 * r + 8.0, 2.0 * r + 8.0));
    let resp = ui.interact(
        area,
        ui.id().with(("sonder-knob", id.index())),
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    st.controls.push((id, area));
    drag_param(ui, params, st, id, &resp);
    let bipolar = matches!(kind, ParamKind::Float { min, max, .. } if min < 0.0 && max > 0.0);
    let col = if enabled { accent } else { color::TEXT_FAINT };
    #[allow(clippy::cast_possible_truncation)]
    let t = norm as f32;
    // Painted with the frame's other knobs by `paint_knobs`.
    st.knobs.push(KnobKey {
        id,
        c,
        r,
        t,
        bipolar,
        col,
    });
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    resp
}

/// Formats a parameter's plain value for display.
pub(crate) type Format<'a> = &'a dyn Fn(f64) -> String;

/// Value box bound to `id`: shows `fmt(plain)`, dragged like a knob.
#[allow(clippy::too_many_arguments)]
pub(crate) fn value_box(
    ui: &mut egui::Ui,
    p: &Painter,
    params: &dyn ParamAccess,
    st: &mut UiState,
    id: ParamId,
    r: Rect,
    enabled: bool,
    fmt: Format<'_>,
) -> egui::Response {
    let resp = ui.interact(
        r,
        ui.id().with(("sonder-value", id.index())),
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    st.controls.push((id, r));
    drag_param(ui, params, st, id, &resp);
    rounded(
        p,
        r,
        radius::CONTROL,
        color::WELL,
        if resp.hovered() && enabled {
            color::GRID_STRONG
        } else {
            color::BORDER
        },
    );
    value(
        p,
        r.center(),
        Align2::CENTER_CENTER,
        &fmt(params.get_plain(id)),
        size::BODY,
        if enabled {
            color::TEXT
        } else {
            color::TEXT_FAINT
        },
    );
    resp
}

/// Vertical drag over the normalized range, one host edit from press to
/// release; wheel and double-click are one edit each.
fn drag_param(
    ui: &egui::Ui,
    params: &dyn ParamAccess,
    st: &mut UiState,
    id: ParamId,
    resp: &egui::Response,
) {
    let kind = id.spec().kind;
    let plain = params.get_plain(id);
    if resp.drag_started() {
        params.begin_edit(id);
        st.knob_drag = Some((id, kind.normalize(plain)));
    }
    if resp.dragged()
        && let Some((d, n0)) = st.knob_drag
        && d == id
        && let (Some(now), Some(from)) = (
            resp.interact_pointer_pos(),
            ui.input(|i| i.pointer.press_origin()),
        )
    {
        let fine = if ui.input(|i| i.modifiers.shift) {
            0.1
        } else {
            1.0
        };
        let n = (n0 - f64::from((now.y - from.y) / KNOB_TRAVEL) * fine).clamp(0.0, 1.0);
        let target = kind.sanitize(kind.denormalize(n));
        if target != plain {
            params.set_plain(id, target);
        }
    }
    if resp.drag_stopped()
        && let Some((d, _)) = st.knob_drag
        && d == id
    {
        st.knob_drag = None;
        params.end_edit(id);
    }
    if resp.double_clicked() {
        set_once(params, id, kind.default_plain());
    } else if resp.hovered() && st.knob_drag.is_none() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            let n =
                (kind.normalize(plain) + f64::from(scroll.signum()) * WHEEL_STEP).clamp(0.0, 1.0);
            let target = kind.sanitize(kind.denormalize(n));
            if target != plain {
                set_once(params, id, target);
            }
        }
    }
}

/// Drop-down chip ending at `right` (vertically centred on it) for an
/// enum parameter: optional caption, current name, chevron; a click
/// opens the list, a choice is one edit. Returns the chip's rect.
pub(crate) fn dropdown(
    ui: &mut egui::Ui,
    p: &Painter,
    params: &dyn ParamAccess,
    id: ParamId,
    right: Pos2,
    caption: Option<&str>,
    names: &[&str],
) -> Rect {
    let current = params.get_plain(id);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let idx = (current.max(0.0).round() as usize).min(names.len() - 1);
    let r = chip_rect(p, right, caption, names[idx]);
    let resp = ui.interact(
        r,
        ui.id().with(("sonder-dropdown", id.index())),
        Sense::click(),
    );
    draw_chip(p, r, caption, names[idx], resp.hovered());
    egui::Popup::menu(&resp).show(|ui| {
        for (i, name) in names.iter().enumerate() {
            if ui.selectable_label(i == idx, *name).clicked() && i != idx {
                #[allow(clippy::cast_precision_loss)]
                set_once(params, id, i as f64);
            }
        }
    });
    r
}

/// Size of a chip for its text, ending at `right`.
pub(crate) fn chip_rect(p: &Painter, right: Pos2, caption: Option<&str>, val: &str) -> Rect {
    let w_of = |s: &str, mono: bool| {
        let font = if mono {
            crate::theme::value_font(size::BODY)
        } else {
            crate::theme::label_font(size::BODY)
        };
        p.layout_no_wrap(s.to_owned(), font, color::TEXT).size().x
    };
    let cap_w = caption.map_or(0.0, |c| w_of(c, false) + space::S);
    let w = space::M + cap_w + w_of(val, false) + space::S + 12.0 + space::M;
    Rect::from_min_max(
        pos2(right.x - w, right.y - 15.0),
        pos2(right.x, right.y + 15.0),
    )
}

fn draw_chip(p: &Painter, r: Rect, caption: Option<&str>, val: &str, hover: bool) {
    rounded(
        p,
        r,
        radius::CONTROL,
        if hover { color::BORDER } else { color::RAISED },
        color::BORDER,
    );
    let mut x = r.left() + space::M;
    if let Some(c) = caption {
        let t = text(
            p,
            pos2(x, r.center().y),
            Align2::LEFT_CENTER,
            c,
            size::BODY,
            color::TEXT_DIM,
        );
        x = t.right() + space::S;
    }
    text(
        p,
        pos2(x, r.center().y),
        Align2::LEFT_CENTER,
        val,
        size::BODY,
        color::TEXT,
    );
    chevron(
        p,
        pos2(r.right() - space::M - 4.0, r.center().y),
        color::TEXT_DIM,
    );
}
