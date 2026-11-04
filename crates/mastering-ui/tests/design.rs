//! Design mock and theme (ADR 0004, É9): the software renderer behind
//! the captures, the PNG output, contrast of the theme tokens, and the
//! captures themselves.
//!
//! `SONDER_WRITE_CAPTURES=1 cargo test -p mastering-ui --test design`
//! rewrites the captures in `docs/design/phase2/` and, for the phase 4
//! modules (É7), `docs/design/phase4/`.

mod support;

use std::cell::RefCell;

use egui::{Color32, Pos2, Rect, pos2, vec2};
use mastering_protocol::{
    CompField, DynEqField, DynEqType, EngineState, EqChannel, EqField, ExciterField, FilterType,
    ImagerField, LimiterField, MbField, ParamId,
};
use mastering_ui::mock::{MOCK_H, MOCK_W, MockLayout, MockPage, draw_mock};
use mastering_ui::mock4::{MOCK4_H, MOCK4_W, Mock4Page, draw_mock4};
use mastering_ui::theme::{self, color};
use mastering_ui::{AnalysisView, BASE_H, BASE_W, Page, ParamAccess, UiState};
use support::raster::{self, Canvas};

const ZOOMS: [f32; 3] = [0.75, 1.0, 2.0];

fn themed_ctx() -> egui::Context {
    let ctx = egui::Context::default();
    theme::apply(&ctx, truce_font::JETBRAINS_MONO);
    ctx
}

fn capture(page: MockPage, zoom: f32) -> Canvas {
    raster::render(&themed_ctx(), MOCK_W, MOCK_H, zoom, 2, color::BG, |ui| {
        draw_mock(ui, page, zoom);
    })
}

/// Paint with a bare painter on a 100 × 100 point screen.
fn paint(zoom: f32, f: impl Fn(&egui::Painter)) -> Canvas {
    raster::render(&themed_ctx(), 100.0, 100.0, zoom, 2, Color32::BLACK, |ui| {
        f(ui.painter());
    })
}

fn close(a: Color32, b: Color32, tol: u8) -> bool {
    a.to_array()
        .iter()
        .zip(b.to_array())
        .all(|(x, y)| x.abs_diff(y) <= tol)
}

#[test]
fn renderer_fills_rectangles_exactly() {
    let c = paint(2.0, |p| {
        p.rect_filled(
            Rect::from_min_max(pos2(10.0, 20.0), pos2(30.0, 25.0)),
            0.0,
            Color32::RED,
        );
    });
    assert_eq!((c.width, c.height), (200, 200));
    // Inside, in pixels (×2), away from the feathered edge.
    assert!(close(c.get(30, 45), Color32::RED, 0));
    assert!(close(c.get(58, 48), Color32::RED, 0));
    // Outside.
    assert!(close(c.get(30, 60), Color32::BLACK, 0));
    assert!(close(c.get(70, 45), Color32::BLACK, 0));
}

#[test]
fn renderer_covers_a_circle_by_its_area() {
    let r = 20.0;
    let c = paint(1.0, |p| {
        p.circle_filled(pos2(50.0, 50.0), r, Color32::WHITE);
    });
    // Coverage summed over the anti-aliased edge.
    let cover: f32 = c.pixels.iter().map(|px| f32::from(px[1]) / 255.0).sum();
    let area = std::f32::consts::PI * r * r;
    assert!(
        (cover / area - 1.0).abs() < 0.02,
        "coverage {cover:.1} for an area of {area:.1}"
    );
}

#[test]
fn renderer_blends_premultiplied_alpha() {
    let c = paint(1.0, |p| {
        p.rect_filled(
            Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            0.0,
            Color32::WHITE,
        );
        p.rect_filled(
            Rect::from_min_size(pos2(20.0, 20.0), vec2(40.0, 40.0)),
            0.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, 128),
        );
    });
    let v = c.get(40, 40).r();
    assert!((126..=128).contains(&v), "half black over white gave {v}");
}

#[test]
fn renderer_draws_text_from_the_font_atlas() {
    let c = paint(2.0, |p| {
        p.text(
            pos2(10.0, 50.0),
            egui::Align2::LEFT_CENTER,
            "Threshold −18.0 dB",
            theme::label_font(13.0),
            Color32::WHITE,
        );
    });
    let lit = c.pixels.iter().filter(|px| px[0] > 128).count();
    // Glyph strokes, not a block: a few percent of the text's box.
    assert!((300..8_000).contains(&lit), "{lit} lit pixels");
    // Nothing outside the text's line.
    for x in 0..c.width {
        assert!(close(c.get(x, 20), Color32::BLACK, 0));
        assert!(close(c.get(x, 180), Color32::BLACK, 0));
    }
}

