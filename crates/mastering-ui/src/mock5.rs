//! Design mock of the phase 5 editor (ADR 0007, É6): the "AI" section
//! (an MCP agent driving this instance) and the reference panel.
//!
//! Same window and areas as the shipped editor. Two new header buttons,
//! `AI` and `REF`, open their panel in the editor area in place of a
//! module (the chain stays visible, no card selected). Fixed, made-up
//! data, for Vincent's review before É7 and É8.
//!
//! The agent's changes are applied at once, so they can be heard; the
//! user keeps or reverts them, and compares with the settings before
//! (A/B). Agent control is off by default (ADR 0007 §4.1).

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::mock::MockLayout;
use crate::mock4::{chain, freq_grid, meters, spectrum};
use crate::paint::*;
use crate::scale::{self, GraphMap};
use crate::theme::{color, label_font, radius, size, space};

pub use crate::mock::{MOCK_H as MOCK5_H, MOCK_W as MOCK5_W};

/// Accent of the AI section: soft mint, distinct from the modules.
pub const AI: Color32 = Color32::from_rgb(0x5E, 0xE6, 0xB8);
/// Accent of the reference: warm white, drawn over the live colours.
pub const REF: Color32 = Color32::from_rgb(0xF2, 0xE6, 0xCF);

/// What the editor area shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mock5Page {
    /// Agent control off (the default): what it is, how to turn it on.
    AiOff,
    /// A proposal being heard, its reasons, the history.
    AiProposal,
    /// A reference loaded and compared with the live signal.
    Reference,
}

impl Mock5Page {
    pub const ALL: [Self; 3] = [Self::AiOff, Self::AiProposal, Self::Reference];

    /// File-name friendly name.
    #[must_use]
    pub fn slug(self) -> &'static str {
        match self {
            Self::AiOff => "ai-off",
            Self::AiProposal => "ai-proposal",
            Self::Reference => "reference",
        }
    }
}

/// Draw the whole mock into `ui`, which should be `MOCK_W × MOCK_H`
/// points (or the same size scaled by `zoom`, shown in the header).
pub fn draw_mock5(ui: &mut egui::Ui, page: Mock5Page, zoom: f32) {
    let full = ui.max_rect();
    let p = ui.painter().clone();
    gradient_v(&p, full, color::BG, Color32::from_rgb(0x07, 0x0B, 0x11));
    let l = MockLayout::new(full);
    header(&p, l.header, zoom, page);
    chain(&p, l.chain, None);
    panel(&p, l.editor);
    match page {
        Mock5Page::AiOff => ai_off(&p, l.editor),
        Mock5Page::AiProposal => ai_proposal(&p, l.editor),
        Mock5Page::Reference => reference(&p, l.editor),
    }
    meters(&p, l.meters);
}

fn header(p: &Painter, r: Rect, zoom: f32, page: Mock5Page) {
    let y = r.center().y;
    let w = spaced(
        p,
        pos2(r.left() + space::XL, y),
        "SONDER",
        22.0,
        7.0,
        color::TEXT,
    );
    text(
        p,
        pos2(w.right() + space::L, y + 1.0),
        Align2::LEFT_CENTER,
        "DuckDSP",
        size::BODY,
        color::TEXT_FAINT,
    );
    let h = 34.0;
    let zoom_r = Rect::from_min_size(
        pos2(r.right() - space::XL - 84.0, y - h / 2.0),
        vec2(84.0, h),
    );
    rounded(p, zoom_r, radius::CONTROL, color::RAISED, color::BORDER);
    text(
        p,
        pos2(zoom_r.left() + space::M, y),
        Align2::LEFT_CENTER,
        &format!("{:.0} %", zoom * 100.0),
        size::BODY,
        color::TEXT,
    );
    chevron(p, pos2(zoom_r.right() - space::M - 4.0, y), color::TEXT_DIM);
    let bypass = Rect::from_min_size(
        pos2(zoom_r.left() - space::S - 86.0, y - h / 2.0),
        vec2(86.0, h),
    );
    pill(p, bypass, "Bypass", false, color::METER_OVER);

    // The two new sections, left of Bypass, set apart by a rule.
    let rule_x = bypass.left() - space::L;
    p.line_segment(
        [pos2(rule_x, y - 14.0), pos2(rule_x, y + 14.0)],
        Stroke::new(1.0_f32, color::GRID_STRONG),
    );
    let refb = Rect::from_min_size(pos2(rule_x - space::L - 70.0, y - h / 2.0), vec2(70.0, h));
    pill(p, refb, "REF", page == Mock5Page::Reference, REF);
    let ai = Rect::from_min_size(
        pos2(refb.left() - space::S - 70.0, y - h / 2.0),
        vec2(70.0, h),
    );
    let ai_on = page != Mock5Page::Reference;
    pill(p, ai, "   AI", ai_on, AI);
    // Status dot in the button: lit while an agent is connected.
    let dot = pos2(ai.left() + 17.0, y);
    if page == Mock5Page::AiProposal {
        glow(p, dot, 3.5, AI);
        p.circle_filled(dot, 3.5, AI);
    } else {
        p.circle_stroke(dot, 3.5, Stroke::new(1.2_f32, color::TEXT_FAINT));
    }
    // A proposal waiting: small badge on the corner.
    if page == Mock5Page::Reference {
        let b = ai.right_top() + vec2(-3.0, 3.0);
        p.circle_filled(b, 7.5, AI);
        text(p, b, Align2::CENTER_CENTER, "1", 11.0, color::BG);
    }
}

