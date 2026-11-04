//! Keys go back to the host unless a text field is being edited (truce-
//! egui patch 3, ADR 0004 É11c): Cmd+Z reaches Logic's undo, typing a
//! preset name stays in the field.

use std::cell::RefCell;

use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2};
use mastering_protocol::{EngineState, ParamId};
use mastering_ui::{AnalysisView, BASE_H, BASE_W, ParamAccess, UiState, draw};
use truce_egui::editor::key_goes_to_host;

struct Host(RefCell<EngineState>);

impl ParamAccess for Host {
    fn get_plain(&self, id: ParamId) -> f64 {
        self.0.borrow().get(id)
    }
    fn begin_edit(&self, _: ParamId) {}
    fn set_plain(&self, id: ParamId, plain: f64) {
        self.0.borrow_mut().set(id, plain);
    }
    fn end_edit(&self, _: ParamId) {}
    fn request_resize(&self, _: u32, _: u32) -> bool {
        true
    }
}

fn frame(ctx: &egui::Context, host: &Host, st: &mut UiState, t: &mut f64, events: Vec<Event>) {
    *t += 1.0 / 60.0;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(BASE_W as f32, BASE_H as f32),
        )),
        time: Some(*t),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| draw(ui, host, &AnalysisView::default(), st));
}

fn click(at: Pos2) -> Vec<Vec<Event>> {
    let b = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![vec![Event::PointerMoved(at)], vec![b(true)], vec![b(false)]]
}

#[test]
fn keys_go_to_the_host_unless_a_text_field_is_edited() {
    let ctx = egui::Context::default();
    mastering_ui::theme::apply(&ctx, truce_font::JETBRAINS_MONO);
    let host = Host(RefCell::new(EngineState::default()));
    let mut st = UiState::default();
    let mut t = 0.0;
    for _ in 0..3 {
        frame(&ctx, &host, &mut st, &mut t, vec![]);
    }
    assert!(
        key_goes_to_host(ctx.egui_wants_keyboard_input()),
        "idle editor"
    );

    // Clicking controls does not keep the keyboard.
    for at in [
        st.browser_rects()[2].center(),
        st.header_button_rects()[0].center(),
        pos2(300.0, 400.0),
    ] {
        for ev in click(at) {
            frame(&ctx, &host, &mut st, &mut t, ev);
        }
        assert!(
            key_goes_to_host(ctx.egui_wants_keyboard_input()),
            "after a click at {at:?}"
        );
    }

    // The preset menu's name field, focused: keys stay in the editor.
    for ev in click(st.browser_rects()[1].center()) {
        frame(&ctx, &host, &mut st, &mut t, ev);
    }
    ctx.memory_mut(|m| m.request_focus(egui::Id::new(mastering_ui::presets::NAME_FIELD)));
    frame(&ctx, &host, &mut st, &mut t, vec![]);
    frame(&ctx, &host, &mut st, &mut t, vec![]);
    assert!(
        !key_goes_to_host(ctx.egui_wants_keyboard_input()),
        "typing a preset name"
    );

    // Escape leaves the field: keys go back to the host.
    let esc = |pressed| Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&ctx, &host, &mut st, &mut t, vec![esc(true), esc(false)]);
    frame(&ctx, &host, &mut st, &mut t, vec![]);
    assert!(
        key_goes_to_host(ctx.egui_wants_keyboard_input()),
        "after Escape"
    );
}