#[test]
fn png_round_trips() {
    let mut c = Canvas::new(7, 3, Color32::from_rgb(1, 2, 3));
    c.pixels[7 + 4] = [200, 100, 50, 255];
    let path = std::env::temp_dir().join(format!("sonder-png-{}.png", std::process::id()));
    raster::write_png(&c, &path).unwrap();
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!((info.width, info.height), (7, 3));
    assert_eq!(info.color_type, png::ColorType::Rgb);
    assert_eq!(&buf[..info.buffer_size()], &c.rgb()[..]);
}

#[test]
fn text_tokens_are_readable_on_every_surface() {
    let surfaces = [color::BG, color::PANEL, color::RAISED, color::WELL];
    // WCAG AA for normal text: 4.5:1.
    let text = [
        ("TEXT", color::TEXT),
        ("TEXT_DIM", color::TEXT_DIM),
        ("TEXT_FAINT", color::TEXT_FAINT),
        ("EQ", color::EQ),
        ("COMP", color::COMP),
        ("LIMITER", color::LIMITER),
        ("GAIN_REDUCTION", color::GAIN_REDUCTION),
        ("METER_HOT", color::METER_HOT),
    ];
    for (name, c) in text {
        for s in surfaces {
            let r = theme::contrast_ratio(c, s);
            assert!(r >= 4.5, "{name} on {s:?}: {r:.2}");
        }
    }
    // Meter fills against their well: 3:1 (graphical objects).
    for c in [color::METER_OK, color::METER_HOT, color::METER_OVER] {
        assert!(theme::contrast_ratio(c, color::WELL) >= 3.0);
    }
    assert!((theme::contrast_ratio(Color32::WHITE, Color32::BLACK) - 21.0).abs() < 0.01);
}

#[test]
fn layout_areas_fit_the_window_without_overlap() {
    let full = Rect::from_min_size(Pos2::ZERO, vec2(MOCK_W, MOCK_H));
    let l = MockLayout::new(full);
    let areas = [l.header, l.chain, l.editor, l.meters];
    for (i, a) in areas.iter().enumerate() {
        assert!(full.contains_rect(*a), "area {i} leaves the window");
        for b in &areas[i + 1..] {
            assert!(a.intersect(*b).area() <= 0.0, "{a:?} overlaps {b:?}");
        }
    }
    // Room for the editor plots and the meter column.
    assert!(l.editor.width() >= 760.0 && l.editor.height() >= 480.0);
    assert!(l.meters.width() >= 190.0);
}

#[test]
fn every_page_renders_its_editor() {
    let full = Rect::from_min_size(Pos2::ZERO, vec2(MOCK_W, MOCK_H));
    let l = MockLayout::new(full);
    let mut editors = Vec::new();
    for page in MockPage::ALL {
        let c = capture(page, 1.0);
        assert_eq!((c.width, c.height), (1100, 660));
        // The meter column is the same on every page.
        let col = |c: &Canvas| -> Vec<[u8; 4]> {
            let m = l.meters;
            (m.top() as usize..m.bottom() as usize)
                .flat_map(|y| (m.left() as usize..m.right() as usize).map(move |x| (x, y)))
                .map(|(x, y)| c.pixels[y * c.width + x])
                .collect()
        };
        editors.push((col(&c), c));
    }
    for w in editors.windows(2) {
        // Same pixels, give or take the glyphs' place in the font atlas.
        let worst = w[0]
            .0
            .iter()
            .zip(&w[1].0)
            .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)))
            .max()
            .unwrap();
        assert!(worst <= 8, "meter column differs between pages ({worst})");
        assert_ne!(w[0].1.pixels, w[1].1.pixels, "two pages look the same");
    }
}

/// Write the captures when asked; otherwise only check they render at
/// every zoom.
#[test]
fn design_captures() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/phase2");
    let write = std::env::var_os("SONDER_WRITE_CAPTURES").is_some();
    for page in MockPage::ALL {
        for zoom in ZOOMS {
            let c = capture(page, zoom);
            assert_eq!(c.width, (MOCK_W * zoom).round() as usize);
            if write {
                std::fs::create_dir_all(&dir).unwrap();
                let name = format!("{}-{:.0}.png", page.slug(), zoom * 100.0);
                raster::write_png(&c, &dir.join(name)).unwrap();
            }
        }
    }
}

