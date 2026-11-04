//! Sonder's editor (ADR 0002 §3.6).
//!
//! The UI never touches truce or the audio object. It reads and writes
//! parameters through [`ParamAccess`], which the plugin adapter
//! implements over the host, so every gesture is a host edit
//! (`begin_edit` / `set_plain` / `end_edit`) and Logic's automation stays
//! consistent. The EQ curve is computed from the parameter values with
//! the pure `mastering_dsp::eq_magnitude_db`.

use mastering_protocol::{EQ_BAND_COUNT, EqBand, EqChannel, EqField, FilterType, ParamId, Slope};

mod ai_view;
mod analysis;
mod brand;
mod comp_view;
mod controls;
mod dyn_eq_view;
mod eq_view;
mod exciter_view;
mod imager_view;
mod lim_view;
pub mod mock;
pub mod mock4;
pub mod mock5;
mod multiband_view;
mod paint;
mod panels;
pub mod presets;
mod ref_view;
pub mod scale;
mod shell;
pub mod snapshots;
pub mod theme;

pub use ai_view::{AgentHandle, AgentLink, AiAction, AiRects, act as ai_act, waiting};
pub use analysis::{
    AnalysisReader, AnalysisView, HISTORY_LEN, HISTORY_SECONDS, History, HistoryPoint,
    METER_FLOOR_DB, MeterDisplay, SpectrumView,
};
pub use comp_view::{CURVE_HI_DB, CURVE_LO_DB, settings as comp_settings, transfer_points};
pub use dyn_eq_view::{DYN_COLORS, dyn_hit_test, handle_position, live_gain_db, read_dyn_band};
pub use eq_view::{NodeHit, hit_test, node_position};
pub use exciter_view::{exciter_settings, saturated};
pub use imager_view::{imager_settings, scope_points};
pub use lim_view::CEILING_NOTE;
pub use multiband_view::{MB_COLORS, band_edges, mb_settings, xover_grip};
pub use presets::PresetLibrary;
pub use ref_view::{
    REF_BANDS, RefRects, RefStatus, RefSummary, ReferenceHandle, ReferenceLink, band_deltas,
    match_gain_db,
};
pub use shell::{
    CARD_COUNT, Order, card_pitch, card_rects, chain_pages, order_after_drag, output_gain_rect,
    power_rect, read_order,
};

/// Parameter access, implemented by the plugin adapter over the host.
pub trait ParamAccess {
    /// Current plain value (Hz, dB, enum index, 0/1).
    fn get_plain(&self, id: ParamId) -> f64;
    fn begin_edit(&self, id: ParamId);
    /// Set a plain value; the adapter converts to the host's normalized
    /// range.
    fn set_plain(&self, id: ParamId, plain: f64);
    fn end_edit(&self, id: ParamId);
    /// Ask the host for a new window size, in logical points.
    fn request_resize(&self, w: u32, h: u32) -> bool;
    /// Zoom saved with the plugin state (not a parameter: no
    /// automation, no undo), restored when the editor opens.
    fn saved_scale(&self) -> f32 {
        1.0
    }
    fn save_scale(&self, _scale: f32) {}
    /// Snapshots A–D saved with the session state (not parameters, not
    /// in presets), read when the editor opens.
    fn saved_snapshots(&self) -> Option<mastering_protocol::SnapshotBank> {
        None
    }
    fn save_snapshots(&self, _bank: &mastering_protocol::SnapshotBank) {}
}

/// Layout size at 100 % zoom, in logical points.
pub const BASE_W: u32 = 1160;
pub const BASE_H: u32 = 720;
pub const MIN_SCALE: f32 = 0.75;
pub const MAX_SCALE: f32 = 2.0;
pub const ZOOM_STEPS: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];

/// Window size for a zoom factor, aspect locked to the base layout.
#[must_use]
pub fn size_for_scale(scale: f32) -> (u32, u32) {
    // NaN would clamp to NaN and give a 0 × 0 window.
    let s = if scale.is_finite() { scale } else { 1.0 }.clamp(MIN_SCALE, MAX_SCALE);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (
        (BASE_W as f32 * s).round() as u32,
        (BASE_H as f32 * s).round() as u32,
    )
}

/// The module shown in the editor area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Eq,
    DynamicEq,
    Compressor,
    Multiband,
    Exciter,
    Imager,
    Limiter,
}

