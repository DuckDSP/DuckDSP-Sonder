//! Listening controls (ADR 0008): what the output plays besides the
//! master, for the ear only.
//!
//! They are not host parameters: never automated, never saved in the
//! state or presets (off on load), passed from the editor to the audio
//! thread as one atomic `u32` ([`Listen::encode`]). They act on the real
//! output, so a bounce made with one on carries it; the editor says so in
//! its header. Meters, loudness and captures always read the master,
//! never the listening signal.

use crate::ChainModule;

/// A point of the chain a listening control can tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListenTap {
    /// A module of the reorderable section.
    Module(ChainModule),
    /// The true-peak limiter.
    Limiter,
}

impl ListenTap {
    /// Every tap: the section modules in stored-value order, then the limiter.
    pub const ALL: [Self; 7] = [
        Self::Module(ChainModule::Eq),
        Self::Module(ChainModule::DynamicEq),
        Self::Module(ChainModule::Compressor),
        Self::Module(ChainModule::Multiband),
        Self::Module(ChainModule::Imager),
        Self::Module(ChainModule::Exciter),
        Self::Limiter,
    ];

    /// Stable lowercase key.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Module(ChainModule::Eq) => "eq",
            Self::Module(ChainModule::DynamicEq) => "dynamic_eq",
            Self::Module(ChainModule::Compressor) => "compressor",
            Self::Module(ChainModule::Multiband) => "multiband",
            Self::Module(ChainModule::Imager) => "imager",
            Self::Module(ChainModule::Exciter) => "exciter",
            Self::Limiter => "limiter",
        }
    }

    fn index(self) -> u32 {
        // ALL has 7 entries: the cast cannot truncate.
        #[allow(clippy::cast_possible_truncation)]
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as u32;
        i
    }

    fn from_index(i: u32) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
}

/// What the output plays. Exclusive: one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Listen {
    /// The chain as it is.
    #[default]
    Off,
    /// Only what the tapped stage changes: its input minus its output,
    /// aligned in time.
    Delta(ListenTap),
    /// The chain up to the end of this module (the stages after it
    /// silent in the ear, the limiter included), aligned in time.
    Solo(ChainModule),
    /// What the compressor's detector hears: its input through the
    /// sidechain filter when that is on.
    Sidechain,
}

impl Listen {
    /// One `u32` for an atomic: 0 = off, `0x100 | tap` = delta.
    #[must_use]
    pub fn encode(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Delta(t) => 0x100 | t.index(),
            Self::Solo(m) => 0x200 | ListenTap::Module(m).index(),
            Self::Sidechain => 0x300,
        }
    }

    /// Inverse of [`encode`](Self::encode); anything unknown is off.
    #[must_use]
    pub fn decode(v: u32) -> Self {
        match v >> 8 {
            1 => ListenTap::from_index(v & 0xff).map_or(Self::Off, Self::Delta),
            2 => match ListenTap::from_index(v & 0xff) {
                Some(ListenTap::Module(m)) => Self::Solo(m),
                _ => Self::Off,
            },
            3 if v & 0xff == 0 => Self::Sidechain,
            _ => Self::Off,
        }
    }

    /// Short name for the bridge (`delta:compressor`); `None` when off.
    #[must_use]
    pub fn describe(self) -> Option<String> {
        match self {
            Self::Off => None,
            Self::Delta(t) => Some(format!("delta:{}", t.key())),
            Self::Solo(m) => Some(format!("solo:{}", ListenTap::Module(m).key())),
            Self::Sidechain => Some("sidechain:compressor".to_owned()),
        }
    }

    /// Whether the output is not the master.
    #[must_use]
    pub fn is_active(self) -> bool {
        self != Self::Off
    }
}

/// Channel matrix of the ear (ADR 0008), combinable with [`Listen`]:
/// mono or side only for compatibility checks, swap for balance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MonitorMode {
    #[default]
    Stereo,
    /// (L + R) / 2 on both sides.
    Mono,
    /// (L − R) / 2 on both sides.
    Side,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Monitor {
    pub mode: MonitorMode,
    /// Left and right exchanged (ignored in mono and side).
    pub swap: bool,
}

impl Monitor {
    /// Bits 0–1 mode, bit 2 swap.
    #[must_use]
    pub fn encode(self) -> u32 {
        let m = match self.mode {
            MonitorMode::Stereo => 0,
            MonitorMode::Mono => 1,
            MonitorMode::Side => 2,
        };
        m | (u32::from(self.swap) << 2)
    }

    #[must_use]
    pub fn decode(v: u32) -> Self {
        let mode = match v & 3 {
            1 => MonitorMode::Mono,
            2 => MonitorMode::Side,
            _ => MonitorMode::Stereo,
        };
        Self {
            mode,
            swap: v & 4 != 0,
        }
    }

    /// Whether the ear gets something else than the stereo output.
    #[must_use]
    pub fn is_active(self) -> bool {
        self.mode != MonitorMode::Stereo || self.swap
    }

    /// Output matrix `[ll, lr, rl, rr]`: out_l = ll·L + lr·R, out_r = rl·L + rr·R.
    #[must_use]
    pub fn matrix(self) -> [f32; 4] {
        match (self.mode, self.swap) {
            (MonitorMode::Stereo, false) => [1.0, 0.0, 0.0, 1.0],
            (MonitorMode::Stereo, true) => [0.0, 1.0, 1.0, 0.0],
            (MonitorMode::Mono, _) => [0.5, 0.5, 0.5, 0.5],
            (MonitorMode::Side, _) => [0.5, -0.5, 0.5, -0.5],
        }
    }

    /// Short name for the bridge (`mono`, `side`, `swap`); `None` in stereo.
    #[must_use]
    pub fn describe(self) -> Option<&'static str> {
        match (self.mode, self.swap) {
            (MonitorMode::Stereo, false) => None,
            (MonitorMode::Stereo, true) => Some("swap"),
            (MonitorMode::Mono, _) => Some("mono"),
            (MonitorMode::Side, _) => Some("side"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_round_trips() {
        for mode in [MonitorMode::Stereo, MonitorMode::Mono, MonitorMode::Side] {
            for swap in [false, true] {
                let m = Monitor { mode, swap };
                assert_eq!(Monitor::decode(m.encode()), m);
            }
        }
        assert!(!Monitor::default().is_active());
    }

    #[test]
    fn encoding_round_trips() {
        assert_eq!(Listen::decode(Listen::Off.encode()), Listen::Off);
        for t in ListenTap::ALL {
            let l = Listen::Delta(t);
            assert_eq!(Listen::decode(l.encode()), l);
        }
        for m in ChainModule::ALL {
            let l = Listen::Solo(m);
            assert_eq!(Listen::decode(l.encode()), l);
        }
        assert_eq!(Listen::decode(0x206), Listen::Off, "no limiter solo");
        assert_eq!(
            Listen::decode(Listen::Sidechain.encode()),
            Listen::Sidechain
        );
        assert_eq!(Listen::decode(0x1ff), Listen::Off);
        assert_eq!(Listen::decode(0x900), Listen::Off);
    }
}
