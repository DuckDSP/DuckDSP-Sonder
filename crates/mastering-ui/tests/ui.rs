//! UI logic: axes, hit testing, and gestures driven through a headless
//! egui context against a recording `ParamAccess`.

use std::cell::RefCell;

use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
use mastering_protocol::{ChainModule, CompField, EngineState, EqField, FilterType, ParamId};
use mastering_ui::scale::{self, GraphMap};
use mastering_ui::{
    AnalysisReader, AnalysisView, BASE_H, BASE_W, MIN_SCALE, NodeHit, Page, ParamAccess, UiState,
    card_pitch, card_rects, chain_pages, draw, grip_target, hit_test, node_position,
    order_after_drag, output_gain_rect, power_rect, read_bands, read_order, size_for_scale,
};

#[derive(Debug, Clone, PartialEq)]
enum Call {
    Begin(ParamId),
    Set(ParamId, f64),
    End(ParamId),
    Resize(u32, u32),
}

/// Host stand-in: holds plain values and records every call.
struct Host {
    state: RefCell<EngineState>,
    calls: RefCell<Vec<Call>>,
    /// Zoom saved with the plugin state.
    scale: RefCell<f32>,
    /// Snapshots saved with the session.
    bank: RefCell<Option<mastering_protocol::SnapshotBank>>,
}

impl Host {
    fn new() -> Self {
        Self {
            state: RefCell::new(EngineState::default()),
            calls: RefCell::new(Vec::new()),
            scale: RefCell::new(1.0),
            bank: RefCell::new(None),
        }
    }
    fn saved_bank(&self) -> Option<mastering_protocol::SnapshotBank> {
        *self.bank.borrow()
    }
    fn calls(&self) -> Vec<Call> {
        self.calls.borrow().clone()
    }
    fn clear(&self) {
        self.calls.borrow_mut().clear();
    }
}

impl ParamAccess for Host {
    fn get_plain(&self, id: ParamId) -> f64 {
        self.state.borrow().get(id)
    }
    fn begin_edit(&self, id: ParamId) {
        self.calls.borrow_mut().push(Call::Begin(id));
    }
    fn set_plain(&self, id: ParamId, plain: f64) {
        self.state.borrow_mut().set(id, plain);
        self.calls.borrow_mut().push(Call::Set(id, plain));
    }
    fn end_edit(&self, id: ParamId) {
        self.calls.borrow_mut().push(Call::End(id));
    }
    fn request_resize(&self, w: u32, h: u32) -> bool {
        self.calls.borrow_mut().push(Call::Resize(w, h));
        true
    }
    fn saved_scale(&self) -> f32 {
        *self.scale.borrow()
    }
    fn save_scale(&self, scale: f32) {
        *self.scale.borrow_mut() = scale;
    }
    fn saved_snapshots(&self) -> Option<mastering_protocol::SnapshotBank> {
        *self.bank.borrow()
    }
    fn save_snapshots(&self, bank: &mastering_protocol::SnapshotBank) {
        *self.bank.borrow_mut() = Some(*bank);
    }
}

/// Headless editor: one egui context at 100 % zoom.
struct Harness {
    ctx: egui::Context,
    st: UiState,
    time: f64,
    /// Audio side, when a test feeds one.
    reader: Option<AnalysisReader>,
    /// Window size, in points.
    screen: egui::Vec2,
    /// Display density (physical pixels per point at 100 %).
    density: f32,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        mastering_ui::theme::apply(&ctx, truce_font::JETBRAINS_MONO);
        Self {
            ctx,
            st: UiState::default(),
            time: 0.0,
            reader: None,
            screen: vec2(BASE_W as f32, BASE_H as f32),
            density: 1.0,
        }
    }

    fn frame(&mut self, host: &Host, events: Vec<Event>) {
        self.time += 1.0 / 60.0;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.density);
        let st = &mut self.st;
        let view = self
            .reader
            .as_mut()
            .map_or_else(AnalysisView::default, |r| r.frame(self.time));
        let _ = self.ctx.run_ui(input, |ui| draw(ui, host, &view, st));
        if st.take_meter_reset()
            && let Some(r) = &mut self.reader
        {
            r.reset();
        }
    }

    fn idle(&mut self, host: &Host, n: usize) {
        for _ in 0..n {
            self.frame(host, vec![]);
        }
    }

    fn map(&self) -> GraphMap {
        self.st.graph_map().expect("graph drawn")
    }

    fn press(&mut self, host: &Host, at: Pos2) {
        self.frame(host, vec![Event::PointerMoved(at)]);
        self.frame(host, vec![button(at, true)]);
    }

    fn release(&mut self, host: &Host, at: Pos2) {
        self.frame(host, vec![button(at, false)]);
        self.idle(host, 1);
    }

    fn drag(&mut self, host: &Host, from: Pos2, to: Pos2) {
        self.press(host, from);
        for i in 1..=10 {
            let p = from + (to - from) * (i as f32 / 10.0);
            self.frame(host, vec![Event::PointerMoved(p)]);
        }
        self.release(host, to);
    }

    fn click(&mut self, host: &Host, at: Pos2) {
        self.press(host, at);
        self.release(host, at);
    }

    fn double_click(&mut self, host: &Host, at: Pos2) {
        // Far from any earlier click, or egui counts a triple click.
        self.time += 1.0;
        self.frame(host, vec![Event::PointerMoved(at)]);
        self.frame(host, vec![button(at, true), button(at, false)]);
        self.frame(host, vec![button(at, true), button(at, false)]);
        self.idle(host, 1);
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}

fn enable(host: &Host, band: usize) {
    host.state
        .borrow_mut()
        .set(ParamId::eq(band, EqField::Enabled), 1.0);
}

#[test]
fn frequency_axis_is_logarithmic() {
    assert_eq!(scale::freq_to_unit(20.0), 0.0);
    assert!((scale::freq_to_unit(20_000.0) - 1.0).abs() < 1e-12);
    // Each decade takes a third of the width.
    assert!((scale::freq_to_unit(200.0) - 1.0 / 3.0).abs() < 1e-12);
    assert!((scale::freq_to_unit(2_000.0) - 2.0 / 3.0).abs() < 1e-12);
    // What confused the generic slider: its middle is ~632 Hz.
    assert!((scale::unit_to_freq(0.5) - 632.46).abs() < 0.01);
    for f in [20.0, 63.0, 1_000.0, 3_000.0, 19_999.0] {
        assert!((scale::unit_to_freq(scale::freq_to_unit(f)) - f).abs() < 1e-9 * f);
    }
    let map = GraphMap {
        rect: Rect::from_min_size(pos2(30.0, 10.0), vec2(600.0, 300.0)),
    };
    for (f, g) in [(50.0, -12.0), (1_000.0, 0.0), (12_000.0, 18.0)] {
        let p = map.pos(f, g);
        assert!((map.freq_at(p.x) - f).abs() < 1e-3 * f);
        assert!((map.gain_at(p.y) - g).abs() < 1e-4);
    }
    assert_eq!(map.y(0.0), map.rect.center().y);
    // Labels: 1-2-5 per decade, inside the axis, increasing.
    assert!(scale::FREQ_LABELS.windows(2).all(|w| w[0] < w[1]));
    assert!(
        scale::FREQ_GRID
            .iter()
            .all(|f| (scale::FREQ_MIN..=scale::FREQ_MAX).contains(f))
    );
}

#[test]
fn frequencies_read_and_parse_like_a_mixing_engineer_writes_them() {
    for (f, s) in [
        (60.0, "60 Hz"),
        (632.4, "632 Hz"),
        (1_000.0, "1 kHz"),
        (1_250.0, "1.25 kHz"),
        (2_500.0, "2.5 kHz"),
        (10_000.0, "10 kHz"),
        (12_500.0, "12.5 kHz"),
        (20_000.0, "20 kHz"),
    ] {
        assert_eq!(scale::format_hz(f), s);
    }
    // Value fields show what a drag can leave behind.
    for (f, s) in [
        (80.0, "80 Hz"),
        (80.3127, "80.3 Hz"),
        (79.98, "80 Hz"),
        (632.4, "632.4 Hz"),
        (999.97, "1 kHz"),
        (1_000.0, "1 kHz"),
        (1_003.2, "1.003 kHz"),
        (1_250.0, "1.25 kHz"),
        (12_345.0, "12.35 kHz"),
        (20_000.0, "20 kHz"),
    ] {
        assert_eq!(scale::format_hz_value(f), s, "{f}");
    }
    for (s, f) in [
        ("1000", 1_000.0),
        ("1k", 1_000.0),
        ("1.5 kHz", 1_500.0),
        ("2,5k", 2_500.0),
        ("60 hz", 60.0),
        (" 3K ", 3_000.0),
    ] {
        assert_eq!(scale::parse_hz(s), Some(f), "{s}");
    }
    // A group of three digits after a separator is thousands, unless a
    // "k" makes it a decimal.
    for (s, f) in [
        ("2,500", 2_500.0),
        ("2.500", 2_500.0),
        ("12,345 Hz", 12_345.0),
        ("1,250k", 1_250.0),
        ("2,5", 2.5),
        ("2,50", 2.5),
    ] {
        assert_eq!(scale::parse_hz(s), Some(f), "{s}");
    }
    assert_eq!(scale::parse_hz("abc"), None);
    assert_eq!(scale::parse_hz(""), None);
    assert_eq!(scale::axis_label(5_000.0), "5k");
    assert_eq!(scale::axis_label(500.0), "500");
}

