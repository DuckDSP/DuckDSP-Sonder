//! Parameter controls: the selected EQ band's, and the compressor's and
//! limiter's (plain rows until their panels, É10c and É10d).

use egui::RichText;
use mastering_protocol::{CompField, LimiterField, ParamId, ParamKind, Unit};

use crate::{ParamAccess, set_once};

/// A numeric control bound to a parameter. Dragging is one host edit
/// from press to release; a typed value is one edit on its own.
fn param_drag(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    id: ParamId,
    make: impl FnOnce(&mut f64) -> egui::DragValue<'_>,
) -> egui::Response {
    let old = params.get_plain(id);
    let mut v = old;
    let resp = ui.add(make(&mut v));
    let gesture = resp.dragged() || resp.drag_started() || resp.drag_stopped();
    if resp.drag_started() {
        params.begin_edit(id);
    }
    if resp.changed() && v != old {
        if gesture {
            params.set_plain(id, v);
        } else {
            set_once(params, id, v);
        }
    }
    if resp.drag_stopped() {
        params.end_edit(id);
    }
    resp
}

/// A lit button bound to a 0/1 parameter. `inverted`: lit when the
/// parameter is 0 (a bypass shown as "on").
fn param_toggle(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    id: ParamId,
    label: &str,
    inverted: bool,
) -> egui::Response {
    let on = (params.get_plain(id) >= 0.5) != inverted;
    let resp = ui.selectable_label(on, label);
    if resp.clicked() {
        let new_on = !on;
        set_once(params, id, if new_on != inverted { 1.0 } else { 0.0 });
    }
    resp
}

fn param_combo(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    id: ParamId,
    names: &[&str],
    width: f32,
) {
    let current = params.get_plain(id);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let idx = (current.max(0.0).round() as usize).min(names.len() - 1);
    egui::ComboBox::from_id_salt(("sonder-combo", id.index()))
        .width(width)
        .selected_text(names[idx])
        .show_ui(ui, |ui| {
            for (i, name) in names.iter().enumerate() {
                if ui.selectable_label(i == idx, *name).clicked() && i != idx {
                    #[allow(clippy::cast_precision_loss)]
                    set_once(params, id, i as f64);
                }
            }
        });
}

/// A loudness or level value, `–` while there is none.
#[must_use]
pub(crate) fn format_level(v: f32) -> String {
    if v.is_finite() {
        format!("{v:.1}")
    } else {
        "–".to_owned()
    }
}

fn unit_suffix(unit: Unit) -> &'static str {
    match unit {
        Unit::Decibels => " dB",
        Unit::Hertz => " Hz",
        Unit::Milliseconds => " ms",
        Unit::Ratio => ":1",
        Unit::Percent => " %",
        Unit::None => "",
    }
}

/// One row per parameter, its control chosen by its kind.
fn rows(ui: &mut egui::Ui, params: &dyn ParamAccess, ids: &[ParamId]) {
    egui::Grid::new(("sonder-rows", ids[0].index()))
        .num_columns(2)
        .spacing(egui::vec2(24.0, 10.0))
        .show(ui, |ui| {
            for &id in ids {
                let spec = id.spec();
                let name = spec
                    .name
                    .trim_start_matches("Comp ")
                    .trim_start_matches("Limiter ");
                ui.label(RichText::new(name).color(crate::theme::color::TEXT_DIM));
                match spec.kind {
                    ParamKind::Float { min, max, .. } => {
                        let suffix = unit_suffix(spec.unit);
                        param_drag(ui, params, id, |v| {
                            egui::DragValue::new(v)
                                .range(min..=max)
                                .speed((max - min) / 400.0)
                                .max_decimals(2)
                                .suffix(suffix)
                        });
                    }
                    ParamKind::Bool { .. } => {
                        param_toggle(ui, params, id, "On", false);
                    }
                    ParamKind::Enum { variants, .. } => {
                        param_combo(ui, params, id, variants, 120.0);
                    }
                }
                ui.end_row();
            }
        });
}

pub(crate) fn comp_controls(ui: &mut egui::Ui, params: &dyn ParamAccess) {
    let ids: Vec<ParamId> = CompField::ALL[1..]
        .iter()
        .map(|&f| ParamId::comp(f))
        .collect();
    rows(ui, params, &ids);
}

pub(crate) fn limiter_controls(ui: &mut egui::Ui, params: &dyn ParamAccess) {
    let ids: Vec<ParamId> = LimiterField::ALL[1..]
        .iter()
        .map(|&f| ParamId::limiter(f))
        .collect();
    rows(ui, params, &ids);
}