impl Page {
    pub const ALL: [Self; 7] = [
        Self::Eq,
        Self::DynamicEq,
        Self::Compressor,
        Self::Multiband,
        Self::Exciter,
        Self::Imager,
        Self::Limiter,
    ];
}

/// Editor state that is not a parameter. Lives with the editor, not the
/// plugin, and is not saved.
#[derive(Debug, Clone)]
pub struct UiState {
    pub scale: f32,
    /// Module shown in the editor area.
    pub page: Page,
    /// Whether the saved zoom was applied (first frame).
    pub(crate) restored: bool,
    /// Zoom measured from the window size in the last frame.
    pub(crate) measured: Option<f32>,
    /// Chain card being dragged: its slot and the horizontal offset.
    pub(crate) card_drag: Option<(usize, f32)>,
    /// Output gain at the start of a drag on its box.
    pub(crate) gain_drag: Option<f64>,
    /// Module trim at the start of a drag on its box (lot 3).
    pub(crate) trim_drag: Option<f64>,
    /// Host edits begun and not yet ended (a drag in progress).
    pub(crate) open_edits: Vec<ParamId>,
    /// Knob or value box being dragged, with its normalized value at press.
    pub(crate) knob_drag: Option<(ParamId, f64)>,
    /// Gestures ended by the safety net rather than by their widget.
    pub(crate) net_ends: u64,
    /// Knobs of the frame and their cached mesh.
    pub(crate) knobs: controls::Knobs,
    /// Band shown in the band panel (0-based).
    pub selected_band: usize,
    /// Dynamic EQ band shown in its controls (0-based).
    pub dyn_band: usize,
    /// Dynamic EQ band whose handle is being dragged.
    pub(crate) dyn_drag: Option<usize>,
    /// Dynamic EQ band chips, last frame.
    pub(crate) dyn_chips: [egui::Rect; mastering_protocol::DYN_EQ_BAND_COUNT],
    /// Dynamic EQ band on/off pill, mode and channel selectors, last
    /// frame.
    pub(crate) dyn_switches: [egui::Rect; 3],
    /// Crossover being dragged (multiband or imager).
    pub(crate) xover_drag: Option<ParamId>,
    /// Multiband band-count selector, last frame.
    pub(crate) mb_count: egui::Rect,
    /// Multiband solo and bypass tags of each band, last frame.
    pub(crate) mb_tags: [[egui::Rect; 2]; mastering_protocol::MB_BANDS],
    /// Exciter character (0) and oversampling (1) selectors, last frame.
    pub(crate) ex_switches: [egui::Rect; 2],
    /// Imager mono-bass switch, last frame.
    pub(crate) im_mono: egui::Rect,
    /// Node being dragged on the graph.
    pub(crate) node_drag: Option<eq_view::NodeDrag>,
    /// Resize grip: zoom at drag start and the zoom the drag points at.
    /// The window is resized once, on release (see [`draw_grip`]).
    pub(crate) grip: Option<(f32, f32)>,
    /// Sample rate used to draw the curve: the engine's, once the host
    /// has started processing (48 kHz until then).
    pub curve_sample_rate: f64,
    /// The meters' reset button was pressed this frame (see
    /// [`UiState::take_meter_reset`]).
    pub(crate) meter_reset: bool,
    /// Listening control asked for (ADR 0008): not a parameter, the
    /// plugin passes it to the audio thread every frame. Off on open.
    pub listen: mastering_protocol::Listen,
    /// Hear button of the compressor's sidechain, last frame.
    pub(crate) comp_hear: egui::Rect,
    /// Learn, Adaptive and Auto buttons of the compressor, last frame.
    pub(crate) comp_extra: [egui::Rect; 3],
    /// Threshold proposed by Learn, waiting for the user to apply it.
    pub(crate) comp_learn: Option<f64>,
    /// « + Add » of the chain, last frame (`NOTHING` when every module
    /// is in the chain).
    pub(crate) add_button: egui::Rect,
    /// Listening pill after the editor title, last frame.
    pub(crate) listen_pill: egui::Rect,
    /// Channel matrix of the ear (ADR 0008), like `listen`. Off on open.
    pub monitor: mastering_protocol::Monitor,
    /// Mono, Side, Swap buttons, last frame.
    pub(crate) monitor_rects: [egui::Rect; 3],
    /// Delta buttons of the chain cards, last frame, in signal order.
    pub(crate) delta_rects: [egui::Rect; shell::CARD_COUNT],
    /// Solo buttons of the section cards, last frame, in signal order.
    pub(crate) solo_rects: [egui::Rect; shell::CARD_COUNT],
    /// Graph area of the last frame (for tests and tooling).
    pub(crate) graph: Option<scale::GraphMap>,
    /// Curves of the last frame, recomputed only when bands, selection,
    /// sample rate or graph size change.
    pub(crate) curves: eq_view::CurveCache,
    /// Grid and axis labels of the graph, rebuilt on resize or zoom.
    pub(crate) grid: eq_view::GridCache,
    /// Grid and curves in one mesh, keyed by the grid build and the
    /// curve mesh it was made from.
    pub(crate) graph_mesh: Option<((u64, eq_view::MeshKey), std::sync::Arc<egui::Mesh>)>,
    /// Knobs and value boxes drawn in the last frame (for tests and
    /// tooling); the knob comes before its box.
    pub(crate) controls: Vec<(ParamId, egui::Rect)>,
    /// Sidechain filter switch of the compressor page, last frame.
    pub(crate) comp_hpf: egui::Rect,
    /// Limiter page: auto-release switch and 4×/8× selector, last frame.
    pub(crate) lim_switches: [egui::Rect; 2],
    /// Band pills of the last frame, then the "+" pill.
    pub(crate) pills: [egui::Rect; EQ_BAND_COUNT + 1],
    /// Short message shown on the graph, and the egui time it expires.
    pub(crate) notice: Option<(String, f64)>,
    /// Factory and user presets, for the header browser.
    pub presets: PresetLibrary,
    /// Header preset browser, last frame: previous, name, next.
    pub(crate) browser: [egui::Rect; 3],
    /// Header Save button, shown while a user preset is modified.
    pub(crate) preset_save: Option<egui::Rect>,
    /// A/B slots and the editor's undo / redo.
    pub snapshots: snapshots::Snapshots,
    /// Header A/B, copy, undo and redo buttons, last frame.
    pub(crate) header_buttons: [egui::Rect; 4],
    /// The copy button is armed: the next slot clicked receives the live
    /// setting.
    pub(crate) snapshot_copy: bool,
    /// Header history button, last frame.
    pub(crate) history_button: egui::Rect,
    /// The instance's bridge, when the plugin has one (ADR 0007 É7).
    pub agent: Option<AgentHandle>,
    /// The AI panel is shown in place of the module.
    pub ai_open: bool,
    pub(crate) ai: ai_view::AiState,
    /// Header AI button, last frame.
    pub(crate) ai_button: egui::Rect,
    /// The plugin's reference player, when it has one (É8).
    pub reference: Option<ReferenceHandle>,
    /// The reference panel is shown in place of the module.
    pub ref_open: bool,
    pub(crate) refp: ref_view::RefState,
    /// Header REF button, last frame.
    pub(crate) ref_button: egui::Rect,
}

