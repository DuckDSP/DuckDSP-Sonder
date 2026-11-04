//! The editor's frame (ADR 0004 É10, design of É9): header, module
//! chain, the selected module's editor and the meter column, laid out
//! like the design mock ([`crate::mock`]) and drawn with the same
//! helpers. Interaction only writes parameters (through
//! [`ParamAccess`]) or editor state; levels come from the analysis view.

use egui::{Align2, Color32, CornerRadius, Painter, Rect, Sense, Stroke, pos2, vec2};
use mastering_protocol::{
    CHAIN_SLOTS, ChainModule, CompField, DYN_EQ_BAND_COUNT, DitherDepth, DynEqField,
    ExciterCharacter, ExciterField, ImagerField, LimiterField, Listen, ListenTap, MbBandCount,
    MbField, MonitorMode, ParamId, chain_order,
};

use crate::mock::MockLayout;
use crate::paint::{
    METER_FLOOR, chevron, editor_title_rect, glow, meter_bar, panel, pill, rounded, text, value,
    y_of,
};
use crate::panels::format_level;
use crate::theme::{color, radius, size, space};
use crate::{
    AnalysisView, MeterDisplay, Page, ParamAccess, UiState, ZOOM_STEPS, eq_view, read_bands,
    set_once, set_scale,
};

pub(crate) fn draw(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
) {
    let full = ui.max_rect();
    let p = ui.painter().clone();
    p.rect_filled(full, 0.0, color::BG);
    let footer = Rect::from_min_max(pos2(full.left(), full.bottom() - FOOTER_H), full.max);
    let l = MockLayout::new(Rect::from_min_max(
        full.min,
        pos2(full.right(), footer.top()),
    ));
    footer_bar(ui, &p, footer);
    // Its own clip, so its shapes form their own mesh: the main one
    // stays smaller and is not regrown (and copied) every frame.
    header(ui, &p.with_clip_rect(l.header), l.header, params, st);
    chain(ui, &p.with_clip_rect(l.chain), l.chain, params, st);
    panel(&p, l.editor);
    editor(ui, &p, l.editor, params, analysis, st);
    meters(ui, &p, l.meters, params, &analysis.meters, st);
}

/// Height of the bottom bar that carries the maker's mark.
pub(crate) const FOOTER_H: f32 = 34.0;
/// Height of the SONDER signature's box in the header (the letters fill
/// about 70 % of it).
const SIGNATURE_H: f32 = 30.0;

/// Bottom bar: a hairline, then the DuckDSP mark on the right, away from
/// the product's name in the header.
fn footer_bar(ui: &egui::Ui, p: &Painter, r: Rect) {
    p.line_segment(
        [pos2(r.left(), r.top()), pos2(r.right(), r.top())],
        Stroke::new(1.0_f32, color::BORDER),
    );
    let h = 15.0;
    let w = crate::brand::Brand::DuckDsp.width_for(h);
    crate::brand::paint(
        ui,
        crate::brand::Brand::DuckDsp,
        Rect::from_min_size(
            pos2(r.right() - space::XL - w, r.center().y - h / 2.0),
            vec2(w, h),
        ),
        color::TEXT_FAINT,
    );
}

// --- Header -----------------------------------------------------------------

fn header(ui: &mut egui::Ui, p: &Painter, r: Rect, params: &dyn ParamAccess, st: &mut UiState) {
    let y = r.center().y;
    // The product's signature alone: the maker's mark lives in the footer.
    let h = SIGNATURE_H;
    crate::brand::paint(
        ui,
        crate::brand::Brand::Sonder,
        Rect::from_min_size(
            pos2(r.left() + space::XL - 6.0, y - h / 2.0),
            vec2(crate::brand::Brand::Sonder.width_for(h), h),
        ),
        color::TEXT,
    );

    preset_browser(ui, p, r, params, st);
    ab_and_undo(ui, p, st.browser[2].right() + space::M, y, params, st);

    let h = 34.0;
    let zoom_r = Rect::from_min_size(
        pos2(r.right() - space::XL - 84.0, y - h / 2.0),
        vec2(84.0, h),
    );
    let zoom = ui.interact(zoom_r, ui.id().with("sonder-zoom"), Sense::click());
    rounded(
        p,
        zoom_r,
        radius::CONTROL,
        if zoom.hovered() {
            color::BORDER
        } else {
            color::RAISED
        },
        color::BORDER,
    );
    text(
        p,
        pos2(zoom_r.left() + space::M, y),
        Align2::LEFT_CENTER,
        &format!("{:.0} %", st.scale * 100.0),
        size::BODY,
        color::TEXT,
    );
    chevron(p, pos2(zoom_r.right() - space::M - 4.0, y), color::TEXT_DIM);
    egui::Popup::menu(&zoom.on_hover_text("Taille de la fenêtre")).show(|ui| {
        for &z in &ZOOM_STEPS {
            let label = format!("{:.0} %", z * 100.0);
            if ui
                .selectable_label((st.scale - z).abs() < 0.02, label)
                .clicked()
            {
                set_scale(params, st, z);
            }
        }
    });

    let bypass_r = Rect::from_min_size(
        pos2(zoom_r.left() - space::S - 74.0, y - h / 2.0),
        vec2(74.0, h),
    );
    let bypassed = params.get_plain(ParamId::GLOBAL_BYPASS) >= 0.5;
    let bypass = ui
        .interact(bypass_r, ui.id().with("sonder-bypass"), Sense::click())
        .on_hover_text("Bypass global (fondu sans clic)");
    pill(p, bypass_r, "Bypass", bypassed, color::METER_OVER);
    if bypass.clicked() {
        set_once(
            params,
            ParamId::GLOBAL_BYPASS,
            if bypassed { 0.0 } else { 1.0 },
        );
    }

    // Level match: on, the chain is brought down to the input's loudness
    // so the bypass compares at equal level; the bypass stays the input.
    let match_r = Rect::from_min_size(
        pos2(bypass_r.left() - space::S - 58.0, y - h / 2.0),
        vec2(58.0, h),
    );
    let matched = params.get_plain(ParamId::GLOBAL_BYPASS_MATCH) >= 0.5;
    let level_match = ui
        .interact(match_r, ui.id().with("sonder-bypass-match"), Sense::click())
        .on_hover_text(
            "Volume égal : la chaîne est ramenée à la loudness de l'entrée, \
             pour comparer avec le bypass sans écart de volume.",
        );
    pill(p, match_r, "Match", matched, color::METER_OVER);
    if level_match.clicked() {
        set_once(
            params,
            ParamId::GLOBAL_BYPASS_MATCH,
            if matched { 0.0 } else { 1.0 },
        );
    }

    let left_of = match_r.left();

    // AI and reference panels (ADR 0007 É7, É8), set apart from the
    // global controls.
    let rule_x = left_of - space::L;
    if st.agent.is_some() || st.reference.is_some() {
        p.line_segment(
            [pos2(rule_x, y - 14.0), pos2(rule_x, y + 14.0)],
            Stroke::new(1.0_f32, color::GRID_STRONG),
        );
    }
    let mut right = rule_x - space::L;
    if st.agent.is_some() {
        right = ai_button(ui, p, right, y, st) - space::S;
    }
    if st.reference.is_some() {
        ref_button(ui, p, right, y, st);
    }
}

/// Header REF button ending at `right`: opens the reference panel; lit
/// while the reference plays in place of the mix.
fn ref_button(ui: &mut egui::Ui, p: &Painter, right: f32, y: f32, st: &mut UiState) {
    let Some(link) = st.reference.clone() else {
        return;
    };
    let h = 34.0;
    let r = Rect::from_min_size(pos2(right - 50.0, y - h / 2.0), vec2(50.0, h));
    st.ref_button = r;
    let resp = ui
        .interact(r, ui.id().with("sonder-ref"), Sense::click())
        .on_hover_text("Reference track: compare and listen at equal loudness");
    if resp.clicked() {
        st.ref_open = !st.ref_open;
        st.ai_open = false;
    }
    pill(p, r, "REF", st.ref_open, color::REF);
    if link.0.listening() && link.0.reference().is_some() {
        // Listening to the reference, not the mix: say so everywhere.
        p.rect_stroke(
            r.expand(2.0),
            radius::CONTROL + 2,
            Stroke::new(1.5_f32, color::METER_HOT),
            egui::StrokeKind::Outside,
        );
    }
}