#[test]
fn nodes_sit_at_their_frequency_and_gain() {
    let host = Host::new();
    let map = GraphMap {
        rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 300.0)),
    };
    host.state
        .borrow_mut()
        .set(ParamId::eq(2, EqField::Gain), 6.0);
    host.state.borrow_mut().set(
        ParamId::eq(0, EqField::Type),
        FilterType::HighPass as u32 as f64,
    );
    host.state
        .borrow_mut()
        .set(ParamId::eq(0, EqField::Gain), 9.0);
    let bands = read_bands(&host);
    assert_eq!(node_position(&map, &bands[2]), map.pos(400.0, 6.0));
    // Low/high pass ignore gain: the node stays on 0 dB.
    assert_eq!(node_position(&map, &bands[0]), map.pos(60.0, 0.0));
}

#[test]
fn hit_test_picks_the_right_node() {
    let host = Host::new();
    let map = GraphMap {
        rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 300.0)),
    };
    let mut bands = read_bands(&host);
    let p3 = node_position(&map, &bands[3]);
    assert_eq!(
        hit_test(&map, &bands, 0, p3 + vec2(4.0, -3.0)),
        NodeHit::Band(3)
    );
    assert_eq!(
        hit_test(&map, &bands, 0, p3 + vec2(40.0, 40.0)),
        NodeHit::Background
    );
    // Two nodes on top of each other: the selected one wins, then an
    // enabled one.
    bands[4].freq_hz = bands[3].freq_hz;
    assert_eq!(hit_test(&map, &bands, 4, p3), NodeHit::Band(4));
    bands[4].enabled = true;
    assert_eq!(hit_test(&map, &bands, 0, p3), NodeHit::Band(4));
}

#[test]
fn dragging_a_node_is_one_host_gesture_on_freq_and_gain() {
    let host = Host::new();
    enable(&host, 3);
    let mut h = Harness::new();
    h.idle(&host, 2);
    let map = h.map();
    let bands = read_bands(&host);
    let from = node_position(&map, &bands[3]);
    let to = map.pos(2_000.0, 6.0);
    host.clear();
    h.drag(&host, from, to);

    let calls = host.calls();
    let freq = ParamId::eq(3, EqField::Freq);
    let gain = ParamId::eq(3, EqField::Gain);
    assert_eq!(calls.first(), Some(&Call::Begin(freq)), "{calls:?}");
    assert_eq!(calls.get(1), Some(&Call::Begin(gain)));
    assert_eq!(calls[calls.len() - 2..], [Call::End(freq), Call::End(gain)]);
    let middle = &calls[2..calls.len() - 2];
    assert!(
        middle.len() >= 2
            && middle
                .iter()
                .all(|c| matches!(c, Call::Set(id, _) if *id == freq || *id == gain))
    );
    let s = host.state.borrow();
    assert!(
        (s.get(freq) - 2_000.0).abs() < 2_000.0 * 0.02,
        "freq {}",
        s.get(freq)
    );
    assert!((s.get(gain) - 6.0).abs() < 0.3, "gain {}", s.get(gain));
    assert_eq!(h.st.selected_band, 3);
}

#[test]
fn dragging_a_cut_filter_moves_frequency_only() {
    let host = Host::new();
    enable(&host, 0);
    host.state.borrow_mut().set(
        ParamId::eq(0, EqField::Type),
        FilterType::HighPass as u32 as f64,
    );
    let mut h = Harness::new();
    h.idle(&host, 2);
    let map = h.map();
    let from = node_position(&map, &read_bands(&host)[0]);
    host.clear();
    h.drag(&host, from, map.pos(200.0, 10.0));
    assert!(host.calls().iter().all(|c| !matches!(c, Call::Begin(id) | Call::Set(id, _) | Call::End(id) if *id == ParamId::eq(0, EqField::Gain))));
    assert!((host.state.borrow().get(ParamId::eq(0, EqField::Freq)) - 200.0).abs() < 5.0);
}

#[test]
fn double_clicks_switch_and_add_bands() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let map = h.map();

    // On a node: toggles that band, as one host edit.
    let p = node_position(&map, &read_bands(&host)[5]);
    host.clear();
    h.double_click(&host, p);
    let on = ParamId::eq(5, EqField::Enabled);
    assert_eq!(
        host.calls(),
        vec![Call::Begin(on), Call::Set(on, 1.0), Call::End(on)]
    );

    // On the background: the first unused band becomes a bell there.
    let at = map.pos(700.0, -6.0);
    host.clear();
    h.double_click(&host, at);
    let s = host.state.borrow();
    assert_eq!(s.get(ParamId::eq(0, EqField::Enabled)), 1.0);
    assert_eq!(
        s.get(ParamId::eq(0, EqField::Type)),
        FilterType::Bell as u32 as f64
    );
    assert!((s.get(ParamId::eq(0, EqField::Freq)) - 700.0).abs() < 10.0);
    assert!((s.get(ParamId::eq(0, EqField::Gain)) + 6.0).abs() < 0.3);
    drop(s);
    let calls = host.calls();
    assert_eq!(
        calls.iter().filter(|c| matches!(c, Call::Begin(_))).count(),
        5
    );
    assert_eq!(
        calls.iter().filter(|c| matches!(c, Call::End(_))).count(),
        5
    );
    assert_eq!(h.st.selected_band, 0);
}

#[test]
fn clicking_a_node_selects_it_without_editing() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let p = node_position(&h.map(), &read_bands(&host)[6]);
    host.clear();
    h.click(&host, p);
    assert_eq!(h.st.selected_band, 6);
    assert!(host.calls().is_empty(), "{:?}", host.calls());
}

#[test]
fn grip_resizes_once_on_release() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let corner = pos2(BASE_W as f32 - 6.0, BASE_H as f32 - 6.0);
    host.clear();
    h.press(&host, corner);
    for i in 1..=10 {
        h.frame(
            &host,
            vec![Event::PointerMoved(corner + vec2(29.0 * i as f32, 0.0))],
        );
        assert!(host.calls().is_empty(), "no resize while dragging");
    }
    h.release(&host, corner + vec2(290.0, 0.0));
    assert_eq!(host.calls(), vec![Call::Resize(1450, 900)]);
    assert_eq!(size_for_scale(1.25), (1450, 900));
}

#[test]
fn grip_target_follows_the_dominant_axis_within_bounds() {
    assert_eq!(grip_target(1.0, vec2(BASE_W as f32 * 0.5, 0.0)), 1.5);
    assert_eq!(grip_target(1.0, vec2(0.0, BASE_H as f32 * 0.5)), 1.5);
    assert_eq!(
        grip_target(1.0, vec2(5_000.0, 0.0)),
        mastering_ui::MAX_SCALE
    );
    assert_eq!(
        grip_target(1.0, vec2(-5_000.0, -5_000.0)),
        mastering_ui::MIN_SCALE
    );
}

#[test]
fn editor_survives_many_open_close_cycles() {
    let host = Host::new();
    for _ in 0..20 {
        let mut h = Harness::new();
        h.idle(&host, 3);
    }
    assert!(host.calls().is_empty());
}

#[test]
fn added_band_starts_from_a_default_q() {
    let host = Host::new();
    host.state
        .borrow_mut()
        .set(ParamId::eq(0, EqField::Q), 12.0);
    let mut h = Harness::new();
    h.idle(&host, 2);
    let at = h.map().pos(700.0, 3.0);
    h.double_click(&host, at);
    let q = host.state.borrow().get(ParamId::eq(0, EqField::Q));
    assert!((q - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12, "q {q}");
}

#[test]
fn double_click_with_all_bands_on_says_why_nothing_happens() {
    let host = Host::new();
    for b in 0..8 {
        enable(&host, b);
    }
    let mut h = Harness::new();
    h.idle(&host, 2);
    let at = h.map().pos(700.0, 15.0);
    host.clear();
    h.double_click(&host, at);
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    assert!(h.st.notice().is_some_and(|m| m.contains("8 bands")));
    // The message goes away by itself.
    h.time += 3.0;
    h.idle(&host, 1);
    assert_eq!(h.st.notice(), None);
}

#[test]
fn curves_are_computed_only_when_something_changes() {
    let host = Host::new();
    enable(&host, 2);
    let mut h = Harness::new();
    h.idle(&host, 3);
    let after_layout = h.st.curve_computations();
    h.idle(&host, 20);
    assert_eq!(
        h.st.curve_computations(),
        after_layout,
        "idle frames reuse the curves"
    );
    host.state
        .borrow_mut()
        .set(ParamId::eq(2, EqField::Gain), 5.0);
    h.idle(&host, 5);
    assert_eq!(h.st.curve_computations(), after_layout + 1);
}

/// With the audio side running: the curve is drawn at the engine's
/// sample rate, the spectrum and the meters are drawn, and the editor's
/// frames keep the rings fed.
#[test]
fn analysis_is_drawn_and_sets_the_curve_rate() {
    use std::sync::Arc;

    use mastering_analysis::share::FeedGate;
    use mastering_analysis::{AnalysisShared, MeterFrame};

    let shared = Arc::new(AnalysisShared::default());
    shared.sample_rate.store(96_000.0);
    let tone: Vec<f32> = (0..1024)
        .map(|i| (0.5 * (std::f64::consts::TAU * 1_000.0 * i as f64 / 96_000.0).sin()) as f32)
        .collect();
    for _ in 0..40 {
        shared.pre.push(&tone, &tone);
        shared.post.push(&tone, &tone);
    }
    shared.meters.publish(&MeterFrame {
        out_peak: [0.5; 2],
        out_true_peak: [0.95; 2],
        integrated_lufs: -14.0,
        ..MeterFrame::default()
    });

    let host = Host::new();
    let mut h = Harness::new();
    h.reader = Some(AnalysisReader::new(shared.clone()));
    let mut gate = FeedGate::default();
    assert!(!gate.should_feed(&shared, 512, 96_000.0));
    h.idle(&host, 3);
    assert!(gate.should_feed(&shared, 512, 96_000.0));
    assert_eq!(h.st.curve_sample_rate, 96_000.0);
    assert!(h.st.curve_computations() > 0);
    assert!(host.calls().is_empty(), "drawing edits nothing");
}

// --- É10a: frame, chain, meter column -----------------------------------

fn full() -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(BASE_W as f32, BASE_H as f32))
}

