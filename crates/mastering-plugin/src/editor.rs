//! Editor glue: `mastering-ui` drawn in a truce-egui window, with
//! [`ParamAccess`] implemented over the host (ADR 0002 §3.6).
//!
//! truce pins the AUv2 view to the editor's own size and ignores host
//! resizes, so the UI resizes itself through `request_resize` (zoom
//! buttons and the corner grip) and egui's zoom factor scales the
//! content to match (ADR 0003).
//!
//! The editor reads the audio through `SonderParams::analysis` (ADR 0004
//! §3.3). The reader lives in the UI closure, which truce-egui keeps
//! between a window's close and its next open; each frame it draws is a
//! heartbeat, and the audio thread feeds the sample rings only while
//! frames keep coming (`FeedGate`, one second of audio after the last).

use std::sync::Arc;

use mastering_protocol::ParamId;
use mastering_protocol::bridge::{EntryStatus, HistoryEntry};
use mastering_ui::{
    AgentHandle, AgentLink, AnalysisReader, BASE_H, BASE_W, MAX_SCALE, MIN_SCALE, ParamAccess,
    RefStatus, RefSummary, ReferenceHandle, ReferenceLink, UiState,
};
use truce::prelude::*;
use truce_core::editor::{PluginContext, PluginContextReadF64};
use truce_egui::EguiEditor;

use crate::SonderParams;

/// Host-backed parameter access. Plain values cross the trait; the host
/// speaks normalized, converted here with the protocol's own mapping.
pub struct HostParams<'a>(pub &'a PluginContext<SonderParams>);

impl ParamAccess for HostParams<'_> {
    fn get_plain(&self, id: ParamId) -> f64 {
        // Through the bridge, like truce's own widgets (host -> GUI sync).
        PluginContextReadF64::get_param_plain(self.0, id.spec().host_id)
    }

    fn begin_edit(&self, id: ParamId) {
        self.0.begin_edit(id.spec().host_id);
    }

    fn set_plain(&self, id: ParamId, plain: f64) {
        let spec = id.spec();
        self.0
            .set_param(spec.host_id, spec.kind.normalize(spec.kind.sanitize(plain)));
    }

    fn end_edit(&self, id: ParamId) {
        self.0.end_edit(id.spec().host_id);
    }

    fn request_resize(&self, w: u32, h: u32) -> bool {
        self.0.request_resize(w, h)
    }

    fn saved_scale(&self) -> f32 {
        self.0.params().schema_version.ui_scale()
    }

    fn save_scale(&self, scale: f32) {
        self.0.params().schema_version.set_ui_scale(scale);
    }

    fn saved_snapshots(&self) -> Option<mastering_protocol::SnapshotBank> {
        self.0.params().snapshots.get()
    }

    fn save_snapshots(&self, bank: &mastering_protocol::SnapshotBank) {
        let p = self.0.params();
        let _ = p.snapshots.bridge.set(p.bridge.0.clone());
        p.snapshots.set(*bank);
    }
}

/// The AI panel reads and records through the instance's bridge
/// (ADR 0007 É7).
impl AgentLink for crate::bridge::BridgeShared {
    fn agent_control(&self) -> bool {
        Self::agent_control(self)
    }
    fn set_agent_control(&self, on: bool) {
        Self::set_agent_control(self, on);
    }
    fn client(&self) -> Option<(String, f64)> {
        Self::client(self)
    }
    fn history(&self) -> Vec<HistoryEntry> {
        Self::history(self)
    }
    fn set_status(&self, id: u64, status: EntryStatus) {
        Self::set_status(self, id, status);
    }
    fn set_change_on(&self, id: u64, index: usize, on: bool) {
        Self::set_change_on(self, id, index, on);
    }
}

/// The reference panel over the instance's reference player (É8).
struct RefLink(Arc<crate::bridge::BridgeShared>);