/// Paragraph wrapped to `width`; returns its rect.
fn paragraph(p: &Painter, pos: Pos2, width: f32, s: &str, size: f32, c: Color32) -> Rect {
    let font = FontId::new(size, label_font(size).family);
    let mut job = egui::text::LayoutJob::simple(s.to_owned(), font, c, width);
    job.wrap.max_width = width;
    let g = p.layout_job(job);
    let r = Rect::from_min_size(pos, g.size());
    p.galley(pos, g, c);
    r
}

/// Check box with its label.
fn checkbox(p: &Painter, pos: Pos2, label: &str, on: bool, accent: Color32) -> Rect {
    let b = Rect::from_center_size(pos + vec2(9.0, 0.0), vec2(18.0, 18.0));
    if on {
        rounded(p, b, 4, accent, accent);
        p.add(Shape::line(
            vec![
                b.center() + vec2(-4.5, 0.0),
                b.center() + vec2(-1.2, 3.5),
                b.center() + vec2(4.8, -3.8),
            ],
            Stroke::new(2.0_f32, color::BG),
        ));
    } else {
        rounded(p, b, 4, color::WELL, color::TEXT_FAINT);
    }
    let t = text(
        p,
        pos2(b.right() + space::S, pos.y),
        Align2::LEFT_CENTER,
        label,
        size::BODY,
        color::TEXT,
    );
    b.union(t)
}

/// Button: `primary` filled in the accent.
fn button(p: &Painter, r: Rect, label: &str, primary: bool, accent: Color32) {
    if primary {
        rounded(p, r, radius::CONTROL, accent.gamma_multiply(0.9), accent);
        text(
            p,
            r.center(),
            Align2::CENTER_CENTER,
            label,
            size::BODY,
            color::BG,
        );
    } else {
        rounded(p, r, radius::CONTROL, color::RAISED, color::BORDER);
        text(
            p,
            r.center(),
            Align2::CENTER_CENTER,
            label,
            size::BODY,
            color::TEXT,
        );
    }
}

/// Small caps section label.
fn section(p: &Painter, pos: Pos2, s: &str) {
    text(p, pos, Align2::LEFT_CENTER, s, size::LABEL, color::TEXT_DIM);
}

