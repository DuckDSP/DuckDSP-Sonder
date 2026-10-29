//! Reference panel (ADR 0007 É8, mock of É6): a reference track loaded
//! beside the live mix. Long-term spectra set at equal loudness, the
//! difference per band, the figures side by side, and listening to the
//! reference instead of the mix, at the mix's loudness. The panel can
//! share the reference with the agent connected over the bridge.
//!
//! Loading (a file dialog, decoding, rate conversion, measurement) and
//! playing belong to the plugin, behind [`ReferenceLink`].

use std::sync::Arc;

use egui::{Align2, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use crate::UiState;
use crate::analysis::AnalysisView;
use crate::paint::{
    button, checkbox, editor_title, fill_to, glowing_line, paragraph, rounded, segmented, text,
    value, well,
};
use crate::scale::{self, GraphMap};
use crate::theme::{color, radius, size, space};

/// A loaded reference, measured once at load.
#[derive(Debug, Clone, PartialEq)]
pub struct RefSummary {
    pub name: String,
    pub duration_s: f64,
    /// Rate of the file (played converted to the host's rate).
    pub file_rate: f64,
    pub integrated_lufs: Option<f64>,
    pub loudness_range_lu: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub plr_db: Option<f64>,
    pub correlation: Option<f64>,
    /// Long-term spectrum on the analyzer's points and scale
    /// (`mastering_analysis::spectrum::average_spectrum`).
    pub freqs: Vec<f32>,
    pub spectrum_db: Vec<f32>,
    /// Peak level (0 to 1) of equal slices of the track, for the timeline.
    pub overview: Vec<f32>,
}

/// Where loading stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefStatus {
    Idle,
    Loading(String),
    Failed(String),
}

/// The plugin's reference player, as the editor sees it.
pub trait ReferenceLink: Send + Sync {
    fn reference(&self) -> Option<Arc<RefSummary>>;
    fn status(&self) -> RefStatus;
    /// Asks the user for a WAV file (a system dialog) and loads it in the
    /// background.
    fn choose_file(&self);
    fn unload(&self);
    fn listening(&self) -> bool;
    /// Plays the reference instead of the mix (crossfaded).
    fn set_listening(&self, on: bool);
    /// Gain applied to the reference while it plays, dB.
    fn set_gain_db(&self, db: f32);
    /// Whether the agent connected over the bridge may read it.
    fn shared(&self) -> bool;
    fn set_shared(&self, on: bool);
    /// Where the reference plays, seconds.
    fn position_s(&self) -> f64;
    /// Moves the play position, seconds.
    fn seek_s(&self, s: f64);
    /// The passage played in a loop, seconds (`None`: the whole track).
    fn loop_s(&self) -> Option<(f64, f64)>;
    fn set_loop_s(&self, range: Option<(f64, f64)>);
}

/// Shared handle to a [`ReferenceLink`], kept in [`UiState`].
#[derive(Clone)]
pub struct ReferenceHandle(pub Arc<dyn ReferenceLink>);

impl std::fmt::Debug for ReferenceHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReferenceHandle")
    }
}

/// Controls of the panel in the last frame, for tests and tooling.
#[derive(Debug, Clone, Default)]
pub struct RefRects {
    pub load: Option<Rect>,
    pub unload: Option<Rect>,
    /// Mix / Ref selector.
    pub listen: Option<Rect>,
    pub matched: Option<Rect>,
    pub share: Option<Rect>,
    pub timeline: Option<Rect>,
}

/// Editor state of the panel.
#[derive(Debug, Clone)]
pub(crate) struct RefState {
    /// Play the reference at the mix's loudness (default) or as is.
    pub matched: bool,
    /// Where a drag on the timeline started, seconds.
    pub drag_from: Option<f64>,
    pub rects: RefRects,
}

impl Default for RefState {
    fn default() -> Self {
        Self {
            matched: true,
            drag_from: None,
            rects: RefRects::default(),
        }
    }
}