impl UiState {
    /// Knob (`box_ == false`) or value box of `id` drawn in the last
    /// frame.
    #[must_use]
    pub fn control_rect(&self, id: ParamId, box_: bool) -> Option<egui::Rect> {
        self.controls
            .iter()
            .filter(|(c, _)| *c == id)
            .nth(usize::from(box_))
            .map(|(_, r)| *r)
    }

    /// How many times a gesture had to be ended by the end-of-frame
    /// safety net (its widget never saw the release).
    #[must_use]
    pub fn safety_net_ends(&self) -> u64 {
        self.net_ends
    }

    /// How many times the graph grid was built (tessellated).
    #[must_use]
    pub fn grid_builds(&self) -> u64 {
        self.grid.builds
    }

    /// Sidechain filter switch of the compressor page, last frame.
    #[must_use]
    pub fn comp_hpf_rect(&self) -> egui::Rect {
        self.comp_hpf
    }

    /// Limiter page, last frame: the auto-release switch (0) and the
    /// 4×/8× selector (1).
    #[must_use]
    pub fn limiter_switch_rect(&self, k: usize) -> egui::Rect {
        self.lim_switches[k]
    }

    /// Band pill `b` of the last frame; `EQ_BAND_COUNT` is the "+" pill.
    #[must_use]
    pub fn pill_rect(&self, b: usize) -> egui::Rect {
        self.pills[b]
    }