/// Parameters for the editor captures: plain values, no host.
struct Values(RefCell<EngineState>);

impl ParamAccess for Values {
    fn get_plain(&self, id: ParamId) -> f64 {
        self.0.borrow().get(id)
    }
    fn begin_edit(&self, _: ParamId) {}
    fn set_plain(&self, id: ParamId, plain: f64) {
        self.0.borrow_mut().set(id, plain);
    }
    fn end_edit(&self, _: ParamId) {}
    fn request_resize(&self, _: u32, _: u32) -> bool {
        false
    }
}

/// The real editor (É10) in a window of `zoom` × the base size: it
/// reads its zoom from the window, like in a host.
fn capture_editor(page: Page, zoom: f32) -> Canvas {
    let values = Values(RefCell::new(EngineState::default()));
    // A typical master: low cut, low shelf, a cut in the mids, air.
    for (b, kind, freq, gain, q) in [
        (0, FilterType::HighPass, 28.0, 0.0, 0.71),
        (1, FilterType::LowShelf, 110.0, 1.5, 0.71),
        (2, FilterType::Bell, 340.0, -2.5, 1.4),
        (3, FilterType::Bell, 2_800.0, 1.2, 0.9),
        (4, FilterType::HighShelf, 11_000.0, 2.0, 0.71),
    ] {
        let set = |f: EqField, v: f64| values.set_plain(ParamId::eq(b, f), v);
        set(EqField::Type, f64::from(kind as u32));
        set(EqField::Freq, freq);
        set(EqField::Gain, gain);
        set(EqField::Q, q);
        set(EqField::Enabled, 1.0);
    }
    // Compressor on, gentle bus settings.
    for (f, v) in [
        (CompField::Bypass, 0.0),
        (CompField::Threshold, -18.0),
        (CompField::Makeup, 2.0),
    ] {
        values.set_plain(ParamId::comp(f), v);
    }
    values.set_plain(ParamId::limiter(LimiterField::Bypass), 0.0);
    // Dynamic EQ: a low shelf that tames the lows, a sibilance cut on
    // the mid.
    for (b, kind, freq, q, thr, range, ch) in [
        (
            0,
            DynEqType::LowShelf,
            110.0,
            0.7,
            -26.0,
            -4.0,
            EqChannel::Stereo,
        ),
        (
            1,
            DynEqType::Bell,
            6_500.0,
            3.0,
            -34.0,
            -7.0,
            EqChannel::Mid,
        ),
    ] {
        let set = |f: DynEqField, v: f64| values.set_plain(ParamId::dyn_eq(b, f), v);
        set(DynEqField::Enabled, 1.0);
        set(DynEqField::Type, f64::from(kind as u8));
        set(DynEqField::Freq, freq);
        set(DynEqField::Q, q);
        set(DynEqField::Threshold, thr);
        set(DynEqField::Range, range);
        set(DynEqField::Channel, f64::from(ch as u8));
    }
    // Multiband on, 4 bands; imager on with mono bass and wider highs.
    values.set_plain(ParamId::mb(MbField::Bypass), 0.0);
    values.set_plain(ParamId::mb(MbField::BandCount), 1.0);
    values.set_plain(ParamId::imager(ImagerField::Bypass), 0.0);
    values.set_plain(ParamId::imager(ImagerField::MonoBass), 1.0);
    values.set_plain(ParamId::exciter(ExciterField::Bypass), 0.0);
    values.set_plain(ParamId::exciter(ExciterField::Drive), 9.0);
    for (f, w) in [
        (ImagerField::Width2, 90.0),
        (ImagerField::Width3, 120.0),
        (ImagerField::Width4, 150.0),
    ] {
        values.set_plain(ParamId::imager(f), w);
    }
    let mut st = UiState::default();
    st.page = page;
    st.selected_band = 2;
    st.dyn_band = 1;
    // A made-up stereo program for the vectorscope.
    let (l, r): (Vec<f32>, Vec<f32>) = (0..2048)
        .map(|i| {
            let t = i as f32 / 48_000.0;
            let m = 0.5 * (2.0 * std::f32::consts::PI * 110.0 * t).sin()
                + 0.2 * (2.0 * std::f32::consts::PI * 1_730.0 * t).sin();
            let s = 0.12 * (2.0 * std::f32::consts::PI * 2_310.0 * t).sin();
            (m + s, m - s)
        })
        .unzip();
    let mut view = AnalysisView::default();
    view.meters.dyn_eq_db = [2.6, 5.1, 0.0, 0.0];
    view.meters.mb_gr_db = [3.2, 1.1, 2.0, 0.4];
    view.meters.correlation = 0.64;
    view.meters.band_correlation = [0.98, 0.71, 0.42, 0.18];
    view.meters.mono_loss_db = 0.8;
    // Loudness in and out, with the widest values the panel shows.
    view.meters.in_short_term_lufs = -23.4;
    view.meters.in_momentary_lufs = -22.3;
    view.meters.in_integrated_lufs = -22.2;
    view.meters.in_loudness_range_lu = 11.6;
    view.meters.in_true_peak_max_db = -16.2;
    view.meters.short_term_lufs = -9.9;
    view.meters.momentary_lufs = -8.8;
    view.meters.integrated_lufs = -9.2;
    view.meters.loudness_range_lu = 10.9;
    view.meters.true_peak_max_db = -1.0;
    view.scope = Some([&l, &r]);
    raster::render_window(
        &themed_ctx(),
        BASE_W as f32 * zoom,
        BASE_H as f32 * zoom,
        4,
        color::BG,
        |ui| mastering_ui::draw(ui, &values, &view, &mut st),
    )
}