/// Bands of the difference row: name and edges, Hz.
pub const REF_BANDS: [(&str, f32, f32); 5] = [
    ("Sub", 20.0, 60.0),
    ("Low", 60.0, 250.0),
    ("Low mid", 250.0, 2_000.0),
    ("High mid", 2_000.0, 6_000.0),
    ("High", 6_000.0, 20_000.0),
];

/// Mix loudness to match: integrated once measured, short-term until.
fn mix_lufs(view: &AnalysisView<'_>) -> Option<f64> {
    let m = &view.meters;
    [m.integrated_lufs, m.short_term_lufs]
        .into_iter()
        .find(|v| v.is_finite())
        .map(f64::from)
}

/// Gain that brings the reference to the mix's loudness, dB (0 when
/// either is unknown or matching is off).
#[must_use]
pub fn match_gain_db(mix_lufs: Option<f64>, reference_lufs: Option<f64>, matched: bool) -> f32 {
    match (matched, mix_lufs, reference_lufs) {
        #[allow(clippy::cast_possible_truncation)]
        (true, Some(m), Some(r)) => ((m - r) as f32).clamp(-40.0, 40.0),
        _ => 0.0,
    }
}

/// `db` of a curve on `freqs`, read at `f` (linear between points).
fn at(freqs: &[f32], db: &[f32], f: f32) -> Option<f32> {
    let i = freqs.partition_point(|&x| x < f);
    match (i.checked_sub(1), freqs.get(i)) {
        (Some(a), Some(&fb)) => {
            let fa = freqs[a];
            let t = if fb > fa { (f - fa) / (fb - fa) } else { 0.0 };
            Some(db[a] + t * (db[i] - db[a]))
        }
        (None, Some(_)) => db.first().copied(),
        (Some(a), None) => (f <= freqs[a] * 1.01).then(|| db[a]),
        (None, None) => None,
    }
}

/// Mean power of a curve over `[lo, hi)`, dB.
fn band_db(freqs: &[f32], db: &[f32], lo: f32, hi: f32) -> Option<f32> {
    let (mut sum, mut n) = (0.0f64, 0u32);
    for (&f, &d) in freqs.iter().zip(db) {
        if f >= lo && f < hi {
            sum += 10f64.powf(f64::from(d) / 10.0);
            n += 1;
        }
    }
    #[allow(clippy::cast_possible_truncation)]
    (n > 0 && sum > 0.0).then(|| (10.0 * (sum / f64::from(n)).log10()) as f32)
}

/// Mix minus reference per [`REF_BANDS`], the reference shifted by
/// `ref_gain_db` (equal loudness).
#[must_use]
pub fn band_deltas(
    mix_freqs: &[f32],
    mix_db: &[f32],
    r: &RefSummary,
    ref_gain_db: f32,
) -> [Option<f32>; 5] {
    REF_BANDS.map(|(_, lo, hi)| {
        Some(
            band_db(mix_freqs, mix_db, lo, hi)?
                - band_db(&r.freqs, &r.spectrum_db, lo, hi)?
                - ref_gain_db,
        )
    })
}

/// Sets the reference's playing gain from the mix loudness; called every
/// frame, whether or not the panel shows.
pub(crate) fn follow_loudness(view: &AnalysisView<'_>, st: &UiState) {
    if let Some(link) = &st.reference {
        let r = link.0.reference();
        link.0.set_gain_db(match_gain_db(
            mix_lufs(view),
            r.and_then(|r| r.integrated_lufs),
            st.refp.matched,
        ));
    }
}

const SIDE_W: f32 = 210.0;