    /// Dynamic EQ band chip `b` of the last frame.
    #[must_use]
    pub fn dyn_chip_rect(&self, b: usize) -> egui::Rect {
        self.dyn_chips[b]
    }

    /// Dynamic EQ page, last frame: the band's on/off pill (0), the
    /// Above/Below selector (1) and the St/Mid/Side selector (2).
    #[must_use]
    pub fn dyn_switch_rect(&self, k: usize) -> egui::Rect {
        self.dyn_switches[k]
    }

    /// Multiband band-count selector of the last frame.
    #[must_use]
    pub fn mb_count_rect(&self) -> egui::Rect {
        self.mb_count
    }

    /// Multiband band `b`'s solo (0) or bypass (1) tag, last frame.
    #[must_use]
    pub fn mb_tag_rect(&self, b: usize, k: usize) -> egui::Rect {
        self.mb_tags[b][k]
    }

    /// Exciter page, last frame: the character (0) and oversampling (1)
    /// selectors.
    #[must_use]
    pub fn exciter_switch_rect(&self, k: usize) -> egui::Rect {
        self.ex_switches[k]
    }

    /// Imager mono-bass switch of the last frame.
    #[must_use]
    pub fn imager_mono_rect(&self) -> egui::Rect {
        self.im_mono
    }

    /// Graph area drawn in the last frame.
    #[must_use]
    pub fn graph_map(&self) -> Option<scale::GraphMap> {
        self.graph
    }

    /// How many times the curves were computed (each costs one filter
    /// design per band and point).
    #[must_use]
    pub fn curve_computations(&self) -> u64 {
        self.curves.computations
    }

    /// Whether the user asked to reset the loudness meters since the
    /// last call. The editor glue forwards it to
    /// [`AnalysisReader::reset`].
    /// Delta button of the chain card in `slot` (signal order), last frame.
    #[must_use]
    pub fn delta_rect(&self, slot: usize) -> egui::Rect {
        self.delta_rects[slot]
    }

    /// Solo button of the chain card in `slot` (section only), last frame.
    #[must_use]
    pub fn solo_rect(&self, slot: usize) -> egui::Rect {
        self.solo_rects[slot]
    }

    /// Mono (0), Side (1), Swap (2) buttons, last frame.
    #[must_use]
    pub fn monitor_rect(&self, i: usize) -> egui::Rect {
        self.monitor_rects[i]
    }

    /// Hear button of the compressor page, last frame.
    #[must_use]
    pub fn comp_hear_rect(&self) -> egui::Rect {
        self.comp_hear
    }

    /// « + Add » of the chain, last frame.
    #[must_use]
    pub fn add_button_rect(&self) -> egui::Rect {
        self.add_button
    }

    /// Learn, Adaptive release and Auto gain buttons of the compressor
    /// page, last frame.
    #[must_use]
    pub fn comp_extra_rects(&self) -> [egui::Rect; 3] {
        self.comp_extra
    }

    /// Listening pill (stops every listening control), last frame.
    #[must_use]
    pub fn listen_pill_rect(&self) -> egui::Rect {
        self.listen_pill
    }

    pub fn take_meter_reset(&mut self) -> bool {
        std::mem::take(&mut self.meter_reset)
    }

    /// Host edits begun by a gesture and not ended yet.
    #[must_use]
    pub fn open_edits(&self) -> &[ParamId] {
        &self.open_edits
    }

    /// End every open host edit: the editor is closing in the middle of
    /// a drag, and the host must not be left inside a gesture.
    pub fn end_open_edits(&mut self, params: &dyn ParamAccess) {
        self.gain_drag = None;
        self.trim_drag = None;
        self.card_drag = None;
        self.knob_drag = None;
        self.node_drag = None;
        self.dyn_drag = None;
        self.xover_drag = None;
        for id in self.open_edits.drain(..) {
            params.end_edit(id);
        }
    }

    /// Header preset browser of the last frame: previous, name (opens
    /// the menu), next.
    #[must_use]
    pub fn browser_rects(&self) -> [egui::Rect; 3] {
        self.browser
    }