/// Header AI button ending at `right`: opens the panel in place of the
/// module. Its dot is lit while an agent is connected; a badge shows a
/// proposal waiting while the panel is closed. Returns its left edge.
fn ai_button(ui: &mut egui::Ui, p: &Painter, right: f32, y: f32, st: &mut UiState) -> f32 {
    let Some(link) = st.agent.clone() else {
        return right;
    };
    let h = 34.0;
    let r = Rect::from_min_size(pos2(right - 50.0, y - h / 2.0), vec2(50.0, h));
    st.ai_button = r;
    let resp = ui
        .interact(r, ui.id().with("sonder-ai"), Sense::click())
        .on_hover_text(
            "Intelligent mastering: an MCP agent proposes, you listen and decide. \
             Dot lit: an agent is connected and Sonder records what plays for its analysis.",
        );
    if resp.clicked() {
        st.ai_open = !st.ai_open;
        st.ref_open = false;
    }
    pill(p, r, "   AI", st.ai_open, color::AI);
    let dot = pos2(r.left() + 13.0, y);
    if link.0.client().is_some() {
        glow(p, dot, 3.5, color::AI);
        p.circle_filled(dot, 3.5, color::AI);
    } else {
        p.circle_stroke(dot, 3.5, Stroke::new(1.2_f32, color::TEXT_FAINT));
    }
    if !st.ai_open && crate::ai_view::waiting(&link.0.history()).is_some() {
        let b = r.right_top() + vec2(-3.0, 3.0);
        p.circle_filled(b, 7.5, color::AI);
        text(p, b, Align2::CENTER_CENTER, "1", 11.0, color::BG);
    }
    r.left()
}

/// Preset browser: previous, name (opens the menu), next. Loading a
/// preset is one gesture over every parameter it changes.
fn preset_browser(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
) {
    let y = r.center().y;
    // Left enough to leave room for the AI button (phase 5).
    let full = Rect::from_center_size(pos2(r.left() + 244.0 + 85.0, y), vec2(170.0, 34.0));
    let prev = Rect::from_min_size(full.min, vec2(34.0, full.height()));
    let next = Rect::from_min_size(pos2(full.right() - 34.0, full.top()), prev.size());
    let name = Rect::from_min_max(
        pos2(prev.right(), full.top()),
        pos2(next.left(), full.bottom()),
    );
    st.browser = [prev, name, next];

    let id = ui.id().with("sonder-presets");
    // Save, inside the name area, while a user preset is modified.
    let state_now = crate::presets::read_state(params);
    let save_r = Rect::from_center_size(pos2(name.right() - 24.0, y), vec2(40.0, 22.0));
    st.preset_save = st
        .presets
        .modified_user_preset(&state_now)
        .is_some()
        .then_some(save_r);
    let name = if st.preset_save.is_some() {
        Rect::from_min_max(name.min, pos2(save_r.left() - 2.0, name.bottom()))
    } else {
        name
    };
    let resp_prev = ui
        .interact(prev, id.with(0), Sense::click())
        .on_hover_text("Preset précédent");
    let resp_name = ui.interact(name, id.with(1), Sense::click());
    let resp_next = ui
        .interact(next, id.with(2), Sense::click())
        .on_hover_text("Preset suivant");
    let state = crate::presets::read_state(params);
    for (resp, step) in [(&resp_prev, -1), (&resp_next, 1)] {
        if resp.clicked()
            && let Some(preset) = st.presets.neighbour(&state, step)
        {
            st.presets.load(params, &preset);
        }
    }

    rounded(
        p,
        full,
        radius::CONTROL,
        if resp_name.hovered() {
            color::RAISED
        } else {
            color::WELL
        },
        color::BORDER,
    );
    for (rect, resp, s) in [(prev, &resp_prev, "‹"), (next, &resp_next, "›")] {
        let c = if resp.hovered() {
            color::TEXT
        } else {
            color::TEXT_DIM
        };
        text(
            p,
            rect.center() - vec2(0.0, 1.0),
            Align2::CENTER_CENTER,
            s,
            20.0,
            c,
        );
    }
    let mut label = st.presets.label(&state);
    let max = if st.preset_save.is_some() { 17 } else { 24 };
    if label.chars().count() > max {
        label = label.chars().take(max - 1).collect::<String>() + "…";
    }
    if let Some(r) = st.preset_save {
        let resp = ui
            .interact(r, id.with(3), Sense::click())
            .on_hover_text("Enregistrer les modifications dans ce preset");
        if resp.clicked() {
            let _ = st.presets.save_current(&state);
        }
        pill(p, r, "Save", resp.hovered(), color::TEXT);
    }
    text(
        p,
        name.center(),
        Align2::CENTER_CENTER,
        &label,
        15.0,
        color::TEXT,
    );

    if resp_name.clicked() {
        // The user folder is read when the menu opens, on this thread.
        st.presets.scan();
    }
    egui::Popup::menu(&resp_name)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(240.0);
            // One line per step, never wrapped.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let mut chosen = None;
            ui.weak("Factory");
            for preset in st.presets.factory_presets() {
                if ui
                    .selectable_label(false, &preset.name)
                    .on_hover_text(&preset.description)
                    .clicked()
                {
                    chosen = Some(preset.clone());
                }
            }
            ui.separator();
            ui.weak("User");
            if st.presets.user_presets().is_empty() {
                ui.weak("  (aucun)");
            }
            let mut delete = None;
            for preset in st.presets.user_presets() {
                ui.horizontal(|ui| {
                    if ui.selectable_label(false, &preset.name).clicked() {
                        chosen = Some(preset.clone());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("✕")
                            .on_hover_text("Supprimer ce preset")
                            .clicked()
                        {
                            delete = Some(preset.name.clone());
                        }
                    });
                });
            }
            if delete.is_some() {
                st.presets.confirm_delete = delete;
            }
            if let Some(name) = st.presets.confirm_delete.clone() {
                ui.horizontal(|ui| {
                    ui.label(format!("Supprimer « {name} » ?"));
                    if ui.button("Supprimer").clicked() {
                        let _ = st.presets.delete(&name);
                        st.presets.confirm_delete = None;
                    }
                    if ui.button("Annuler").clicked() {
                        st.presets.confirm_delete = None;
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut st.presets.save_name)
                        .id(egui::Id::new(crate::presets::NAME_FIELD))
                        .hint_text("Nom du preset")
                        .desired_width(150.0),
                );
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Save").clicked() || enter {
                    let name = st.presets.save_name.trim().to_owned();
                    if st.presets.user_preset_named(&name).is_some() {
                        st.presets.confirm_replace = Some(name);
                    } else if st.presets.save(&name, &state).is_ok() {
                        st.presets.save_name.clear();
                    }
                }
            });
            if let Some(name) = st.presets.confirm_replace.clone() {
                ui.horizontal(|ui| {
                    ui.label(format!("Remplacer « {name} » ?"));
                    if ui.button("Remplacer").clicked() {
                        if st.presets.save(&name, &state).is_ok() {
                            st.presets.save_name.clear();
                        }
                        st.presets.confirm_replace = None;
                    }
                    if ui.button("Annuler").clicked() {
                        st.presets.confirm_replace = None;
                    }
                });
            }
            if let Some(msg) = st.presets.message() {
                ui.colored_label(color::METER_OVER, msg);
            }
            if let Some(preset) = chosen {
                st.presets.load(params, &preset);
                ui.close();
            }
        });
}

