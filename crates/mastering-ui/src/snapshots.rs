//! Snapshots A–D (ADR 0009, extension of the A/B of ADR 0004 É11) and
//! the plugin's own undo / redo.
//!
//! Restores go through the host as one gesture ([`apply_where`]), so a
//! switch or an undo is one entry in the host's own history and goes
//! through the engine's smoothing like any edit.
//!
//! Two histories exist: the host's (Logic's Cmd+Z, which sees every
//! gesture) and this one, behind the editor's Undo / Redo buttons. They
//! are independent: this one records the editor's gestures only (not
//! automation, not the host's undo, not a preset the host loads), and an
//! undo puts back only the parameters its gesture changed.

use std::collections::VecDeque;

use mastering_protocol::{EngineState, ParamId, SNAPSHOT_SLOTS, SnapshotBank};

use crate::ParamAccess;
use crate::presets::{apply_where, same_setting};

/// Most undo steps kept.
pub const UNDO_DEPTH: usize = 100;

/// One recorded change: the state before and after it. Undo and redo
/// touch only the parameters that differ between the two.
#[derive(Debug, Clone, Copy)]
struct Step {
    before: EngineState,
    after: EngineState,
    /// A switch to this snapshot slot, or an edit.
    snapshot: Option<usize>,
}

/// One line of the visible history, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryItem {
    pub label: String,
    /// Done (on the undo side), or undone (redo side).
    pub done: bool,
}

impl Step {
    /// What the step did, for the history list.
    fn label(&self) -> String {
        if let Some(i) = self.snapshot {
            return format!("Snapshot {}", mastering_protocol::SNAPSHOT_NAMES[i]);
        }
        let changed: Vec<ParamId> = ParamId::all()
            .filter(|&id| self.before.get(id) != self.after.get(id))
            .collect();
        match changed.as_slice() {
            [] => "Réglage".to_owned(),
            [one] => one.spec().name.to_owned(),
            [first, rest @ ..] => format!("{} (+{})", first.spec().name, rest.len()),
        }
    }

    fn apply(&self, params: &dyn ParamAccess, backwards: bool) {
        let target = if backwards { &self.before } else { &self.after };
        apply_where(params, target, |id: ParamId| {
            self.before.get(id) != self.after.get(id)
        });
    }
}

/// The snapshot slots, which one is live, and the undo / redo stacks.
#[derive(Debug, Clone, Default)]
pub struct Snapshots {
    /// The slots (the live one is the host's state).
    bank: SnapshotBank,
    /// The bank was read from the host's session state.
    loaded: bool,
    /// The bank changed since the host last got it.
    dirty: bool,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// State at the last settle: the "before" of the next change.
    committed: Option<EngineState>,
    /// An editor gesture began since the last settle.
    touched: bool,
}

impl Snapshots {
    /// The live slot, 0 to 3.
    #[must_use]
    pub fn active(&self) -> usize {
        self.bank.active
    }

    /// Whether slot `i` holds a setting of its own (the live one always
    /// does).
    #[must_use]
    pub fn filled(&self, i: usize) -> bool {
        i == self.bank.active || self.bank.slots[i].is_some()
    }

    /// The bank as saved with the session.
    #[must_use]
    pub fn bank(&self) -> &SnapshotBank {
        &self.bank
    }

    /// Once, when the editor opens: the bank saved with the session.
    pub fn load(&mut self, bank: Option<SnapshotBank>) {
        if !self.loaded {
            self.loaded = true;
            if let Some(b) = bank {
                self.bank = b;
            }
        }
    }