    /// Header Save button of the last frame, while a user preset is
    /// modified.
    #[must_use]
    pub fn preset_save_rect(&self) -> Option<egui::Rect> {
        self.preset_save
    }

    /// Header snapshot slots A–D (the whole segmented control), copy,
    /// undo and redo buttons of the last frame.
    #[must_use]
    pub fn header_button_rects(&self) -> [egui::Rect; 4] {
        self.header_buttons
    }

    /// Header history button, last frame.
    #[must_use]
    pub fn history_rect(&self) -> egui::Rect {
        self.history_button
    }

    /// Snapshot slot `i` (A to D) in the header, last frame.
    #[must_use]
    pub fn snapshot_slot_rect(&self, i: usize) -> egui::Rect {
        let r = self.header_buttons[0];
        let w = r.width() / mastering_protocol::SNAPSHOT_SLOTS as f32;
        egui::Rect::from_min_size(
            egui::pos2(r.left() + w * i as f32, r.top()),
            egui::vec2(w, r.height()),
        )
    }

    /// Controls of the AI panel in the last frame.
    #[must_use]
    pub fn ai_rects(&self) -> &AiRects {
        &self.ai.rects
    }

    /// Controls of the reference panel in the last frame.
    #[must_use]
    pub fn ref_rects(&self) -> &RefRects {
        &self.refp.rects
    }

    /// Header REF button of the last frame.
    #[must_use]
    pub fn ref_button_rect(&self) -> egui::Rect {
        self.ref_button
    }

    /// Header AI button of the last frame.
    #[must_use]
    pub fn ai_button_rect(&self) -> egui::Rect {
        self.ai_button
    }

    /// Message currently shown on the graph, if any.
    #[must_use]
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_ref().map(|(m, _)| m.as_str())
    }
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            scale: 1.0,
            page: Page::Eq,
            restored: false,
            measured: None,
            card_drag: None,
            gain_drag: None,
            trim_drag: None,
            open_edits: Vec::new(),
            knob_drag: None,
            knobs: controls::Knobs::default(),
            net_ends: 0,
            selected_band: 0,
            node_drag: None,
            xover_drag: None,
            mb_count: egui::Rect::NOTHING,
            mb_tags: [[egui::Rect::NOTHING; 2]; mastering_protocol::MB_BANDS],
            im_mono: egui::Rect::NOTHING,
            ex_switches: [egui::Rect::NOTHING; 2],
            dyn_band: 0,
            dyn_drag: None,
            dyn_chips: [egui::Rect::NOTHING; mastering_protocol::DYN_EQ_BAND_COUNT],
            dyn_switches: [egui::Rect::NOTHING; 3],
            grip: None,
            curve_sample_rate: 48_000.0,
            meter_reset: false,
            listen: mastering_protocol::Listen::Off,
            comp_hear: egui::Rect::NOTHING,
            comp_extra: [egui::Rect::NOTHING; 3],
            comp_learn: None,
            add_button: egui::Rect::NOTHING,
            listen_pill: egui::Rect::NOTHING,
            monitor: mastering_protocol::Monitor::default(),
            monitor_rects: [egui::Rect::NOTHING; 3],
            delta_rects: [egui::Rect::NOTHING; shell::CARD_COUNT],
            solo_rects: [egui::Rect::NOTHING; shell::CARD_COUNT],
            graph: None,
            curves: eq_view::CurveCache::default(),
            grid: eq_view::GridCache::default(),
            graph_mesh: None,
            controls: Vec::new(),
            pills: [egui::Rect::NOTHING; EQ_BAND_COUNT + 1],
            comp_hpf: egui::Rect::NOTHING,
            lim_switches: [egui::Rect::NOTHING; 2],
            notice: None,
            presets: PresetLibrary::default(),
            browser: [egui::Rect::NOTHING; 3],
            preset_save: None,
            snapshots: snapshots::Snapshots::default(),
            header_buttons: [egui::Rect::NOTHING; 4],
            snapshot_copy: false,
            history_button: egui::Rect::NOTHING,
            agent: None,
            ai_open: false,
            ai: ai_view::AiState::default(),
            ai_button: egui::Rect::NOTHING,
            reference: None,
            ref_open: false,
            refp: ref_view::RefState::default(),
            ref_button: egui::Rect::NOTHING,
        }
    }
}

