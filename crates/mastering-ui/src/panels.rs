//! Header, module chain with meters, and the selected band's controls.

use egui::{Color32, RichText};
use mastering_protocol::{EqField, FilterType, ParamId, Slope};

use crate::eq_view::BAND_COLORS;
use crate::scale;
use crate::{
    METER_FLOOR_DB, MeterDisplay, ParamAccess, UiState, ZOOM_STEPS, read_band, set_once, set_scale,
};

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

pub(crate) fn header(ui: &mut egui::Ui, params: &dyn ParamAccess, st: &mut UiState) {
    egui::Panel::top("sonder-header")
        .exact_size(30.0)
        .show_inside(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("SONDER").strong());
                ui.label(RichText::new("DuckDSP").weak().small());
                ui.add_space(16.0);
                param_toggle(ui, params, ParamId::GLOBAL_BYPASS, "Bypass", false)
                    .on_hover_text("Bypass global (fondu sans clic)");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(20.0); // keep clear of the resize grip column
                    for &z in ZOOM_STEPS.iter().rev() {
                        let selected = (st.scale - z).abs() < 0.02;
                        if ui
                            .selectable_label(selected, format!("{:.0}%", z * 100.0))
                            .clicked()
                        {
                            set_scale(params, st, z);
                        }
                    }
                });
            });
        });
}

/// Peak meter, -60..0 dBFS, red above -0.1 dBFS. `db` is the shown
/// level (ballistics applied by [`MeterDisplay`]).
fn meter(ui: &mut egui::Ui, db: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, height), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let fill = ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0);
    let top = rect.bottom() - fill * rect.height();
    let color = if db > -0.1 {
        Color32::from_rgb(0xE5, 0x4B, 0x4B)
    } else if db > -6.0 {
        Color32::from_rgb(0xE5, 0xC0, 0x4B)
    } else {
        Color32::from_rgb(0x5B, 0xC0, 0x6E)
    };
    p.rect_filled(
        egui::Rect::from_min_max(egui::pos2(rect.left(), top), rect.right_bottom()),
        2.0,
        color,
    );
    if db > f32::NEG_INFINITY {
        // Still falling.
        ui.ctx().request_repaint();
    }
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

/// Loudness and true-peak read-outs, with the reset button.
fn readouts(ui: &mut egui::Ui, m: &MeterDisplay, st: &mut UiState) {
    let warn = Color32::from_rgb(0xE5, 0x4B, 0x4B);
    egui::Grid::new("sonder-loudness")
        .num_columns(2)
        .spacing(egui::vec2(6.0, 1.0))
        .show(ui, |ui| {
            let row = |ui: &mut egui::Ui, name: &str, value: String, tip: &str| {
                ui.label(RichText::new(name).small().weak())
                    .on_hover_text(tip);
                ui.label(RichText::new(value).small().monospace());
                ui.end_row();
            };
            row(
                ui,
                "M",
                format_level(m.momentary_lufs),
                "Momentary (400 ms), LUFS",
            );
            row(
                ui,
                "S",
                format_level(m.short_term_lufs),
                "Short-term (3 s), LUFS",
            );
            row(ui, "I", format_level(m.integrated_lufs), "Intégré, LUFS");
            row(
                ui,
                "LRA",
                format!("{:.1}", m.loudness_range_lu),
                "Loudness range, LU",
            );
            ui.label(RichText::new("TP").small().weak())
                .on_hover_text("True peak maximal de la sortie, dBTP");
            let tp = RichText::new(format_level(m.true_peak_max_db))
                .small()
                .monospace();
            ui.label(if m.true_peak_max_db > -1.0 {
                tp.color(warn)
            } else {
                tp
            });
            ui.end_row();
        });
    ui.horizontal(|ui| {
        if ui
            .small_button("Réinit.")
            .on_hover_text("Remettre à zéro l'intégré, la LRA, le true peak max et les écrêtages")
            .clicked()
        {
            st.meter_reset = true;
        }
        if m.clipped > 0 {
            ui.label(
                RichText::new(format!("clip {}", m.clipped))
                    .small()
                    .color(warn),
            )
            .on_hover_text("Échantillons de sortie à 0 dBFS ou plus");
        }
    });
}

pub(crate) fn chain(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    meters: &MeterDisplay,
    st: &mut UiState,
) {
    egui::Panel::left("sonder-chain")
        .exact_size(150.0)
        .show_inside(ui, |ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Chaîne").weak().small());
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    param_toggle(ui, params, ParamId::EQ_BYPASS, "EQ", true)
                        .on_hover_text("Activer / contourner l'EQ");
                    ui.label(RichText::new("8 bandes").weak().small());
                });
            });
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label("Sortie");
                param_drag(ui, params, ParamId::OUTPUT_GAIN, |v| {
                    egui::DragValue::new(v)
                        .range(-24.0..=24.0)
                        .speed(0.05)
                        .fixed_decimals(1)
                        .suffix(" dB")
                })
                .on_hover_text("Gain de sortie. Glisser ou double-cliquer pour saisir.");
            });
            ui.add_space(8.0);
            // Room below for the labels and the loudness read-outs.
            let h = (ui.available_height() - 130.0).clamp(40.0, 200.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("IN").small());
                    ui.horizontal(|ui| {
                        meter(ui, meters.in_db[0], h);
                        meter(ui, meters.in_db[1], h);
                    });
                });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("OUT").small());
                    ui.horizontal(|ui| {
                        meter(ui, meters.out_db[0], h);
                        meter(ui, meters.out_db[1], h);
                    });
                });
            });
            ui.add_space(4.0);
            readouts(ui, meters, st);
        });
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