fn chain_row() -> Rect {
    mastering_ui::mock::MockLayout::new(full()).chain
}

#[test]
fn clicking_a_card_shows_its_module_without_editing() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    host.clear();
    let cards = card_rects(chain_row());
    // Canonical order: EQ, dynamic EQ, compressor, multiband, exciter,
    // imager, then the limiter.
    for (i, page) in [
        (1, Page::DynamicEq),
        (2, Page::Compressor),
        (3, Page::Multiband),
        (4, Page::Exciter),
        (5, Page::Imager),
        (6, Page::Limiter),
        (0, Page::Eq),
    ] {
        h.click(&host, cards[i].center());
        assert_eq!(h.st.page, page);
    }
    assert!(host.calls().is_empty(), "{:?}", host.calls());
}

#[test]
fn power_button_toggles_the_module_bypass_in_one_edit() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    host.clear();
    let id = ParamId::comp(CompField::Bypass);
    assert_eq!(host.get_plain(id), 1.0, "compressor bypassed by default");
    h.click(&host, power_rect(card_rects(chain_row())[2]).center());
    assert_eq!(
        host.calls(),
        vec![Call::Begin(id), Call::Set(id, 0.0), Call::End(id)]
    );
    assert_eq!(h.st.page, Page::Eq, "the power button does not select");
    // The new modules' cards drive their own bypass.
    host.clear();
    h.click(&host, power_rect(card_rects(chain_row())[1]).center());
    let d = ParamId::DYN_EQ_BYPASS;
    assert_eq!(
        host.calls(),
        vec![Call::Begin(d), Call::Set(d, 1.0), Call::End(d)]
    );
}

#[test]
fn dragging_a_card_moves_its_module_and_writes_the_chain_order_only() {
    use ChainModule::*;
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let cards = card_rects(chain_row());
    host.clear();
    // Not far enough: nothing changes.
    h.drag(
        &host,
        cards[0].center(),
        cards[0].center() + vec2(card_pitch(chain_row()) / 2.0 - 10.0, 0.0),
    );
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    // Onto the compressor: the EQ moves to slot 3, the dynamic EQ and
    // the compressor shift left, in one gesture that opens every edit
    // first.
    h.drag(
        &host,
        cards[0].center(),
        cards[2].center() + vec2(10.0, 0.0),
    );
    let s = |i| ParamId::chain_slot(i);
    let v = |m: ChainModule| f64::from(m as u8);
    assert_eq!(
        host.calls(),
        vec![
            Call::Begin(s(0)),
            Call::Begin(s(1)),
            Call::Begin(s(2)),
            Call::Set(s(0), v(DynamicEq)),
            Call::Set(s(1), v(Compressor)),
            Call::Set(s(2), v(Eq)),
            Call::End(s(0)),
            Call::End(s(1)),
            Call::End(s(2)),
        ]
    );
    assert_eq!(
        read_order(&host),
        [DynamicEq, Compressor, Eq, Multiband, Exciter, Imager]
    );
    assert_eq!(
        chain_pages(&read_order(&host)),
        [
            Page::DynamicEq,
            Page::Compressor,
            Page::Eq,
            Page::Multiband,
            Page::Exciter,
            Page::Imager,
            Page::Limiter
        ]
    );
    // And back, dragging the EQ (now third) to the first card.
    host.clear();
    h.drag(&host, cards[2].center(), cards[0].center());
    assert_eq!(host.calls().len(), 9, "{:?}", host.calls());
    assert_eq!(read_order(&host), ChainModule::CANONICAL);
    // The limiter does not move, and nothing moves past slot 6.
    host.clear();
    h.drag(&host, cards[6].center(), cards[0].center());
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    h.drag(&host, cards[4].center(), cards[6].center());
    assert_eq!(
        read_order(&host),
        [Eq, DynamicEq, Compressor, Multiband, Imager, Exciter]
    );
}

#[test]
fn order_after_drag_moves_to_the_slot_under_the_card() {
    use ChainModule::*;
    let canon = ChainModule::CANONICAL;
    let pitch = card_pitch(chain_row());
    let half = pitch / 2.0;
    assert_eq!(order_after_drag(canon, 0, half - 1.0, pitch), canon);
    assert_eq!(
        order_after_drag(canon, 0, half + 1.0, pitch),
        [DynamicEq, Eq, Compressor, Multiband, Exciter, Imager]
    );
    assert_eq!(
        order_after_drag(canon, 5, -3.0 * pitch, pitch),
        [Eq, DynamicEq, Imager, Compressor, Multiband, Exciter]
    );
    // Clamped to the section.
    assert_eq!(order_after_drag(canon, 0, -500.0, pitch), canon);
    assert_eq!(
        order_after_drag(canon, 0, 5_000.0, pitch),
        [DynamicEq, Compressor, Multiband, Exciter, Imager, Eq]
    );
    // The limiter's card has no slot.
    assert_eq!(order_after_drag(canon, 6, -500.0, pitch), canon);
    // A move is a permutation: every module once.
    for from in 0..6 {
        for k in -6..=6 {
            #[allow(clippy::cast_precision_loss)]
            let o = order_after_drag(canon, from, k as f32 * pitch, pitch);
            let mut sorted = o.map(|m| m as u8);
            sorted.sort_unstable();
            assert_eq!(sorted, [0, 1, 2, 3, 4, 5]);
        }
    }
}

#[test]
fn output_gain_drags_in_one_gesture_and_steps_by_half_a_db() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    host.clear();
    let g = output_gain_rect(full());
    let at = g.left_center() + vec2(30.0, 0.0);
    h.drag(&host, at, at - vec2(0.0, 20.0));
    let calls = host.calls();
    let id = ParamId::OUTPUT_GAIN;
    assert_eq!(calls.first(), Some(&Call::Begin(id)));
    assert_eq!(calls.last(), Some(&Call::End(id)));
    assert!(
        calls[1..calls.len() - 1]
            .iter()
            .all(|c| matches!(c, Call::Set(i, _) if *i == id))
    );
    assert!(
        (host.get_plain(id) - 2.0).abs() < 1e-9,
        "{}",
        host.get_plain(id)
    );
    // Up arrow: +0.5 dB, one edit.
    host.clear();
    h.click(&host, g.right_center() + vec2(-13.0, -7.0));
    assert_eq!(
        host.calls(),
        vec![Call::Begin(id), Call::Set(id, 2.5), Call::End(id)]
    );
}

#[test]
fn the_editor_reopens_at_the_saved_zoom() {
    let host = Host::new();
    *host.scale.borrow_mut() = 1.5;
    let mut h = Harness::new();
    h.idle(&host, 1);
    assert_eq!(host.calls(), vec![Call::Resize(1740, 1080)]);
    // Out of range (or a corrupt value): clamped to the zoom range,
    // never under the minimum size.
    for (saved, expect) in [
        (9.0, (2320, 1440)),
        (0.1, (870, 540)),
        (f32::NAN, (1160, 720)),
    ] {
        let host = Host::new();
        *host.scale.borrow_mut() = saved;
        let mut h = Harness::new();
        h.idle(&host, 1);
        let want = if expect == (1160, 720) {
            vec![]
        } else {
            vec![Call::Resize(expect.0, expect.1)]
        };
        assert_eq!(host.calls(), want, "saved {saved}");
    }
}

#[test]
fn a_zoom_change_is_saved() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let corner = pos2(BASE_W as f32 - 6.0, BASE_H as f32 - 6.0);
    h.drag(&host, corner, corner + vec2(290.0, 0.0));
    assert_eq!(*host.scale.borrow(), 1.25);
}