/// Snapshot slots A–D, copy to a slot, and the editor's undo / redo.
/// Every restore is one host gesture (see [`crate::snapshots`]).
fn ab_and_undo(
    ui: &mut egui::Ui,
    p: &Painter,
    left: f32,
    y: f32,
    params: &dyn ParamAccess,
    st: &mut UiState,
) {
    use mastering_protocol::{SNAPSHOT_NAMES, SNAPSHOT_SLOTS};
    let h = 34.0;
    let ab = Rect::from_min_size(pos2(left, y - h / 2.0), vec2(96.0, h));
    let mut x = ab.right() + space::S;
    let mut next = |w: f32| {
        let b = Rect::from_min_size(pos2(x, y - h / 2.0), vec2(w, h));
        x = b.right() + space::S;
        b
    };
    let (copy, undo, redo, hist) = (next(40.0), next(30.0), next(30.0), next(30.0));
    st.header_buttons = [ab, copy, undo, redo];
    st.history_button = hist;

    let id = ui.id().with("sonder-ab");
    let active = st.snapshots.active();
    let arming = st.snapshot_copy;
    let mut slot_clicked = None;
    for (i, name) in SNAPSHOT_NAMES.iter().enumerate() {
        let r = st.snapshot_slot_rect(i);
        let tip = if arming {
            format!("Copier {} dans {}", SNAPSHOT_NAMES[active], name)
        } else if st.snapshots.filled(i) {
            format!("Snapshot {name} (bascule sans clic)")
        } else {
            format!("Snapshot {name} : vide, démarre comme copie du réglage actuel")
        };
        if ui
            .interact(r, id.with(("slot", i)), Sense::click())
            .on_hover_text(tip)
            .clicked()
        {
            slot_clicked = Some(i);
        }
    }
    let resp_copy = ui
        .interact(copy, id.with(1), Sense::click())
        .on_hover_text(format!(
            "Copier {} vers un autre snapshot : cliquez ensuite sur la destination",
            SNAPSHOT_NAMES[active]
        ));
    let resp_undo = ui
        .interact(undo, id.with(2), Sense::click())
        .on_hover_text("Annuler le dernier geste de l'éditeur (Cmd+Z : historique de Logic)");
    let resp_redo = ui
        .interact(redo, id.with(3), Sense::click())
        .on_hover_text("Rétablir le dernier geste annulé");
    let resp_hist = ui
        .interact(hist, id.with(4), Sense::click())
        .on_hover_text("Historique : revenir à un geste précis");
    crate::paint::segmented(p, ab, &SNAPSHOT_NAMES, active, color::EQ);
    for i in 0..SNAPSHOT_SLOTS {
        if i != active && st.snapshots.filled(i) {
            // A slot holding its own setting.
            let r = st.snapshot_slot_rect(i);
            p.circle_filled(pos2(r.center().x, r.bottom() - 6.0), 1.5, color::TEXT_DIM);
        }
    }
    pill(
        p,
        copy,
        &format!("{}→", SNAPSHOT_NAMES[active]),
        arming,
        color::EQ,
    );
    // Icons: the header has no room for three words.
    pill(p, undo, "", false, color::EQ);
    pill(p, redo, "", false, color::EQ);
    pill(p, hist, "", false, color::EQ);
    let ink = Stroke::new(1.5_f32, color::TEXT);
    crate::paint::turn_arrow(p, undo.center(), false, ink);
    crate::paint::turn_arrow(p, redo.center(), true, ink);
    crate::paint::clock(p, hist.center(), ink);
    let snaps = &st.snapshots;
    for (r, on) in [(undo, snaps.can_undo()), (redo, snaps.can_redo())] {
        if !on {
            p.rect_filled(r, radius::CONTROL, color::BG.gamma_multiply(0.6));
        }
    }

    if resp_copy.clicked() {
        st.snapshot_copy = !st.snapshot_copy;
    }
    if let Some(i) = slot_clicked {
        let now = crate::presets::read_state(params);
        if std::mem::take(&mut st.snapshot_copy) {
            st.snapshots.copy_to(&now, i);
        } else {
            st.snapshots.switch(params, &now, i);
        }
    }
    let mut jump = None;
    egui::Popup::menu(&resp_hist)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(240.0)
        .show(|ui| {
            ui.set_min_width(240.0);
            let items = st.snapshots.history();
            let done = items.iter().filter(|i| i.done).count();
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    // Newest first; undone steps greyed above the
                    // current point.
                    if items.is_empty() {
                        ui.weak("Aucun geste pour l'instant");
                    }
                    for (k, item) in items.iter().enumerate().rev() {
                        let label = egui::RichText::new(&item.label).color(if item.done {
                            color::TEXT
                        } else {
                            color::TEXT_FAINT
                        });
                        if ui.selectable_label(k + 1 == done, label).clicked() {
                            jump = Some(k + 1);
                        }
                    }
                    if ui.selectable_label(done == 0, "Début").clicked() {
                        jump = Some(0);
                    }
                });
        });
    if let Some(k) = jump {
        st.snapshot_copy = false;
        st.snapshots.jump(params, k);
    }
    if resp_undo.clicked() {
        st.snapshot_copy = false;
        st.snapshots.undo(params);
    } else if resp_redo.clicked() {
        st.snapshot_copy = false;
        st.snapshots.redo(params);
    }
}

// --- Chain ------------------------------------------------------------------

const CARD_H: f32 = 48.0;
/// Gap between cards, with the arrow (or the limiter's divider) in it.
const CARD_GAP: f32 = 18.0;
/// Room for "IN" on the left and "OUT" on the right of the cards.
const CHAIN_IN_W: f32 = 28.0;
const CHAIN_OUT_W: f32 = 34.0;
/// Cards: the six modules of the reorderable section, then the limiter.
pub const CARD_COUNT: usize = CHAIN_SLOTS + 1;

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Eq => "EQ",
            Self::DynamicEq => "DYN EQ",
            Self::Compressor => "COMP",
            Self::Multiband => "MULTI",
            Self::Exciter => "EXCITER",
            Self::Imager => "IMAGER",
            Self::Limiter => "LIMITER",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Eq => "EQUALIZER",
            Self::DynamicEq => "DYNAMIC EQ",
            Self::Compressor => "COMPRESSOR",
            Self::Multiband => "MULTIBAND",
            Self::Exciter => "EXCITER",
            Self::Imager => "IMAGER",
            Self::Limiter => "LIMITER",
        }
    }

    pub(crate) fn accent(self) -> Color32 {
        match self {
            Self::Eq => color::EQ,
            Self::DynamicEq => color::DYN_EQ,
            Self::Compressor => color::COMP,
            Self::Multiband => color::MULTIBAND,
            Self::Exciter => color::EXCITER,
            Self::Imager => color::IMAGER,
            Self::Limiter => color::LIMITER,
        }
    }

    /// The module's bypass parameter (1 = bypassed).
    fn bypass(self) -> ParamId {
        match self {
            Self::Eq => ParamId::EQ_BYPASS,
            Self::DynamicEq => ParamId::DYN_EQ_BYPASS,
            Self::Compressor => ParamId::comp(CompField::Bypass),
            Self::Multiband => ParamId::mb(MbField::Bypass),
            Self::Exciter => ParamId::exciter(ExciterField::Bypass),
            Self::Imager => ParamId::imager(ImagerField::Bypass),
            Self::Limiter => ParamId::limiter(LimiterField::Bypass),
        }
    }

    /// The listening tap of this page's stage.
    fn tap(self) -> ListenTap {
        match self {
            Self::Eq => ListenTap::Module(ChainModule::Eq),
            Self::DynamicEq => ListenTap::Module(ChainModule::DynamicEq),
            Self::Compressor => ListenTap::Module(ChainModule::Compressor),
            Self::Multiband => ListenTap::Module(ChainModule::Multiband),
            Self::Imager => ListenTap::Module(ChainModule::Imager),
            Self::Exciter => ListenTap::Module(ChainModule::Exciter),
            Self::Limiter => ListenTap::Limiter,
        }
    }

    fn of_module(m: ChainModule) -> Self {
        match m {
            ChainModule::Eq => Self::Eq,
            ChainModule::DynamicEq => Self::DynamicEq,
            ChainModule::Compressor => Self::Compressor,
            ChainModule::Multiband => Self::Multiband,
            ChainModule::Imager => Self::Imager,
            ChainModule::Exciter => Self::Exciter,
        }
    }
}

