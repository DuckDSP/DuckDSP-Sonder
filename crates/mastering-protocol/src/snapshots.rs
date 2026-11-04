//! Snapshots A–D (lot 2 of the ergonomics ideas, ADR 0009): four slots
//! of every automatable parameter, the extension of the A/B comparison.
//! The live slot is the host's state; the others are kept here. Saved
//! with the session (not in presets).

use crate::EngineState;

/// Number of snapshot slots.
pub const SNAPSHOT_SLOTS: usize = 4;

/// Slot names, in order.
pub const SNAPSHOT_NAMES: [&str; SNAPSHOT_SLOTS] = ["A", "B", "C", "D"];

/// The four slots and which one is live.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SnapshotBank {
    /// The live slot, 0 to 3.
    pub active: usize,
    /// Content of each slot when it is not live. The live slot's entry
    /// is the state it had when it was left (stale while it is live:
    /// the host's state is the truth). `None`: never filled.
    pub slots: [Option<EngineState>; SNAPSHOT_SLOTS],
}

#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
struct BankFile {
    active: usize,
    /// Each slot in the state file format (so it migrates with the
    /// schema), or null.
    slots: Vec<Option<serde_json::Value>>,
}

impl SnapshotBank {
    /// Name of the live slot ("A" to "D").
    #[must_use]
    pub fn active_name(&self) -> &'static str {
        SNAPSHOT_NAMES[self.active.min(SNAPSHOT_SLOTS - 1)]
    }

    /// JSON for the session state. States use the state file format, so
    /// they migrate with the schema.
    #[cfg(feature = "serde")]
    #[must_use]
    pub fn to_json(&self) -> String {
        let file = BankFile {
            active: self.active,
            slots: self
                .slots
                .iter()
                .map(|s| s.and_then(|s| serde_json::from_str(&s.to_json()).ok()))
                .collect(),
        };
        serde_json::to_string(&file).expect("snapshot bank serializes")
    }

    /// Reads [`Self::to_json`]. A slot that does not load is left empty.
    #[cfg(feature = "serde")]
    #[must_use]
    pub fn from_json(json: &str) -> Option<Self> {
        let file: BankFile = serde_json::from_str(json).ok()?;
        let mut bank = Self {
            active: file.active.min(SNAPSHOT_SLOTS - 1),
            slots: [None; SNAPSHOT_SLOTS],
        };
        for (d, s) in bank.slots.iter_mut().zip(file.slots) {
            *d = s.and_then(|v| EngineState::from_json(&v.to_string()).ok().map(|l| l.state));
        }
        Some(bank)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "serde")]
    use super::*;
    #[cfg(feature = "serde")]
    use crate::ParamId;

    #[cfg(feature = "serde")]
    #[test]
    fn round_trip() {
        let mut s = EngineState::default();
        s.set(ParamId::OUTPUT_GAIN, -3.0);
        let bank = SnapshotBank {
            active: 2,
            slots: [Some(EngineState::default()), None, Some(s), None],
        };
        let back = SnapshotBank::from_json(&bank.to_json()).unwrap();
        assert_eq!(back, bank);
        assert_eq!(back.active_name(), "C");
        assert!(SnapshotBank::from_json("nope").is_none());
    }
}