/// The editor renders at every zoom, filling its window; captures
/// written next to the mock's when asked.
#[test]
fn editor_captures() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/phase2/editor");
    let phase4 =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/phase4/editor");
    let write = std::env::var_os("SONDER_WRITE_CAPTURES").is_some();
    for page in Page::ALL {
        for zoom in ZOOMS {
            let c = capture_editor(page, zoom);
            assert_eq!(c.width, (BASE_W as f32 * zoom).round() as usize);
            // The frame covers the window: the corners are the
            // background gradient, not the clear colour.
            assert_ne!(c.get(c.width - 2, c.height - 2), Color32::BLACK);
            if write {
                let (dir, slug) = match page {
                    Page::Eq => (dir.clone(), "eq"),
                    Page::Compressor => (dir.clone(), "compressor"),
                    Page::Limiter => (dir.clone(), "limiter"),
                    Page::DynamicEq => (phase4.clone(), "dynamic-eq"),
                    Page::Multiband => (phase4.clone(), "multiband"),
                    Page::Imager => (phase4.clone(), "imager"),
                    Page::Exciter => (phase4.clone(), "exciter"),
                };
                std::fs::create_dir_all(&dir).unwrap();
                let name = format!("{slug}-{:.0}.png", zoom * 100.0);
                raster::write_png(&c, &dir.join(name)).unwrap();
            }
        }
    }
}

/// Phase 4 mock (É7): the advanced module pages at 100 % and 200 %.
#[test]
fn phase4_captures() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/phase4");
    let write = std::env::var_os("SONDER_WRITE_CAPTURES").is_some();
    for page in Mock4Page::ALL {
        for zoom in [1.0, 2.0] {
            let c = raster::render(&themed_ctx(), MOCK4_W, MOCK4_H, zoom, 2, color::BG, |ui| {
                draw_mock4(ui, page, zoom);
            });
            assert_eq!(c.width, (MOCK4_W * zoom).round() as usize);
            if write {
                std::fs::create_dir_all(&dir).unwrap();
                let name = format!("{}-{:.0}.png", page.slug(), zoom * 100.0);
                raster::write_png(&c, &dir.join(name)).unwrap();
            }
        }
    }
}

/// Phase 5 mock (É6): the AI section and the reference at 100 % and 200 %.
#[test]
fn phase5_captures() {
    use mastering_ui::mock5::{MOCK5_H, MOCK5_W, Mock5Page, draw_mock5};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/phase5");
    let write = std::env::var_os("SONDER_WRITE_CAPTURES").is_some();
    for page in Mock5Page::ALL {
        for zoom in [1.0, 2.0] {
            let c = raster::render(&themed_ctx(), MOCK5_W, MOCK5_H, zoom, 2, color::BG, |ui| {
                draw_mock5(ui, page, zoom);
            });
            assert_eq!(c.width, (MOCK5_W * zoom).round() as usize);
            if write {
                std::fs::create_dir_all(&dir).unwrap();
                let name = format!("{}-{:.0}.png", page.slug(), zoom * 100.0);
                raster::write_png(&c, &dir.join(name)).unwrap();
            }
        }
    }
}