impl ReferenceLink for RefLink {
    fn reference(&self) -> Option<Arc<RefSummary>> {
        self.0.reference.current().map(|t| t.summary.clone())
    }
    fn status(&self) -> RefStatus {
        self.0.reference.status()
    }
    fn choose_file(&self) {
        let bridge = self.0.clone();
        crate::reference::choose_audio_file(move |chosen| match chosen {
            Ok(path) => {
                let rate = bridge.sample_rate();
                bridge.reference.load_in_background(path, rate);
            }
            Err(e) => bridge.reference.fail(e),
        });
    }
    fn unload(&self) {
        self.0.reference.unload();
    }
    fn listening(&self) -> bool {
        self.0.reference.listening()
    }
    fn set_listening(&self, on: bool) {
        self.0.reference.set_listening(on);
    }
    fn set_gain_db(&self, db: f32) {
        self.0.reference.set_gain_db(db);
    }
    fn shared(&self) -> bool {
        self.0.reference.shared()
    }
    fn set_shared(&self, on: bool) {
        self.0.reference.set_shared(on);
    }
    fn position_s(&self) -> f64 {
        self.0.reference.position_s()
    }
    fn seek_s(&self, s: f64) {
        self.0.reference.seek_s(s);
    }
    fn loop_s(&self) -> Option<(f64, f64)> {
        self.0.reference.loop_s()
    }
    fn set_loop_s(&self, range: Option<(f64, f64)>) {
        self.0.reference.set_loop_s(range);
    }
}

/// Editor state and the last host context. VST3 and AU keep the editor
/// across a window close, so a drag cut by a close is ended by the next
/// frame's safety net (`mastering_ui::draw`: edits open, no button
/// down). This `Drop` covers the last case: the plugin destroyed with
/// the window open mid-drag.
struct Session {
    st: UiState,
    ctx: Option<PluginContext<SonderParams>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(ctx) = &self.ctx {
            self.st.end_open_edits(&HostParams(ctx));
        }
    }
}