/// Right column of the AI panel: control, connection, history.
fn ai_side(p: &Painter, r: Rect, on: bool) {
    let x0 = r.left();
    let x1 = r.right();
    let mut y = r.top();
    section(p, pos2(x0, y), "CONTROL");
    y += 30.0;
    checkbox(p, pos2(x0, y), "Agent control", on, AI);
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
    section(p, pos2(x0, y), "CONNECTION");
    y += 28.0;
    let dot = pos2(x0 + 5.0, y);
    if on {
        glow(p, dot, 4.0, AI);
        p.circle_filled(dot, 4.0, AI);
    } else {
        p.circle_stroke(dot, 4.0, Stroke::new(1.2_f32, color::TEXT_FAINT));
    }
    text(
        p,
        pos2(x0 + 18.0, y),
        Align2::LEFT_CENTER,
        if on { "Claude Code" } else { "No agent" },
        size::BODY,
        color::TEXT,
    );
    y += 22.0;
    value(
        p,
        pos2(x0 + 18.0, y),
        Align2::LEFT_CENTER,
        if on {
            "sonder-mcp 0.5 · 2 min"
        } else {
            "waiting on the bridge"
        },
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    y += 30.0;
    p.line_segment(
        [pos2(x0, y), pos2(x1, y)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    y += 24.0;
    section(p, pos2(x0, y), "HISTORY");
    if !on {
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
    // Newest first: author, what, outcome.
    let rows = [
        ("AI", "#3  Low end, ceiling", "trying", AI),
        ("AI", "#2  Glue: comp 2:1", "kept", color::TEXT_DIM),
        ("You", "Limiter gain +1.0", "", color::TEXT_DIM),
        ("AI", "#1  Tame 3 kHz", "reverted", color::TEXT_FAINT),
    ];
    for (i, (who, what, out, c)) in rows.iter().enumerate() {
        let ry = y + 30.0 + i as f32 * 30.0;
        let chip = Rect::from_min_size(pos2(x0, ry - 9.0), vec2(30.0, 18.0));
        let ai = *who == "AI";
        rounded(
            p,
            chip,
            4,
            if ai {
                AI.gamma_multiply(0.18)
            } else {
                color::RAISED
            },
            if ai {
                AI.gamma_multiply(0.6)
            } else {
                color::BORDER
            },
        );
        text(
            p,
            chip.center(),
            Align2::CENTER_CENTER,
            who,
            11.0,
            if ai { AI } else { color::TEXT_DIM },
        );
        text(
            p,
            pos2(chip.right() + space::S, ry),
            Align2::LEFT_CENTER,
            what,
            size::LABEL,
            if i == 0 { color::TEXT } else { color::TEXT_DIM },
        );
        text(
            p,
            pos2(x1, ry),
            Align2::RIGHT_CENTER,
            out,
            size::CAPTION - 1.5,
            *c,
        );
    }
}

fn ai_title(p: &Painter, r: Rect) -> f32 {
    editor_title(p, r, "INTELLIGENT MASTERING", AI)
}

fn ai_off(p: &Painter, r: Rect) {
    let ty = ai_title(p, r);
    let side_w = 236.0;
    let side = Rect::from_min_max(
        pos2(r.right() - space::L - side_w, ty + 34.0),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    p.line_segment(
        [
            pos2(side.left() - space::L, ty + 26.0),
            pos2(side.left() - space::L, r.bottom() - space::L),
        ],
        Stroke::new(1.0_f32, color::BORDER),
    );
    ai_side(p, side, false);

    let main = Rect::from_min_max(
        pos2(r.left() + space::XL + 8.0, ty + 60.0),
        pos2(side.left() - space::XL - space::L, r.bottom() - space::L),
    );
    // Emblem: two linked nodes, the agent and Sonder.
    let c = pos2(main.center().x, main.top() + 60.0);
    for (dx, col) in [(-34.0, color::TEXT_FAINT), (34.0, AI)] {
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
    text(p, c + vec2(34.0, 0.0), Align2::CENTER_CENTER, "S", 18.0, AI);
    text(
        p,
        pos2(main.center().x, c.y + 58.0),
        Align2::CENTER_CENTER,
        "Let an AI agent master with you",
        size::TITLE,
        color::TEXT,
    );
    let pw = 420.0;
    paragraph(
        p,
        pos2(main.center().x - pw / 2.0, c.y + 84.0),
        pw,
        "An MCP agent (Claude Code, or any MCP client running sonder-mcp) \
         listens to this instance, measures it and proposes settings. Each \
         proposal is applied so you can hear it, with its reasons: keep it \
         (all changes or some), revert it, or compare A/B with your settings.",
        size::BODY,
        color::TEXT_DIM,
    );
    let b = Rect::from_center_size(pos2(main.center().x, c.y + 200.0), vec2(200.0, 36.0));
    button(p, b, "Allow agent control", true, AI);
    text(
        p,
        pos2(main.center().x, b.bottom() + 22.0),
        Align2::CENTER_CENTER,
        "Setup: docs/mcp-install.md",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
}

fn ai_proposal(p: &Painter, r: Rect) {
    let ty = ai_title(p, r);
    let side_w = 236.0;
    let side = Rect::from_min_max(
        pos2(r.right() - space::L - side_w, ty + 34.0),
        pos2(r.right() - space::L, r.bottom() - space::L),
    );
    p.line_segment(
        [
            pos2(side.left() - space::L, ty + 26.0),
            pos2(side.left() - space::L, r.bottom() - space::L),
        ],
        Stroke::new(1.0_f32, color::BORDER),
    );
    ai_side(p, side, true);

    let x0 = r.left() + space::L;
    let x1 = side.left() - space::L * 2.0;
    // Proposal header: number, author, age; status chip.
    let mut y = ty + 40.0;
    text(
        p,
        pos2(x0, y),
        Align2::LEFT_CENTER,
        "Proposal 3",
        size::TITLE - 2.0,
        color::TEXT,
    );
    value(
        p,
        pos2(x0 + 112.0, y + 1.0),
        Align2::LEFT_CENTER,
        "Claude Code · 12 s ago",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    let chip = Rect::from_min_size(pos2(x1 - 108.0, y - 11.0), vec2(108.0, 22.0));
    rounded(p, chip, 11, AI.gamma_multiply(0.16), AI.gamma_multiply(0.7));
    glow(p, pos2(chip.left() + 13.0, y), 3.0, AI);
    p.circle_filled(pos2(chip.left() + 13.0, y), 3.0, AI);
    text(
        p,
        pos2(chip.left() + 24.0, y),
        Align2::LEFT_CENTER,
        "Listening",
        size::LABEL,
        AI,
    );

    // Reasons, as the agent wrote them (rationale is required).
    y += 22.0;
    let rr = paragraph(
        p,
        pos2(x0, y),
        x1 - x0,
        "The low end is 3 dB above the reference below 80 Hz and the limiter \
         works hard on the kick (GR peaks at 4 dB). A gentle low shelf cut \
         and a slightly lower ceiling keep the punch with fewer overs; \
         loudness stays at -9.8 LUFS.",
        size::BODY,
        color::TEXT_DIM,
    );
    y = rr.bottom() + space::L;

    // The changes: module, parameter, before → after.
    let rows = [
        (color::EQ, "EQ", "Band 1 gain", "0.0 dB", "-2.0 dB"),
        (color::EQ, "EQ", "Band 1 frequency", "60 Hz", "75 Hz"),
        (color::COMP, "COMP", "Attack", "30 ms", "45 ms"),
        (
            color::LIMITER,
            "LIMITER",
            "Ceiling",
            "-1.0 dBTP",
            "-1.2 dBTP",
        ),
    ];
    let table = Rect::from_min_max(pos2(x0, y), pos2(x1, y + 30.0 * rows.len() as f32 + 8.0));
    well(p, table);
    for (i, (c, m, name, before, after)) in rows.iter().enumerate() {
        let ry = table.top() + 19.0 + i as f32 * 30.0;
        if i > 0 {
            p.line_segment(
                [
                    pos2(table.left() + space::M, ry - 15.0),
                    pos2(table.right() - space::M, ry - 15.0),
                ],
                Stroke::new(1.0_f32, color::GRID),
            );
        }
        // Each change can be left out: unticked, it is heard and kept
        // without it.
        let on = i != 2;
        let dim = |c: Color32| if on { c } else { c.gamma_multiply(0.45) };
        checkbox(p, pos2(table.left() + space::M, ry), "", on, AI);
        p.circle_filled(pos2(table.left() + 46.0, ry), 4.0, dim(*c));
        text(
            p,
            pos2(table.left() + 58.0, ry),
            Align2::LEFT_CENTER,
            m,
            size::LABEL,
            dim(color::TEXT_DIM),
        );
        text(
            p,
            pos2(table.left() + 128.0, ry),
            Align2::LEFT_CENTER,
            name,
            size::LABEL,
            dim(color::TEXT),
        );
        value(
            p,
            pos2(table.right() - 150.0, ry),
            Align2::RIGHT_CENTER,
            before,
            size::VALUE,
            dim(color::TEXT_FAINT),
        );
        text(
            p,
            pos2(table.right() - 132.0, ry),
            Align2::CENTER_CENTER,
            "→",
            size::BODY,
            dim(color::TEXT_FAINT),
        );
        value(
            p,
            pos2(table.right() - space::M, ry),
            Align2::RIGHT_CENTER,
            after,
            size::VALUE,
            if on { AI } else { color::TEXT_FAINT },
        );
    }
    value(
        p,
        pos2(table.left(), table.bottom() + 14.0),
        Align2::LEFT_CENTER,
        "3 of 4 changes on",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );

    // Actions: A/B, revert, keep.
    let by = r.bottom() - space::L - 20.0;
    let ab = Rect::from_min_size(pos2(x0, by - 17.0), vec2(170.0, 34.0));
    segmented(p, ab, &["Before", "After"], 1, AI);
    let keep = Rect::from_min_size(pos2(x1 - 110.0, by - 17.0), vec2(110.0, 34.0));
    button(p, keep, "Keep 3", true, AI);
    let revert = Rect::from_min_size(
        pos2(keep.left() - space::S - 100.0, by - 17.0),
        vec2(100.0, 34.0),
    );
    button(p, revert, "Revert", false, AI);
    text(
        p,
        pos2(x0, by - 34.0),
        Align2::LEFT_CENTER,
        "Compare by ear: same loudness, the agent matched it.",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
}

/// Made-up reference tilt against the live mix: brighter, less low end.
fn ref_tilt(f: f64) -> f64 {
    let o = (f / 1_000.0).log2();
    -2.5 * (-(f / 70.0).log2().max(0.0)).exp() + 0.9 * o.clamp(-3.0, 4.0) - 1.0
}

fn reference(p: &Painter, r: Rect) {
    let ty = editor_title(p, r, "REFERENCE", REF);
    // File, then listening controls.
    let right = pos2(r.right() - space::L, ty);
    let listen = Rect::from_min_size(pos2(right.x - 128.0, ty - 15.0), vec2(128.0, 30.0));
    segmented(p, listen, &["Mix", "Ref"], 0, REF);
    text(
        p,
        pos2(listen.left() - space::S, ty),
        Align2::RIGHT_CENTER,
        "Listen",
        size::LABEL,
        color::TEXT_FAINT,
    );
    let file = dropdown(
        p,
        pos2(listen.left() - 64.0, ty),
        Some("File"),
        "Night Drive (master).wav",
    );
    value(
        p,
        pos2(file.left() - space::M, ty),
        Align2::RIGHT_CENTER,
        "3:42 · 48 kHz",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );

    // Spectra: live (filled) and reference (line), level-matched.
    let side_w = 210.0;
    let graph = Rect::from_min_max(
        pos2(r.left() + space::L + 38.0, ty + 34.0),
        pos2(
            r.right() - space::L * 2.0 - side_w,
            r.bottom() - space::L - 128.0,
        ),
    );
    well(p, graph);
    let inner = graph.shrink(1.0);
    let map = GraphMap { rect: inner };
    let db_y = |db: f64| inner.bottom() - ((db + 120.0) / 100.0) as f32 * inner.height();
    let gains: Vec<(f64, f32)> = [-30.0, -50.0, -70.0, -90.0]
        .iter()
        .map(|&g| (g, db_y(g)))
        .collect();
    freq_grid(p, graph, &map, &gains, "");
    spectrum(p, &map, |_| 0.0, color::EQ);
    let clip = p.with_clip_rect(inner);
    let n = 300;
    let ref_pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let f = scale::unit_to_freq(f64::from(i) / f64::from(n));
            let db = crate::mock::mock_spectrum_db(f) + ref_tilt(f);
            pos2(map.x(f), db_y(db))
        })
        .collect();
    glowing_line(&clip, ref_pts, 1.6, REF);
    // Legend.
    let lx = inner.right() - 150.0;
    let ly = inner.top() + 16.0;
    p.rect_filled(
        Rect::from_center_size(pos2(lx, ly), vec2(14.0, 3.0)),
        1.0,
        color::EQ.gamma_multiply(0.7),
    );
    text(
        p,
        pos2(lx + 12.0, ly),
        Align2::LEFT_CENTER,
        "Mix",
        size::CAPTION - 1.0,
        color::TEXT_DIM,
    );
    p.rect_filled(
        Rect::from_center_size(pos2(lx + 62.0, ly), vec2(14.0, 3.0)),
        1.0,
        REF,
    );
    text(
        p,
        pos2(lx + 74.0, ly),
        Align2::LEFT_CENTER,
        "Reference",
        size::CAPTION - 1.0,
        color::TEXT_DIM,
    );

    // Difference per band, mix minus reference.
    let bands = [
        ("Sub", 2.8_f64),
        ("Low", 1.6),
        ("Low mid", 0.4),
        ("High mid", -1.1),
        ("High", -2.3),
    ];
    let br = Rect::from_min_max(
        pos2(graph.left(), graph.bottom() + 36.0),
        pos2(graph.right(), r.bottom() - space::L),
    );
    text(
        p,
        pos2(br.left() - 38.0, br.top() + 2.0),
        Align2::LEFT_CENTER,
        "MIX − REFERENCE",
        size::LABEL,
        color::TEXT_DIM,
    );
    let bw = br.width() / bands.len() as f32;
    let zero = br.top() + 52.0;
    for (i, (name, d)) in bands.iter().enumerate() {
        let cx = br.left() + bw * (i as f32 + 0.5);
        let h = (*d as f32) * 9.0;
        let bar = Rect::from_min_max(
            pos2(cx - 22.0, zero.min(zero - h)),
            pos2(cx + 22.0, zero.max(zero - h)),
        );
        let c = if d.abs() > 2.0 {
            color::METER_HOT
        } else {
            REF.gamma_multiply(0.7)
        };
        p.rect_filled(bar, 3.0, c.gamma_multiply(0.75));
        value(
            p,
            pos2(cx + 30.0, zero - h),
            Align2::LEFT_CENTER,
            &format!("{d:+.1}"),
            size::CAPTION - 1.5,
            color::TEXT_DIM,
        );
        text(
            p,
            pos2(cx, br.bottom() - 8.0),
            Align2::CENTER_CENTER,
            name,
            size::CAPTION - 1.0,
            color::TEXT_FAINT,
        );
    }
    p.line_segment(
        [pos2(br.left(), zero), pos2(br.right(), zero)],
        Stroke::new(1.0_f32, color::GRID_STRONG),
    );

    // Side: the figures side by side.
    let sx0 = r.right() - space::L - side_w;
    let sx1 = r.right() - space::L;
    let mut y = ty + 48.0;
    text(
        p,
        pos2(sx0 + 92.0, y),
        Align2::RIGHT_CENTER,
        "",
        size::LABEL,
        color::TEXT_DIM,
    );
    text(
        p,
        pos2(sx1 - 64.0, y),
        Align2::RIGHT_CENTER,
        "MIX",
        size::LABEL,
        color::TEXT_DIM,
    );
    text(
        p,
        pos2(sx1, y),
        Align2::RIGHT_CENTER,
        "REF",
        size::LABEL,
        REF,
    );
    let rows = [
        ("LUFS I", "-9.8", "-8.9"),
        ("LUFS S max", "-8.1", "-7.6"),
        ("Range LU", "5.2", "4.1"),
        ("True peak", "-1.0", "-0.3"),
        ("PLR dB", "8.8", "8.6"),
        ("Width %", "64", "71"),
        ("Correlation", "+0.64", "+0.52"),
    ];
    for (l, m, rf) in rows {
        y += 30.0;
        text(
            p,
            pos2(sx0, y),
            Align2::LEFT_CENTER,
            l,
            size::LABEL,
            color::TEXT,
        );
        value(
            p,
            pos2(sx1 - 64.0, y),
            Align2::RIGHT_CENTER,
            m,
            size::VALUE,
            color::TEXT_DIM,
        );
        value(p, pos2(sx1, y), Align2::RIGHT_CENTER, rf, size::VALUE, REF);
    }
    y += 26.0;
    p.line_segment(
        [pos2(sx0, y), pos2(sx1, y)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    y += 28.0;
    checkbox(p, pos2(sx0, y), "Level-matched", true, REF);
    paragraph(
        p,
        pos2(sx0 + 26.0, y + 14.0),
        sx1 - sx0 - 26.0,
        "The reference plays 0.9 dB lower, at the loudness of the mix.",
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    let send = Rect::from_min_size(
        pos2(sx0, r.bottom() - space::L - 34.0),
        vec2(sx1 - sx0, 34.0),
    );
    button(p, send, "Share with the agent", false, REF);
}