/// Read band `band` (0-based) from the parameters.
#[must_use]
pub fn read_band(params: &dyn ParamAccess, band: usize) -> EqBand {
    let get = |f| params.get_plain(ParamId::eq(band, f));
    EqBand {
        enabled: get(EqField::Enabled) >= 0.5,
        kind: FilterType::from_plain(get(EqField::Type)),
        freq_hz: get(EqField::Freq),
        gain_db: get(EqField::Gain),
        q: get(EqField::Q),
        slope: Slope::from_plain(get(EqField::Slope)),
        channel: EqChannel::from_plain(get(EqField::Channel)),
    }
}

#[must_use]
pub fn read_bands(params: &dyn ParamAccess) -> [EqBand; EQ_BAND_COUNT] {
    std::array::from_fn(|b| read_band(params, b))
}

/// One complete host edit: a click, a menu choice, a typed value.
pub(crate) fn set_once(params: &dyn ParamAccess, id: ParamId, plain: f64) {
    params.begin_edit(id);
    params.set_plain(id, plain);
    params.end_edit(id);
}

/// Records which host edits are open, so none is left open.
struct Tracked<'a> {
    inner: &'a dyn ParamAccess,
    open: std::cell::RefCell<Vec<ParamId>>,
    /// A gesture began this frame.
    touched: std::cell::Cell<bool>,
}

impl ParamAccess for Tracked<'_> {
    fn get_plain(&self, id: ParamId) -> f64 {
        self.inner.get_plain(id)
    }
    fn begin_edit(&self, id: ParamId) {
        self.touched.set(true);
        self.open.borrow_mut().push(id);
        self.inner.begin_edit(id);
    }
    fn set_plain(&self, id: ParamId, plain: f64) {
        self.inner.set_plain(id, plain);
    }
    fn end_edit(&self, id: ParamId) {
        let mut open = self.open.borrow_mut();
        if let Some(i) = open.iter().position(|&o| o == id) {
            open.swap_remove(i);
        }
        self.inner.end_edit(id);
    }
    fn request_resize(&self, w: u32, h: u32) -> bool {
        self.inner.request_resize(w, h)
    }
    fn saved_scale(&self) -> f32 {
        self.inner.saved_scale()
    }
    fn save_scale(&self, scale: f32) {
        self.inner.save_scale(scale);
    }
    fn saved_snapshots(&self) -> Option<mastering_protocol::SnapshotBank> {
        self.inner.saved_snapshots()
    }
    fn save_snapshots(&self, bank: &mastering_protocol::SnapshotBank) {
        self.inner.save_snapshots(bank);
    }
}