/// Whether the card of `page` is lit for delta and for solo.
fn listen_state(l: Listen, page: Page) -> (bool, bool) {
    (
        l == Listen::Delta(page.tap()),
        matches!(l, Listen::Solo(m) if Page::of_module(m) == page),
    )
}

fn tap_page(t: ListenTap) -> Page {
    match t {
        ListenTap::Module(m) => Page::of_module(m),
        ListenTap::Limiter => Page::Limiter,
    }
}

/// Delta button of a card, bottom right.
#[must_use]
pub fn delta_rect(card: Rect) -> Rect {
    Rect::from_center_size(
        pos2(card.right() - 14.0, card.center().y + 11.0),
        vec2(20.0, 16.0),
    )
}

/// Solo button of a section card, left of the delta button.
#[must_use]
pub fn solo_rect(card: Rect) -> Rect {
    delta_rect(card).translate(vec2(-22.0, 0.0))
}

/// Order of the reorderable section (`chain.slot1`..`chain.slot6`).
pub type Order = [ChainModule; CHAIN_SLOTS];

/// Card pages in signal order: the section in its order, then the
/// limiter.
#[must_use]
pub fn chain_pages(order: &Order) -> [Page; CARD_COUNT] {
    std::array::from_fn(|i| {
        if i < CHAIN_SLOTS {
            Page::of_module(order[i])
        } else {
            Page::Limiter
        }
    })
}

/// Card rectangles in the chain row `r`, in signal order.
#[must_use]
pub fn card_rects(r: Rect) -> [Rect; CARD_COUNT] {
    let y = r.center().y;
    let x0 = r.left() + space::XL + CHAIN_IN_W;
    let x1 = r.right() - space::XL - CHAIN_OUT_W;
    #[allow(clippy::cast_precision_loss)]
    let w = (x1 - x0 - CARD_GAP * (CARD_COUNT - 1) as f32) / CARD_COUNT as f32;
    std::array::from_fn(|i| {
        #[allow(clippy::cast_precision_loss)]
        let x = x0 + i as f32 * (w + CARD_GAP);
        Rect::from_min_size(pos2(x, y - CARD_H / 2.0), vec2(w, CARD_H))
    })
}

/// Power button of a card, on the top line before the name.
#[must_use]
pub fn power_rect(card: Rect) -> Rect {
    Rect::from_center_size(
        pos2(card.left() + 18.0, card.center().y - 8.0),
        vec2(20.0, 20.0),
    )
}

/// Order a drag of the card in slot `from` by `dx` points asks for: the
/// module moves to the slot its centre is over, the ones in between
/// shift by one. The limiter (slot 6) does not move.
#[must_use]
pub fn order_after_drag(order: Order, from: usize, dx: f32, pitch: f32) -> Order {
    if from >= CHAIN_SLOTS || pitch <= 0.0 {
        return order;
    }
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let to = ((from as f32 + dx / pitch).round().max(0.0) as usize).min(CHAIN_SLOTS - 1);
    let mut out = order;
    if to > from {
        out[from..=to].rotate_left(1);
    } else {
        out[to..=from].rotate_right(1);
    }
    out
}

/// Distance between two cards' left edges.
#[must_use]
pub fn card_pitch(r: Rect) -> f32 {
    let c = card_rects(r);
    c[1].left() - c[0].left()
}

/// Write the slots that differ between `from` and `to` as one host
/// gesture: every edit opens before the first value changes, so a host
/// never records a duplicate on its own.
fn write_order(params: &dyn ParamAccess, from: &Order, to: &Order) {
    let changed = (0..CHAIN_SLOTS).filter(|&i| from[i] != to[i]);
    for i in changed.clone() {
        params.begin_edit(ParamId::chain_slot(i));
    }
    for i in changed.clone() {
        params.set_plain(ParamId::chain_slot(i), f64::from(to[i] as u8));
    }
    for i in changed {
        params.end_edit(ParamId::chain_slot(i));
    }
}

/// The section's order as the host holds it, normalized.
#[must_use]
pub fn read_order(params: &dyn ParamAccess) -> Order {
    let mut s = mastering_protocol::EngineState::default();
    for i in 0..CHAIN_SLOTS {
        let id = ParamId::chain_slot(i);
        s.set(id, params.get_plain(id));
    }
    chain_order(&s)
}

/// Short summary under a card's name (the cards are narrow).
fn subtitle(page: Page, params: &dyn ParamAccess) -> String {
    let rest = subtitle_rest(page, params);
    match page.tap() {
        ListenTap::Module(m) => {
            let t = params.get_plain(ParamId::trim(m));
            if t.abs() >= 0.05 {
                format!("{t:+.1} · {rest}")
            } else {
                rest
            }
        }
        _ => rest,
    }
}

fn subtitle_rest(page: Page, params: &dyn ParamAccess) -> String {
    let get = |id| params.get_plain(id);
    match page {
        Page::Eq => {
            let on = read_bands(params).iter().filter(|b| b.enabled).count();
            format!("{on} bands")
        }
        Page::DynamicEq => {
            let on = (0..DYN_EQ_BAND_COUNT)
                .filter(|&b| get(ParamId::dyn_eq(b, DynEqField::Enabled)) >= 0.5)
                .count();
            format!("{on} bands")
        }
        Page::Compressor => format!("{:.1}:1", get(ParamId::comp(CompField::Ratio))),
        Page::Multiband => {
            let n = MbBandCount::from_plain(get(ParamId::mb(MbField::BandCount)));
            format!("{} bands", n.bands())
        }
        Page::Exciter => {
            let c = ExciterCharacter::from_plain(get(ParamId::exciter(ExciterField::Character)));
            format!(
                "{} {:.0} dB",
                ["Tape", "Tube", "Warm", "Hard"][c as usize],
                get(ParamId::exciter(ExciterField::Drive))
            )
        }
        Page::Imager => {
            if get(ParamId::imager(ImagerField::MonoBass)) >= 0.5 {
                format!("Mono {:.0}", get(ParamId::imager(ImagerField::MonoFreq)))
            } else {
                "Stereo".to_owned()
            }
        }
        Page::Limiter => format!("{:.1} dBTP", get(ParamId::limiter(LimiterField::Ceiling))),
    }
}

