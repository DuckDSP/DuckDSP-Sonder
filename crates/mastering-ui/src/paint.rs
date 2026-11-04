//! Painter helpers shared by the editor and the design mock: text,
//! surfaces, chips, knobs, plots. Pure drawing, no interaction.

use egui::{Align2, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::theme::{color, label_font, radius, size, space, value_font};
use egui::FontId;

pub(crate) fn text(p: &Painter, pos: Pos2, align: Align2, s: &str, size: f32, c: Color32) -> Rect {
    p.text(pos, align, s, label_font(size), c)
}

pub(crate) fn value(p: &Painter, pos: Pos2, align: Align2, s: &str, size: f32, c: Color32) -> Rect {
    p.text(pos, align, s, value_font(size), c)
}

/// Text with extra space between letters (titles, the wordmark).
pub(crate) fn spaced(p: &Painter, pos: Pos2, s: &str, size: f32, track: f32, c: Color32) -> Rect {
    let mut x = pos.x;
    let mut r = Rect::NOTHING;
    for ch in s.chars() {
        let g = p.text(pos2(x, pos.y), Align2::LEFT_CENTER, ch, label_font(size), c);
        r = r.union(g);
        x = g.right() + track;
    }
    r
}

/// Vertical gradient from `top` to `bottom`.
pub(crate) fn gradient_v(p: &Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(Shape::mesh(mesh));
}

pub(crate) fn rounded(p: &Painter, r: Rect, rad: u8, fill: Color32, border: Color32) {
    p.rect(
        r,
        CornerRadius::same(rad),
        fill,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
}

pub(crate) fn panel(p: &Painter, r: Rect) {
    rounded(p, r, radius::PANEL, color::PANEL, color::BORDER);
}

pub(crate) fn well(p: &Painter, r: Rect) {
    rounded(p, r, radius::CONTROL, color::WELL, color::GRID_STRONG);
}

/// Down chevron centred on `c`.
pub(crate) fn chevron(p: &Painter, c: Pos2, col: Color32) {
    p.add(Shape::line(
        vec![
            c + vec2(-4.0, -2.0),
            c + vec2(0.0, 2.0),
            c + vec2(4.0, -2.0),
        ],
        Stroke::new(1.4_f32, col),
    ));
}

/// Button-like box with centred text. `on` lights it in `accent`.
pub(crate) fn pill(p: &Painter, r: Rect, label: &str, on: bool, accent: Color32) {
    if on {
        rounded(
            p,
            r,
            radius::CONTROL,
            accent.gamma_multiply(0.20),
            accent.gamma_multiply(0.9),
        );
    } else {
        rounded(p, r, radius::CONTROL, color::RAISED, color::BORDER);
    }
    let fg = if on { accent } else { color::TEXT_DIM };
    text(p, r.center(), Align2::CENTER_CENTER, label, size::BODY, fg);
}

/// Drop-down chip ending at `right`: optional caption, value, chevron.
pub(crate) fn dropdown(p: &Painter, right: Pos2, caption: Option<&str>, val: &str) -> Rect {
    let font = label_font(size::LABEL);
    let cw = caption.map_or(0.0, |c| {
        p.layout_no_wrap(c.to_owned(), font.clone(), color::TEXT_FAINT)
            .size()
            .x
            + space::M
    });
    let vw = p.layout_no_wrap(val.to_owned(), font, color::TEXT).size().x;
    let w = space::M + cw + vw + space::S + 10.0 + space::M;
    let r = Rect::from_min_max(
        pos2(right.x - w, right.y - 15.0),
        pos2(right.x, right.y + 15.0),
    );
    rounded(p, r, radius::CONTROL, color::RAISED, color::BORDER);
    let mut x = r.left() + space::M;
    if let Some(c) = caption {
        x = text(
            p,
            pos2(x, r.center().y),
            Align2::LEFT_CENTER,
            c,
            size::LABEL,
            color::TEXT_FAINT,
        )
        .right()
            + space::M;
    }
    text(
        p,
        pos2(x, r.center().y),
        Align2::LEFT_CENTER,
        val,
        size::LABEL,
        color::TEXT,
    );
    chevron(
        p,
        pos2(r.right() - space::M - 4.0, r.center().y),
        color::TEXT_DIM,
    );
    r
}

/// The "…" menu button ending at `right`.
pub(crate) fn more(p: &Painter, right: Pos2) -> Rect {
    let r = Rect::from_min_max(
        pos2(right.x - 32.0, right.y - 15.0),
        pos2(right.x, right.y + 15.0),
    );
    rounded(p, r, radius::CONTROL, color::RAISED, color::BORDER);
    for k in -1..=1 {
        p.circle_filled(r.center() + vec2(k as f32 * 5.0, 0.0), 1.5, color::TEXT_DIM);
    }
    r
}

/// Segmented control: one lit segment among `labels`.
pub(crate) fn segmented(p: &Painter, r: Rect, labels: &[&str], lit: usize, accent: Color32) {
    rounded(p, r, radius::CONTROL, color::WELL, color::BORDER);
    let w = r.width() / labels.len() as f32;
    for (i, label) in labels.iter().enumerate() {
        let seg = Rect::from_min_size(pos2(r.left() + w * i as f32, r.top()), vec2(w, r.height()));
        if i == lit {
            rounded(
                p,
                seg.shrink(2.0),
                radius::CONTROL - 1,
                accent.gamma_multiply(0.22),
                accent.gamma_multiply(0.8),
            );
        }
        let c = if i == lit { accent } else { color::TEXT_DIM };
        text(p, seg.center(), Align2::CENTER_CENTER, label, size::BODY, c);
    }
}

/// Soft glow behind a coloured dot or node.
pub(crate) fn glow(p: &Painter, c: Pos2, r: f32, col: Color32) {
    for (k, a) in [(2.4, 0.06), (1.8, 0.10), (1.35, 0.16)] {
        p.circle_filled(c, r * k, col.gamma_multiply(a));
    }
}

/// Power dot: lit in `accent` when on.
pub(crate) fn power(p: &Painter, c: Pos2, on: bool, accent: Color32) {
    if on {
        p.circle_filled(c, 7.0, accent);
        p.circle_stroke(c, 7.0, Stroke::new(1.0_f32, Color32::from_white_alpha(60)));
    } else {
        p.circle_stroke(c, 6.5, Stroke::new(1.5_f32, color::TEXT_FAINT));
    }
}

/// Point on a knob arc: `t` in 0..1 over 270°, from the lower left.
pub(crate) fn arc_point(c: Pos2, r: f32, t: f32) -> Pos2 {
    let a = (135.0 + 270.0 * t).to_radians();
    c + vec2(a.cos(), a.sin()) * r
}

fn arc_shape(c: Pos2, r: f32, from: f32, to: f32, stroke: Stroke) -> Shape {
    let (from, to) = (from.min(to), from.max(to));
    let n = ((to - from) * 24.0).ceil().max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| arc_point(c, r, from + (to - from) * i as f32 / n as f32))
        .collect();
    Shape::line(pts, stroke)
}

/// Rotary control without its texts, in Knock's flat style: thin
/// neutral track, thin value arc, flat face with a subtle neutral
/// contour, pale pointer. A bipolar knob fills from the centre.
pub(crate) fn knob(p: &Painter, c: Pos2, r: f32, t: f32, bipolar: bool, accent: Color32) {
    for s in knob_shapes(c, r, t, bipolar, accent) {
        p.add(s);
    }
}

/// The shapes [`knob`] paints (no text).
pub(crate) fn knob_shapes(c: Pos2, r: f32, t: f32, bipolar: bool, accent: Color32) -> Vec<Shape> {
    let from = if bipolar { 0.5 } else { 0.0 };
    let body = r - 5.0;
    vec![
        arc_shape(c, r, 0.0, 1.0, Stroke::new(2.0_f32, color::GRID_STRONG)),
        arc_shape(c, r, from, t, Stroke::new(2.0_f32, accent)),
        Shape::circle_filled(c, body, color::RAISED),
        Shape::circle_stroke(c, body, Stroke::new(1.0_f32, color::BORDER)),
        Shape::line_segment(
            [arc_point(c, body * 0.45, t), arc_point(c, body * 0.85, t)],
            Stroke::new(1.5_f32, color::TEXT),
        ),
    ]
}

/// Knob with its label above and its value in a box below.
pub(crate) fn labelled_knob(
    p: &Painter,
    c: Pos2,
    label: &str,
    val: &str,
    t: f32,
    accent: Color32,
    box_w: f32,
) {
    text(
        p,
        c - vec2(0.0, 38.0),
        Align2::CENTER_CENTER,
        label,
        size::BODY,
        color::TEXT,
    );
    knob(p, c, 22.0, t, false, accent);
    value_box(p, c + vec2(0.0, 40.0), box_w, val);
}

/// A value in a recessed box.
pub(crate) fn value_box(p: &Painter, c: Pos2, w: f32, val: &str) -> Rect {
    let r = Rect::from_center_size(c, vec2(w, 26.0));
    rounded(p, r, radius::CONTROL, color::WELL, color::BORDER);
    value(
        p,
        r.center(),
        Align2::CENTER_CENTER,
        val,
        size::BODY,
        color::TEXT,
    );
    r
}

/// Horizontal dashed line.
pub(crate) fn dashed(p: &Painter, y: f32, x0: f32, x1: f32, stroke: Stroke) {
    p.extend(Shape::dashed_line(
        &[pos2(x0, y), pos2(x1, y)],
        stroke,
        5.0,
        4.0,
    ));
}

/// Title row of an editor: accent bar and the spaced name. Returns the
/// vertical centre of the row, for the controls on its right.
pub(crate) fn editor_title(p: &Painter, r: Rect, name: &str, accent: Color32) -> f32 {
    editor_title_rect(p, r, name, accent).center().y
}

/// [`editor_title`], returning the title's rectangle.
pub(crate) fn editor_title_rect(p: &Painter, r: Rect, name: &str, accent: Color32) -> Rect {
    let y = r.top() + 30.0;
    p.rect_filled(
        Rect::from_center_size(pos2(r.left() + space::L + 2.0, y), vec2(4.0, 22.0)),
        2.0,
        accent,
    );
    spaced(
        p,
        pos2(r.left() + space::L + 16.0, y),
        name,
        size::TITLE,
        1.6,
        color::TEXT,
    )
}

/// Area between a polyline and the line `y = base`, as vertical quads
/// with a gradient from `at_curve` to `at_base`.
pub(crate) fn fill_to(p: &Painter, pts: &[Pos2], base: f32, at_curve: Color32, at_base: Color32) {
    p.add(fill_shape(pts, base, at_curve, at_base));
}

/// The shape [`fill_to`] paints.
pub(crate) fn fill_shape(pts: &[Pos2], base: f32, at_curve: Color32, at_base: Color32) -> Shape {
    // Two vertices per point, shared by neighbouring quads.
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(2 * pts.len());
    mesh.reserve_triangles(2 * pts.len().saturating_sub(1));
    for (k, q) in pts.iter().enumerate() {
        mesh.colored_vertex(*q, at_curve);
        mesh.colored_vertex(pos2(q.x, base), at_base);
        if k > 0 {
            let i = 2 * k as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
        }
    }
    Shape::mesh(mesh)
}

/// A curve over a wide, faint stroke.
pub(crate) fn glowing_line(p: &Painter, pts: Vec<Pos2>, width: f32, c: Color32) {
    for s in glowing_shapes(pts, width, c) {
        p.add(s);
    }
}

/// The shapes [`glowing_line`] paints, widest first.
pub(crate) fn glowing_shapes(pts: Vec<Pos2>, width: f32, c: Color32) -> [Shape; 3] {
    [
        Shape::line(
            pts.clone(),
            Stroke::new(width * 4.0, c.gamma_multiply(0.08)),
        ),
        Shape::line(
            pts.clone(),
            Stroke::new(width * 2.2, c.gamma_multiply(0.16)),
        ),
        Shape::line(pts, Stroke::new(width, c)),
    ]
}

/// Plot of `db` in `lo..=hi` on the vertical axis of `r` (top = `hi`).
pub(crate) fn y_of(r: Rect, db: f32, lo: f32, hi: f32) -> f32 {
    r.bottom() - ((db - lo) / (hi - lo)).clamp(0.0, 1.0) * r.height()
}

/// Time axis under a 6-second history: "6 s", 5 … 0.
pub(crate) fn time_axis(p: &Painter, r: Rect, y: f32) {
    for k in 0..=6 {
        let x = r.left() + r.width() * k as f32 / 6.0;
        let (lab, a) = match k {
            0 => ("6 s".to_owned(), Align2::LEFT_CENTER),
            6 => ("0".to_owned(), Align2::RIGHT_CENTER),
            _ => ((6 - k).to_string(), Align2::CENTER_CENTER),
        };
        value(p, pos2(x, y), a, &lab, size::CAPTION, color::TEXT_FAINT);
    }
}

// --- Made-up program material ----------------------------------------------

pub(crate) const METER_FLOOR: f32 = -60.0;

/// Vertical level bar, `METER_FLOOR`..0 dBFS, with a peak-hold tick.
/// Colours are anchored to the dBFS scale, as in Knock: neutral under
/// −6 dBFS, amber from −6 to `red_at`, red from `red_at` (0 dBFS, or the
/// limiter's ceiling on the output meters).
pub(crate) fn meter_bar(p: &Painter, r: Rect, db: f32, hold: f32, red_at: f32) {
    let hot_from = (-6.0_f32).min(red_at);
    rounded(p, r, 3, color::WELL, color::BORDER);
    let inner = r.shrink(1.0);
    let y = |db: f32| y_of(inner, db, METER_FLOOR, 0.0);
    let zones = [
        (METER_FLOOR, hot_from, color::METER_OK),
        (hot_from, red_at, color::METER_HOT),
        (red_at, 0.0, color::METER_OVER),
    ];
    for (lo, hi, c) in zones {
        if db <= lo {
            break;
        }
        let seg = Rect::from_min_max(
            pos2(inner.left(), y(db.min(hi))),
            pos2(inner.right(), y(lo)),
        );
        p.rect_filled(seg, 0.0, c);
    }
    let hy = y(hold);
    let hc = if hold >= red_at {
        color::METER_OVER
    } else if hold > hot_from {
        color::METER_HOT
    } else {
        color::METER_OK
    };
    p.line_segment(
        [pos2(inner.left(), hy), pos2(inner.right(), hy)],
        Stroke::new(2.0_f32, hc),
    );
}

/// Paragraph wrapped to `width`; returns its rect.
pub(crate) fn paragraph(
    p: &Painter,
    pos: Pos2,
    width: f32,
    s: &str,
    size: f32,
    c: Color32,
) -> Rect {
    let font = FontId::new(size, label_font(size).family);
    let mut job = egui::text::LayoutJob::simple(s.to_owned(), font, c, width);
    job.wrap.max_width = width;
    let g = p.layout_job(job);
    let r = Rect::from_min_size(pos, g.size());
    p.galley(pos, g, c);
    r
}

/// Check box with its label.
pub(crate) fn checkbox(p: &Painter, pos: Pos2, label: &str, on: bool, accent: Color32) -> Rect {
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
pub(crate) fn button(p: &Painter, r: Rect, label: &str, primary: bool, accent: Color32) {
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

/// Undo (or, mirrored, redo) icon: a three-quarter arc with an arrow
/// head at its start, centred on `c`.
pub(crate) fn turn_arrow(p: &Painter, c: Pos2, redo: bool, stroke: Stroke) {
    let r = 6.0;
    let m = if redo { -1.0 } else { 1.0 };
    // From the top, around the right side, to the left.
    let pts: Vec<Pos2> = (0..=18)
        .map(|k| {
            let a = -std::f32::consts::FRAC_PI_2 + k as f32 / 18.0 * 1.5 * std::f32::consts::PI;
            pos2(c.x + m * r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    let start = pts[0];
    p.add(egui::Shape::line(pts, stroke));
    // Head at the start (top), pointing back the way the arc came.
    let tip = start;
    p.line_segment([tip, tip + vec2(m * 3.5, -3.0)], stroke);
    p.line_segment([tip, tip + vec2(m * 3.5, 3.0)], stroke);
}

/// History icon: a clock face, centred on `c`.
pub(crate) fn clock(p: &Painter, c: Pos2, stroke: Stroke) {
    p.circle_stroke(c, 6.5, stroke);
    p.line_segment([c, c + vec2(0.0, -4.0)], stroke);
    p.line_segment([c, c + vec2(3.0, 0.0)], stroke);
}
