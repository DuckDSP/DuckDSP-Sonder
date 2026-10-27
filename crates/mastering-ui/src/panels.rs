//! Parameter controls: the selected EQ band's, and the compressor's and
//! limiter's (plain rows until their panels, É10c and É10d).

use egui::RichText;
use mastering_protocol::{
    CompField, EqField, FilterType, LimiterField, ParamId, ParamKind, Slope, Unit,
};

use crate::eq_view::BAND_COLORS;
use crate::scale;
use crate::{ParamAccess, UiState, read_band, set_once};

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

/// A loudness or level value, `-` while there is none.
#[must_use]
pub(crate) fn format_level(v: f32) -> String {
    if v.is_finite() {
        format!("{v:.1}")
    } else {
        "-".to_owned()
    }
}

pub(crate) fn band_panel(ui: &mut egui::Ui, params: &dyn ParamAccess, st: &mut UiState) {
    egui::Panel::bottom("sonder-bands")
        .exact_size(78.0)
        .show_inside(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (b, &band_color) in BAND_COLORS.iter().enumerate() {
                    let on = read_band(params, b).enabled;
                    let color = if on {
                        band_color
                    } else {
                        band_color.gamma_multiply(0.45)
                    };
                    let text = RichText::new(format!(" {} ", b + 1)).color(color).strong();
                    if ui.selectable_label(st.selected_band == b, text).clicked() {
                        st.selected_band = b;
                    }
                }
                ui.label(
                    RichText::new("Double-clic : ajouter / couper · molette : Q")
                        .weak()
                        .small(),
                );
            });
            ui.add_space(4.0);
            let b = st.selected_band;
            let band = read_band(params, b);
            ui.horizontal(|ui| {
                param_toggle(
                    ui,
                    params,
                    ParamId::eq(b, EqField::Enabled),
                    &format!("Bande {}", b + 1),
                    false,
                );
                param_combo(
                    ui,
                    params,
                    ParamId::eq(b, EqField::Type),
                    FilterType::NAMES,
                    92.0,
                );
                ui.label("Fréq.");
                param_drag(ui, params, ParamId::eq(b, EqField::Freq), |v| {
                    // Speed proportional to the value: even feel on a log axis.
                    let speed = (*v * 0.004).max(0.05);
                    egui::DragValue::new(v)
                        .range(scale::FREQ_MIN..=scale::FREQ_MAX)
                        .speed(speed)
                        .custom_formatter(|v, _| scale::format_hz_value(v))
                        .custom_parser(scale::parse_hz)
                });
                ui.add_enabled_ui(band.kind.uses_gain(), |ui| {
                    ui.label("Gain");
                    param_drag(ui, params, ParamId::eq(b, EqField::Gain), |v| {
                        egui::DragValue::new(v)
                            .range(-18.0..=18.0)
                            .speed(0.05)
                            .fixed_decimals(1)
                            .suffix(" dB")
                    });
                });
                ui.add_enabled_ui(!band.kind.uses_slope(), |ui| {
                    ui.label("Q");
                    param_drag(ui, params, ParamId::eq(b, EqField::Q), |v| {
                        let speed = (*v * 0.01).max(0.001);
                        egui::DragValue::new(v)
                            .range(0.1..=18.0)
                            .speed(speed)
                            .fixed_decimals(2)
                    });
                });
                ui.add_enabled_ui(band.kind.uses_slope(), |ui| {
                    param_combo(
                        ui,
                        params,
                        ParamId::eq(b, EqField::Slope),
                        Slope::NAMES,
                        86.0,
                    );
                });
            });
        });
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