    /// The bank, when it changed since the last call (to save it).
    pub fn take_changed(&mut self) -> Option<SnapshotBank> {
        std::mem::take(&mut self.dirty).then_some(self.bank)
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Undo steps held.
    #[must_use]
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// An editor gesture began (the editor calls it for its own edits).
    pub(crate) fn touch(&mut self) {
        self.touched = true;
    }

    /// End of a frame with no gesture open: what the editor changed
    /// since the last call is one undo step. Changes made by someone else
    /// (automation, the host's undo, a host preset) move the reference
    /// without being recorded.
    pub fn settle(&mut self, now: &EngineState) {
        let touched = std::mem::take(&mut self.touched);
        let Some(before) = self.committed.replace(*now) else {
            return;
        };
        if touched && !same_setting(&before, now) {
            self.record(Step {
                before,
                after: *now,
                snapshot: None,
            });
        }
    }

    fn record(&mut self, step: Step) {
        if self.undo.len() == UNDO_DEPTH {
            self.undo.pop_front();
        }
        self.undo.push_back(step);
        self.redo.clear();
    }

    /// Go back one step.
    pub fn undo(&mut self, params: &dyn ParamAccess) {
        if let Some(step) = self.undo.pop_back() {
            step.apply(params, true);
            self.redo.push(step);
            // The restore is not a new step.
            self.committed = None;
        }
    }

    pub fn redo(&mut self, params: &dyn ParamAccess) {
        if let Some(step) = self.redo.pop() {
            step.apply(params, false);
            self.undo.push_back(step);
            self.committed = None;
        }
    }

    /// Switch to slot `to`. The live setting stays in the slot it
    /// leaves; an empty slot starts as a copy of it. A switch is one host
    /// gesture and one undo step, like any edit.
    pub fn switch(&mut self, params: &dyn ParamAccess, now: &EngineState, to: usize) {
        if to >= SNAPSHOT_SLOTS || to == self.bank.active {
            return;
        }
        self.bank.slots[self.bank.active] = Some(*now);
        let target = self.bank.slots[to].unwrap_or(*now);
        self.bank.slots[to] = Some(target);
        self.bank.active = to;
        self.dirty = true;
        if !same_setting(&target, now) {
            let step = Step {
                before: *now,
                after: target,
                snapshot: Some(to),
            };
            step.apply(params, false);
            self.record(step);
            self.committed = None;
        }
    }

    /// The history, oldest first: the steps done, then those undone.
    #[must_use]
    pub fn history(&self) -> Vec<HistoryItem> {
        let done = self.undo.iter().map(|s| HistoryItem {
            label: s.label(),
            done: true,
        });
        let undone = self.redo.iter().rev().map(|s| HistoryItem {
            label: s.label(),
            done: false,
        });
        done.chain(undone).collect()
    }

    /// Go to the point of the history where `done` steps are done (0 =
    /// before the oldest kept): the steps between are undone or redone
    /// together, as one host gesture.
    pub fn jump(&mut self, params: &dyn ParamAccess, done: usize) {
        let mut target = crate::presets::read_state(params);
        let mut touched = [false; mastering_protocol::PARAM_COUNT];
        let mut mark = |step: &Step, backwards: bool, target: &mut EngineState| {
            let to = if backwards { &step.before } else { &step.after };
            for id in ParamId::all() {
                if step.before.get(id) != step.after.get(id) {
                    target.set(id, to.get(id));
                    touched[id.index()] = true;
                }
            }
        };
        let mut moved = false;
        while self.undo.len() > done {
            let Some(step) = self.undo.pop_back() else {
                break;
            };
            mark(&step, true, &mut target);
            self.redo.push(step);
            moved = true;
        }
        while self.undo.len() < done {
            let Some(step) = self.redo.pop() else { break };
            mark(&step, false, &mut target);
            self.undo.push_back(step);
            moved = true;
        }
        if moved {
            apply_where(params, &target, |id| touched[id.index()]);
            self.committed = None;
        }
    }

    /// Copy the live setting into slot `to`.
    pub fn copy_to(&mut self, now: &EngineState, to: usize) {
        if to < SNAPSHOT_SLOTS && to != self.bank.active {
            self.bank.slots[to] = Some(*now);
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mastering_protocol::ParamId;

    /// Applies nothing: the steps are driven through `settle`.
    struct Null;
    impl ParamAccess for Null {
        fn get_plain(&self, _: ParamId) -> f64 {
            0.0
        }
        fn begin_edit(&self, _: ParamId) {}
        fn set_plain(&self, _: ParamId, _: f64) {}
        fn end_edit(&self, _: ParamId) {}
        fn request_resize(&self, _: u32, _: u32) -> bool {
            true
        }
    }

    #[test]
    fn history_lists_and_jumps() {
        let mut s = Snapshots::default();
        let mut state = EngineState::default();
        s.settle(&state);
        for i in 0..3 {
            s.touch();
            state.set(ParamId::OUTPUT_GAIN, -(i as f64 + 1.0));
            s.settle(&state);
        }
        let h = s.history();
        assert_eq!(h.len(), 3);
        assert!(h.iter().all(|i| i.done));
        assert_eq!(h[0].label, ParamId::OUTPUT_GAIN.spec().name);
        s.jump(&Null, 1);
        let h = s.history();
        assert_eq!(h.iter().filter(|i| i.done).count(), 1);
        assert!(!h[2].done);
        s.jump(&Null, 3);
        assert!(!s.can_redo());
    }

    #[test]
    fn slots_keep_their_settings() {
        let mut s = Snapshots::default();
        // Loaded once only.
        s.load(None);
        s.load(Some(SnapshotBank {
            active: 1,
            ..SnapshotBank::default()
        }));
        assert_eq!(s.active(), 0);
        let a = EngineState::default();
        let mut b = a;
        b.set(ParamId::OUTPUT_GAIN, -4.0);
        // Empty C starts as a copy of A.
        s.switch(&Null, &a, 2);
        assert_eq!(s.active(), 2);
        assert!(s.filled(0) && s.filled(2) && !s.filled(1));
        // Edit C into b, copy it to D, back to A.
        s.copy_to(&b, 3);
        s.switch(&Null, &b, 0);
        assert_eq!(s.bank().slots[2], Some(b));
        assert_eq!(s.bank().slots[3], Some(b));
        assert!(s.take_changed().is_some());
        assert!(s.take_changed().is_none());
    }

    #[test]
    fn the_undo_stack_keeps_the_last_hundred_steps() {
        let mut s = Snapshots::default();
        let mut state = EngineState::default();
        s.settle(&state);
        for i in 0..UNDO_DEPTH + 20 {
            s.touch();
            state.set(ParamId::OUTPUT_GAIN, -0.1 * (i + 1) as f64);
            s.settle(&state);
        }
        assert_eq!(s.undo_len(), UNDO_DEPTH);
        // The oldest steps went first: the oldest kept starts at step 20.
        let oldest = s.undo.front().unwrap();
        assert!((oldest.before.get(ParamId::OUTPUT_GAIN) + 2.0).abs() < 1e-9);
        s.undo(&Null);
        assert_eq!(s.undo_len(), UNDO_DEPTH - 1);
        assert!(s.can_redo());
    }
}
