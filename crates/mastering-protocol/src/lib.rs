//! Parameter and protocol definitions shared by every component.
//!
//! This crate has no dependency on any plugin framework, GUI toolkit
//! or audio code. The plugin adapter, the offline renderer, the UI and
//! the MCP agent all read parameter metadata from here; adapter tests
//! check that the framework-side declarations match these specs.

/// Version of the parameter set. Bump on any change to ids, ranges or
/// semantics, and add a state migration in the plugin adapter.
pub const PARAM_SCHEMA_VERSION: u32 = 1;

/// Unit of a parameter's plain value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Decibels,
    Hertz,
    Milliseconds,
    Ratio,
    Percent,
    None,
}

/// Value kind and range of a parameter, in plain units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamKind {
    /// Continuous value, linear mapping between `min` and `max`.
    Float { min: f64, max: f64, default: f64 },
    /// Two-state switch.
    Bool { default: bool },
}

impl ParamKind {
    #[must_use]
    pub fn default_plain(&self) -> f64 {
        match *self {
            Self::Float { default, .. } => default,
            Self::Bool { default } => f64::from(u8::from(default)),
        }
    }

    #[must_use]
    pub fn bounds(&self) -> (f64, f64) {
        match *self {
            Self::Float { min, max, .. } => (min, max),
            Self::Bool { .. } => (0.0, 1.0),
        }
    }

    /// Clamp a plain value into range. Non-finite input yields the default.
    #[must_use]
    pub fn sanitize(&self, value: f64) -> f64 {
        if !value.is_finite() {
            return self.default_plain();
        }
        let (min, max) = self.bounds();
        match self {
            Self::Float { .. } => value.clamp(min, max),
            Self::Bool { .. } => {
                if value >= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }
}

/// Complete description of one automatable parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamSpec {
    /// Stable textual id, used by presets, snapshots and the agent.
    /// Never reuse or rename once shipped.
    pub key: &'static str,
    /// Stable numeric id exposed to the host (AU parameter id, VST3
    /// ParamID, CLAP id). Never reuse or renumber once shipped.
    pub host_id: u32,
    pub name: &'static str,
    /// Owning module, e.g. `"output"` or `"global"`.
    pub module: &'static str,
    pub unit: Unit,
    pub kind: ParamKind,
    /// Smoothing time applied by the DSP when the value changes.
    pub smoothing_ms: f64,
    pub description: &'static str,
}

pub mod ids {
    //! Host ids. Kept in one place so collisions are visible in review.
    pub const OUTPUT_GAIN: u32 = 1;
    pub const GLOBAL_BYPASS: u32 = 2;
}

pub const OUTPUT_GAIN: ParamSpec = ParamSpec {
    key: "output.gain_db",
    host_id: ids::OUTPUT_GAIN,
    name: "Output Gain",
    module: "output",
    unit: Unit::Decibels,
    kind: ParamKind::Float {
        min: -24.0,
        max: 24.0,
        default: 0.0,
    },
    smoothing_ms: 20.0,
    description: "Broadband gain applied at the output, in dB.",
};

pub const GLOBAL_BYPASS: ParamSpec = ParamSpec {
    key: "global.bypass",
    host_id: ids::GLOBAL_BYPASS,
    name: "Bypass",
    module: "global",
    unit: Unit::None,
    kind: ParamKind::Bool { default: false },
    smoothing_ms: 10.0,
    description: "Bypass the whole chain with a click-free crossfade. Latency is kept constant.",
};

/// Every parameter, in host order.
pub const ALL_PARAMS: &[ParamSpec] = &[OUTPUT_GAIN, GLOBAL_BYPASS];

#[must_use]
pub fn find_by_key(key: &str) -> Option<&'static ParamSpec> {
    ALL_PARAMS.iter().find(|p| p.key == key)
}

#[must_use]
pub fn find_by_host_id(id: u32) -> Option<&'static ParamSpec> {
    ALL_PARAMS.iter().find(|p| p.host_id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_host_ids_are_unique() {
        for (i, a) in ALL_PARAMS.iter().enumerate() {
            for b in &ALL_PARAMS[i + 1..] {
                assert_ne!(a.key, b.key);
                assert_ne!(a.host_id, b.host_id);
            }
        }
    }

    #[test]
    fn defaults_are_in_range() {
        for p in ALL_PARAMS {
            let (min, max) = p.kind.bounds();
            let d = p.kind.default_plain();
            assert!(min < max, "{}", p.key);
            assert!((min..=max).contains(&d), "{}", p.key);
            assert!(p.smoothing_ms >= 0.0);
        }
    }

    #[test]
    fn sanitize_rejects_non_finite_and_clamps() {
        let k = OUTPUT_GAIN.kind;
        assert_eq!(k.sanitize(f64::NAN), 0.0);
        assert_eq!(k.sanitize(f64::INFINITY), 0.0);
        assert_eq!(k.sanitize(100.0), 24.0);
        assert_eq!(k.sanitize(-100.0), -24.0);
        assert_eq!(GLOBAL_BYPASS.kind.sanitize(0.7), 1.0);
    }

    #[test]
    fn lookup() {
        assert_eq!(find_by_key("output.gain_db"), Some(&OUTPUT_GAIN));
        assert_eq!(find_by_host_id(2), Some(&GLOBAL_BYPASS));
        assert!(find_by_key("nope").is_none());
    }
}
