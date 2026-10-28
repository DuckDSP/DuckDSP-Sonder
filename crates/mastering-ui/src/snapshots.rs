//! A/B comparison and the plugin's own undo / redo (ADR 0004 É11).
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

use mastering_protocol::{EngineState, ParamId};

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
}

impl Step {
    fn apply(&self, params: &dyn ParamAccess, backwards: bool) {
        let target = if backwards { &self.before } else { &self.after };
        apply_where(params, target, |id: ParamId| {
            self.before.get(id) != self.after.get(id)
        });
    }
}

/// The A/B slot not being edited, which one is live, and the undo / redo
/// stacks.
#[derive(Debug, Clone, Default)]
pub struct Snapshots {
    /// The slot not being edited (the live one is the host's state).
    other: Option<EngineState>,
    /// Whether B is live.
    b_live: bool,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// State at the last settle: the "before" of the next change.
    committed: Option<EngineState>,
    /// An editor gesture began since the last settle.
    touched: bool,
}

impl Snapshots {
    /// Whether B is the live slot.
    #[must_use]
    pub fn b_live(&self) -> bool {
        self.b_live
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

    /// Switch to the other slot. The first switch to B starts B as a
    /// copy of A. A switch is an undo step like any edit.
    pub fn switch(&mut self, params: &dyn ParamAccess, now: &EngineState) {
        let target = self.other.replace(*now).unwrap_or(*now);
        self.b_live = !self.b_live;
        if !same_setting(&target, now) {
            let step = Step {
                before: *now,
                after: target,
            };
            step.apply(params, false);
            self.record(step);
            self.committed = None;
        }
    }

    /// Copy the live slot into the other one (A→B, or B→A when B is live).
    pub fn copy_to_other(&mut self, now: &EngineState) {
        self.other = Some(*now);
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