pub fn build(params: Arc<SonderParams>) -> Box<dyn Editor> {
    let mut st = UiState::default();
    st.agent = Some(AgentHandle(params.bridge.0.clone()));
    st.reference = Some(ReferenceHandle(Arc::new(RefLink(params.bridge.0.clone()))));
    let reference = params.bridge.reference.clone();
    let mut session = Session { st, ctx: None };
    let mut reader: Option<AnalysisReader> = None;
    let shared = params.analysis.clone();
    let (min_w, min_h) = mastering_ui::size_for_scale(MIN_SCALE);
    let (max_w, max_h) = mastering_ui::size_for_scale(MAX_SCALE);
    // Open at the size saved with the project (clamped to the zoom
    // range, so never under the minimum of the truce-au resize patch).
    let initial = mastering_ui::size_for_scale(params.schema_version.ui_scale());
    let mut themed = false;
    EguiEditor::new(params, initial, move |ui, ctx| {
        if !std::mem::replace(&mut themed, true) {
            mastering_ui::theme::apply(ui.ctx(), truce_font::JETBRAINS_MONO);
            // Fonts set here only take effect on the next frame, and the
            // titles use a named family (Inter Medium) that egui's
            // default fonts lack: drawing now would panic. Skip this one.
            ui.ctx().request_repaint();
            return;
        }
        // Built on the first frame, so a closure built but never shown
        // does not keep the rings fed.
        let reader = reader.get_or_insert_with(|| AnalysisReader::new(shared.clone()));
        let now = ui.input(|i| i.time);
        let view = reader.frame(now);
        if let Some(sr) = view.sample_rate {
            reference.follow_rate(sr);
        }
        let st = &mut session.st;
        mastering_ui::draw(ui, &HostParams(ctx), &view, st);
        // Listening control (ADR 0008): not a parameter.
        shared.commands.set_listen(st.listen);
        shared.commands.set_monitor(st.monitor);
        if st.take_meter_reset() {
            reader.reset();
        }
        if session.ctx.is_none() {
            session.ctx = Some(ctx.clone());
        }
    })
    .with_visuals(truce_egui::theme::dark())
    .with_font(truce_font::JETBRAINS_MONO)
    // Honoured by CLAP / VST3 / AUv3 hosts; AUv2 relies on the
    // in-plugin controls.
    .resizable(true)
    .aspect_ratio(Some((BASE_W, BASE_H)))
    .min_size((min_w, min_h))
    .max_size((max_w, max_h))
    .into_editor()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use mastering_protocol::{EqField, ParamId};
    use truce_core::editor::ClosureBridge;
    use truce_params::Params;

    use super::*;

    /// A bridge that writes into the plugin's own parameters and logs
    /// the calls, as the format wrappers do.
    fn context() -> (PluginContext<SonderParams>, Arc<Mutex<Vec<String>>>) {
        let params = Arc::new(SonderParams::default());
        let log = Arc::new(Mutex::new(Vec::new()));
        let (p_set, p_get, p_plain) = (params.clone(), params.clone(), params.clone());
        let (l_begin, l_set, l_end) = (log.clone(), log.clone(), log.clone());
        let bridge = ClosureBridge {
            begin_edit: Box::new(move |id| l_begin.lock().unwrap().push(format!("begin {id}"))),
            set_param: Box::new(move |id, n| {
                l_set.lock().unwrap().push(format!("set {id} {n:.6}"));
                p_set.set_normalized(id, n);
            }),
            end_edit: Box::new(move |id| l_end.lock().unwrap().push(format!("end {id}"))),
            request_resize: Box::new(|_, _| true),
            get_param: Box::new(move |id| p_get.get_normalized(id).unwrap_or(0.0)),
            get_param_plain: Box::new(move |id| p_plain.get_plain(id).unwrap_or(0.0)),
            format_param: Box::new(|_| String::new()),
            get_meter: Box::new(|_| 0.0),
            get_state: Box::new(Vec::new),
            set_state: Box::new(|_| {}),
            transport: Box::new(|| None),
        };
        (PluginContext::new(Arc::new(bridge), params), log)
    }

    /// Plain values from the UI reach the host as the protocol's
    /// normalized value, and read back unchanged: the frequency shown is
    /// the frequency the engine gets (log taper included).
    #[test]
    fn plain_values_round_trip_through_the_host() {
        let (ctx, log) = context();
        let host = HostParams(&ctx);
        for (id, plain) in [
            (ParamId::eq(0, EqField::Freq), 3_000.0),
            (ParamId::eq(7, EqField::Freq), 47.5),
            (ParamId::eq(2, EqField::Gain), -7.25),
            (ParamId::eq(2, EqField::Q), 4.0),
            (ParamId::eq(1, EqField::Type), 4.0),
            (ParamId::eq(1, EqField::Slope), 5.0),
            (ParamId::OUTPUT_GAIN, 3.5),
            (ParamId::EQ_BYPASS, 1.0),
        ] {
            host.begin_edit(id);
            host.set_plain(id, plain);
            host.end_edit(id);
            let got = host.get_plain(id);
            assert!(
                (got - plain).abs() < 1e-6 * plain.abs().max(1.0),
                "{}: {got} vs {plain}",
                id.spec().key
            );
            let spec = id.spec();
            let n = spec.kind.normalize(plain);
            let log = log.lock().unwrap();
            assert_eq!(
                log[log.len() - 3..],
                [
                    format!("begin {}", spec.host_id),
                    format!("set {} {n:.6}", spec.host_id),
                    format!("end {}", spec.host_id)
                ]
            );
        }
        // Out-of-range input is clamped by the protocol, not the host.
        host.set_plain(ParamId::eq(0, EqField::Freq), 1e9);
        assert!((host.get_plain(ParamId::eq(0, EqField::Freq)) - 20_000.0).abs() < 1e-6);
    }
}