/// Every text the editor draws, with its size in points.
fn text_sizes(shapes: &[egui::epaint::ClippedShape]) -> Vec<(f32, String)> {
    fn walk(s: &egui::Shape, out: &mut Vec<(f32, String)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => {
                for sec in &t.galley.job.sections {
                    let txt = t.galley.job.text[sec.byte_range.clone()].to_owned();
                    if !txt.trim().is_empty() {
                        out.push((sec.format.font_id.size, txt));
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// Coordinator follow-up of É9: no text under 10 logical pixels at the
/// smallest zoom, on every page.
#[test]
fn no_text_is_smaller_than_10_px_at_the_smallest_zoom() {
    for page in Page::ALL {
        let host = Host::new();
        let mut h = Harness::new();
        h.st.page = page;
        h.idle(&host, 2);
        let input = RawInput {
            screen_rect: Some(full()),
            time: Some(1.0),
            ..Default::default()
        };
        let st = &mut h.st;
        let out = h
            .ctx
            .run_ui(input, |ui| draw(ui, &host, &AnalysisView::default(), st));
        let sizes = text_sizes(&out.shapes);
        assert!(sizes.len() > 20, "{page:?}: {} texts", sizes.len());
        for (size, txt) in sizes {
            assert!(
                size * MIN_SCALE >= 10.0 - 1e-3,
                "{page:?}: {txt:?} at {size} pt is {:.1} px at {MIN_SCALE}",
                size * MIN_SCALE
            );
        }
    }
}

/// Cost of one editor frame per page (layout, drawing and
/// tessellation; the analysis is costed by `sonder-bench`). Run with
/// `cargo test --release -p mastering-ui --test ui -- --ignored
/// editor_frame_cost --nocapture`.
#[test]
#[ignore = "benchmark"]
fn editor_frame_cost() {
    // SONDER_BENCH_PAGE=Eq (or Compressor, Limiter) measures one page,
    // e.g. under callgrind.
    let only = std::env::var("SONDER_BENCH_PAGE").ok();
    let batches: u32 = std::env::var("SONDER_BENCH_BATCHES")
        .ok()
        .and_then(|b| b.parse().ok())
        .unwrap_or(10);
    for page in Page::ALL {
        if only.as_ref().is_some_and(|o| *o != format!("{page:?}")) {
            continue;
        }
        let host = Host::new();
        let mut h = Harness::new();
        h.st.page = page;
        h.idle(&host, 5);
        // Best of ten batches: the machine's noise only adds time.
        let frames = 100;
        let mut us = f64::INFINITY;
        for batch in 0..batches {
            let start = std::time::Instant::now();
            for i in 0..frames {
                let input = RawInput {
                    screen_rect: Some(full()),
                    time: Some(1.0 + f64::from(batch * frames + i) / 60.0),
                    ..Default::default()
                };
                let st = &mut h.st;
                let out = h
                    .ctx
                    .run_ui(input, |ui| draw(ui, &host, &AnalysisView::default(), st));
                std::hint::black_box(h.ctx.tessellate(out.shapes, out.pixels_per_point));
            }
            us = us.min(start.elapsed().as_secs_f64() * 1e6 / f64::from(frames));
        }
        println!(
            "editor frame, {page:?}: {us:.0} µs ({:.2}% of a core at 60 frames/s)",
            us * 60.0 / 1e4
        );
    }
}

#[test]
fn size_for_scale_never_gives_an_empty_window() {
    assert_eq!(size_for_scale(f32::NAN), (BASE_W, BASE_H));
    assert_eq!(size_for_scale(f32::INFINITY), (BASE_W, BASE_H));
    assert_eq!(size_for_scale(f32::NEG_INFINITY), (BASE_W, BASE_H));
    assert_eq!(size_for_scale(0.0), size_for_scale(MIN_SCALE));
    assert_eq!(size_for_scale(100.0), size_for_scale(2.0));
}

/// Closing the editor mid-drag: the glue ends the open edit, so the
/// host is never left inside a gesture.
#[test]
fn closing_mid_drag_ends_the_open_edit() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let at = output_gain_rect(full()).left_center() + vec2(30.0, 0.0);
    h.press(&host, at);
    for i in 1..=5 {
        h.frame(
            &host,
            vec![Event::PointerMoved(at - vec2(0.0, 4.0 * i as f32))],
        );
    }
    let id = ParamId::OUTPUT_GAIN;
    assert_eq!(h.st.open_edits(), &[id]);
    host.clear();
    h.st.end_open_edits(&host);
    assert_eq!(host.calls(), vec![Call::End(id)]);
    assert!(h.st.open_edits().is_empty());
}

/// The window closes mid-drag and reopens (a new egui context, the
/// editor state kept): the first frame ends the edit; a normal release
/// ends it once only.
#[test]
fn a_gesture_without_its_release_is_ended_once() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let at = output_gain_rect(full()).left_center() + vec2(30.0, 0.0);
    let id = ParamId::OUTPUT_GAIN;

    h.drag(&host, at, at - vec2(0.0, 20.0));
    let ends = host.calls().iter().filter(|c| **c == Call::End(id)).count();
    assert_eq!(ends, 1);

    host.clear();
    h.press(&host, at);
    for i in 1..=5 {
        h.frame(
            &host,
            vec![Event::PointerMoved(at - vec2(0.0, 4.0 * i as f32))],
        );
    }
    h.ctx = egui::Context::default();
    mastering_ui::theme::apply(&h.ctx, truce_font::JETBRAINS_MONO);
    h.idle(&host, 2);
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(id)));
    assert_eq!(
        calls.iter().filter(|c| **c == Call::End(id)).count(),
        1,
        "{calls:?}"
    );
    assert!(h.st.open_edits().is_empty());
    // Ended by the end-of-frame safety net, exactly once.
    assert_eq!(h.st.safety_net_ends(), 1);
}

#[test]
fn a_knob_drag_is_one_gesture_on_its_parameter() {
    let host = Host::new();
    enable(&host, 2);
    let mut h = Harness::new();
    h.st.selected_band = 2;
    h.idle(&host, 2);
    host.clear();
    let id = ParamId::eq(2, EqField::Gain);
    let k = h.st.control_rect(id, false).expect("gain knob drawn");
    // Up by a quarter of the travel: +¼ of the range from 0 dB.
    h.drag(&host, k.center(), k.center() - vec2(0.0, 50.0));
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(id)));
    assert_eq!(calls.last(), Some(&Call::End(id)));
    assert!(
        calls[1..calls.len() - 1]
            .iter()
            .all(|c| matches!(c, Call::Set(i, _) if *i == id))
    );
    let (min, max) = id.spec().kind.bounds();
    let want = (max - min) / 4.0;
    assert!(
        (host.get_plain(id) - want).abs() < 1e-6,
        "{}",
        host.get_plain(id)
    );
    assert!(h.st.open_edits().is_empty());

    // Double-click on the value box: back to the default, one edit.
    host.clear();
    let b = h.st.control_rect(id, true).expect("gain box drawn");
    h.double_click(&host, b.center());
    let d = id.spec().kind.default_plain();
    assert_eq!(host.get_plain(id), d);
    assert_eq!(
        host.calls()
            .iter()
            .filter(|c| matches!(c, Call::Begin(_)))
            .count(),
        host.calls()
            .iter()
            .filter(|c| matches!(c, Call::End(_)))
            .count()
    );
}

#[test]
fn controls_a_band_type_does_not_use_are_inert() {
    let host = Host::new();
    enable(&host, 0);
    host.state.borrow_mut().set(
        ParamId::eq(0, EqField::Type),
        FilterType::HighPass as u32 as f64,
    );
    let mut h = Harness::new();
    h.idle(&host, 2);
    host.clear();
    for f in [EqField::Gain, EqField::Q] {
        let k = h.st.control_rect(ParamId::eq(0, f), false).unwrap();
        h.drag(&host, k.center(), k.center() - vec2(0.0, 60.0));
    }
    assert!(host.calls().is_empty(), "{:?}", host.calls());
}

#[test]
fn pills_select_switch_and_add_bands() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    host.clear();
    // Click: select, no edit.
    h.click(&host, h.st.pill_rect(5).center());
    assert_eq!(h.st.selected_band, 5);
    assert!(host.calls().is_empty());
    // Double-click: on, one edit.
    h.double_click(&host, h.st.pill_rect(5).center());
    let on = ParamId::eq(5, EqField::Enabled);
    assert_eq!(host.get_plain(on), 1.0);
    assert_eq!(
        host.calls()
            .iter()
            .filter(|c| **c == Call::Begin(on))
            .count(),
        1
    );
    // "+": first unused band, a bell at 1 kHz, selected.
    host.clear();
    h.click(
        &host,
        h.st.pill_rect(mastering_protocol::EQ_BAND_COUNT).center(),
    );
    assert_eq!(h.st.selected_band, 0);
    assert_eq!(host.get_plain(ParamId::eq(0, EqField::Enabled)), 1.0);
    assert_eq!(host.get_plain(ParamId::eq(0, EqField::Freq)), 1_000.0);
    assert_eq!(
        host.get_plain(ParamId::eq(0, EqField::Type)),
        FilterType::Bell as u32 as f64
    );
}

#[test]
fn the_grid_is_built_once_per_size_and_zoom() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 10);
    enable(&host, 3);
    h.idle(&host, 10);
    assert_eq!(h.st.grid_builds(), 1);
    // A bigger window, then another pixel density: the grid is built
    // again while the zoom settles (a few frames), then not any more.
    let mut before = h.st.grid_builds();
    for change in 0..3 {
        match change {
            // Taller only: the zoom (set by the width) stays, the plot
            // grows: the rect alone invalidates the cache.
            0 => h.screen.y += 60.0,
            1 => h.screen = vec2(BASE_W as f32 * 1.5, BASE_H as f32 * 1.5),
            _ => h.density = 2.0,
        }
        h.idle(&host, 10);
        let settled = h.st.grid_builds();
        assert!(settled > before, "change {change}: not rebuilt");
        h.idle(&host, 10);
        assert_eq!(
            h.st.grid_builds(),
            settled,
            "change {change}: rebuilt at rest"
        );
        before = settled;
    }
}

#[test]
fn range_shows_a_dash_until_there_is_an_integrated_loudness() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let input = RawInput {
        screen_rect: Some(full()),
        time: Some(10.0),
        ..Default::default()
    };
    let st = &mut h.st;
    let out = h
        .ctx
        .run_ui(input, |ui| draw(ui, &host, &AnalysisView::default(), st));
    let texts: Vec<String> = text_sizes(&out.shapes)
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    // The last "Range": the loudness row (the first is the EQ header).
    let at = texts.iter().rposition(|s| s == "Range").expect("Range row");
    // The row: label, unit, then the input and output values.
    assert_eq!(texts[at + 1], "LU", "{:?}", &texts[at..at + 4]);
    assert_eq!(texts[at + 2], "–", "{:?}", &texts[at..at + 4]);
    assert_eq!(texts[at + 3], "–", "{:?}", &texts[at..at + 4]);
    assert!(
        texts
            .iter()
            .all(|s| !s.contains("NaN") && !s.contains("inf"))
    );
}

#[test]
fn the_comp_page_edits_its_own_parameters_in_single_gestures() {
    use mastering_protocol::CompField;
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::Compressor;
    h.idle(&host, 2);
    host.clear();
    let id = ParamId::comp(CompField::Threshold);
    let k = h.st.control_rect(id, false).expect("threshold knob");
    h.drag(&host, k.center(), k.center() + vec2(0.0, 40.0));
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(id)));
    assert_eq!(calls.last(), Some(&Call::End(id)));
    assert!(host.get_plain(id) < -18.0, "{}", host.get_plain(id));
    // Sidechain filter switch: one edit, on.
    host.clear();
    let on = ParamId::comp(CompField::ScHpfOn);
    h.click(&host, h.st.comp_hpf_rect().center());
    assert_eq!(
        host.calls(),
        vec![Call::Begin(on), Call::Set(on, 1.0), Call::End(on)]
    );
}

