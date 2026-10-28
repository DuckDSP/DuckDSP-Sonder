//! Order of the reorderable modules (ADR 0006 §3.1).
//!
//! Six slots, `chain.slot1` to `chain.slot6`, each naming a module. The
//! limiter and the output gain follow them. A state never has two slots naming the same module
//! once read through [`chain_order`]: the first slot that names a module
//! wins, later ones are ignored, and the modules no slot names are added
//! at the end in canonical order. [`crate::apply_changes`] refuses a batch
//! that leaves a duplicate, so the agent and the editor never rely on
//! that normalization; it is there for what a host may hand over.

use crate::{EngineState, ModuleId, ParamId, ParamKind, ParamSpec, Unit, ids};

/// Schema version that introduced the slots.
const SINCE: u32 = 4;

/// A module that can be moved in the chain. The order is the stored
/// enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChainModule {
    Eq,
    DynamicEq,
    Compressor,
    Multiband,
    Imager,
    Exciter,
}

pub const CHAIN_SLOTS: usize = 6;

impl ChainModule {
    /// Every module, in stored-value order.
    pub const ALL: [Self; CHAIN_SLOTS] = [
        Self::Eq,
        Self::DynamicEq,
        Self::Compressor,
        Self::Multiband,
        Self::Imager,
        Self::Exciter,
    ];
    /// Canonical order, also the default (ADR 0006 §3.1).
    pub const CANONICAL: [Self; CHAIN_SLOTS] = [
        Self::Eq,
        Self::DynamicEq,
        Self::Compressor,
        Self::Multiband,
        Self::Exciter,
        Self::Imager,
    ];
    pub const NAMES: &'static [&'static str] = &[
        "EQ",
        "Dynamic EQ",
        "Compressor",
        "Multiband",
        "Imager",
        "Exciter",
    ];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[crate::dynamics::index(plain, Self::ALL.len())]
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// Order of the reorderable modules in `s`, normalized (see the module
/// documentation).
#[must_use]
pub fn chain_order(s: &EngineState) -> [ChainModule; CHAIN_SLOTS] {
    let mut out = ChainModule::CANONICAL;
    let mut seen = [false; CHAIN_SLOTS];
    let mut n = 0;
    for slot in 0..CHAIN_SLOTS {
        let m = ChainModule::from_plain(s.get(ParamId::chain_slot(slot)));
        if !seen[m as usize] {
            seen[m as usize] = true;
            out[n] = m;
            n += 1;
        }
    }
    for m in ChainModule::CANONICAL {
        if !seen[m as usize] {
            out[n] = m;
            n += 1;
        }
    }
    out
}

/// Write `order` into the slots of `s`.
pub fn set_chain_order(s: &mut EngineState, order: &[ChainModule; CHAIN_SLOTS]) {
    for (slot, m) in order.iter().enumerate() {
        s.set(ParamId::chain_slot(slot), f64::from(*m as u8));
    }
}

/// Whether the slots of `s` name every module once.
#[must_use]
pub fn slots_are_unique(s: &EngineState) -> bool {
    let mut seen = [false; CHAIN_SLOTS];
    for slot in 0..CHAIN_SLOTS {
        let m = ChainModule::from_plain(s.get(ParamId::chain_slot(slot)));
        if seen[m as usize] {
            return false;
        }
        seen[m as usize] = true;
    }
    true
}

/// Order of the EQ and the compressor in schema 3 (`chain.order`). Kept
/// to read projects and states written then; nothing in this version
/// writes it. The order is the stored enum value: never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainOrder {
    EqThenComp,
    CompThenEq,
}

impl ChainOrder {
    pub const ALL: [Self; 2] = [Self::EqThenComp, Self::CompThenEq];
    pub const NAMES: &'static [&'static str] = &["EQ > Comp", "Comp > EQ"];

    #[must_use]
    pub fn from_plain(plain: f64) -> Self {
        Self::ALL[crate::dynamics::index(plain, Self::ALL.len())]
    }

    /// The slots a schema 3 state with this order migrates to (ADR 0006
    /// §3.1): the pair in its order, then the modules schema 3 did not
    /// have, in canonical order.
    #[must_use]
    pub const fn slots(self) -> [ChainModule; CHAIN_SLOTS] {
        use ChainModule::{Compressor, DynamicEq, Eq, Exciter, Imager, Multiband};
        match self {
            Self::EqThenComp => [Eq, DynamicEq, Compressor, Multiband, Exciter, Imager],
            Self::CompThenEq => [Compressor, Eq, DynamicEq, Multiband, Exciter, Imager],
        }
    }
}