fn chain(ui: &mut egui::Ui, p: &Painter, r: Rect, params: &dyn ParamAccess, st: &mut UiState) {
    let y = r.center().y;
    let (order, k) = shown_order(params);
    let pages = chain_pages(&order);
    let shown = |slot: usize| slot < k || slot == CHAIN_SLOTS;
    let rects = card_rects(r);
    let pitch = card_pitch(r);
    text(
        p,
        pos2(r.left() + space::XL, y),
        Align2::LEFT_CENTER,
        "IN",
        size::BODY,
        color::TEXT_DIM,
    );
    for (i, card) in rects[..CHAIN_SLOTS].iter().enumerate() {
        let gx = card.right() + CARD_GAP / 2.0;
        if i == CHAIN_SLOTS - 1 {
            // The reorderable section ends here; the limiter stays last.
            p.line_segment(
                [pos2(gx, y - 20.0), pos2(gx, y + 20.0)],
                Stroke::new(1.0_f32, color::GRID_STRONG),
            );
        } else if i + 1 < k {
            text(
                p,
                pos2(gx, y - 1.0),
                Align2::CENTER_CENTER,
                "›",
                17.0,
                color::TEXT_FAINT,
            );
        }
    }
    text(
        p,
        pos2(r.right() - space::XL, y),
        Align2::RIGHT_CENTER,
        "OUT",
        size::BODY,
        color::TEXT_DIM,
    );

    add_button(ui, p, &rects, &order, k, params, st);

    // Interaction first, so a card being dragged is drawn on top.
    for (slot, (&page, &card)) in pages.iter().zip(&rects).enumerate() {
        if !shown(slot) {
            st.delta_rects[slot] = Rect::NOTHING;
            if slot < CHAIN_SLOTS {
                st.solo_rects[slot] = Rect::NOTHING;
            }
            continue;
        }
        let id = ui.id().with(("sonder-card", slot));
        let movable = slot < CHAIN_SLOTS;
        let sense = if movable {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let resp = ui.interact(card, id, sense);
        let pw = ui.interact(power_rect(card), id.with("power"), Sense::click());
        let dr = delta_rect(card);
        st.delta_rects[slot] = dr;
        let delta = ui
            .interact(dr, id.with("delta"), Sense::click())
            .on_hover_text("Delta : écouter seulement ce que ce module change");
        let solo = if movable {
            let sr = solo_rect(card);
            st.solo_rects[slot] = sr;
            ui.interact(sr, id.with("solo"), Sense::click())
                .on_hover_text("Solo : écouter ce module seul")
                .clicked()
        } else {
            false
        };
        if solo && let Some(&m) = order.get(slot) {
            let want = Listen::Solo(m);
            st.listen = if st.listen == want { Listen::Off } else { want };
        } else if delta.clicked() {
            let want = Listen::Delta(page.tap());
            st.listen = if st.listen == want { Listen::Off } else { want };
        } else if pw.clicked() {
            let bypassed = params.get_plain(page.bypass()) >= 0.5;
            set_once(params, page.bypass(), if bypassed { 0.0 } else { 1.0 });
        } else if resp.clicked() {
            st.page = page;
            st.ai_open = false;
            st.ref_open = false;
        }
        if movable && let Some(&m) = order.get(slot) {
            resp.context_menu(|ui| {
                if ui.button("Retirer de la chaîne").clicked() {
                    remove_module(params, st, m);
                    ui.close();
                }
            });
        }
        // Within the shown cards only.
        let lo = rects[0].left() - card.left();
        let hi = rects[k.max(1) - 1].left() - card.left();
        if resp.dragged()
            && let (Some(now), Some(from)) = (
                resp.interact_pointer_pos(),
                ui.input(|i| i.pointer.press_origin()),
            )
        {
            st.card_drag = Some((slot, (now.x - from.x).clamp(lo, hi.max(lo))));
        }
        if resp.drag_stopped()
            && let Some((s, dx)) = st.card_drag.take()
            && s == slot
        {
            let new = order_after_drag(order, slot, dx, pitch);
            if new != order {
                // One host gesture (the slots are hidden from the host's
                // automation; Logic still records them in its undo).
                write_order(params, &order, &new);
            }
        }
        if resp.hovered() && movable {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    let dragged = st.card_drag;
    let target = dragged.map(|(s, dx)| {
        let new = order_after_drag(order, s, dx, pitch);
        new.iter().position(|m| *m == order[s]).unwrap_or(s)
    });
    for (slot, (&page, &card)) in pages.iter().zip(&rects).enumerate() {
        if !shown(slot) || dragged.is_some_and(|(s, _)| s == slot) {
            continue;
        }
        draw_card(
            p,
            card,
            page,
            slot < CHAIN_SLOTS,
            params,
            !st.ai_open && !st.ref_open && st.page == page,
            listen_state(st.listen, page),
        );
    }
    if let (Some((slot, dx)), Some(to)) = (dragged, target) {
        // Where it lands: a bar in the gap on the side it comes from.
        if to != slot {
            let gx = if to > slot {
                rects[to].right() + CARD_GAP / 2.0
            } else {
                rects[to].left() - CARD_GAP / 2.0
            };
            p.line_segment(
                [pos2(gx, y - CARD_H / 2.0), pos2(gx, y + CARD_H / 2.0)],
                Stroke::new(2.0_f32, pages[slot].accent()),
            );
        }
        let lo = rects[0].left() - rects[slot].left();
        let hi = rects[k.max(1) - 1].left() - rects[slot].left();
        let card = rects[slot].translate(vec2(dx.clamp(lo, hi), 0.0));
        draw_card(
            p,
            card,
            pages[slot],
            true,
            params,
            !st.ai_open && !st.ref_open && st.page == pages[slot],
            listen_state(st.listen, pages[slot]),
        );
    }
}

/// Whether section module `m` is in the chain (schema 7).
fn in_chain(params: &dyn ParamAccess, m: ChainModule) -> bool {
    params.get_plain(ParamId::in_chain(m)) >= 0.5
}

/// The chain as shown: the modules in the chain, in their order, then
/// the removed ones (hidden), and how many are shown. Removed modules
/// are processed as bypassed, so where they sit does not change the
/// sound.
#[must_use]
pub fn shown_order(params: &dyn ParamAccess) -> (Order, usize) {
    let mut out = read_order(params);
    // Stable: each group keeps its order.
    out.sort_by_key(|&m| !in_chain(params, m));
    let k = out.iter().filter(|&&m| in_chain(params, m)).count();
    (out, k)
}

/// Take `m` out of the chain: hidden, processed as bypassed. Its Delta
/// or solo stops, and its editor gives way to the limiter's.
fn remove_module(params: &dyn ParamAccess, st: &mut UiState, m: ChainModule) {
    set_once(params, ParamId::in_chain(m), 0.0);
    let page = Page::of_module(m);
    if matches!(st.listen, Listen::Solo(x) if x == m) || st.listen == Listen::Delta(page.tap()) {
        st.listen = Listen::Off;
    }
    if st.page == page {
        st.page = Page::Limiter;
    }
}

/// « + Add » after the shown modules while some are out of the chain:
/// the module picked comes back just before the limiter.
fn add_button(
    ui: &mut egui::Ui,
    p: &Painter,
    rects: &[Rect; CARD_COUNT],
    order: &Order,
    k: usize,
    params: &dyn ParamAccess,
    st: &mut UiState,
) {
    if k >= CHAIN_SLOTS {
        st.add_button = Rect::NOTHING;
        return;
    }
    let r = rects[k];
    st.add_button = r;
    let resp = ui
        .interact(r, ui.id().with("sonder-chain-add"), Sense::click())
        .on_hover_text("Ajouter un module à la chaîne, avant le limiteur");
    let stroke = if resp.hovered() {
        color::TEXT_DIM
    } else {
        color::BORDER
    };
    p.rect_stroke(
        r.shrink(1.0),
        CornerRadius::same(radius::CONTROL + 2),
        Stroke::new(1.0_f32, stroke),
        egui::StrokeKind::Inside,
    );
    text(
        p,
        r.center(),
        Align2::CENTER_CENTER,
        "+ Add",
        size::BODY,
        color::TEXT_DIM,
    );
    egui::Popup::menu(&resp).show(|ui| {
        for &m in &order[k..] {
            if ui.button(Page::of_module(m).title()).clicked() {
                // Back just before the limiter: after the shown ones.
                let mut new = *order;
                let at = new.iter().position(|x| *x == m).unwrap_or(k);
                new[k..=at].rotate_right(1);
                write_order(params, &read_order(params), &new);
                set_once(params, ParamId::in_chain(m), 1.0);
                st.page = Page::of_module(m);
            }
        }
    });
}

fn draw_card(
    p: &Painter,
    card: Rect,
    page: Page,
    movable: bool,
    params: &dyn ParamAccess,
    selected: bool,
    (delta, solo): (bool, bool),
) {
    let y = card.center().y;
    let accent = page.accent();
    let on = params.get_plain(page.bypass()) < 0.5;
    let rad = CornerRadius::same(radius::CONTROL + 2);
    // Flat card, as in Knock: a tint and an accent border when selected,
    // no gradient and no side stripe.
    if selected {
        p.rect_filled(card, rad, color::PANEL);
        p.rect_filled(card.shrink(1.0), rad, accent.gamma_multiply(0.10));
        p.rect_stroke(
            card,
            rad,
            Stroke::new(1.5_f32, accent),
            egui::StrokeKind::Inside,
        );
    } else {
        p.rect(
            card,
            rad,
            color::PANEL,
            Stroke::new(1.0_f32, color::BORDER),
            egui::StrokeKind::Inside,
        );
    }
    // Power: a lit dot when on, a ring when bypassed.
    let dot = power_rect(card).center();
    if on {
        p.circle_filled(dot, 4.5, accent);
    } else {
        p.circle_stroke(dot, 4.0, Stroke::new(1.5_f32, color::TEXT_FAINT));
    }
    text(
        p,
        pos2(card.left() + 29.0, y - 8.0),
        Align2::LEFT_CENTER,
        page.name(),
        size::LABEL,
        if selected {
            color::TEXT
        } else {
            color::TEXT_DIM
        },
    );
    // The subtitle stops before the S and Δ buttons.
    let stop = if movable {
        solo_rect(card)
    } else {
        delta_rect(card)
    }
    .left()
        - 3.0;
    let clipped = p.with_clip_rect(Rect::from_min_max(card.min, pos2(stop, card.bottom())));
    value(
        &clipped,
        pos2(card.left() + 11.0, y + 11.0),
        Align2::LEFT_CENTER,
        &if on {
            subtitle(page, params)
        } else {
            "bypassed".to_owned()
        },
        size::CAPTION,
        color::TEXT_FAINT,
    );
    // Delta: lit while the output plays only what this stage changes.
    let dr = delta_rect(card);
    if delta {
        p.rect_filled(dr, CornerRadius::same(radius::CONTROL), color::METER_HOT);
    }
    text(
        p,
        dr.center(),
        Align2::CENTER_CENTER,
        "Δ",
        size::CAPTION,
        if delta { color::BG } else { color::TEXT_FAINT },
    );
    if movable {
        let sr = solo_rect(card);
        if solo {
            p.rect_filled(sr, CornerRadius::same(radius::CONTROL), color::METER_HOT);
        }
        text(
            p,
            sr.center(),
            Align2::CENTER_CENTER,
            "S",
            size::CAPTION,
            if solo { color::BG } else { color::TEXT_FAINT },
        );
    }
    if movable {
        // Grip: drag the card to move the module in the chain.
        for row in 0..3 {
            for col in 0..2 {
                p.circle_filled(
                    pos2(
                        card.right() - 13.0 + col as f32 * 4.0,
                        y - 12.0 + row as f32 * 4.0,
                    ),
                    1.2,
                    color::TEXT_FAINT,
                );
            }
        }
    }
}

// --- Editor area ------------------------------------------------------------

/// Label and hint of the listening pill, when a listening control is on.
fn listen_label(st: &UiState) -> Option<(String, &'static str)> {
    let listening = match st.listen {
        Listen::Delta(tap) => Some((
            format!("Δ {}", tap_page(tap).name()),
            "Écoute delta : vous n'entendez que ce que ce module enlève ou ajoute. \
             La sortie (et un bounce) n'est pas le master. Clic = arrêter.",
        )),
        Listen::Solo(m) => Some((
            format!("S {}", Page::of_module(m).name()),
            "Solo : vous entendez l'entrée passée par ce module seul, sans les \
             autres ni le limiteur. La sortie (et un bounce) n'est pas le master. Clic = arrêter.",
        )),
        Listen::Sidechain => Some((
            "HEAR SC".to_owned(),
            "Écoute du sidechain du compresseur : ce que son détecteur entend. \
             La sortie (et un bounce) n'est pas le master. Clic = arrêter.",
        )),
        Listen::Off => None,
    };
    // Mono / Side / Swap add to the pill (or make it on their own).
    match (listening, st.monitor.describe()) {
        (l, None) => l,
        (None, Some(m)) => Some((
            m.to_uppercase(),
            "Écoute modifiée (mono, side ou swap) : la sortie (et un bounce) \
             n'est pas le master stéréo. Clic = arrêter.",
        )),
        (Some((l, h)), Some(m)) => Some((format!("{l} · {}", m.to_uppercase()), h)),
    }
}

/// Listening pill (ADR 0008) after the editor title: always in sight,
/// since the output (and a bounce) is not the master. A click stops it.
fn listen_pill(ui: &mut egui::Ui, p: &Painter, title: Rect, st: &mut UiState) {
    let Some((label, hint)) = listen_label(st) else {
        st.listen_pill = Rect::NOTHING;
        return;
    };
    let w = if st.listen.is_active() && st.monitor.is_active() {
        140.0
    } else {
        96.0
    };
    let lr = Rect::from_min_size(
        pos2(title.right() + space::L, title.center().y - 13.0),
        vec2(w, 26.0),
    );
    st.listen_pill = lr;
    let resp = ui
        .interact(lr, ui.id().with("sonder-listen"), Sense::click())
        .on_hover_text(hint);
    pill(p, lr, &label, true, color::METER_HOT);
    if resp.clicked() {
        st.listen = Listen::Off;
        st.monitor = mastering_protocol::Monitor::default();
    }
}

fn editor(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
) {
    if st.ai_open {
        crate::ai_view::page(ui, p, r, params, st);
        return;
    }
    if st.ref_open {
        crate::ref_view::page(ui, p, r, analysis, st);
        return;
    }
    let title = editor_title_rect(p, r, st.page.title(), st.page.accent());
    let after = match st.page.tap() {
        ListenTap::Module(m) => trim_field(ui, p, title, m, params, st),
        _ => dither_pill(ui, p, title, params),
    };
    listen_pill(ui, p, after, st);
    let title_y = title.center().y;
    let body = Rect::from_min_max(
        pos2(r.left() + space::L, title_y + 24.0),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(body);
    match st.page {
        Page::Eq => {
            eq_view::page(ui, p, r, title_y, params, analysis.spectrum.as_ref(), st);
        }
        Page::DynamicEq => crate::dyn_eq_view::page(ui, p, r, title_y, params, analysis, st),
        Page::Compressor => crate::comp_view::page(ui, p, r, title_y, params, analysis, st),
        Page::Limiter => crate::lim_view::page(ui, p, r, title_y, params, analysis, st),
        Page::Multiband => crate::multiband_view::page(ui, p, r, title_y, params, analysis, st),
        Page::Imager => crate::imager_view::page(ui, p, r, title_y, params, analysis, st),
        Page::Exciter => crate::exciter_view::page(ui, p, r, title_y, params, analysis, st),
    }
}

// --- Meter column -----------------------------------------------------------

/// How far over the ceiling the output peak must go to turn red, dB.
const CEILING_MARGIN_DB: f32 = 0.1;

fn meters(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    params: &dyn ParamAccess,
    m: &MeterDisplay,
    st: &mut UiState,
) {
    panel(p, r);
    let x0 = r.left() + space::L;
    let x1 = r.right() - space::L;
    text(
        p,
        pos2(x0, r.top() + 26.0),
        Align2::LEFT_CENTER,
        "LEVELS",
        size::LABEL,
        color::TEXT_DIM,
    );

    // Bars: IN L R, scale, OUT L R.
    let bars_top = r.top() + BARS_TOP;
    let bars_h = BARS_H;
    let bw = 14.0;
    let col = |x: f32| Rect::from_min_size(pos2(x, bars_top), vec2(bw, bars_h));
    let in_x = x0 + 18.0;
    let out_x = x1 - 18.0 - 2.0 * bw - 4.0;
    let scale_x = (in_x + 2.0 * bw + 4.0 + out_x) / 2.0;
    // Output turns red 0.1 dB over the limiter's ceiling when the
    // limiter is on (so a limiter working at its ceiling stays amber),
    // at 0 dBFS otherwise; the input always at 0 dBFS.
    #[allow(clippy::cast_possible_truncation)]
    let out_red = if params.get_plain(Page::Limiter.bypass()) < 0.5 {
        (params.get_plain(ParamId::limiter(LimiterField::Ceiling)) as f32 + CEILING_MARGIN_DB)
            .min(0.0)
    } else {
        0.0
    };
    for (k, x) in [in_x, in_x + bw + 4.0].into_iter().enumerate() {
        meter_bar(p, col(x), m.in_db[k], m.in_db[k], 0.0);
    }
    for (k, x) in [out_x, out_x + bw + 4.0].into_iter().enumerate() {
        meter_bar(p, col(x), m.out_db[k], m.out_db[k], out_red);
    }
    let s = Rect::from_min_size(pos2(scale_x, bars_top + 1.0), vec2(0.0, bars_h - 2.0));
    for db in [0, -6, -12, -18, -24, -36, -48, -60] {
        value(
            p,
            pos2(scale_x, y_of(s, db as f32, METER_FLOOR, 0.0)),
            Align2::CENTER_CENTER,
            &db.to_string(),
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    let in_peak = m.in_db[0].max(m.in_db[1]);
    let out_peak = m.out_db[0].max(m.out_db[1]);
    for (x, label, peak, red_at) in [
        (in_x, "IN", in_peak, 0.0),
        (out_x, "OUT", out_peak, out_red),
    ] {
        let cx = x + bw + 2.0;
        // Anchored to dBFS: amber from −6, red with CLIP from `red_at`.
        let c = if peak >= red_at {
            color::METER_OVER
        } else if peak > (-6.0_f32).min(red_at) {
            color::METER_HOT
        } else {
            color::TEXT
        };
        value(
            p,
            pos2(cx, bars_top - 18.0),
            Align2::CENTER_CENTER,
            &format_level(peak),
            15.0,
            if peak > f32::NEG_INFINITY {
                c
            } else {
                color::TEXT_FAINT
            },
        );
        text(
            p,
            pos2(cx, bars_top + bars_h + 16.0),
            Align2::CENTER_CENTER,
            // CLIP replaces the label while the peak reaches `red_at`.
            if peak >= red_at { "CLIP" } else { label },
            size::LABEL,
            if peak >= red_at {
                color::METER_OVER
            } else {
                color::TEXT_DIM
            },
        );
    }
    if m.in_db
        .iter()
        .chain(&m.out_db)
        .any(|d| *d > f32::NEG_INFINITY)
    {
        // Still falling.
        ui.ctx().request_repaint();
    }

    // Output gain.
    let g = gain_rect(r);
    let gy = g.center().y;
    text(
        p,
        pos2(x0, gy),
        Align2::LEFT_CENTER,
        "Output gain",
        size::BODY,
        color::TEXT,
    );
    output_gain(ui, p, g, params, st);

    // Loudness.
    let ly = gy + 28.0;
    p.line_segment(
        [pos2(x0, ly), pos2(x1, ly)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    text(
        p,
        pos2(x0, ly + 22.0),
        Align2::LEFT_CENTER,
        "LOUDNESS",
        size::LABEL,
        color::TEXT_DIM,
    );
    let reset_r = Rect::from_min_max(pos2(x1 - 64.0, ly + 10.0), pos2(x1, ly + 34.0));
    let reset = ui
        .interact(reset_r, ui.id().with("sonder-meter-reset"), Sense::click())
        .on_hover_text("Remettre à zéro l'intégré, la LRA, le true peak max et les écrêtages");
    pill(p, reset_r, "Reset", reset.hovered(), color::EQ);
    if reset.clicked() {
        st.meter_reset = true;
    }
    let tp_c = |db: f32| {
        if db > -1.0 {
            color::METER_HOT
        } else {
            color::TEXT
        }
    };
    // No range before there is an integrated loudness.
    let range = |lu: f32, i: f32| {
        if i.is_finite() {
            format!("{lu:.1}")
        } else {
            format_level(f32::NAN)
        }
    };
    // Input and output side by side: the chain's gain at a glance.
    // Columns pushed right so the longest label (« Short-term ») keeps
    // its room before the input value.
    let (in_x, out_x) = (x1 - 48.0, x1);
    let head_y = ly + 46.0;
    for (x, h) in [(in_x, "IN"), (out_x, "OUT")] {
        text(
            p,
            pos2(x, head_y),
            Align2::RIGHT_CENTER,
            h,
            size::CAPTION,
            color::TEXT_FAINT,
        );
    }
    let rows = [
        (
            "Momentary",
            format_level(m.in_momentary_lufs),
            format_level(m.momentary_lufs),
            "LUFS",
            color::TEXT,
            color::TEXT,
        ),
        (
            "Short-term",
            format_level(m.in_short_term_lufs),
            format_level(m.short_term_lufs),
            "LUFS",
            color::TEXT,
            color::TEXT,
        ),
        (
            "Integrated",
            format_level(m.in_integrated_lufs),
            format_level(m.integrated_lufs),
            "LUFS",
            color::TEXT,
            color::TEXT,
        ),
        (
            "Range",
            range(m.in_loudness_range_lu, m.in_integrated_lufs),
            range(m.loudness_range_lu, m.integrated_lufs),
            "LU",
            color::TEXT,
            color::TEXT,
        ),
        (
            "True peak",
            format_level(m.in_true_peak_max_db),
            format_level(m.true_peak_max_db),
            "dBTP",
            tp_c(m.in_true_peak_max_db),
            tp_c(m.true_peak_max_db),
        ),
    ];
    for (k, (label, vin, vout, unit, cin, cout)) in rows.iter().enumerate() {
        let y = ly + 64.0 + k as f32 * 19.0;
        // The unit follows the label, so the values get the right edge;
        // LUFS, the panel's unit, goes unsaid.
        let l = text(
            p,
            pos2(x0, y),
            Align2::LEFT_CENTER,
            label,
            size::LABEL,
            color::TEXT_DIM,
        );
        if *unit != "LUFS" {
            text(
                p,
                pos2(l.right() + 4.0, y + 1.0),
                Align2::LEFT_CENTER,
                unit,
                size::CAPTION,
                color::TEXT_FAINT,
            );
        }
        value(
            p,
            pos2(in_x, y),
            Align2::RIGHT_CENTER,
            vin,
            size::BODY,
            cin.gamma_multiply(0.75),
        );
        value(
            p,
            pos2(out_x, y),
            Align2::RIGHT_CENTER,
            vout,
            size::BODY,
            *cout,
        );
    }

    if m.clipped > 0 {
        text(
            p,
            pos2(reset_r.left() - space::S, ly + 22.0),
            Align2::RIGHT_CENTER,
            &format!("{} clips", m.clipped),
            size::CAPTION,
            color::METER_OVER,
        );
    }
    monitor_row(ui, p, r, st);
}

/// Monitor buttons of the levels panel, bottom: Mono, Side, Swap.
#[must_use]
pub fn monitor_rects(panel: Rect) -> [Rect; 3] {
    let x0 = panel.left() + space::L;
    let x1 = panel.right() - space::L;
    let h = 24.0;
    let y = panel.bottom() - space::L - h;
    let w = (x1 - x0 - 2.0 * space::S) / 3.0;
    std::array::from_fn(|i| {
        #[allow(clippy::cast_precision_loss)]
        let x = x0 + i as f32 * (w + space::S);
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    })
}

/// Ear checks (ADR 0008): not parameters, the meters stay stereo. Mono
/// and Side exclude each other; Swap combines with stereo only.
fn monitor_row(ui: &mut egui::Ui, p: &Painter, r: Rect, st: &mut UiState) {
    let rects = monitor_rects(r);
    st.monitor_rects = rects;
    let mon = st.monitor;
    let items = [
        (
            "Mono",
            mon.mode == MonitorMode::Mono,
            "Écouter en mono (L+R)/2 : compatibilité mono. Les vumètres restent en stéréo.",
        ),
        (
            "Side",
            mon.mode == MonitorMode::Side,
            "Écouter le side seul (L−R)/2 : ce que la largeur ajoute.",
        ),
        (
            "Swap",
            mon.swap,
            "Échanger gauche et droite : vérifier l'équilibre.",
        ),
    ];
    for (i, (rect, (label, on, hint))) in rects.iter().zip(items).enumerate() {
        let resp = ui
            .interact(*rect, ui.id().with(("sonder-monitor", i)), Sense::click())
            .on_hover_text(hint);
        pill(p, *rect, label, on, color::METER_HOT);
        if resp.clicked() {
            let m = &mut st.monitor;
            match i {
                0 => {
                    m.mode = if on {
                        MonitorMode::Stereo
                    } else {
                        MonitorMode::Mono
                    }
                }
                1 => {
                    m.mode = if on {
                        MonitorMode::Stereo
                    } else {
                        MonitorMode::Side
                    }
                }
                _ => m.swap = !m.swap,
            }
        }
    }
}

/// Step of the output gain arrows, in dB.
const GAIN_STEP: f64 = 0.5;
/// Output gain change per point of vertical drag, in dB.
const GAIN_PER_POINT: f64 = 0.1;

/// Output gain box: vertical drag (one host edit from press to
/// release), arrows (one edit each), double-click back to 0 dB.
fn output_gain(
    ui: &mut egui::Ui,
    p: &Painter,
    g: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
) {
    let id = ParamId::OUTPUT_GAIN;
    let spec = id.spec();
    let v = params.get_plain(id);
    let arrows = Rect::from_min_max(pos2(g.right() - 26.0, g.top()), g.max);
    let field = ui.interact(
        Rect::from_min_max(g.min, pos2(arrows.left(), g.bottom())),
        ui.id().with("sonder-out-gain"),
        Sense::click_and_drag(),
    );
    let up = ui.interact(
        Rect::from_min_max(arrows.min, pos2(arrows.right(), arrows.center().y)),
        ui.id().with("sonder-out-gain-up"),
        Sense::click(),
    );
    let down = ui.interact(
        Rect::from_min_max(pos2(arrows.left(), arrows.center().y), arrows.max),
        ui.id().with("sonder-out-gain-down"),
        Sense::click(),
    );
    let clamp = |x: f64| spec.kind.sanitize(x);
    if field.drag_started() {
        params.begin_edit(id);
        st.gain_drag = Some(v);
    }
    if field.dragged()
        && let (Some(v0), Some(now), Some(from)) = (
            st.gain_drag,
            field.interact_pointer_pos(),
            ui.input(|i| i.pointer.press_origin()),
        )
    {
        // From the value at press: the drag threshold loses nothing.
        let target = clamp(v0 - f64::from(now.y - from.y) * GAIN_PER_POINT);
        if target != v {
            params.set_plain(id, target);
        }
    }
    if field.drag_stopped() && st.gain_drag.take().is_some() {
        params.end_edit(id);
    }
    if field.double_clicked() {
        set_once(params, id, 0.0);
    } else if up.clicked() {
        set_once(params, id, clamp(v + GAIN_STEP));
    } else if down.clicked() {
        set_once(params, id, clamp(v - GAIN_STEP));
    }
    let _ = field.on_hover_text("Gain de sortie : glisser verticalement, double-clic = 0 dB");

    rounded(p, g, radius::CONTROL, color::WELL, color::BORDER);
    value(
        p,
        pos2(g.left() + space::M, g.center().y),
        Align2::LEFT_CENTER,
        &format!("{:+.1} dB", params.get_plain(id)),
        size::BODY,
        color::TEXT,
    );
    for (dy, s) in [(-4.0, -1.0), (4.0, 1.0)] {
        let c = pos2(g.right() - 14.0, g.center().y + dy);
        p.add(egui::Shape::line(
            vec![
                c + vec2(-3.5, -1.5 * s),
                c + vec2(0.0, 1.5 * s),
                c + vec2(3.5, -1.5 * s),
            ],
            Stroke::new(1.2_f32, color::TEXT_DIM),
        ));
    }
}

/// Trim box after the editor title (lot 3): gain after the module,
/// ±12 dB. Vertical drag (one host edit), double-click back to 0 dB.
/// Returns the rect the next title-row item follows.
fn trim_field(
    ui: &mut egui::Ui,
    p: &Painter,
    title: Rect,
    m: ChainModule,
    params: &dyn ParamAccess,
    st: &mut UiState,
) -> Rect {
    let id = ParamId::trim(m);
    let spec = id.spec();
    let v = params.get_plain(id);
    let g = Rect::from_min_size(
        pos2(title.right() + space::L, title.center().y - 13.0),
        vec2(118.0, 26.0),
    );
    let field = ui.interact(g, ui.id().with("sonder-trim"), Sense::click_and_drag());
    if field.drag_started() {
        params.begin_edit(id);
        st.trim_drag = Some(v);
        st.open_edits.push(id);
    }
    if field.dragged()
        && let (Some(v0), Some(now), Some(from)) = (
            st.trim_drag,
            field.interact_pointer_pos(),
            ui.input(|i| i.pointer.press_origin()),
        )
    {
        let target = spec
            .kind
            .sanitize(v0 - f64::from(now.y - from.y) * GAIN_PER_POINT);
        let target = (target * 10.0).round() / 10.0;
        if target != v {
            params.set_plain(id, target);
        }
    }
    if field.drag_stopped() && st.trim_drag.take().is_some() {
        st.open_edits.retain(|x| *x != id);
        params.end_edit(id);
    }
    if field.double_clicked() {
        set_once(params, id, 0.0);
    }
    let _ = field
        .on_hover_text("Trim : gain après le module, glisser verticalement, double-clic = 0 dB");
    let v = params.get_plain(id);
    rounded(p, g, radius::CONTROL, color::WELL, color::BORDER);
    text(
        p,
        pos2(g.left() + space::M, g.center().y),
        Align2::LEFT_CENTER,
        "Trim",
        size::LABEL,
        color::TEXT_DIM,
    );
    value(
        p,
        pos2(g.right() - space::M, g.center().y),
        Align2::RIGHT_CENTER,
        &format!("{v:+.1}"),
        size::BODY,
        if v.abs() >= 0.05 {
            color::TEXT
        } else {
            color::TEXT_DIM
        },
    );
    g
}

/// Dither pill after the Limiter title (lot 3): the very last stage.
/// A click cycles Off, 16 bits, 24 bits.
fn dither_pill(ui: &mut egui::Ui, p: &Painter, title: Rect, params: &dyn ParamAccess) -> Rect {
    let id = ParamId::DITHER;
    let d = DitherDepth::from_plain(params.get_plain(id));
    let g = Rect::from_min_size(
        pos2(title.right() + space::L, title.center().y - 13.0),
        vec2(118.0, 26.0),
    );
    let resp = ui
        .interact(g, ui.id().with("sonder-dither"), Sense::click())
        .on_hover_text("Dither TPDF en toute fin de chaîne : clic = Off, 16 bits, 24 bits");
    let label = match d.bits() {
        Some(b) => format!("Dither {b}"),
        None => "Dither off".to_owned(),
    };
    pill(p, g, &label, d.bits().is_some(), color::LIMITER);
    if resp.clicked() {
        let next = DitherDepth::ALL[(d as usize + 1) % DitherDepth::ALL.len()];
        set_once(params, id, f64::from(next as u8));
    }
    g
}

/// Level bars: top, from the top of the meter column, and height.
const BARS_TOP: f32 = 70.0;
const BARS_H: f32 = 160.0;

/// Output gain box in the meter column `r`.
fn gain_rect(r: Rect) -> Rect {
    let gy = r.top() + BARS_TOP + BARS_H + 46.0;
    let x1 = r.right() - space::L;
    Rect::from_min_size(pos2(x1 - 104.0, gy - 15.0), vec2(104.0, 30.0))
}

/// Output gain box for a window of `full` at the base size, for tests.
#[must_use]
pub fn output_gain_rect(full: Rect) -> Rect {
    gain_rect(MockLayout::new(full).meters)
}