#[test]
fn the_transfer_curve_is_the_compressors_own() {
    use mastering_protocol::CompField;
    let host = Host::new();
    for (f, v) in [
        (CompField::Threshold, -30.0),
        (CompField::Ratio, 4.0),
        (CompField::Makeup, 3.0),
        (CompField::Mix, 70.0),
    ] {
        host.state.borrow_mut().set(ParamId::comp(f), v);
    }
    let s = mastering_ui::comp_settings(&host);
    let r = Rect::from_min_size(Pos2::ZERO, vec2(720.0, 720.0));
    let pts = mastering_ui::transfer_points(r, &s, 72);
    for (i, p) in pts.iter().enumerate() {
        let x = mastering_ui::CURVE_LO_DB + f64::from(i as u32);
        let want = mastering_dsp::compressor::transfer_db(x, &s)
            .clamp(mastering_ui::CURVE_LO_DB, mastering_ui::CURVE_HI_DB);
        let got = mastering_ui::CURVE_LO_DB + f64::from(720.0 - p.y) / 10.0;
        assert!((got - want).abs() < 1e-3, "x {x}: {got} vs {want}");
    }
}

#[test]
fn history_fills_at_sixty_columns_a_second() {
    use mastering_analysis::MeterFrame;
    use mastering_ui::{HISTORY_LEN, History};
    let mut h = History::default();
    let quiet = MeterFrame::default();
    // Half a second at 120 frames/s: 30 columns, whatever the rate.
    for _ in 0..60 {
        h.push(&quiet, 1.0 / 120.0);
    }
    let loud = MeterFrame {
        comp_gr_db: 4.0,
        in_peak: [0.5, 0.25],
        ..MeterFrame::default()
    };
    h.push(&loud, 1.0 / 60.0);
    let cols: Vec<_> = h.iter().collect();
    assert_eq!(cols.len(), HISTORY_LEN);
    let last = cols[HISTORY_LEN - 1];
    assert_eq!(last.comp_gr_db, 4.0);
    assert!((last.input_db - 20.0 * 0.5f32.log10()).abs() < 1e-4);
    // The 30 columns before it are silent, at no gain reduction.
    assert!(
        cols[HISTORY_LEN - 31..HISTORY_LEN - 1]
            .iter()
            .all(|c| c.comp_gr_db == 0.0 && c.input_db == f32::NEG_INFINITY)
    );
    // After a long pause (editor hidden) the reading lands in one column,
    // not smeared over the hour.
    h.push(&loud, 3600.0);
    assert_eq!(h.iter().filter(|c| c.comp_gr_db == 4.0).count(), 1);
}

#[test]
fn the_limiter_page_edits_its_own_parameters_in_single_gestures() {
    use mastering_protocol::LimiterField;
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::Limiter;
    h.idle(&host, 2);
    host.clear();
    // Ceiling knob: one gesture, ceiling only.
    let id = ParamId::limiter(LimiterField::Ceiling);
    let k = h.st.control_rect(id, false).expect("ceiling knob");
    h.drag(&host, k.center(), k.center() + vec2(0.0, 40.0));
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(id)));
    assert_eq!(calls.last(), Some(&Call::End(id)));
    assert!(host.get_plain(id) < -1.0);
    // Auto release: one edit, off.
    host.clear();
    let ar = ParamId::limiter(LimiterField::AutoRelease);
    h.click(&host, h.st.limiter_switch_rect(0).center());
    assert_eq!(
        host.calls(),
        vec![Call::Begin(ar), Call::Set(ar, 0.0), Call::End(ar)]
    );
    // 8× on the right half, one edit; clicking the lit half does nothing.
    host.clear();
    let tp = ParamId::limiter(LimiterField::TpOversampling);
    let seg = h.st.limiter_switch_rect(1);
    h.click(&host, seg.right_center() - vec2(10.0, 0.0));
    h.click(&host, seg.right_center() - vec2(10.0, 0.0));
    assert_eq!(
        host.calls(),
        vec![Call::Begin(tp), Call::Set(tp, 1.0), Call::End(tp)]
    );
}

#[test]
fn the_ceiling_note_says_what_is_guaranteed() {
    assert!(mastering_ui::CEILING_NOTE.contains("BS.1770"));
    assert!(mastering_ui::CEILING_NOTE.contains("4×"));
}

#[test]
fn the_release_label_says_it_is_a_base_under_auto_release() {
    use mastering_protocol::LimiterField;
    let texts = |host: &Host| {
        let mut h = Harness::new();
        h.st.page = Page::Limiter;
        h.idle(host, 2);
        let input = RawInput {
            screen_rect: Some(full()),
            time: Some(10.0),
            ..Default::default()
        };
        let st = &mut h.st;
        let out = h
            .ctx
            .run_ui(input, |ui| draw(ui, host, &AnalysisView::default(), st));
        text_sizes(&out.shapes)
            .into_iter()
            .map(|(_, s)| s)
            .collect::<Vec<_>>()
    };
    let host = Host::new();
    assert!(texts(&host).iter().any(|s| s == "Release (base)"));
    host.state
        .borrow_mut()
        .set(ParamId::limiter(LimiterField::AutoRelease), 0.0);
    let t = texts(&host);
    assert!(t.iter().any(|s| s == "Release") && !t.iter().any(|s| s == "Release (base)"));
}

#[test]
fn the_preset_arrows_load_a_preset_in_one_gesture() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let factory = mastering_ui::presets::factory();
    assert_eq!(h.st.presets.label(&host.state.borrow()), "Init");
    let [prev, _, next] = h.st.browser_rects();
    host.clear();
    h.click(&host, next.center());
    assert!(
        mastering_ui::presets::same_setting(&host.state.borrow(), &factory[1].state),
        "next loads the second factory preset"
    );
    // Every begin, then every set, then every end: one host gesture.
    let calls = host.calls();
    let n = calls.len() / 3;
    assert!(n > 0 && calls.len() == 3 * n);
    assert!(calls[..n].iter().all(|c| matches!(c, Call::Begin(_))));
    assert!(calls[n..2 * n].iter().all(|c| matches!(c, Call::Set(..))));
    assert!(calls[2 * n..].iter().all(|c| matches!(c, Call::End(_))));
    assert_eq!(h.st.presets.label(&host.state.borrow()), factory[1].name);

    // A change marks the preset as modified; back to the previous one.
    host.state.borrow_mut().set(ParamId::OUTPUT_GAIN, -3.0);
    assert_eq!(
        h.st.presets.label(&host.state.borrow()),
        format!("{} *", factory[1].name)
    );
    h.click(&host, prev.center());
    assert_eq!(*host.state.borrow(), factory[0].state);
    h.click(&host, prev.center());
    assert_eq!(
        *host.state.borrow(),
        factory.last().unwrap().state,
        "wraps around"
    );
}

