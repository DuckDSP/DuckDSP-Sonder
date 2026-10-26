//! Phase 0 editor (egui). Its main job is to test plugin-driven
//! resizing: truce pins the AUv2 view to the editor's own size and
//! ignores host resizes, so the editor resizes itself through
//! `request_resize` (zoom buttons and a corner grip), and egui's zoom
//! factor scales the content to match.

use std::sync::Arc;

use truce::prelude::*;
use truce_core::editor::PluginContext;
use truce_egui::EguiEditor;
use truce_egui::widgets::{level_meter, param_knob, param_toggle};

use crate::{P, SonderParams};

/// Layout size at 100 % zoom, in logical points.
pub const BASE_W: u32 = 320;
pub const BASE_H: u32 = 220;
pub const MIN_SCALE: f32 = 0.75;
pub const MAX_SCALE: f32 = 3.0;
const ZOOM_STEPS: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];

/// Window size for a zoom factor, aspect locked to the base layout.
#[must_use]
pub fn size_for_scale(scale: f32) -> (u32, u32) {
    let s = scale.clamp(MIN_SCALE, MAX_SCALE);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (
        (BASE_W as f32 * s).round() as u32,
        (BASE_H as f32 * s).round() as u32,
    )
}

struct UiState {
    scale: f32,
    /// Scale at the start of a grip drag, and accumulated drag distance.
    drag_origin: Option<(f32, egui::Vec2)>,
    /// Window size last requested by the grip drag. The host's aspect
    /// fit can round the height one pixel away from `size_for_scale`;
    /// re-requesting only when the target size itself moves stops the
    /// 1 px resize ping-pong seen in Logic while dragging.
    drag_requested: Option<(u32, u32)>,
}

pub fn build(params: Arc<SonderParams>) -> Box<dyn Editor> {
    let mut st = UiState {
        scale: 1.0,
        drag_origin: None,
        drag_requested: None,
    };
    let (min_w, min_h) = size_for_scale(MIN_SCALE);
    let (max_w, max_h) = size_for_scale(MAX_SCALE);
    EguiEditor::new(params, (BASE_W, BASE_H), move |ui, ctx| {
        draw(ui, ctx, &mut st)
    })
    .with_visuals(truce_egui::theme::dark())
    .with_font(truce_font::JETBRAINS_MONO)
    // Honoured by CLAP / VST3 / AUv3 hosts; AUv2 relies on the
    // in-plugin controls below.
    .resizable(true)
    .aspect_ratio(Some((BASE_W, BASE_H)))
    .min_size((min_w, min_h))
    .max_size((max_w, max_h))
    .into_editor()
}

fn set_scale(ctx: &PluginContext<SonderParams>, st: &mut UiState, scale: f32) {
    let scale = scale.clamp(MIN_SCALE, MAX_SCALE);
    if (scale - st.scale).abs() < 1e-3 {
        return;
    }
    let (w, h) = size_for_scale(scale);
    if ctx.request_resize(w, h) {
        st.scale = scale;
    }
}

fn draw(ui: &mut egui::Ui, ctx: &PluginContext<SonderParams>, st: &mut UiState) {
    // Follow the real window size, whoever changed it (host or us).
    let rect = ui.ctx().content_rect();
    let zoom = ui.ctx().zoom_factor();
    let actual_w = rect.width() * zoom;
    if actual_w > 0.0 {
        st.scale = (actual_w / BASE_W as f32).clamp(MIN_SCALE, MAX_SCALE);
    }
    if (zoom - st.scale).abs() > 1e-3 {
        ui.ctx().set_zoom_factor(st.scale);
    }

    egui::Panel::top("header")
        .exact_size(28.0)
        .show_inside(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(8.0);
                ui.label(egui::RichText::new("SONDER").strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for &z in ZOOM_STEPS.iter().rev() {
                        let label = format!("{:.0}%", z * 100.0);
                        let selected = (st.scale - z).abs() < 0.02;
                        if ui.selectable_label(selected, label).clicked() {
                            set_scale(ctx, st, z);
                        }
                    }
                });
            });
        });

    egui::CentralPanel::default().show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            param_knob(ui, ctx, P::Gain, "Gain");
            ui.add_space(16.0);
            param_toggle(ui, ctx, P::Bypass, "Bypass");
            ui.add_space(16.0);
            level_meter(ui, ctx, &[P::MeterLeft, P::MeterRight], 120.0);
        });

        // Resize grip in the bottom-right corner.
        let grip = egui::Rect::from_min_size(
            ui.max_rect().right_bottom() - egui::vec2(16.0, 16.0),
            egui::vec2(16.0, 16.0),
        );
        let resp = ui.interact(grip, ui.id().with("resize-grip"), egui::Sense::drag());
        let painter = ui.painter();
        let stroke = egui::Stroke::new(1.0_f32, ui.visuals().weak_text_color());
        for i in 1..=3 {
            let o = 4.0 * i as f32;
            painter.line_segment(
                [
                    grip.right_bottom() - egui::vec2(o, 0.0),
                    grip.right_bottom() - egui::vec2(0.0, o),
                ],
                stroke,
            );
        }
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        if resp.drag_started() {
            st.drag_origin = Some((st.scale, egui::Vec2::ZERO));
            st.drag_requested = None;
        }
        if let Some((origin, acc)) = st.drag_origin.as_mut() {
            *acc += resp.drag_delta() * st.scale;
            let target = *origin + acc.x.max(acc.y * BASE_W as f32 / BASE_H as f32) / BASE_W as f32;
            let size = size_for_scale(target);
            if st.drag_requested != Some(size) {
                st.drag_requested = Some(size);
                set_scale(ctx, st, target);
            }
        }
        if resp.drag_stopped() {
            st.drag_origin = None;
            st.drag_requested = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_sizes_keep_aspect_and_bounds() {
        assert_eq!(size_for_scale(1.0), (BASE_W, BASE_H));
        assert_eq!(size_for_scale(2.0), (2 * BASE_W, 2 * BASE_H));
        assert_eq!(size_for_scale(10.0), size_for_scale(MAX_SCALE));
        assert_eq!(size_for_scale(0.1), size_for_scale(MIN_SCALE));
        for z in ZOOM_STEPS {
            let (w, h) = size_for_scale(z);
            let ratio = f64::from(w) / f64::from(h);
            assert!((ratio - f64::from(BASE_W) / f64::from(BASE_H)).abs() < 0.01);
        }
    }
}
