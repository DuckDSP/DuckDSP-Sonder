//! "Intelligent mastering" panel (ADR 0007 É7, mock of É6): an MCP agent
//! connected to this instance over the bridge proposes settings; each
//! proposal is applied at once so the user hears it, with the agent's
//! reasons and every change before → after. The user leaves changes out
//! (one box each), compares with the settings before (A/B), then keeps
//! or reverts.
//!
//! The panel never queues anything on the bridge: it writes the values
//! as host gestures through [`ParamAccess`] (so Logic records them, undo
//! included) and records the decision in the instance's journal through
//! [`AgentLink`], where the agent reads it back (`get_history`).

use std::sync::Arc;

use egui::{Align2, Painter, Rect, Sense, Stroke, pos2, vec2};
use mastering_protocol::ParamId;
use mastering_protocol::bridge::{Author, EntryStatus, HistoryEntry};

use crate::paint::{
    button, checkbox, dashed, editor_title, glow, paragraph, rounded, segmented, text, value, well,
};
use crate::theme::{color, size, space};
use crate::{ParamAccess, UiState};

/// The instance's side of the bridge, as the editor sees it. The plugin
/// implements it over its bridge state.
pub trait AgentLink: Send + Sync {
    /// Whether agents may change this instance (saved with the project).
    fn agent_control(&self) -> bool;
    fn set_agent_control(&self, on: bool);
    /// Connected client and for how many seconds, while one is.
    fn client(&self) -> Option<(String, f64)>;
    /// Changes made over the bridge, newest first.
    fn history(&self) -> Vec<HistoryEntry>;
    fn set_status(&self, id: u64, status: EntryStatus);
    fn set_change_on(&self, id: u64, index: usize, on: bool);
}

/// Shared handle to an [`AgentLink`], kept in [`UiState`].
#[derive(Clone)]
pub struct AgentHandle(pub Arc<dyn AgentLink>);

impl std::fmt::Debug for AgentHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AgentHandle")
    }
}

/// Controls of the panel in the last frame, for tests and tooling.
#[derive(Debug, Clone, Default)]
pub struct AiRects {
    /// "Agent control" check box (side column).
    pub control: Option<Rect>,
    /// "Allow agent control" button (shown while off).
    pub allow: Option<Rect>,
    /// One box per change of the proposal waiting.
    pub changes: Vec<Rect>,
    /// Before / After selector, Revert, Keep.
    pub before_after: Option<Rect>,
    pub revert: Option<Rect>,
    pub keep: Option<Rect>,
}

/// Editor state of the panel.
#[derive(Debug, Clone, Default)]
pub(crate) struct AiState {
    /// Proposal currently heard as "before" (its old values).
    pub before: Option<u64>,
    pub rects: AiRects,
    /// Scroll of the proposal's reasons and changes, in points, and the
    /// proposal it belongs to.
    pub scroll: (u64, f32),
}

/// The proposal waiting for the user's decision, if any.
#[must_use]
pub fn waiting(history: &[HistoryEntry]) -> Option<&HistoryEntry> {
    history.iter().find(|e| e.status == EntryStatus::Listening)
}

/// Writes `(key, value)` pairs as one host gesture.
fn put(params: &dyn ParamAccess, values: &[(ParamId, f64)]) {
    for &(id, _) in values {
        params.begin_edit(id);
    }
    for &(id, v) in values {
        params.set_plain(id, v);
    }
    for &(id, _) in values {
        params.end_edit(id);
    }
}

/// Values of `e`'s parameters: the old ones (`before`), else the new
/// ones of the changes left in.
fn values(e: &HistoryEntry, before: bool) -> Vec<(ParamId, f64)> {
    e.changes
        .iter()
        .filter_map(|c| {
            let id = ParamId::from_key(&c.change.key)?;
            let v = if before || !c.on {
                c.change.old
            } else {
                c.change.new
            };
            Some((id, v))
        })
        .collect()
}

/// What the user can do with the proposal waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAction {
    /// Leave change `n` in or out.
    Toggle(usize),
    /// Hear the settings before the proposal (`true`) or with it.
    Before(bool),
    Keep,
    Revert,
}