/// Phase 5 É7: the AI panel of the real editor, off (the default) and
/// with a proposal waiting.
#[test]
fn ai_panel_captures() {
    use std::sync::{Arc, Mutex};

    use mastering_protocol::bridge::{Author, Change, EntryChange, EntryStatus, HistoryEntry};
    use mastering_protocol::{ParamChange, apply_changes};
    use mastering_ui::{AgentHandle, AgentLink};

    struct Link(Mutex<bool>, Vec<HistoryEntry>);
    impl AgentLink for Link {
        fn agent_control(&self) -> bool {
            *self.0.lock().unwrap()
        }
        fn set_agent_control(&self, on: bool) {
            *self.0.lock().unwrap() = on;
        }
        fn client(&self) -> Option<(String, f64)> {
            self.agent_control()
                .then(|| ("sonder-mcp 0.5.0".to_owned(), 130.0))
        }
        fn history(&self) -> Vec<HistoryEntry> {
            if self.agent_control() {
                self.1.clone()
            } else {
                Vec::new()
            }
        }
        fn set_status(&self, _: u64, _: EntryStatus) {}
        fn set_change_on(&self, _: u64, _: usize, _: bool) {}
    }

    let state = EngineState::default();
    let entry = |id, status, rationale: &str, changes: &[ParamChange], off: &[usize]| {
        let applied = apply_changes(&mut { state }, changes).unwrap();
        HistoryEntry {
            id,
            author: Author::Agent,
            client: "sonder-mcp 0.5.0".into(),
            rationale: Some(rationale.into()),
            status,
            changes: applied
                .iter()
                .enumerate()
                .map(|(i, c)| EntryChange {
                    change: Change::from(c),
                    on: !off.contains(&i),
                })
                .collect(),
            age_seconds: 12.0,
        }
    };
    let history = vec![
        entry(
            3,
            EntryStatus::Listening,
            "The low end is 3 dB above the reference below 80 Hz and the limiter works hard \
             on the kick (GR peaks at 4 dB). A gentle low shelf cut and a slightly lower \
             ceiling keep the punch with fewer overs; loudness stays at -9.8 LUFS. (measurement)",
            &[
                ParamChange::new("eq.band1.gain_db", -2.0),
                ParamChange::new("eq.band1.freq_hz", 75.0),
                ParamChange::new("comp.attack_ms", 45.0),
                ParamChange::new("limiter.ceiling_db", -1.2),
            ],
            &[2],
        ),
        entry(
            2,
            EntryStatus::Kept,
            "Glue: comp 2:1",
            &[ParamChange::new("comp.ratio", 2.0)],
            &[],
        ),
        entry(
            1,
            EntryStatus::Reverted,
            "Tame 3 kHz",
            &[ParamChange::new("eq.band3.gain_db", -1.5)],
            &[],
        ),
    ];
    // A long proposal: the reasons and changes scroll.
    let long = vec![entry(
        4,
        EntryStatus::Listening,
        "Measured on 20 s played, compared with the reference at equal loudness: the \
         reference has 3 to 5 dB less between 2.9 and 6.5 kHz, 4 to 8 dB more between 90 \
         and 140 Hz, a wider side above 8 kHz and a lower crest factor. Band 4 moves to \
         4 kHz and cuts, band 3 moves down and lifts, band 5 opens the top. (measurement)",
        &[
            ParamChange::new("eq.band4.freq_hz", 4000.0),
            ParamChange::new("eq.band4.gain_db", -2.5),
            ParamChange::new("eq.band4.q", 0.7),
            ParamChange::new("eq.band3.freq_hz", 110.0),
            ParamChange::new("eq.band3.gain_db", 2.5),
            ParamChange::new("eq.band3.q", 0.8),
            ParamChange::new("eq.band5.freq_hz", 340.0),
            ParamChange::new("eq.band5.gain_db", -2.0),
            ParamChange::new("comp.ratio", 2.0),
            ParamChange::new("limiter.ceiling_db", -1.2),
        ],
        &[],
    )];
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/phase5/editor");
    let write = std::env::var_os("SONDER_WRITE_CAPTURES").is_some();
    for (slug, on, history) in [
        ("ai-off", false, &history),
        ("ai-proposal", true, &history),
        ("ai-long", true, &long),
    ] {
        let link = Arc::new(Link(Mutex::new(on), history.clone()));
        for zoom in [1.0, 2.0] {
            let values = Values(RefCell::new(EngineState::default()));
            let mut st = UiState::default();
            st.agent = Some(AgentHandle(link.clone()));
            st.ai_open = true;
            let view = AnalysisView::default();
            let c = raster::render_window(
                &themed_ctx(),
                BASE_W as f32 * zoom,
                BASE_H as f32 * zoom,
                4,
                color::BG,
                |ui| mastering_ui::draw(ui, &values, &view, &mut st),
            );
            assert_eq!(c.width, (BASE_W as f32 * zoom).round() as usize);
            // The header's left group stops before the AI button, with
            // room for REF (50 pt and a gap) between them.
            assert!(
                st.history_rect().right() + 58.0 < st.ai_button_rect().left(),
                "{:?} {:?}",
                st.history_rect(),
                st.ai_button_rect()
            );
            if write {
                std::fs::create_dir_all(&dir).unwrap();
                let name = format!("{slug}-{:.0}.png", zoom * 100.0);
                raster::write_png(&c, &dir.join(name)).unwrap();
            }
        }
    }
}