#[test]
fn user_presets_save_load_and_survive_a_bad_file() {
    let dir = std::env::temp_dir().join(format!("sonder-presets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut lib = mastering_ui::PresetLibrary::new(Some(dir.join("Presets")));
    lib.scan();
    assert!(
        lib.user_presets().is_empty() && lib.message().is_none(),
        "no folder is no preset"
    );

    let mut state = EngineState::default();
    state.set(ParamId::comp(CompField::Ratio), 4.0);
    lib.save("Bus/Master", &state).unwrap();
    assert!(
        dir.join("Presets/Bus_Master.json").exists(),
        "folder created on demand"
    );
    assert!(lib.save("  ", &state).is_err());
    assert!(lib.message().is_some());

    std::fs::write(dir.join("Presets/broken.json"), "{ not json").unwrap();
    lib.scan();
    assert_eq!(lib.user_presets().len(), 1);
    assert_eq!(lib.user_presets()[0].name, "Bus/Master");
    assert_eq!(lib.user_presets()[0].state, state, "bit-exact round trip");
    assert!(lib.message().unwrap().contains("broken.json"));

    let host = Host::new();
    let p = lib.user_presets()[0].clone();
    lib.load(&host, &p);
    assert_eq!(*host.state.borrow(), state);
    assert_eq!(lib.label(&host.state.borrow()), "Bus/Master");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every call is a begin, then every set, then every end (or nothing).
fn assert_one_gesture(calls: &[Call]) {
    let n = calls.len() / 3;
    assert_eq!(calls.len(), 3 * n, "{calls:?}");
    assert!(
        calls[..n].iter().all(|c| matches!(c, Call::Begin(_))),
        "{calls:?}"
    );
    assert!(
        calls[n..2 * n].iter().all(|c| matches!(c, Call::Set(..))),
        "{calls:?}"
    );
    assert!(
        calls[2 * n..].iter().all(|c| matches!(c, Call::End(_))),
        "{calls:?}"
    );
}

#[test]
fn undo_and_redo_restore_editor_gestures_only() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let [_, _, undo, redo] = h.st.header_button_rects();
    let comp = ParamId::comp(CompField::Bypass);
    let power = power_rect(card_rects(chain_row())[2]).center();
    h.click(&host, power);
    assert_eq!(host.get_plain(comp), 0.0);
    // Automation is not an editor gesture: not recorded, not undone.
    host.state.borrow_mut().set(ParamId::OUTPUT_GAIN, -2.0);
    h.idle(&host, 2);
    assert!(h.st.snapshots.can_undo() && !h.st.snapshots.can_redo());

    host.clear();
    h.click(&host, undo.center());
    assert_eq!(host.get_plain(comp), 1.0);
    assert_eq!(
        host.get_plain(ParamId::OUTPUT_GAIN),
        -2.0,
        "only the gesture is undone"
    );
    assert_one_gesture(&host.calls());
    assert!(!h.st.snapshots.can_undo() && h.st.snapshots.can_redo());

    h.click(&host, redo.center());
    assert_eq!(host.get_plain(comp), 0.0);
    // A new gesture clears the redo stack.
    h.click(&host, undo.center());
    h.click(&host, power);
    assert!(!h.st.snapshots.can_redo());
}

#[test]
fn snapshots_restore_each_slot_exactly() {
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let [_, copy, undo, _] = h.st.header_button_rects();
    let slot = |h: &Harness, i: usize| h.st.snapshot_slot_rect(i).center();
    let a = *host.state.borrow();

    // First switch to B: B starts as a copy of A, nothing to send.
    host.clear();
    let to_b = slot(&h, 1);
    h.click(&host, to_b);
    assert_eq!(h.st.snapshots.active(), 1);
    assert!(host.calls().is_empty(), "{:?}", host.calls());

    h.click(&host, power_rect(card_rects(chain_row())[6]).center());
    let b = *host.state.borrow();
    assert_ne!(a, b);

    host.clear();
    let to_a = slot(&h, 0);
    h.click(&host, to_a);
    assert_eq!(*host.state.borrow(), a, "back to A, bit for bit");
    assert_one_gesture(&host.calls());
    let to_b = slot(&h, 1);
    h.click(&host, to_b);
    assert_eq!(*host.state.borrow(), b);

    // Copy B into D, then D is B, and A is untouched.
    h.click(&host, copy.center());
    let to_d = slot(&h, 3);
    h.click(&host, to_d);
    assert_eq!(h.st.snapshots.active(), 1, "a copy does not switch");
    let to_a = slot(&h, 0);
    h.click(&host, to_a);
    assert_eq!(*host.state.borrow(), a);
    let to_d = slot(&h, 3);
    h.click(&host, to_d);
    assert_eq!(*host.state.borrow(), b);
    // A switch is an undo step.
    h.click(&host, undo.center());
    h.idle(&host, 1);
    assert!(h.st.snapshots.can_redo());
    // The bank reached the host for the session.
    assert_eq!(host.saved_bank().map(|b| b.active), Some(3));
}

// --- É8: dynamic EQ page ------------------------------------------------

#[test]
fn dynamic_eq_band_is_switched_on_where_asked_and_dragged_in_one_gesture() {
    use mastering_protocol::DynEqField;
    use mastering_ui::{handle_position, read_dyn_band};
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::DynamicEq;
    h.idle(&host, 2);
    let map = h.map();
    // Double-click on an empty spot: band 1 comes on at that frequency.
    host.clear();
    h.double_click(&host, map.pos(1_000.0, 18.0));
    let (f, e) = (
        ParamId::dyn_eq(0, DynEqField::Freq),
        ParamId::dyn_eq(0, DynEqField::Enabled),
    );
    assert_one_gesture(&host.calls());
    assert!(read_dyn_band(&host, 0).enabled);
    assert!(
        (host.get_plain(f) / 1_000.0 - 1.0).abs() < 0.02,
        "{}",
        host.get_plain(f)
    );
    assert_eq!(h.st.dyn_band, 0);
    assert!(host.calls().contains(&Call::Set(e, 1.0)));

    // Drag its handle: frequency and range in one gesture.
    let from = handle_position(&map, &read_dyn_band(&host, 0));
    host.clear();
    h.drag(&host, from, map.pos(2_000.0, -9.0));
    let r = ParamId::dyn_eq(0, DynEqField::Range);
    let calls = host.calls();
    assert_eq!(&calls[..2], &[Call::Begin(f), Call::Begin(r)]);
    assert_eq!(&calls[calls.len() - 2..], &[Call::End(f), Call::End(r)]);
    let band = read_dyn_band(&host, 0);
    assert!(
        (band.freq_hz / 2_000.0 - 1.0).abs() < 0.03,
        "{}",
        band.freq_hz
    );
    assert!((band.range_db + 9.0).abs() < 0.3, "{}", band.range_db);
    assert!(h.st.open_edits().is_empty());

    // Double-click on the handle: the band goes off.
    host.clear();
    h.double_click(&host, handle_position(&map, &band));
    assert_eq!(
        host.calls(),
        vec![Call::Begin(e), Call::Set(e, 0.0), Call::End(e)]
    );
}

#[test]
fn dynamic_eq_controls_edit_the_selected_band() {
    use mastering_protocol::{DynEqField, DynEqMode, EqChannel};
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::DynamicEq;
    h.idle(&host, 2);
    h.click(&host, h.st.dyn_chip_rect(2).center());
    assert_eq!(h.st.dyn_band, 2);
    let id = |f| ParamId::dyn_eq(2, f);

    host.clear();
    h.click(&host, h.st.dyn_switch_rect(0).center());
    let e = id(DynEqField::Enabled);
    assert_eq!(
        host.calls(),
        vec![Call::Begin(e), Call::Set(e, 1.0), Call::End(e)]
    );
    // Below: right half of the mode selector.
    let m = h.st.dyn_switch_rect(1);
    h.click(&host, pos2(m.right() - 10.0, m.center().y));
    assert_eq!(
        host.get_plain(id(DynEqField::Mode)),
        DynEqMode::Below as u8 as f64
    );
    // Side: last third of the channel selector.
    let c = h.st.dyn_switch_rect(2);
    h.click(&host, pos2(c.right() - 10.0, c.center().y));
    assert_eq!(
        host.get_plain(id(DynEqField::Channel)),
        EqChannel::Side as u8 as f64
    );
    // A knob drag is one gesture on the band's own parameter.
    let t = id(DynEqField::Threshold);
    let k = h.st.control_rect(t, false).expect("threshold knob");
    host.clear();
    h.drag(&host, k.center(), k.center() - vec2(0.0, 40.0));
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(t)));
    assert_eq!(calls.last(), Some(&Call::End(t)));
    assert!(calls.iter().all(|c| match c {
        Call::Begin(i) | Call::End(i) | Call::Set(i, _) => *i == t,
        Call::Resize(..) => false,
    }));
    // Band 1 untouched.
    assert!(!mastering_ui::read_dyn_band(&host, 0).enabled);
}

#[test]
fn live_gain_takes_the_sign_of_the_range_and_stays_within_it() {
    use mastering_ui::live_gain_db;
    let mut b = mastering_ui::read_dyn_band(&Host::new(), 0);
    assert_eq!(live_gain_db(&b, 3.0), 0.0, "off: no gain");
    b.enabled = true;
    b.range_db = -6.0;
    assert_eq!(live_gain_db(&b, 3.0), -3.0);
    assert_eq!(live_gain_db(&b, 9.0), -6.0);
    b.range_db = 4.0;
    assert_eq!(live_gain_db(&b, 3.0), 3.0);
}

// --- É9: multiband and imager pages -------------------------------------

#[test]
fn multiband_crossover_drags_in_one_gesture_and_tags_toggle() {
    use mastering_protocol::{MbBandField, MbField};
    use mastering_ui::{mb_settings, xover_grip};
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::Multiband;
    h.idle(&host, 2);
    let map = h.map();
    // Default: 3 bands, so 2 crossovers on screen.
    let s = mb_settings(&host);
    assert_eq!(s.band_count.bands(), 3);
    let x2 = ParamId::mb(MbField::Xover2);
    let grip = xover_grip(&map, s.crossovers()[1]);
    host.clear();
    h.drag(&host, grip.center(), pos2(map.x(2_000.0), grip.center().y));
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(x2)));
    assert_eq!(calls.last(), Some(&Call::End(x2)));
    assert!(calls.iter().all(|c| match c {
        Call::Begin(i) | Call::End(i) | Call::Set(i, _) => *i == x2,
        Call::Resize(..) => false,
    }));
    assert!(
        (host.get_plain(x2) / 2_000.0 - 1.0).abs() < 0.03,
        "{}",
        host.get_plain(x2)
    );

    // 4 bands: right half of the selector, one edit.
    let seg = h.st.mb_count_rect();
    host.clear();
    h.click(&host, pos2(seg.right() - 10.0, seg.center().y));
    let bc = ParamId::mb(MbField::BandCount);
    assert_eq!(
        host.calls(),
        vec![Call::Begin(bc), Call::Set(bc, 1.0), Call::End(bc)]
    );

    // Solo of band 2, one edit; its bypass too.
    for (k, f) in [(0, MbBandField::Solo), (1, MbBandField::Bypass)] {
        host.clear();
        h.click(&host, h.st.mb_tag_rect(1, k).center());
        let id = ParamId::mb_band(1, f);
        assert_eq!(
            host.calls(),
            vec![Call::Begin(id), Call::Set(id, 1.0), Call::End(id)]
        );
    }
    assert!(h.st.open_edits().is_empty());
}

#[test]
fn imager_mono_bass_and_width_knob_are_host_gestures() {
    use mastering_protocol::ImagerField;
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::Imager;
    h.idle(&host, 2);
    let mb = ParamId::imager(ImagerField::MonoBass);
    host.clear();
    h.click(&host, h.st.imager_mono_rect().center());
    assert_eq!(
        host.calls(),
        vec![Call::Begin(mb), Call::Set(mb, 1.0), Call::End(mb)]
    );
    let w = ParamId::imager(ImagerField::Width4);
    let k = h.st.control_rect(w, false).expect("width knob");
    host.clear();
    h.drag(&host, k.center(), k.center() - vec2(0.0, 50.0));
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(w)));
    assert_eq!(calls.last(), Some(&Call::End(w)));
    assert!(host.get_plain(w) > 100.0);
    // Crossovers of the imager are its own parameters.
    let x1 = ParamId::imager(ImagerField::Xover1);
    assert!(h.st.control_rect(x1, false).is_some());
}