/// Applies `action` to the proposal waiting: parameters through the
/// host, decision in the journal. Public for tests.
pub fn act(
    link: &dyn AgentLink,
    params: &dyn ParamAccess,
    st: &mut UiState,
    e: &HistoryEntry,
    action: AiAction,
) {
    let before = st.ai.before == Some(e.id);
    match action {
        AiAction::Toggle(n) => {
            let Some(c) = e.changes.get(n) else {
                return;
            };
            let on = !c.on;
            link.set_change_on(e.id, n, on);
            if !before && let Some(id) = ParamId::from_key(&c.change.key) {
                put(
                    params,
                    &[(id, if on { c.change.new } else { c.change.old })],
                );
            }
        }
        AiAction::Before(b) => {
            if b != before {
                put(params, &values(e, b));
                st.ai.before = b.then_some(e.id);
            }
        }
        AiAction::Keep => {
            if before {
                put(params, &values(e, false));
            }
            st.ai.before = None;
            let any = e.changes.iter().any(|c| c.on);
            link.set_status(
                e.id,
                if any {
                    EntryStatus::Kept
                } else {
                    EntryStatus::Reverted
                },
            );
        }
        AiAction::Revert => {
            put(params, &values(e, true));
            st.ai.before = None;
            link.set_status(e.id, EntryStatus::Reverted);
        }
    }
}

const SIDE_W: f32 = 236.0;