/// The reference panel (É8), empty and loaded, written next to the AI
/// panel's captures.
#[test]
fn reference_panel_captures() {
    use std::sync::Arc;

    use mastering_ui::{RefStatus, RefSummary, ReferenceHandle, ReferenceLink};

    struct Link(Option<Arc<RefSummary>>);
    impl ReferenceLink for Link {
        fn reference(&self) -> Option<Arc<RefSummary>> {
            self.0.clone()
        }
        fn status(&self) -> RefStatus {
            RefStatus::Idle
        }
        fn choose_file(&self) {}
        fn unload(&self) {}
        fn listening(&self) -> bool {
            false
        }
        fn set_listening(&self, _: bool) {}
        fn set_gain_db(&self, _: f32) {}
        fn shared(&self) -> bool {
            true
        }
        fn set_shared(&self, _: bool) {}
        fn position_s(&self) -> f64 {
            71.0
        }
        fn seek_s(&self, _: f64) {}
        fn loop_s(&self) -> Option<(f64, f64)> {
            Some((60.0, 92.0))
        }
        fn set_loop_s(&self, _: Option<(f64, f64)>) {}
    }

    let freqs: Vec<f32> = (0..96)
        .map(|i| 20.0 * 1000f32.powf(i as f32 / 95.0))
        .collect();
    let summary = RefSummary {
        name: "Reference master".into(),
        duration_s: 214.0,
        file_rate: 44_100.0,
        integrated_lufs: Some(-9.0),
        loudness_range_lu: Some(5.2),
        true_peak_dbtp: Some(-0.8),
        plr_db: Some(8.2),
        correlation: Some(0.82),
        spectrum_db: freqs
            .iter()
            .map(|f| -28.0 - 4.5 * (f / 100.0).log2().max(0.0) + 2.0 * (f / 3000.0).ln().cos())
            .collect(),
        overview: (0..600)
            .map(|i| 0.35 + 0.45 * ((i as f32) / 29.0).sin().abs() * (1.0 - (i as f32 / 900.0)))
            .collect(),
        freqs,
    };
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/design/phase5/editor");
    let write = std::env::var_os("SONDER_WRITE_CAPTURES").is_some();
    for (slug, loaded) in [("ref-empty", None), ("ref-loaded", Some(Arc::new(summary)))] {
        let link = Arc::new(Link(loaded));
        for zoom in [1.0, 2.0] {
            let values = Values(RefCell::new(EngineState::default()));
            let mut st = UiState::default();
            st.reference = Some(ReferenceHandle(link.clone()));
            st.ref_open = true;
            let view = AnalysisView::default();
            let c = raster::render_window(
                &themed_ctx(),
                BASE_W as f32 * zoom,
                BASE_H as f32 * zoom,
                4,
                color::BG,
                |ui| mastering_ui::draw(ui, &values, &view, &mut st),
            );
            assert_eq!(c.width, (BASE_W as f32 * zoom).round() as usize);
            if write {
                std::fs::create_dir_all(&dir).unwrap();
                let name = format!("{slug}-{:.0}.png", zoom * 100.0);
                raster::write_png(&c, &dir.join(name)).unwrap();
            }
        }
    }
}
