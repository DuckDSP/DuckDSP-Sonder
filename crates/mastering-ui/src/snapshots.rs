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
    undo: Vec<Step>,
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
            self.undo.remove(0);
        }
        self.undo.push(step);
        self.redo.clear();
    }

    /// Go back one step.
    pub fn undo(&mut self, params: &dyn ParamAccess) {
        if let Some(step) = self.undo.pop() {
            step.apply(params, true);
            self.redo.push(step);
            // The restore is not a new step.
            self.committed = None;
        }
    }

    pub fn redo(&mut self, params: &dyn ParamAccess) {
        if let Some(step) = self.redo.pop() {
            step.apply(params, false);
            self.undo.push(step);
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