pub(crate) fn page(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    view: &AnalysisView<'_>,
    st: &mut UiState,
) {
    st.refp.rects = RefRects::default();
    let ty = editor_title(p, r, "REFERENCE", color::REF);
    let Some(link) = st.reference.clone() else {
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
    let id = ui.id().with("sonder-ref");
    let reference = link.reference();
    let status = link.status();

    // Title row: file, then listening.
    let right = r.right() - space::L;
    let listen = Rect::from_min_size(pos2(right - 128.0, ty - 15.0), vec2(128.0, 30.0));
    let listening = link.listening() && reference.is_some();
    let load = match &reference {
        Some(rf) => {
            segmented(
                p,
                listen,
                &["Mix", "Ref"],
                usize::from(listening),
                color::REF,
            );
            st.refp.rects.listen = Some(listen);
            let resp = ui.interact(listen, id.with("listen"), Sense::click());
            if resp.clicked()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                link.set_listening(pos.x > listen.center().x);
            }
            text(
                p,
                pos2(listen.left() - space::S, ty),
                Align2::RIGHT_CENTER,
                "Listen",
                size::LABEL,
                color::TEXT_FAINT,
            );
            let x = listen.left() - 64.0;
            let unload = Rect::from_min_size(pos2(x - 30.0, ty - 15.0), vec2(30.0, 30.0));
            rounded(p, unload, radius::CONTROL, color::RAISED, color::BORDER);
            text(
                p,
                unload.center(),
                Align2::CENTER_CENTER,
                "×",
                size::BODY,
                color::TEXT_DIM,
            );
            st.refp.rects.unload = Some(unload);
            if ui
                .interact(unload, id.with("unload"), Sense::click())
                .on_hover_text("Remove the reference")
                .clicked()
            {
                link.unload();
            }
            let name_w = 220.0;
            let load = Rect::from_min_size(
                pos2(unload.left() - space::S - name_w, ty - 15.0),
                vec2(name_w, 30.0),
            );
            rounded(p, load, radius::CONTROL, color::RAISED, color::BORDER);
            let label = crate::ai_view::fit_label(p, &rf.name, name_w - 2.0 * space::M);
            text(
                p,
                pos2(load.left() + space::M, ty),
                Align2::LEFT_CENTER,
                &label,
                size::LABEL,
                color::TEXT,
            );
            value(
                p,
                pos2(load.left() - space::M, ty),
                Align2::RIGHT_CENTER,
                &format!(
                    "{}:{:02} · {:.1} kHz",
                    (rf.duration_s / 60.0).floor(),
                    (rf.duration_s % 60.0).floor(),
                    rf.file_rate / 1000.0
                ),
                size::CAPTION - 1.0,
                color::TEXT_FAINT,
            );
            load
        }
        None => {
            let load = Rect::from_min_size(pos2(right - 160.0, ty - 16.0), vec2(160.0, 32.0));
            button(p, load, "Load a track…", true, color::REF);
            load
        }
    };
    st.refp.rects.load = Some(load);
    if ui
        .interact(load, id.with("load"), Sense::click())
        .on_hover_text("Choose a reference track (WAV, AIFF, FLAC, MP3, M4A)")
        .clicked()
        && !matches!(status, RefStatus::Loading(_))
    {
        link.choose_file();
    }

    let Some(rf) = reference else {
        empty(p, r, ty, &status);
        return;
    };
    let gain = match_gain_db(mix_lufs(view), rf.integrated_lufs, st.refp.matched);
    // A newer load running or failed, while this one stays.
    let note = match &status {
        RefStatus::Loading(name) => Some((format!("Loading {name}…"), color::TEXT_DIM)),
        RefStatus::Failed(e) => Some((format!("Could not load: {e}"), color::LIMITER)),
        RefStatus::Idle => None,
    };
    if let Some((note, c)) = note {
        let w = r.width() - 2.0 * space::L;
        let note = crate::ai_view::fit_label(p, &note, w);
        text(
            p,
            pos2(r.right() - space::L, ty + 22.0),
            Align2::RIGHT_CENTER,
            &note,
            size::CAPTION - 1.0,
            c,
        );
    }

    // Timeline: click to move, drag to loop a passage, double-click to
    // play the whole track again.
    let tl = Rect::from_min_max(
        pos2(r.left() + space::L + 38.0, ty + 36.0),
        pos2(r.right() - space::L * 2.0 - SIDE_W, ty + 76.0),
    );
    timeline(ui, p, tl, &rf, link, st);

    // Spectra: the mix averaged (filled), the reference (line), at
    // equal loudness.
    let graph = Rect::from_min_max(
        pos2(r.left() + space::L + 38.0, ty + 88.0),
        pos2(
            r.right() - space::L * 2.0 - SIDE_W,
            r.bottom() - space::L - 128.0,
        ),
    );
    well(p, graph);
    let inner = graph.shrink(1.0);
    let map = GraphMap { rect: inner };
    let db_y = |db: f32| inner.bottom() - (db + 120.0) / 100.0 * inner.height();
    let gains: Vec<(f64, f32)> = [-30.0, -50.0, -70.0, -90.0]
        .iter()
        .map(|&g: &f32| (f64::from(g), db_y(g)))
        .collect();
    crate::mock4::freq_grid(p, graph, &map, &gains, "");
    let clip = p.with_clip_rect(inner);
    let mix = view.spectrum.as_ref().filter(|s| !s.post_avg_db.is_empty());
    if let Some(s) = mix {
        let pts: Vec<Pos2> = s
            .freqs
            .iter()
            .zip(s.post_avg_db)
            .map(|(&f, &d)| pos2(map.x(f64::from(f)), db_y(d)))
            .collect();
        fill_to(
            &clip,
            &pts,
            inner.bottom(),
            color::EQ.gamma_multiply(0.18),
            color::EQ.gamma_multiply(0.02),
        );
        clip.add(Shape::line(
            pts,
            Stroke::new(1.0_f32, color::EQ.gamma_multiply(0.6)),
        ));
    }
    let n = 300;
    let ref_pts: Vec<Pos2> = (0..=n)
        .filter_map(|i| {
            let f = scale::unit_to_freq(f64::from(i) / f64::from(n));
            #[allow(clippy::cast_possible_truncation)]
            let d = at(&rf.freqs, &rf.spectrum_db, f as f32)?;
            Some(pos2(map.x(f), db_y(d + gain)))
        })
        .collect();
    glowing_line(&clip, ref_pts, 1.6, color::REF);
    legend(p, inner);

    // Difference per band.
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
    let deltas = mix.map_or([None; 5], |s| {
        band_deltas(s.freqs, s.post_avg_db, &rf, gain)
    });
    let bw = br.width() / REF_BANDS.len() as f32;
    let zero = br.top() + 52.0;
    for (i, ((name, ..), d)) in REF_BANDS.iter().zip(deltas).enumerate() {
        let cx = br.left() + bw * (i as f32 + 0.5);
        text(
            p,
            pos2(cx, br.bottom() - 8.0),
            Align2::CENTER_CENTER,
            name,
            size::CAPTION - 1.0,
            color::TEXT_FAINT,
        );
        let Some(d) = d else {
            value(
                p,
                pos2(cx, zero),
                Align2::CENTER_CENTER,
                "–",
                size::CAPTION,
                color::TEXT_FAINT,
            );
            continue;
        };
        let h = d.clamp(-4.5, 4.5) * 9.0;
        let bar = Rect::from_min_max(
            pos2(cx - 22.0, zero.min(zero - h)),
            pos2(cx + 22.0, zero.max(zero - h)),
        );
        let c = if d.abs() > 2.0 {
            color::METER_HOT
        } else {
            color::REF.gamma_multiply(0.7)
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
    }
    p.line_segment(
        [pos2(br.left(), zero), pos2(br.right(), zero)],
        Stroke::new(1.0_f32, color::GRID_STRONG),
    );

    side(ui, p, r, ty, view, &rf, gain, link, st);
}

fn legend(p: &Painter, inner: Rect) {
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
        color::REF,
    );
    text(
        p,
        pos2(lx + 74.0, ly),
        Align2::LEFT_CENTER,
        "Reference",
        size::CAPTION - 1.0,
        color::TEXT_DIM,
    );
}