/// The schema 3 parameter `chain.order`, retired in schema 4. Not in
/// [`crate::ALL_PARAMS`]: the engine, the agent and the state files no
/// longer know it. The plugin still declares it (hidden) under host id 3,
/// so a Logic project saved in schema 3 hands its value back and the
/// migration can turn it into slots; the id is never reused.
pub const LEGACY_CHAIN_ORDER: ParamSpec = ParamSpec {
    key: "chain.order",
    host_id: ids::CHAIN_ORDER,
    name: "Chain Order",
    module: ModuleId::Global,
    unit: Unit::None,
    kind: ParamKind::Enum {
        variants: ChainOrder::NAMES,
        default: ChainOrder::EqThenComp as u32,
    },
    smoothing_ms: 10.0,
    automatable: false,
    since: 3,
    description: "Retired in schema 4 (replaced by chain.slot1 to chain.slot6). Read only to migrate schema 3 projects.",
};

const fn slot(n: usize, key: &'static str, name: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        #[allow(clippy::cast_possible_truncation)]
        host_id: ids::CHAIN_SLOT_BASE + n as u32,
        name,
        module: ModuleId::Global,
        unit: Unit::None,
        kind: ParamKind::Enum {
            variants: ChainModule::NAMES,
            default: ChainModule::CANONICAL[n] as u32,
        },
        smoothing_ms: 10.0,
        automatable: false,
        since: SINCE,
        description: "Module at this position of the reorderable section (EQ, dynamic EQ, compressor, multiband, exciter, imager; the limiter and the output gain follow, fixed). Each module appears once: a change that would put a module in two slots is refused. Changing the order dips the level for 10 ms (fade out, swap, fade in).",
    }
}

pub(crate) const SLOTS: [ParamSpec; CHAIN_SLOTS] = [
    slot(0, "chain.slot1", "Chain Slot 1"),
    slot(1, "chain.slot2", "Chain Slot 2"),
    slot(2, "chain.slot3", "Chain Slot 3"),
    slot(3, "chain.slot4", "Chain Slot 4"),
    slot(4, "chain.slot5", "Chain Slot 5"),
    slot(5, "chain.slot6", "Chain Slot 6"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use ChainModule::{Compressor, DynamicEq, Eq, Exciter, Imager, Multiband};

    fn with_slots(v: [ChainModule; CHAIN_SLOTS]) -> EngineState {
        let mut s = EngineState::default();
        for (i, m) in v.into_iter().enumerate() {
            s.set(ParamId::chain_slot(i), f64::from(m as u8));
        }
        s
    }

    #[test]
    fn default_is_canonical_and_unique() {
        let s = EngineState::default();
        assert_eq!(chain_order(&s), ChainModule::CANONICAL);
        assert!(slots_are_unique(&s));
        let mut sorted = ChainModule::CANONICAL;
        sorted.sort_by_key(|m| *m as u8);
        assert_eq!(
            sorted,
            ChainModule::ALL,
            "canonical names every module once"
        );
    }

    #[test]
    fn duplicates_normalize_first_slot_wins_missing_appended() {
        // Comp, Comp, EQ, EQ, Imager, Imager: the repeats are ignored;
        // dynamic EQ, multiband and exciter are missing, appended in
        // canonical order.
        let s = with_slots([Compressor, Compressor, Eq, Eq, Imager, Imager]);
        assert!(!slots_are_unique(&s));
        assert_eq!(
            chain_order(&s),
            [Compressor, Eq, Imager, DynamicEq, Multiband, Exciter]
        );
        // All the same module.
        let s = with_slots([Exciter; CHAIN_SLOTS]);
        assert_eq!(
            chain_order(&s),
            [Exciter, Eq, DynamicEq, Compressor, Multiband, Imager]
        );
        // Normalization is idempotent.
        let mut t = EngineState::default();
        set_chain_order(&mut t, &chain_order(&s));
        assert!(slots_are_unique(&t));
        assert_eq!(chain_order(&t), chain_order(&s));
    }

    #[test]
    fn every_permutation_reads_back() {
        // 720 permutations: each one written is the one read.
        fn perms(
            k: usize,
            a: &mut [ChainModule; CHAIN_SLOTS],
            out: &mut Vec<[ChainModule; CHAIN_SLOTS]>,
        ) {
            if k == CHAIN_SLOTS {
                out.push(*a);
                return;
            }
            for i in k..CHAIN_SLOTS {
                a.swap(k, i);
                perms(k + 1, a, out);
                a.swap(k, i);
            }
        }
        let mut all = Vec::new();
        perms(0, &mut ChainModule::ALL.clone(), &mut all);
        assert_eq!(all.len(), 720);
        for p in all {
            let s = with_slots(p);
            assert!(slots_are_unique(&s));
            assert_eq!(chain_order(&s), p);
        }
    }

    #[test]
    fn legacy_order_maps_to_slots() {
        assert_eq!(ChainOrder::EqThenComp.slots(), ChainModule::CANONICAL);
        assert_eq!(
            ChainOrder::CompThenEq.slots(),
            [Compressor, Eq, DynamicEq, Multiband, Exciter, Imager]
        );
    }
}