pub(crate) fn page(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    params: &dyn ParamAccess,
    st: &mut UiState,
) {
    st.ai.rects = AiRects::default();
    let ty = editor_title(p, r, "INTELLIGENT MASTERING", color::AI);
    let Some(link) = st.agent.clone() else {
        text(
            p,
            r.center(),
            Align2::CENTER_CENTER,
            "Not available in this host",
            size::BODY,
            color::TEXT_FAINT,
        );
        return;
    };
    let link = &*link.0;
    let on = link.agent_control();
    let history = link.history();
    let side = Rect::from_min_max(
        pos2(r.right() - space::L - SIDE_W, ty + 34.0),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    p.line_segment(
        [
            pos2(side.left() - space::L, ty + 26.0),
            pos2(side.left() - space::L, r.bottom() - space::L),
        ],
        Stroke::new(1.0_f32, color::BORDER),
    );
    side_column(ui, p, side, link, &history, st);
    let main = Rect::from_min_max(
        pos2(r.left() + space::L, ty + 26.0),
        pos2(side.left() - space::L * 2.0, r.bottom() - space::L),
    );
    if !on {
        off(ui, p, main, link, st);
        return;
    }
    match waiting(&history) {
        Some(e) => proposal(ui, p, main, params, link, e, st),
        None => {
            st.ai.before = None;
            idle(p, main, link.client().is_some(), history.first());
        }
    }
}

fn side_column(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    link: &dyn AgentLink,
    history: &[HistoryEntry],
    st: &mut UiState,
) {
    let (x0, x1) = (r.left(), r.right());
    let on = link.agent_control();
    let mut y = r.top();
    text(
        p,
        pos2(x0, y),
        Align2::LEFT_CENTER,
        "CONTROL",
        size::LABEL,
        color::TEXT_DIM,
    );
    y += 30.0;
    let cb = checkbox(p, pos2(x0, y), "Agent control", on, color::AI);
    st.ai.rects.control = Some(cb);
    if ui
        .interact(cb, ui.id().with("sonder-ai-control"), Sense::click())
        .on_hover_text("Allow MCP agents to change this instance (saved with the project)")
        .clicked()
    {
        link.set_agent_control(!on);
    }
    y += 22.0;
    paragraph(
        p,
        pos2(x0 + 26.0, y - 6.0),
        x1 - x0 - 26.0,
        if on {
            "An MCP agent may change this instance. Saved with the project."
        } else {
            "Off: agents can read levels and settings, not change them."
        },
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    y += 50.0;
    p.line_segment(
        [pos2(x0, y), pos2(x1, y)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    y += 24.0;
    text(
        p,
        pos2(x0, y),
        Align2::LEFT_CENTER,
        "CONNECTION",
        size::LABEL,
        color::TEXT_DIM,
    );
    y += 28.0;
    let client = link.client();
    let dot = pos2(x0 + 5.0, y);
    if client.is_some() {
        glow(p, dot, 4.0, color::AI);
        p.circle_filled(dot, 4.0, color::AI);
    } else {
        p.circle_stroke(dot, 4.0, Stroke::new(1.2_f32, color::TEXT_FAINT));
    }
    let (name, detail) = match &client {
        Some((n, secs)) => (n.clone(), format!("connected {} · recording", ago(*secs))),
        None => ("No agent".to_owned(), "waiting on the bridge".to_owned()),
    };
    text(
        p,
        pos2(x0 + 18.0, y),
        Align2::LEFT_CENTER,
        &fit_label(p, &name, x1 - x0 - 18.0),
        size::BODY,
        color::TEXT,
    );
    y += 22.0;
    value(
        p,
        pos2(x0 + 18.0, y),
        Align2::LEFT_CENTER,
        &fit_label(p, &detail, x1 - x0 - 18.0),
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    y += 30.0;
    p.line_segment(
        [pos2(x0, y), pos2(x1, y)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    y += 24.0;
    text(
        p,
        pos2(x0, y),
        Align2::LEFT_CENTER,
        "HISTORY",
        size::LABEL,
        color::TEXT_DIM,
    );
    if history.is_empty() {
        text(
            p,
            pos2(x0, y + 30.0),
            Align2::LEFT_CENTER,
            "Nothing yet",
            size::LABEL,
            color::TEXT_FAINT,
        );
        return;
    }
    let rows = ((r.bottom() - y - 16.0) / 30.0).max(0.0) as usize;
    let clip = p.with_clip_rect(Rect::from_min_max(pos2(x0, y), pos2(x1, r.bottom())));
    for (i, e) in history.iter().take(rows).enumerate() {
        let ry = y + 30.0 + i as f32 * 30.0;
        let agent = e.author == Author::Agent;
        let chip = Rect::from_min_size(pos2(x0, ry - 9.0), vec2(30.0, 18.0));
        rounded(
            &clip,
            chip,
            4,
            if agent {
                color::AI.gamma_multiply(0.18)
            } else {
                color::RAISED
            },
            if agent {
                color::AI.gamma_multiply(0.6)
            } else {
                color::BORDER
            },
        );
        text(
            &clip,
            chip.center(),
            Align2::CENTER_CENTER,
            if agent { "AI" } else { "You" },
            11.0,
            if agent { color::AI } else { color::TEXT_DIM },
        );
        let (status, c) = match e.status {
            EntryStatus::Listening => ("trying", color::AI),
            EntryStatus::Kept => ("kept", color::TEXT_DIM),
            EntryStatus::Reverted => ("reverted", color::TEXT_FAINT),
            EntryStatus::Replaced => ("replaced", color::TEXT_FAINT),
            EntryStatus::Applied => ("", color::TEXT_FAINT),
        };
        let sw = text(
            &clip,
            pos2(x1, ry),
            Align2::RIGHT_CENTER,
            status,
            size::CAPTION - 1.5,
            c,
        )
        .width();
        let room = x1 - chip.right() - space::S - sw - space::S;
        let label = fit_label(p, &format!("#{}  {}", e.id, summary(e)), room);
        text(
            &clip,
            pos2(chip.right() + space::S, ry),
            Align2::LEFT_CENTER,
            &label,
            size::LABEL,
            if i == 0 { color::TEXT } else { color::TEXT_DIM },
        );
    }
}

/// One line about an entry: its reasons, else what it changed.
fn summary(e: &HistoryEntry) -> String {
    match e.rationale.as_deref().map(str::trim) {
        Some(r) if !r.is_empty() => r.to_owned(),
        _ => match e.changes.as_slice() {
            [c] => format!("{} {}", label(&c.change.key).1, c.change.new_text),
            cs => format!("{} changes", cs.len()),
        },
    }
}

/// `s`, cut with an ellipsis to fit `width` points at label size.
pub(crate) fn fit_label(p: &Painter, s: &str, width: f32) -> String {
    let w = |t: &str| {
        p.layout_no_wrap(
            t.to_owned(),
            crate::theme::label_font(size::LABEL),
            color::TEXT,
        )
        .size()
        .x
    };
    if w(s) <= width {
        return s.to_owned();
    }
    let mut out: String = s.to_owned();
    while !out.is_empty() && w(&format!("{out}…")) > width {
        out.pop();
    }
    format!("{}…", out.trim_end())
}

/// "12 s", "3 min", "2 h".
fn ago(secs: f64) -> String {
    if secs < 60.0 {
        format!("{secs:.0} s")
    } else if secs < 3600.0 {
        format!("{:.0} min", secs / 60.0)
    } else {
        format!("{:.0} h", secs / 3600.0)
    }
}

/// Module (short, with its accent) and name of a parameter key.
fn label(key: &str) -> ((&'static str, egui::Color32), &'static str) {
    use mastering_protocol::ModuleId as M;
    let Some(spec) = ParamId::from_key(key).map(ParamId::spec) else {
        return (("", color::TEXT_FAINT), "?");
    };
    let module = match spec.module {
        M::Global | M::Output => ("OUTPUT", color::TEXT_DIM),
        M::Eq => ("EQ", color::EQ),
        M::Compressor => ("COMP", color::COMP),
        M::Limiter => ("LIMITER", color::LIMITER),
        M::DynamicEq => ("DYN EQ", color::DYN_EQ),
        M::Multiband => ("MULTI", color::MULTIBAND),
        M::Imager => ("IMAGER", color::IMAGER),
        M::Exciter => ("EXCITER", color::EXCITER),
    };
    (module, spec.name)
}

fn off(ui: &mut egui::Ui, p: &Painter, r: Rect, link: &dyn AgentLink, st: &mut UiState) {
    let cx = r.center().x;
    let c = pos2(cx, r.top() + 94.0);
    for (dx, col) in [(-34.0, color::TEXT_FAINT), (34.0, color::AI)] {
        p.circle_stroke(c + vec2(dx, 0.0), 22.0, Stroke::new(1.5_f32, col));
    }
    dashed(
        p,
        c.y,
        c.x - 12.0,
        c.x + 12.0,
        Stroke::new(1.5_f32, color::TEXT_FAINT),
    );
    text(
        p,
        c + vec2(-34.0, 0.0),
        Align2::CENTER_CENTER,
        "MCP",
        11.0,
        color::TEXT_DIM,
    );
    text(
        p,
        c + vec2(34.0, 0.0),
        Align2::CENTER_CENTER,
        "S",
        18.0,
        color::AI,
    );
    text(
        p,
        pos2(cx, c.y + 58.0),
        Align2::CENTER_CENTER,
        "Let an AI agent master with you",
        size::TITLE,
        color::TEXT,
    );
    let pw = 420.0_f32.min(r.width());
    paragraph(
        p,
        pos2(cx - pw / 2.0, c.y + 84.0),
        pw,
        "An MCP agent (Claude Code, or any MCP client running sonder-mcp) \
         listens to this instance, measures it and proposes settings. Each \
         proposal is applied so you can hear it, with its reasons: keep it \
         (all changes or some), revert it, or compare A/B with your settings.",
        size::BODY,
        color::TEXT_DIM,
    );
    let b = Rect::from_center_size(pos2(cx, c.y + 200.0), vec2(200.0, 36.0));
    button(p, b, "Allow agent control", true, color::AI);
    st.ai.rects.allow = Some(b);
    if ui
        .interact(b, ui.id().with("sonder-ai-allow"), Sense::click())
        .clicked()
    {
        link.set_agent_control(true);
    }
    text(
        p,
        pos2(cx, b.bottom() + 22.0),
        Align2::CENTER_CENTER,
        "Setup: docs/mcp-install.md",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
}

fn idle(p: &Painter, r: Rect, connected: bool, last: Option<&HistoryEntry>) {
    let cx = r.center().x;
    let y = r.top() + 140.0;
    text(
        p,
        pos2(cx, y),
        Align2::CENTER_CENTER,
        if connected {
            "Waiting for a proposal"
        } else {
            "No agent connected"
        },
        size::TITLE,
        color::TEXT,
    );
    let pw = 400.0_f32.min(r.width());
    paragraph(
        p,
        pos2(cx - pw / 2.0, y + 26.0),
        pw,
        if connected {
            "Play the passage you are working on: the agent listens to what \
             goes through this instance. Its next proposal will show here."
        } else {
            "Start your MCP client (Claude Code with sonder-mcp) and ask it to \
             connect to Sonder in this project."
        },
        size::BODY,
        color::TEXT_DIM,
    );
    if let Some(e) = last {
        let what = match e.status {
            EntryStatus::Kept => "kept",
            EntryStatus::Reverted => "reverted",
            _ => "applied",
        };
        value(
            p,
            pos2(cx, y + 120.0),
            Align2::CENTER_CENTER,
            &format!("Last: #{} {what}, {} ago", e.id, ago(e.age_seconds)),
            size::CAPTION - 1.0,
            color::TEXT_FAINT,
        );
    }
}

#[allow(clippy::too_many_lines)]
fn proposal(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    params: &dyn ParamAccess,
    link: &dyn AgentLink,
    e: &HistoryEntry,
    st: &mut UiState,
) {
    if st.ai.before.is_some_and(|id| id != e.id) {
        st.ai.before = None;
    }
    let before = st.ai.before == Some(e.id);
    let (x0, x1) = (r.left(), r.right());
    let mut y = r.top() + 14.0;
    let t = text(
        p,
        pos2(x0, y),
        Align2::LEFT_CENTER,
        &format!("Proposal {}", e.id),
        size::TITLE - 2.0,
        color::TEXT,
    );
    value(
        p,
        pos2(t.right() + space::M, y + 1.0),
        Align2::LEFT_CENTER,
        &format!("{} · {} ago", e.client, ago(e.age_seconds)),
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    let chip = Rect::from_min_size(pos2(x1 - 108.0, y - 11.0), vec2(108.0, 22.0));
    rounded(
        p,
        chip,
        11,
        color::AI.gamma_multiply(0.16),
        color::AI.gamma_multiply(0.7),
    );
    glow(p, pos2(chip.left() + 13.0, y), 3.0, color::AI);
    p.circle_filled(pos2(chip.left() + 13.0, y), 3.0, color::AI);
    text(
        p,
        pos2(chip.left() + 24.0, y),
        Align2::LEFT_CENTER,
        if before { "Before" } else { "Listening" },
        size::LABEL,
        color::AI,
    );

    // Reasons, then every change, in one area that scrolls when they do
    // not fit.
    y += 22.0;
    let actions_h = 34.0 + 30.0;
    let row_h = 30.0;
    let view = Rect::from_min_max(pos2(x0, y), pos2(x1, r.bottom() - actions_h - 26.0));
    let bar_w = 10.0;
    let reasons = e.rationale.as_deref().unwrap_or("No reasons given.");
    if st.ai.scroll.0 != e.id {
        st.ai.scroll = (e.id, 0.0);
    }
    let scroll = st.ai.scroll.1;
    let clip = p.with_clip_rect(view);
    let w = x1 - x0 - bar_w - space::S;
    let rr = paragraph(
        &clip,
        pos2(x0, y - scroll),
        w,
        reasons,
        size::BODY,
        color::TEXT_DIM,
    );
    let table_h = row_h * e.changes.len() as f32 + 8.0;
    let table = Rect::from_min_size(pos2(x0, rr.bottom() + space::L), vec2(w, table_h));
    let content_h = table.bottom() - (y - scroll);
    well(&clip, table);
    let mut toggled = None;
    for (i, c) in e.changes.iter().enumerate() {
        let ry = table.top() + 19.0 + i as f32 * row_h;
        if i > 0 {
            clip.line_segment(
                [
                    pos2(table.left() + space::M, ry - 15.0),
                    pos2(table.right() - space::M, ry - 15.0),
                ],
                Stroke::new(1.0_f32, color::GRID),
            );
        }
        let dim = |col: egui::Color32| if c.on { col } else { col.gamma_multiply(0.45) };
        let cb = checkbox(
            &clip,
            pos2(table.left() + space::M, ry),
            "",
            c.on,
            color::AI,
        );
        let hit = cb.expand2(vec2(4.0, 6.0));
        if view.contains_rect(hit) {
            st.ai.rects.changes.push(hit);
            if ui
                .interact(
                    hit,
                    ui.id().with(("sonder-ai-change", e.id, i)),
                    Sense::click(),
                )
                .clicked()
            {
                toggled = Some(i);
            }
        }
        let ((m, mc), name) = label(&c.change.key);
        clip.circle_filled(pos2(table.left() + 46.0, ry), 4.0, dim(mc));
        text(
            &clip,
            pos2(table.left() + 58.0, ry),
            Align2::LEFT_CENTER,
            m,
            size::LABEL,
            dim(color::TEXT_DIM),
        );
        let after_w = 110.0;
        let before_x = table.right() - space::M - after_w - 34.0;
        let name_room = before_x - 110.0 - (table.left() + 128.0);
        text(
            &clip,
            pos2(table.left() + 128.0, ry),
            Align2::LEFT_CENTER,
            &fit_label(p, name, name_room),
            size::LABEL,
            dim(color::TEXT),
        );
        value(
            &clip,
            pos2(before_x, ry),
            Align2::RIGHT_CENTER,
            &fit_label(p, &c.change.old_text, 100.0),
            size::VALUE,
            dim(color::TEXT_FAINT),
        );
        text(
            &clip,
            pos2(before_x + 18.0, ry),
            Align2::CENTER_CENTER,
            "→",
            size::BODY,
            dim(color::TEXT_FAINT),
        );
        value(
            &clip,
            pos2(table.right() - space::M, ry),
            Align2::RIGHT_CENTER,
            &fit_label(p, &c.change.new_text, after_w - 6.0),
            size::VALUE,
            if c.on { color::AI } else { color::TEXT_FAINT },
        );
    }
    // Wheel over the area, or drag of the bar.
    let max = (content_h - view.height()).max(0.0);
    let mut next = scroll;
    if max > 0.0 {
        if ui.rect_contains_pointer(view) {
            next -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        let track = Rect::from_min_max(
            pos2(x1 - bar_w + 3.0, view.top()),
            pos2(x1 - 3.0, view.bottom()),
        );
        let thumb_h = (track.height() * view.height() / content_h).max(24.0);
        let thumb = Rect::from_min_size(
            pos2(
                track.left(),
                track.top() + (track.height() - thumb_h) * (scroll / max),
            ),
            vec2(track.width(), thumb_h),
        );
        let drag = ui.interact(
            track,
            ui.id().with(("sonder-ai-scroll", e.id)),
            Sense::drag(),
        );
        next += drag.drag_delta().y * max / (track.height() - thumb_h).max(1.0);
        rounded(p, track, 2, color::WELL, color::WELL);
        rounded(
            p,
            thumb,
            2,
            if drag.hovered() || drag.dragged() {
                color::TEXT_DIM
            } else {
                color::TEXT_FAINT
            },
            color::BORDER,
        );
    }
    st.ai.scroll.1 = next.clamp(0.0, max);
    if (st.ai.scroll.1 - scroll).abs() > f32::EPSILON {
        ui.ctx().request_repaint();
    }
    let kept = e.changes.iter().filter(|c| c.on).count();
    value(
        p,
        pos2(x0, view.bottom() + 13.0),
        Align2::LEFT_CENTER,
        &if max > 0.0 {
            format!("{kept} of {} changes on · scroll for more", e.changes.len())
        } else {
            format!("{kept} of {} changes on", e.changes.len())
        },
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );

    let by = r.bottom() - 17.0;
    let ab = Rect::from_min_size(pos2(x0, by - 17.0), vec2(170.0, 34.0));
    segmented(p, ab, &["Before", "After"], usize::from(!before), color::AI);
    let keep = Rect::from_min_size(pos2(x1 - 110.0, by - 17.0), vec2(110.0, 34.0));
    button(
        p,
        keep,
        &if kept == e.changes.len() {
            "Keep".to_owned()
        } else {
            format!("Keep {kept}")
        },
        true,
        color::AI,
    );
    let revert = Rect::from_min_size(
        pos2(keep.left() - space::S - 100.0, by - 17.0),
        vec2(100.0, 34.0),
    );
    button(p, revert, "Revert", false, color::AI);
    text(
        p,
        pos2(x0, by - 34.0),
        Align2::LEFT_CENTER,
        "Compare by ear, then keep or revert.",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    st.ai.rects.before_after = Some(ab);
    st.ai.rects.revert = Some(revert);
    st.ai.rects.keep = Some(keep);

    let id = ui.id().with(("sonder-ai", e.id));
    let mut action = toggled.map(AiAction::Toggle);
    let ab_resp = ui.interact(ab, id.with("ab"), Sense::click());
    if ab_resp.clicked()
        && let Some(pos) = ab_resp.interact_pointer_pos()
    {
        action = Some(AiAction::Before(pos.x < ab.center().x));
    }
    if ui
        .interact(revert, id.with("revert"), Sense::click())
        .clicked()
    {
        action = Some(AiAction::Revert);
    }
    if ui.interact(keep, id.with("keep"), Sense::click()).clicked() {
        action = Some(AiAction::Keep);
    }
    if let Some(a) = action {
        act(link, params, st, e, a);
    }
}