fn timeline(
    ui: &mut egui::Ui,
    p: &Painter,
    tl: Rect,
    rf: &RefSummary,
    link: &dyn ReferenceLink,
    st: &mut UiState,
) {
    well(p, tl);
    st.refp.rects.timeline = Some(tl);
    let dur = rf.duration_s.max(1e-3);
    #[allow(clippy::cast_possible_truncation)]
    let x_of = |s: f64| tl.left() + (s / dur).clamp(0.0, 1.0) as f32 * tl.width();
    let s_of = |x: f32| f64::from(((x - tl.left()) / tl.width()).clamp(0.0, 1.0)) * dur;
    let looped = link.loop_s();
    if let Some((a, z)) = looped {
        let lr = Rect::from_x_y_ranges(x_of(a)..=x_of(z), tl.y_range());
        p.rect_filled(lr, 0.0, color::REF.gamma_multiply(0.14));
    }
    // Peak envelope, mirrored around the middle.
    let n = rf.overview.len();
    if n > 0 {
        let mid = tl.center().y;
        let half = tl.height() / 2.0 - 3.0;
        #[allow(clippy::cast_precision_loss)]
        let step = tl.width() / n as f32;
        for (i, &v) in rf.overview.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let x = tl.left() + (i as f32 + 0.5) * step;
            let h = (v * half).max(0.5);
            let inside = looped.is_none_or(|(a, z)| {
                let s = s_of(x);
                s >= a && s <= z
            });
            let c = if inside {
                color::REF.gamma_multiply(0.55)
            } else {
                color::REF.gamma_multiply(0.2)
            };
            p.line_segment(
                [pos2(x, mid - h), pos2(x, mid + h)],
                Stroke::new(step.max(1.0), c),
            );
        }
    }
    let px = x_of(link.position_s());
    p.line_segment(
        [pos2(px, tl.top() + 1.0), pos2(px, tl.bottom() - 1.0)],
        Stroke::new(1.5_f32, color::TEXT),
    );
    let label = |s: f64| format!("{}:{:02}", (s / 60.0).floor(), (s % 60.0).floor());
    let caption = match looped {
        Some((a, z)) => format!("Loop {} – {}", label(a), label(z)),
        None => "Click to move · drag to loop".to_owned(),
    };
    text(
        p,
        pos2(tl.left() - 38.0, tl.center().y),
        Align2::LEFT_CENTER,
        &label(link.position_s()),
        size::CAPTION - 1.0,
        color::TEXT_DIM,
    );
    text(
        p,
        pos2(tl.right() - 6.0, tl.top() + 9.0),
        Align2::RIGHT_CENTER,
        &caption,
        size::CAPTION - 2.0,
        color::TEXT_FAINT,
    );
    let resp = ui.interact(
        tl,
        ui.id().with("sonder-ref-timeline"),
        Sense::click_and_drag(),
    );
    if resp.double_clicked() {
        link.set_loop_s(None);
    } else if resp.drag_started() {
        st.refp.drag_from = resp.interact_pointer_pos().map(|p| s_of(p.x));
    } else if resp.dragged()
        && let (Some(a), Some(pos)) = (st.refp.drag_from, ui.ctx().pointer_latest_pos())
    {
        // The passage being chosen; set when the drag ends.
        let b = s_of(pos.x);
        let lr = Rect::from_x_y_ranges(x_of(a.min(b))..=x_of(a.max(b)), tl.y_range());
        p.rect_stroke(
            lr,
            0.0,
            Stroke::new(1.0_f32, color::REF),
            egui::StrokeKind::Inside,
        );
    } else if resp.drag_stopped() {
        if let (Some(a), Some(pos)) = (st.refp.drag_from.take(), ui.ctx().pointer_latest_pos()) {
            let b = s_of(pos.x);
            let (a, z) = if b < a { (b, a) } else { (a, b) };
            // A loop is at least half a second long.
            if z - a >= 0.5 {
                link.set_loop_s(Some((a, z)));
            }
        }
    } else if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        link.seek_s(s_of(pos.x));
    }
}