/// Draw the whole editor into `ui` (the window's root).
pub fn draw(
    ui: &mut egui::Ui,
    params: &dyn ParamAccess,
    analysis: &AnalysisView<'_>,
    st: &mut UiState,
) {
    if let Some(sr) = analysis.sample_rate {
        st.curve_sample_rate = sr;
    }
    let host = params;
    let tracked = Tracked {
        inner: host,
        open: std::cell::RefCell::new(std::mem::take(&mut st.open_edits)),
        touched: std::cell::Cell::new(false),
    };
    let params: &dyn ParamAccess = &tracked;
    st.snapshots.load(host.saved_snapshots());
    st.controls.clear();
    st.knobs.begin_frame();
    follow_window_size(ui, params, st);
    ref_view::follow_loudness(analysis, st);
    shell::draw(ui, params, analysis, st);
    draw_grip(ui, params, st);
    if tracked.touched.get() {
        st.snapshots.touch();
    }
    st.open_edits = tracked.open.into_inner();
    if !st.open_edits.is_empty() && !ui.input(|i| i.pointer.any_down()) {
        // A gesture whose release never reached its widget (the window
        // closed or lost the pointer mid-drag): end it.
        st.net_ends += 1;
        st.end_open_edits(host);
    }
    if st.open_edits.is_empty() {
        // Between gestures: record the last one as an undo step.
        st.snapshots.settle(&presets::read_state(host));
    }
    if let Some(bank) = st.snapshots.take_changed() {
        host.save_snapshots(&bank);
    }
    if analysis.spectrum.is_some() {
        // The analyser moves: about 60 frames per second while shown.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
}

/// Follow the real window size, whoever changed it (host or us).
fn follow_window_size(ui: &egui::Ui, params: &dyn ParamAccess, st: &mut UiState) {
    let rect = ui.ctx().content_rect();
    let zoom = ui.ctx().zoom_factor();
    let actual_w = rect.width() * zoom;
    if actual_w > 0.0 {
        let measured = (actual_w / BASE_W as f32).clamp(MIN_SCALE, MAX_SCALE);
        st.scale = measured;
        if st
            .measured
            .replace(measured)
            .is_some_and(|prev| (prev - measured).abs() > 1e-3)
        {
            // The window changed size (our request, or the host's own
            // resize in CLAP / VST3): remember it.
            params.save_scale(measured);
        }
    }
    if !std::mem::replace(&mut st.restored, true) {
        // The window opens at the saved size when the host honours the
        // editor's initial size; ask again otherwise.
        set_scale(params, st, params.saved_scale());
    }
    if (zoom - st.scale).abs() > 1e-3 {
        ui.ctx().set_zoom_factor(st.scale);
    }
}

pub(crate) fn set_scale(params: &dyn ParamAccess, st: &mut UiState, scale: f32) {
    let scale = if scale.is_finite() { scale } else { 1.0 }.clamp(MIN_SCALE, MAX_SCALE);
    if (scale - st.scale).abs() < 1e-3 {
        return;
    }
    let (w, h) = size_for_scale(scale);
    if params.request_resize(w, h) {
        st.scale = scale;
        params.save_scale(scale);
    }
}

/// Zoom a grip drag points at: the drag distance, in window pixels,
/// along the dominant axis, added to the zoom at drag start.
#[must_use]
pub fn grip_target(origin: f32, drag_px: egui::Vec2) -> f32 {
    let along = drag_px.x.max(drag_px.y * BASE_W as f32 / BASE_H as f32);
    (origin + along / BASE_W as f32).clamp(MIN_SCALE, MAX_SCALE)
}

/// Corner grip. Live resizing through the host stutters (truce-egui
/// debounces swapchain reconfigures, ADR 0003), so the drag shows the
/// target size and the window is resized once, on release.
fn draw_grip(ui: &mut egui::Ui, params: &dyn ParamAccess, st: &mut UiState) {
    let full = ui.ctx().content_rect();
    let grip = egui::Rect::from_min_size(
        full.right_bottom() - egui::vec2(16.0, 16.0),
        egui::vec2(16.0, 16.0),
    );
    let resp = ui.interact(
        grip,
        egui::Id::new("sonder-resize-grip"),
        egui::Sense::drag(),
    );
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("sonder-grip-layer"),
    ));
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
        st.grip = Some((st.scale, st.scale));
    }
    if let (Some((origin, target)), Some(press), Some(now)) = (
        st.grip.as_mut(),
        ui.input(|i| i.pointer.press_origin()),
        ui.input(|i| i.pointer.interact_pos()),
    ) {
        // Points to window pixels: the content is drawn at `scale`.
        *target = grip_target(*origin, (now - press) * st.scale);
        let (w, h) = size_for_scale(*target);
        let label = format!("{:.0} %  ({w} × {h})", *target * 100.0);
        let pos = full.right_bottom() - egui::vec2(24.0, 24.0);
        let galley = painter.layout_no_wrap(
            label,
            egui::FontId::proportional(theme::size::CAPTION),
            ui.visuals().strong_text_color(),
        );
        let bg = egui::Rect::from_min_size(
            pos - galley.size() - egui::vec2(8.0, 6.0),
            galley.size() + egui::vec2(16.0, 12.0),
        );
        painter.rect_filled(bg, 4.0, ui.visuals().extreme_bg_color);
        painter.galley(
            bg.min + egui::vec2(8.0, 6.0),
            galley,
            ui.visuals().strong_text_color(),
        );
        // Outline of the new size when shrinking (it fits in the window).
        if *target < *origin {
            let r = egui::Rect::from_min_size(full.min, full.size() * (*target / *origin));
            painter.rect_stroke(
                r,
                0.0,
                egui::Stroke::new(1.5_f32, ui.visuals().selection.bg_fill),
                egui::StrokeKind::Inside,
            );
        }
    }
    if resp.drag_stopped()
        && let Some((_, target)) = st.grip.take()
    {
        set_scale(params, st, target);
    }
}