#[test]
fn band_edges_and_scope_points() {
    use mastering_ui::{band_edges, scope_points};
    let e = band_edges([120.0, 1_000.0, 5_000.0], 3);
    assert_eq!(
        e,
        vec![(20.0, 120.0), (120.0, 1_000.0), (1_000.0, 20_000.0)]
    );
    assert_eq!(band_edges([120.0, 1_000.0, 5_000.0], 4).len(), 4);
    // Mono goes up, side across; full scale at the rim.
    let c = pos2(100.0, 100.0);
    let p = scope_points(&[1.0, 1.0, 0.0], &[1.0, -1.0, 0.0], c, 50.0);
    assert_eq!(p, vec![pos2(100.0, 50.0), pos2(150.0, 100.0), c]);
}

// --- É10: exciter page --------------------------------------------------

#[test]
fn exciter_selectors_and_tone_handle_are_host_gestures() {
    use mastering_protocol::{ExciterCharacter, ExciterField};
    use mastering_ui::{exciter_settings, xover_grip};
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::Exciter;
    h.idle(&host, 2);
    // Hard clip: last quarter of the character selector.
    let ch = h.st.exciter_switch_rect(0);
    let c = ParamId::exciter(ExciterField::Character);
    host.clear();
    h.click(&host, pos2(ch.right() - 10.0, ch.center().y));
    assert_eq!(
        host.calls(),
        vec![Call::Begin(c), Call::Set(c, 3.0), Call::End(c)]
    );
    assert_eq!(
        exciter_settings(&host).character,
        ExciterCharacter::HardClip
    );
    // 1x: first third of the oversampling selector.
    let os = h.st.exciter_switch_rect(1);
    let o = ParamId::exciter(ExciterField::Oversampling);
    h.click(&host, pos2(os.left() + 10.0, os.center().y));
    assert_eq!(host.get_plain(o), 0.0);
    // The tone handle drags the tone, one gesture.
    let map = h.map();
    let t = ParamId::exciter(ExciterField::Tone);
    let grip = xover_grip(&map, exciter_settings(&host).tone_hz);
    host.clear();
    h.drag(&host, grip.center(), pos2(map.x(6_000.0), grip.center().y));
    let calls = host.calls();
    assert_eq!(calls.first(), Some(&Call::Begin(t)));
    assert_eq!(calls.last(), Some(&Call::End(t)));
    assert!(
        (host.get_plain(t) / 6_000.0 - 1.0).abs() < 0.03,
        "{}",
        host.get_plain(t)
    );
}

#[test]
fn transfer_curve_keeps_small_signals_and_saturates_large_ones() {
    use mastering_protocol::ExciterCharacter;
    use mastering_ui::saturated;
    for c in [
        ExciterCharacter::Tape,
        ExciterCharacter::WarmClip,
        ExciterCharacter::HardClip,
    ] {
        // Odd curves: symmetric, monotonic, below the input at full scale.
        let y = saturated(c, 12.0, 1.0);
        assert!((saturated(c, 12.0, -1.0) + y).abs() < 1e-9, "{c:?}");
        assert!(y < 1.0 && y > 0.0, "{c:?}: {y}");
        assert!(saturated(c, 12.0, 0.5) <= y + 1e-12);
    }
}

// --- AI panel (ADR 0007 É7) ----------------------------------------------------

mod ai {
    use std::sync::{Arc, Mutex};

    use mastering_protocol::bridge::{Author, Change, EntryChange, EntryStatus, HistoryEntry};
    use mastering_protocol::{ParamChange, ParamId, apply_changes};
    use mastering_ui::{AgentHandle, AgentLink};

    use super::{Call, Harness, Host};

    /// The plugin's journal, reduced to what the editor uses.
    #[derive(Default)]
    pub struct Link {
        pub control: Mutex<bool>,
        pub entries: Mutex<Vec<HistoryEntry>>,
    }

    impl AgentLink for Link {
        fn agent_control(&self) -> bool {
            *self.control.lock().unwrap()
        }
        fn set_agent_control(&self, on: bool) {
            *self.control.lock().unwrap() = on;
        }
        fn client(&self) -> Option<(String, f64)> {
            Some(("sonder-mcp 0.5.0".into(), 12.0))
        }
        fn history(&self) -> Vec<HistoryEntry> {
            self.entries.lock().unwrap().iter().rev().cloned().collect()
        }
        fn set_status(&self, id: u64, status: EntryStatus) {
            for e in self.entries.lock().unwrap().iter_mut() {
                if e.id == id {
                    e.status = status;
                }
            }
        }
        fn set_change_on(&self, id: u64, index: usize, on: bool) {
            for e in self.entries.lock().unwrap().iter_mut() {
                if e.id == id {
                    e.changes[index].on = on;
                }
            }
        }
    }

    /// The agent applies `changes` (the host now holds them) and the
    /// journal records them as a proposal.
    fn propose(link: &Link, host: &Host, id: u64, changes: &[ParamChange]) {
        let mut state = *host.state.borrow();
        let applied = apply_changes(&mut state, changes).unwrap();
        *host.state.borrow_mut() = state;
        link.entries.lock().unwrap().push(HistoryEntry {
            id,
            author: Author::Agent,
            client: "sonder-mcp 0.5.0".into(),
            rationale: Some("Lower ceiling, a bit more level.".into()),
            status: EntryStatus::Listening,
            changes: applied
                .iter()
                .map(|c| EntryChange {
                    change: Change::from(c),
                    on: true,
                })
                .collect(),
            age_seconds: 3.0,
        });
    }

    fn get(host: &Host, key: &str) -> f64 {
        host.state.borrow().get(ParamId::from_key(key).unwrap())
    }

    /// Every write of the panel is a complete host gesture.
    fn gestures_closed(host: &Host) {
        let calls = host.calls();
        let begins = calls.iter().filter(|c| matches!(c, Call::Begin(_))).count();
        let ends = calls.iter().filter(|c| matches!(c, Call::End(_))).count();
        assert_eq!(begins, ends, "{calls:?}");
    }

    #[test]
    fn a_proposal_is_heard_then_kept_in_part_or_reverted() {
        let host = Host::new();
        let link = Arc::new(Link::default());
        let mut h = Harness::new();
        h.st.agent = Some(AgentHandle(link.clone()));
        h.idle(&host, 2);

        // The header button opens the panel; agent control is off.
        let b = h.st.ai_button_rect();
        assert!(b.is_positive(), "AI button drawn");
        h.click(&host, b.center());
        assert!(h.st.ai_open);
        let allow = h.st.ai_rects().allow.expect("off: allow button");
        h.click(&host, allow.center());
        assert!(link.agent_control());
        assert!(host.calls().is_empty(), "the switch is not a parameter");

        // A proposal of two changes, already applied.
        propose(
            &link,
            &host,
            1,
            &[
                ParamChange::new("limiter.ceiling_db", -2.0),
                ParamChange::new("output.gain_db", 1.5),
            ],
        );
        h.idle(&host, 1);
        let rects = h.st.ai_rects().clone();
        assert_eq!(rects.changes.len(), 2);

        // Leave the gain out: back to its old value, in the journal too.
        h.click(&host, rects.changes[1].center());
        assert_eq!(get(&host, "output.gain_db"), 0.0);
        assert_eq!(get(&host, "limiter.ceiling_db"), -2.0);
        assert!(!link.history()[0].changes[1].on);

        // Before: every old value; After: the changes left in.
        let ab = rects.before_after.unwrap();
        h.click(&host, ab.left_center() + egui::vec2(20.0, 0.0));
        assert_eq!(get(&host, "limiter.ceiling_db"), -1.0);
        h.click(&host, ab.right_center() - egui::vec2(20.0, 0.0));
        assert_eq!(get(&host, "limiter.ceiling_db"), -2.0);
        assert_eq!(get(&host, "output.gain_db"), 0.0);

        // Keep from "before": the kept changes come back.
        h.click(&host, ab.left_center() + egui::vec2(20.0, 0.0));
        h.click(&host, rects.keep.unwrap().center());
        assert_eq!(get(&host, "limiter.ceiling_db"), -2.0);
        assert_eq!(get(&host, "output.gain_db"), 0.0);
        assert_eq!(link.history()[0].status, EntryStatus::Kept);
        gestures_closed(&host);

        // A second proposal, reverted: every value back.
        propose(
            &link,
            &host,
            2,
            &[ParamChange::new("limiter.ceiling_db", -3.0)],
        );
        h.idle(&host, 1);
        let revert = h.st.ai_rects().revert.unwrap();
        h.click(&host, revert.center());
        assert_eq!(get(&host, "limiter.ceiling_db"), -2.0);
        assert_eq!(link.history()[0].status, EntryStatus::Reverted);
        assert!(h.st.ai_rects().changes.is_empty(), "nothing waiting");
        gestures_closed(&host);
        assert!(h.st.open_edits().is_empty());

        // A module card closes the panel.
        let card = mastering_ui::card_rects(
            mastering_ui::mock::MockLayout::new(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                h.screen,
            ))
            .chain,
        )[0];
        h.click(&host, card.center());
        assert!(!h.st.ai_open);
    }

    #[test]
    fn without_a_bridge_there_is_no_ai_button() {
        let host = Host::new();
        let mut h = Harness::new();
        h.idle(&host, 2);
        assert!(!h.st.ai_button_rect().is_positive());
    }
}

/// The reference panel (É8): header button, load, listen, level match,
/// share, unload; none of it touches a parameter.
mod reference {
    use std::sync::{Arc, Mutex};

    use mastering_ui::{RefStatus, RefSummary, ReferenceHandle, ReferenceLink};