fn empty(p: &Painter, r: Rect, ty: f32, status: &RefStatus) {
    let cx = r.center().x;
    let y = ty + 150.0;
    let (title, body) = match status {
        RefStatus::Loading(name) => (
            format!("Loading {name}…"),
            "Decoding and measuring the track.".to_owned(),
        ),
        RefStatus::Failed(e) => ("Could not load the reference".to_owned(), e.clone()),
        RefStatus::Idle => (
            "No reference".to_owned(),
            "Load a finished master you like: its spectrum and figures show beside your \
             mix, at equal loudness, and you can listen to it in place of the mix. A reference \
             shows choices made on other music, not settings to copy."
                .to_owned(),
        ),
    };
    text(
        p,
        pos2(cx, y),
        Align2::CENTER_CENTER,
        &title,
        size::TITLE,
        color::TEXT,
    );
    let pw = 440.0_f32.min(r.width() - 2.0 * space::XL);
    paragraph(
        p,
        pos2(cx - pw / 2.0, y + 26.0),
        pw,
        &body,
        size::BODY,
        color::TEXT_DIM,
    );
}

#[allow(clippy::too_many_arguments)]
fn side(
    ui: &mut egui::Ui,
    p: &Painter,
    r: Rect,
    ty: f32,
    view: &AnalysisView<'_>,
    rf: &RefSummary,
    gain: f32,
    link: &dyn ReferenceLink,
    st: &mut UiState,
) {
    let sx0 = r.right() - space::L - SIDE_W;
    let sx1 = r.right() - space::L;
    let mut y = ty + 48.0;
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
        color::REF,
    );
    let m = &view.meters;
    let fin = |v: f32| v.is_finite().then_some(f64::from(v));
    let mix_i = fin(m.integrated_lufs);
    let mix_tp = fin(m.true_peak_max_db);
    let rows: [(&str, Option<f64>, Option<f64>, usize); 5] = [
        ("LUFS I", mix_i, rf.integrated_lufs, 1),
        (
            "Range LU",
            (m.loudness_range_lu > 0.0).then_some(f64::from(m.loudness_range_lu)),
            rf.loudness_range_lu,
            1,
        ),
        ("True peak", mix_tp, rf.true_peak_dbtp, 1),
        (
            "PLR dB",
            mix_tp.zip(mix_i).map(|(t, i)| t - i),
            rf.plr_db,
            1,
        ),
        ("Correlation", fin(m.correlation), rf.correlation, 2),
    ];
    let show = |v: Option<f64>, d: usize| v.map_or("–".to_owned(), |v| format!("{v:.d$}"));
    for (l, mx, rv, d) in rows {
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
            &show(mx, d),
            size::VALUE,
            color::TEXT_DIM,
        );
        value(
            p,
            pos2(sx1, y),
            Align2::RIGHT_CENTER,
            &show(rv, d),
            size::VALUE,
            color::REF,
        );
    }
    y += 26.0;
    p.line_segment(
        [pos2(sx0, y), pos2(sx1, y)],
        Stroke::new(1.0_f32, color::BORDER),
    );
    y += 28.0;
    let cb = checkbox(
        p,
        pos2(sx0, y),
        "Level-matched",
        st.refp.matched,
        color::REF,
    );
    st.refp.rects.matched = Some(cb);
    if ui
        .interact(cb, ui.id().with("sonder-ref-matched"), Sense::click())
        .clicked()
    {
        st.refp.matched = !st.refp.matched;
    }
    let note = if !st.refp.matched {
        "The reference plays at its own level.".to_owned()
    } else if gain.abs() < 0.05 {
        "The reference plays at the loudness of the mix.".to_owned()
    } else {
        format!(
            "The reference plays {:.1} dB {}, at the loudness of the mix.",
            gain.abs(),
            if gain < 0.0 { "lower" } else { "higher" }
        )
    };
    paragraph(
        p,
        pos2(sx0 + 26.0, y + 14.0),
        sx1 - sx0 - 26.0,
        &note,
        size::CAPTION - 1.0,
        color::TEXT_FAINT,
    );
    let share = Rect::from_min_size(
        pos2(sx0, r.bottom() - space::L - 34.0),
        vec2(sx1 - sx0, 34.0),
    );
    let shared = link.shared();
    crate::paint::pill(
        p,
        share,
        if shared {
            "Shared with the agent"
        } else {
            "Share with the agent"
        },
        shared,
        color::REF,
    );
    st.refp.rects.share = Some(share);
    if ui
        .interact(share, ui.id().with("sonder-ref-share"), Sense::click())
        .on_hover_text("Let the connected agent read this reference (live_get_reference)")
        .clicked()
    {
        link.set_shared(!shared);
    }
}