    use super::{Harness, Host};

    #[derive(Default)]
    pub struct Link {
        pub loaded: Mutex<Option<Arc<RefSummary>>>,
        pub chosen: Mutex<u32>,
        pub listen: Mutex<bool>,
        pub gain: Mutex<f32>,
        pub shared: Mutex<bool>,
        pub seek: Mutex<f64>,
        pub looped: Mutex<Option<(f64, f64)>>,
    }

    pub fn summary() -> RefSummary {
        let freqs: Vec<f32> = (0..64)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 63.0))
            .collect();
        RefSummary {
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
                .map(|f| -30.0 - 4.5 * (f / 100.0).log2().max(0.0))
                .collect(),
            overview: vec![0.5; 600],
            freqs,
        }
    }

    impl ReferenceLink for Link {
        fn reference(&self) -> Option<Arc<RefSummary>> {
            self.loaded.lock().unwrap().clone()
        }
        fn status(&self) -> RefStatus {
            RefStatus::Idle
        }
        fn choose_file(&self) {
            *self.chosen.lock().unwrap() += 1;
            *self.loaded.lock().unwrap() = Some(Arc::new(summary()));
        }
        fn unload(&self) {
            *self.loaded.lock().unwrap() = None;
            *self.listen.lock().unwrap() = false;
        }
        fn listening(&self) -> bool {
            *self.listen.lock().unwrap()
        }
        fn set_listening(&self, on: bool) {
            *self.listen.lock().unwrap() = on;
        }
        fn set_gain_db(&self, db: f32) {
            *self.gain.lock().unwrap() = db;
        }
        fn shared(&self) -> bool {
            *self.shared.lock().unwrap()
        }
        fn set_shared(&self, on: bool) {
            *self.shared.lock().unwrap() = on;
        }
        fn position_s(&self) -> f64 {
            *self.seek.lock().unwrap()
        }
        fn seek_s(&self, s: f64) {
            *self.seek.lock().unwrap() = s;
        }
        fn loop_s(&self) -> Option<(f64, f64)> {
            *self.looped.lock().unwrap()
        }
        fn set_loop_s(&self, range: Option<(f64, f64)>) {
            *self.looped.lock().unwrap() = range;
        }
    }

    #[test]
    fn a_reference_is_loaded_heard_shared_and_unloaded() {
        let host = Host::new();
        let link = Arc::new(Link::default());
        let mut h = Harness::new();
        h.st.reference = Some(ReferenceHandle(link.clone()));
        h.idle(&host, 2);

        let b = h.st.ref_button_rect();
        assert!(b.is_positive(), "REF button drawn");
        h.click(&host, b.center());
        assert!(h.st.ref_open);
        let load = h.st.ref_rects().load.expect("empty: load button");
        h.click(&host, load.center());
        assert_eq!(*link.chosen.lock().unwrap(), 1);
        h.idle(&host, 1);

        // Mix / Ref selector.
        let listen = h.st.ref_rects().listen.expect("loaded: selector");
        h.click(&host, listen.right_center() - egui::vec2(10.0, 0.0));
        assert!(link.listening());
        h.click(&host, listen.left_center() + egui::vec2(10.0, 0.0));
        assert!(!link.listening());

        // Level match off: the reference plays as is.
        let matched = h.st.ref_rects().matched.unwrap();
        h.click(&host, matched.center());
        h.idle(&host, 1);
        assert_eq!(*link.gain.lock().unwrap(), 0.0);

        // Timeline: a click moves, a drag loops, a double-click unloops.
        let tl = h.st.ref_rects().timeline.unwrap();
        h.click(&host, tl.center());
        assert!(
            (link.position_s() - 107.0).abs() < 2.0,
            "{}",
            link.position_s()
        );
        h.drag(
            &host,
            tl.left_center() + egui::vec2(tl.width() * 0.25, 0.0),
            tl.left_center() + egui::vec2(tl.width() * 0.5, 0.0),
        );
        let (a, z) = link.loop_s().expect("loop set");
        assert!((a - 53.5).abs() < 8.0 && (z - 107.0).abs() < 3.0, "{a} {z}");
        h.double_click(&host, tl.center());
        assert!(link.loop_s().is_none());

        let share = h.st.ref_rects().share.unwrap();
        h.click(&host, share.center());
        assert!(link.shared());

        let unload = h.st.ref_rects().unload.unwrap();
        h.click(&host, unload.center());
        assert!(link.reference().is_none());
        assert!(host.calls().is_empty(), "no parameter touched");
    }

    #[test]
    fn no_ref_button_without_a_reference_player() {
        let host = Host::new();
        let mut h = Harness::new();
        h.idle(&host, 2);
        assert!(!h.st.ref_button_rect().is_positive());
    }
}

#[test]
fn a_modified_user_preset_saves_from_the_header_and_deletes() {
    let dir = std::env::temp_dir().join(format!("sonder-presets-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let host = Host::new();
    let mut h = Harness::new();
    h.st.presets = mastering_ui::PresetLibrary::new(Some(dir.join("Presets")));
    let mut state = EngineState::default();
    state.set(ParamId::comp(CompField::Ratio), 4.0);
    h.st.presets.save("Master", &state).unwrap();
    let p = h.st.presets.user_presets()[0].clone();
    h.st.presets.load(&host, &p);
    h.idle(&host, 2);
    assert!(h.st.preset_save_rect().is_none(), "unchanged: no Save");

    // Modified: Save appears next to the name and writes over the file.
    host.state
        .borrow_mut()
        .set(ParamId::comp(CompField::Ratio), 2.0);
    h.idle(&host, 2);
    let save = h.st.preset_save_rect().expect("Save shown");
    h.click(&host, save.center());
    h.idle(&host, 1);
    h.st.presets.scan();
    let saved = &h.st.presets.user_presets()[0];
    assert_eq!(saved.name, "Master");
    assert_eq!(saved.state, *host.state.borrow());
    assert!(h.st.preset_save_rect().is_none(), "saved: no Save");

    // A factory preset modified offers no Save (it cannot be written).
    let f = mastering_ui::presets::factory()[1].clone();
    h.st.presets.load(&host, &f);
    host.state
        .borrow_mut()
        .set(ParamId::comp(CompField::Ratio), 3.0);
    h.idle(&host, 2);
    assert!(h.st.preset_save_rect().is_none());
    assert!(h.st.presets.save_current(&host.state.borrow()).is_err());

    // Delete: the file goes, factory names are refused.
    assert!(h.st.presets.delete(&f.name).is_err());
    h.st.presets.delete("Master").unwrap();
    assert!(h.st.presets.user_presets().is_empty());
    assert!(!dir.join("Presets/Master.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delta_buttons_toggle_listening_without_touching_the_host() {
    use mastering_protocol::{ChainModule, Listen, ListenTap};
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    let page = h.st.page;
    host.clear();
    // Slot 2 in the default order is the compressor; slot 6 the limiter.
    h.click(&host, h.st.delta_rect(2).center());
    assert_eq!(
        h.st.listen,
        Listen::Delta(ListenTap::Module(ChainModule::Compressor))
    );
    h.click(&host, h.st.delta_rect(6).center());
    assert_eq!(h.st.listen, Listen::Delta(ListenTap::Limiter));
    h.click(&host, h.st.delta_rect(6).center());
    assert_eq!(h.st.listen, Listen::Off);
    assert!(host.calls().is_empty(), "not a parameter");
    assert_eq!(h.st.page, page, "the delta button does not open the page");
}

#[test]
fn solo_buttons_toggle_listening_and_exclude_delta() {
    use mastering_protocol::{ChainModule, Listen, ListenTap};
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    host.clear();
    h.click(&host, h.st.solo_rect(0).center());
    assert_eq!(h.st.listen, Listen::Solo(ChainModule::Eq));
    h.click(&host, h.st.delta_rect(2).center());
    assert_eq!(
        h.st.listen,
        Listen::Delta(ListenTap::Module(ChainModule::Compressor)),
        "one listening control at a time"
    );
    h.click(&host, h.st.solo_rect(2).center());
    h.click(&host, h.st.solo_rect(2).center());
    assert_eq!(h.st.listen, Listen::Off);
    assert_eq!(h.st.solo_rect(6), egui::Rect::NOTHING, "no limiter solo");
    assert!(host.calls().is_empty(), "not a parameter");
}

#[test]
fn monitor_buttons_set_the_ear_matrix_without_touching_the_host() {
    use mastering_protocol::{Monitor, MonitorMode};
    let host = Host::new();
    let mut h = Harness::new();
    h.idle(&host, 2);
    host.clear();
    h.click(&host, h.st.monitor_rect(0).center());
    assert_eq!(h.st.monitor.mode, MonitorMode::Mono);
    h.click(&host, h.st.monitor_rect(1).center());
    assert_eq!(
        h.st.monitor.mode,
        MonitorMode::Side,
        "mono and side exclude each other"
    );
    h.click(&host, h.st.monitor_rect(2).center());
    assert!(h.st.monitor.swap);
    h.click(&host, h.st.monitor_rect(1).center());
    h.click(&host, h.st.monitor_rect(2).center());
    assert_eq!(h.st.monitor, Monitor::default());
    assert!(host.calls().is_empty(), "not a parameter");
}

#[test]
fn hear_button_listens_to_the_compressor_sidechain() {
    use mastering_protocol::Listen;
    let host = Host::new();
    let mut h = Harness::new();
    h.st.page = Page::Compressor;
    h.idle(&host, 2);
    host.clear();
    h.click(&host, h.st.comp_hear_rect().center());
    assert_eq!(h.st.listen, Listen::Sidechain);
    h.click(&host, h.st.comp_hear_rect().center());
    assert_eq!(h.st.listen, Listen::Off);
    assert!(host.calls().is_empty(), "not a parameter");
}
