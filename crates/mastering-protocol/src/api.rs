//! Parameter API for the agent (ADR 0005 É4, cahier §7 and §8.2): a
//! machine-readable catalog of the parameters, and validated, atomic
//! changes to an [`EngineState`] by stable key.
//!
//! Unlike [`EngineState::set`], which clamps (a host or a preset must
//! always load), a change through [`apply_changes`] is **refused** when
//! its value is out of range or of the wrong type: an agent must learn
//! that its request was not applied as asked. A batch applies entirely or
//! not at all.

use std::fmt;

use crate::{ALL_PARAMS, EngineState, ModuleId, ParamId, ParamKind, ParamSpec, Taper, Unit};

/// How the signal flows through the modules, for the agent.
pub const SIGNAL_FLOW: &str = "input -> the reorderable modules (EQ, dynamic EQ, compressor, multiband, exciter, imager), in the order of \
     chain.slot1 to chain.slot6 -> true-peak limiter (constant latency) -> output gain (capped at 0 dB while the limiter is \
     on) -> output. global.bypass crossfades the whole chain with a dry path delayed by the \
     same latency.";

impl ModuleId {
    /// Stable lowercase name, used by the catalog and the agent.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Eq => "eq",
            Self::Output => "output",
            Self::Compressor => "compressor",
            Self::Limiter => "limiter",
            Self::DynamicEq => "dyneq",
            Self::Multiband => "multiband",
            Self::Imager => "imager",
            Self::Exciter => "exciter",
        }
    }

    pub const ALL: [Self; 9] = [
        Self::Global,
        Self::Eq,
        Self::DynamicEq,
        Self::Compressor,
        Self::Multiband,
        Self::Exciter,
        Self::Imager,
        Self::Limiter,
        Self::Output,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Eq => "Equalizer",
            Self::Output => "Output",
            Self::Compressor => "Compressor",
            Self::Limiter => "True-peak limiter",
            Self::DynamicEq => "Dynamic EQ",
            Self::Multiband => "Multiband compressor",
            Self::Imager => "Stereo imager",
            Self::Exciter => "Exciter",
        }
    }

    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::Global => "Global bypass and the order of the reorderable modules (chain slots).",
            Self::Eq => {
                "8-band minimum-phase parametric EQ: bell, low/high shelf, low/high pass \
                 (6 to 48 dB/oct). Each band acts on stereo, mid or side."
            }
            Self::Output => "Output gain, after the limiter.",
            Self::Multiband => {
                "3- or 4-band compressor: Linkwitz-Riley 24 dB/oct crossovers whose bands \
                 sum flat (an all-pass), one compressor per band (threshold, ratio, \
                 attack, release, makeup, bypass, solo), peak or RMS detection, stereo linked."
            }
            Self::Exciter => {
                "Harmonic exciter: saturation (tape, tube, warm clip, hard clip) with drive, \
                 a high-pass on the saturated path (tone), mix, output gain, and 1x/2x/4x \
                 minimum-phase oversampling with no latency."
            }
            Self::Imager => {
                "4-band stereo imager: Linkwitz-Riley 24 dB/oct crossovers whose bands sum \
                 flat (an all-pass), side level of each band from 0 % (mono) to 200 %, and \
                 mono bass (no side below a frequency). Mono content is never changed."
            }
            Self::DynamicEq => {
                "4-band dynamic EQ: bell or shelf bands whose gain follows the band's own \
                 level (threshold, ratio, signed range, above or below the threshold, \
                 attack, release). Each band acts on stereo, mid or side."
            }
            Self::Compressor => {
                "Broadband compressor: threshold, ratio, soft knee, attack, release, \
                 peak or RMS detection, stereo link, sidechain high-pass, parallel mix."
            }
            Self::Limiter => {
                "True-peak limiter with lookahead (2 ms latency): input gain, ceiling in \
                 dBTP (BS.1770, 4x), release with optional program-dependent auto release, \
                 4x or 8x detection."
            }
        }
    }

    /// Key of the parameter that switches the module off, if any.
    #[must_use]
    pub const fn bypass_key(self) -> Option<&'static str> {
        match self {
            Self::Global => Some("global.bypass"),
            Self::Eq => Some("eq.bypass"),
            Self::Compressor => Some("comp.bypass"),
            Self::Limiter => Some("limiter.bypass"),
            Self::DynamicEq => Some("dyneq.bypass"),
            Self::Multiband => Some("mb.bypass"),
            Self::Imager => Some("imager.bypass"),
            Self::Exciter => Some("exciter.bypass"),
            Self::Output => None,
        }
    }
}

impl Unit {
    /// Short unit label ("" for none).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Decibels => "dB",
            Self::Hertz => "Hz",
            Self::Milliseconds => "ms",
            Self::Ratio => ":1",
            Self::Percent => "%",
            Self::None => "",
        }
    }
}

/// A requested value. Floats take a number; switches take `true` /
/// `false` (or 0 / 1); choices take a variant name (case-insensitive) or
/// its index.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum ParamValue {
    Bool(bool),
    Number(f64),
    Choice(String),
}

impl From<f64> for ParamValue {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}

impl From<bool> for ParamValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<&str> for ParamValue {
    fn from(v: &str) -> Self {
        Self::Choice(v.to_string())
    }
}

/// One change, by stable key.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParamChange {
    pub key: String,
    pub value: ParamValue,
}

impl ParamChange {
    pub fn new(key: impl Into<String>, value: impl Into<ParamValue>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

/// A change as applied (or a difference between two states): plain
/// values before and after, and their readable form.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct AppliedChange {
    pub key: &'static str,
    pub old: f64,
    pub new: f64,
    pub old_text: String,
    pub new_text: String,
}

impl AppliedChange {
    fn new(id: ParamId, old: f64, new: f64) -> Self {
        let spec = id.spec();
        Self {
            key: spec.key,
            old,
            new,
            old_text: format_value(spec, old),
            new_text: format_value(spec, new),
        }
    }
}

/// Why a change was refused.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "error", rename_all = "snake_case"))]
pub enum ChangeError {
    UnknownKey {
        key: String,
    },
    /// The same key twice in one batch.
    DuplicateKey {
        key: String,
    },
    NotFinite {
        key: String,
    },
    OutOfRange {
        key: String,
        value: f64,
        min: f64,
        max: f64,
    },
    /// The value's type does not fit the parameter (`expected` says what
    /// does).
    WrongType {
        key: String,
        expected: String,
    },
    UnknownChoice {
        key: String,
        value: String,
        choices: Vec<&'static str>,
    },
    /// The batch would leave `module` in more than one chain slot. Move
    /// modules by changing every slot involved in one batch.
    ChainDuplicate {
        module: &'static str,
        keys: Vec<&'static str>,
    },
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey { key } => write!(f, "{key}: unknown parameter"),
            Self::DuplicateKey { key } => write!(f, "{key}: given more than once"),
            Self::NotFinite { key } => write!(f, "{key}: value is not a finite number"),
            Self::OutOfRange {
                key,
                value,
                min,
                max,
            } => write!(f, "{key}: {value} is outside {min} to {max}"),
            Self::WrongType { key, expected } => write!(f, "{key}: expected {expected}"),
            Self::UnknownChoice {
                key,
                value,
                choices,
            } => write!(f, "{key}: \"{value}\" is not one of {}", choices.join(", ")),
            Self::ChainDuplicate { module, keys } => write!(
                f,
                "{module} would be in {}; each module takes one chain slot (change every slot involved in the same batch)",
                keys.join(" and ")
            ),
        }
    }
}

impl std::error::Error for ChangeError {}

/// Relative slack on float bounds, so a value printed and read back at
/// the edge of its range still passes.
const RANGE_SLACK: f64 = 1e-9;

/// The plain value `value` stands for, or why it is refused.
///
/// # Errors
/// See [`ChangeError`].
pub fn resolve(spec: &ParamSpec, value: &ParamValue) -> Result<f64, ChangeError> {
    let key = || spec.key.to_string();
    match (spec.kind, value) {
        (_, ParamValue::Number(v)) if !v.is_finite() => Err(ChangeError::NotFinite { key: key() }),
        (ParamKind::Float { min, max, .. }, ParamValue::Number(v)) => {
            let slack = RANGE_SLACK * (max - min).abs().max(1.0);
            if *v < min - slack || *v > max + slack {
                Err(ChangeError::OutOfRange {
                    key: key(),
                    value: *v,
                    min,
                    max,
                })
            } else {
                Ok(v.clamp(min, max))
            }
        }
        (ParamKind::Bool { .. }, ParamValue::Bool(b)) => Ok(if *b { 1.0 } else { 0.0 }),
        (ParamKind::Bool { .. }, ParamValue::Number(v)) if *v == 0.0 || *v == 1.0 => Ok(*v),
        (ParamKind::Enum { variants, .. }, ParamValue::Choice(name)) => variants
            .iter()
            .position(|v| v.eq_ignore_ascii_case(name.trim()))
            .map(|i| i as f64)
            .ok_or_else(|| ChangeError::UnknownChoice {
                key: key(),
                value: name.clone(),
                choices: variants.to_vec(),
            }),
        (ParamKind::Enum { variants, .. }, ParamValue::Number(v))
            if v.fract() == 0.0 && *v >= 0.0 && *v < variants.len() as f64 =>
        {
            Ok(*v)
        }
        (ParamKind::Enum { variants, .. }, ParamValue::Number(v)) if v.fract() == 0.0 => {
            Err(ChangeError::OutOfRange {
                key: key(),
                value: *v,
                min: 0.0,
                max: (variants.len() - 1) as f64,
            })
        }
        (kind, _) => Err(ChangeError::WrongType {
            key: key(),
            expected: match kind {
                ParamKind::Float { .. } => "a number".into(),
                ParamKind::Bool { .. } => "true or false".into(),
                ParamKind::Enum { variants, .. } => {
                    format!("one of {} (or its index)", variants.join(", "))
                }
            },
        }),
    }
}

/// `plain` as the host will hold it. AU parameter values are `Float32`
/// in plain units, and the plugin sets them through its normalized range,
/// so a value the agent picks (say −1.3 dB) comes back from Logic as the
/// nearest `f32`, after the normalize / denormalize round trip.
/// Snapping every change here (ADR 0005 É9, coordinator's decision) keeps
/// the agent's state, its renders and its presets equal, bit for bit, to
/// what the plugin plays. Values already representable are unchanged,
/// as are booleans and choices.
#[must_use]
pub fn host_value(spec: &ParamSpec, plain: f64) -> f64 {
    let ParamKind::Float { min, max, .. } = spec.kind else {
        return plain;
    };
    let to_f32 = |v: f64| {
        #[allow(clippy::cast_possible_truncation)]
        let mut x = v as f32;
        // Rounding must not leave the range.
        if f64::from(x) > max {
            x = f32::from_bits(x.to_bits() - u32::from(x > 0.0) + u32::from(x < 0.0));
        } else if f64::from(x) < min {
            x = f32::from_bits(x.to_bits() + u32::from(x > 0.0) - u32::from(x < 0.0));
        }
        f64::from(x)
    };
    // The plugin keeps the f64 that denormalize gives back and tells the
    // host the f32 of it; the host then stores and sends back that f32.
    // Pick the nearest f32 for which both agree, so the value survives the
    // round trip whichever one is played (with a log taper that can be a
    // few dozen f32 steps away: about 1e-5 relative, far below hearing).
    let stable = |x: f64| spec.kind.denormalize(spec.kind.normalize(x)).to_bits() == x.to_bits();
    let x = to_f32(plain);
    if stable(x) {
        return x;
    }
    #[allow(clippy::cast_possible_truncation)]
    let bits = (x as f32).to_bits();
    for d in 1..=256u32 {
        for c in [bits.wrapping_add(d), bits.wrapping_sub(d)] {
            let y = f64::from(f32::from_bits(c));
            if (min..=max).contains(&y) && stable(y) {
                return y;
            }
        }
    }
    x
}

/// Apply `changes` to `state`, all or nothing. Every change is checked
/// first; on any error the state is untouched and every error is
/// returned. On success, returns one entry per change, in order (also
/// for a value that did not change). Float values are stored as the host
/// holds them ([`host_value`]).
///
/// # Errors
/// Every [`ChangeError`] found in the batch.
pub fn apply_changes(
    state: &mut EngineState,
    changes: &[ParamChange],
) -> Result<Vec<AppliedChange>, Vec<ChangeError>> {
    let mut errors = Vec::new();
    let mut resolved = Vec::with_capacity(changes.len());
    for (i, c) in changes.iter().enumerate() {
        let Some(id) = ParamId::from_key(&c.key) else {
            errors.push(ChangeError::UnknownKey { key: c.key.clone() });
            continue;
        };
        if changes[..i].iter().any(|p| p.key == c.key) {
            errors.push(ChangeError::DuplicateKey { key: c.key.clone() });
            continue;
        }
        match resolve(id.spec(), &c.value) {
            Ok(v) => resolved.push((id, host_value(id.spec(), v))),
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        errors.extend(chain_duplicates(state, &resolved));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(resolved
        .into_iter()
        .map(|(id, v)| {
            let old = state.get(id);
            state.set(id, v);
            AppliedChange::new(id, old, state.get(id))
        })
        .collect())
}

/// The chain-slot duplicates `state` would have after `resolved`, one
/// error per repeated module. None when no slot changes, so a batch
/// never fails for a duplicate it did not touch.
fn chain_duplicates(state: &EngineState, resolved: &[(ParamId, f64)]) -> Vec<ChangeError> {
    let slots: Vec<ParamId> = (0..crate::CHAIN_SLOTS).map(ParamId::chain_slot).collect();
    if !resolved.iter().any(|(id, _)| slots.contains(id)) {
        return Vec::new();
    }
    let mut after = *state;
    for &(id, v) in resolved {
        after.set(id, v);
    }
    let mut errors = Vec::new();
    for m in crate::ChainModule::ALL {
        let keys: Vec<&'static str> = slots
            .iter()
            .filter(|id| crate::ChainModule::from_plain(after.get(**id)) == m)
            .map(|id| id.spec().key)
            .collect();
        if keys.len() > 1 {
            errors.push(ChangeError::ChainDuplicate {
                module: m.name(),
                keys,
            });
        }
    }
    errors
}

/// Parameters whose values differ between `from` and `to`, in host
/// order.
#[must_use]
pub fn diff(from: &EngineState, to: &EngineState) -> Vec<AppliedChange> {
    ParamId::all()
        .filter(|&id| from.get(id).to_bits() != to.get(id).to_bits())
        .map(|id| AppliedChange::new(id, from.get(id), to.get(id)))
        .collect()
}

/// Readable form of a plain value: "-3.0 dB", "1.20 kHz", "on", "Bell".
#[must_use]
pub fn format_value(spec: &ParamSpec, plain: f64) -> String {
    match spec.kind {
        ParamKind::Bool { .. } => if plain >= 0.5 { "on" } else { "off" }.to_string(),
        ParamKind::Enum { variants, .. } => {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let i = plain.round().max(0.0) as usize;
            variants.get(i).copied().unwrap_or("?").to_string()
        }
        ParamKind::Float { .. } => match spec.unit {
            Unit::Hertz if plain >= 1_000.0 => format!("{:.2} kHz", plain / 1_000.0),
            Unit::Hertz => format!("{plain:.1} Hz"),
            Unit::Decibels => format!("{plain:.1} dB"),
            Unit::Milliseconds => format!("{plain:.1} ms"),
            Unit::Ratio => format!("{plain:.2}:1"),
            Unit::Percent => format!("{plain:.0} %"),
            Unit::None => format!("{plain:.2}"),
        },
    }
}

/// One parameter in the [`Catalog`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ParamInfo {
    pub key: &'static str,
    pub host_id: u32,
    pub name: &'static str,
    pub module: &'static str,
    /// "float", "bool" or "enum".
    pub kind: &'static str,
    pub unit: &'static str,
    /// Plain range; for an enum, the variant indices.
    pub min: f64,
    pub max: f64,
    pub default: f64,
    /// "linear" or "log" (floats only): how the host's knob maps.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub taper: Option<&'static str>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub choices: Option<&'static [&'static str]>,
    pub automatable: bool,
    pub smoothing_ms: f64,
    /// Schema version that introduced it.
    pub since: u32,
    pub description: &'static str,
}

impl ParamInfo {
    #[must_use]
    pub fn of(spec: &'static ParamSpec) -> Self {
        let (min, max) = spec.kind.bounds();
        let (kind, taper, choices) = match spec.kind {
            ParamKind::Float { taper, .. } => (
                "float",
                Some(match taper {
                    Taper::Linear => "linear",
                    Taper::Log => "log",
                }),
                None,
            ),
            ParamKind::Bool { .. } => ("bool", None, None),
            ParamKind::Enum { variants, .. } => ("enum", None, Some(variants)),
        };
        Self {
            key: spec.key,
            host_id: spec.host_id,
            name: spec.name,
            module: spec.module.key(),
            kind,
            unit: spec.unit.label(),
            min,
            max,
            default: spec.kind.default_plain(),
            taper,
            choices,
            automatable: spec.automatable,
            smoothing_ms: spec.smoothing_ms,
            since: spec.since,
            description: spec.description,
        }
    }
}

/// One module in the [`Catalog`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ModuleInfo {
    pub key: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub bypass_key: Option<&'static str>,
    /// Keys of its parameters, in host order.
    pub params: Vec<&'static str>,
}

/// Everything an agent needs to know about the parameters.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Catalog {
    pub schema_version: u32,
    pub signal_flow: &'static str,
    pub modules: Vec<ModuleInfo>,
    pub params: Vec<ParamInfo>,
}

/// The catalog of this build.
#[must_use]
pub fn catalog() -> Catalog {
    Catalog {
        schema_version: crate::PARAM_SCHEMA_VERSION,
        signal_flow: SIGNAL_FLOW,
        modules: ModuleId::ALL
            .iter()
            .map(|&m| ModuleInfo {
                key: m.key(),
                name: m.name(),
                description: m.description(),
                bypass_key: m.bypass_key(),
                params: ALL_PARAMS
                    .iter()
                    .filter(|p| p.module == m)
                    .map(|p| p.key)
                    .collect(),
            })
            .collect(),
        params: ALL_PARAMS.iter().map(ParamInfo::of).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompField, EqField, LimiterField};

    #[test]
    fn catalog_covers_every_parameter_once() {
        let c = catalog();
        assert_eq!(c.params.len(), ALL_PARAMS.len());
        let mut in_modules: Vec<&str> = c.modules.iter().flat_map(|m| m.params.clone()).collect();
        in_modules.sort_unstable();
        let mut keys: Vec<&str> = c.params.iter().map(|p| p.key).collect();
        keys.sort_unstable();
        assert_eq!(in_modules, keys, "every parameter in exactly one module");
        keys.dedup();
        assert_eq!(keys.len(), ALL_PARAMS.len(), "keys are unique");
        for m in &c.modules {
            if let Some(b) = m.bypass_key {
                assert!(m.params.contains(&b), "{} owns its bypass", m.key);
            }
        }
        for p in &c.params {
            assert!(p.min <= p.default && p.default <= p.max, "{}", p.key);
        }
    }

    #[test]
    fn every_parameter_has_a_real_description() {
        for p in ALL_PARAMS {
            assert!(p.description.len() >= 20, "{}: {:?}", p.key, p.description);
        }
        for m in ModuleId::ALL {
            assert!(m.description().len() >= 20, "{m:?}");
        }
    }

    #[test]
    fn a_valid_batch_applies_in_order_and_reports_old_and_new() {
        let mut s = EngineState::default();
        let changes = [
            ParamChange::new("eq.band1.gain_db", -2.5),
            ParamChange::new("eq.band1.type", "low shelf"),
            ParamChange::new("comp.bypass", false),
            ParamChange::new("limiter.tp_oversampling", 1.0),
        ];
        let applied = apply_changes(&mut s, &changes).unwrap();
        assert_eq!(applied.len(), 4);
        assert_eq!(s.get(ParamId::eq(0, EqField::Gain)), -2.5);
        assert_eq!(applied[0].new_text, "-2.5 dB");
        assert_eq!(applied[1].new_text, "Low Shelf");
        assert_eq!(s.get(ParamId::comp(CompField::Bypass)), 0.0);
        assert_eq!(
            (applied[2].old_text.as_str(), applied[2].new_text.as_str()),
            ("on", "off")
        );
        assert_eq!(s.get(ParamId::limiter(LimiterField::TpOversampling)), 1.0);
    }

    #[test]
    fn one_bad_change_leaves_the_state_untouched_and_all_errors_are_reported() {
        let before = EngineState::default();
        let mut s = before;
        let changes = [
            ParamChange::new("output.gain_db", -3.0),
            ParamChange::new("output.gain_db", -4.0),
            ParamChange::new("nope", 1.0),
            ParamChange::new("comp.ratio", 50.0),
            ParamChange::new("comp.ratio", f64::NAN),
            ParamChange::new("comp.bypass", 0.5),
            ParamChange::new("comp.detection", "loud"),
            ParamChange::new("limiter.tp_oversampling", 2.0),
            ParamChange::new("eq.band2.freq_hz", "high"),
        ];
        let errors = apply_changes(&mut s, &changes).unwrap_err();
        assert_eq!(s, before, "nothing applied");
        assert_eq!(errors.len(), 8, "{errors:#?}");
        assert!(matches!(errors[0], ChangeError::DuplicateKey { .. }));
        assert!(matches!(errors[1], ChangeError::UnknownKey { .. }));
        assert!(matches!(errors[2], ChangeError::OutOfRange { max, .. } if max == 20.0));
        assert!(matches!(errors[3], ChangeError::DuplicateKey { .. }));
        assert!(matches!(errors[4], ChangeError::WrongType { .. }));
        assert!(matches!(errors[5], ChangeError::UnknownChoice { .. }));
        assert!(matches!(errors[6], ChangeError::OutOfRange { .. }));
        assert!(matches!(errors[7], ChangeError::WrongType { .. }));
        assert!(errors[2].to_string().contains("outside 1 to 20"));
    }

    #[test]
    fn values_at_the_edges_pass_and_nan_is_refused() {
        let mut s = EngineState::default();
        let spec = ParamId::comp(CompField::Ratio).spec();
        assert_eq!(
            resolve(spec, &ParamValue::Number(20.000_000_000_1)),
            Ok(20.0)
        );
        assert_eq!(resolve(spec, &ParamValue::Number(1.0)), Ok(1.0));
        assert!(matches!(
            resolve(spec, &ParamValue::Number(f64::INFINITY)),
            Err(ChangeError::NotFinite { .. })
        ));
        assert!(apply_changes(&mut s, &[]).unwrap().is_empty());
    }

    #[test]
    fn diff_lists_what_changed_in_host_order() {
        let a = EngineState::default();
        let mut b = a;
        apply_changes(
            &mut b,
            &[
                ParamChange::new("limiter.ceiling_db", -0.5),
                ParamChange::new("output.gain_db", 1.0),
            ],
        )
        .unwrap();
        let d = diff(&a, &b);
        let keys: Vec<&str> = d.iter().map(|c| c.key).collect();
        assert_eq!(keys, ["output.gain_db", "limiter.ceiling_db"]);
        assert!(diff(&b, &b).is_empty());
    }

    #[test]
    fn values_read_well() {
        let f = ParamId::eq(0, EqField::Freq).spec();
        assert_eq!(format_value(f, 1_234.5), "1.23 kHz");
        assert_eq!(format_value(f, 80.0), "80.0 Hz");
        assert_eq!(
            format_value(ParamId::comp(CompField::Ratio).spec(), 4.0),
            "4.00:1"
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn changes_and_catalog_go_through_json() {
        let json = r#"[{"key":"output.gain_db","value":-1.5},
                      {"key":"comp.bypass","value":false},
                      {"key":"comp.detection","value":"Peak"}]"#;
        let changes: Vec<ParamChange> = serde_json::from_str(json).unwrap();
        assert_eq!(changes[1].value, ParamValue::Bool(false));
        assert_eq!(changes[2].value, ParamValue::Choice("Peak".into()));
        let mut s = EngineState::default();
        let applied = apply_changes(&mut s, &changes).unwrap();
        let out = serde_json::to_value(&applied).unwrap();
        assert_eq!(out[0]["new_text"], "-1.5 dB");
        let err = apply_changes(&mut s, &[ParamChange::new("x", 1.0)]).unwrap_err();
        assert_eq!(
            serde_json::to_value(&err).unwrap()[0]["error"],
            "unknown_key"
        );
        let cat = serde_json::to_value(catalog()).unwrap();
        assert_eq!(cat["params"].as_array().unwrap().len(), ALL_PARAMS.len());
        assert_eq!(cat["params"][0]["key"], "output.gain_db");
        assert!(cat["params"][0].get("choices").is_none());
    }

    #[test]
    fn a_batch_that_leaves_a_chain_duplicate_is_refused() {
        let before = EngineState::default();
        let mut s = before;
        // Compressor into slot 1 alone: EQ's slot is not freed.
        let errors =
            apply_changes(&mut s, &[ParamChange::new("chain.slot1", "Compressor")]).unwrap_err();
        assert_eq!(s, before, "nothing applied");
        assert_eq!(
            errors,
            [ChangeError::ChainDuplicate {
                module: "Compressor",
                keys: vec!["chain.slot1", "chain.slot3"],
            }]
        );
        assert!(errors[0].to_string().contains("one chain slot"));
        // A swap in one batch is accepted.
        let applied = apply_changes(
            &mut s,
            &[
                ParamChange::new("chain.slot1", "Compressor"),
                ParamChange::new("chain.slot3", "EQ"),
            ],
        )
        .unwrap();
        assert_eq!(applied.len(), 2);
        assert!(crate::slots_are_unique(&s));
        assert_eq!(
            crate::chain_order(&s)[..3],
            [
                crate::ChainModule::Compressor,
                crate::ChainModule::DynamicEq,
                crate::ChainModule::Eq
            ]
        );
        // A batch that does not touch the slots is never refused for them.
        let mut dup = EngineState::default();
        dup.set(ParamId::chain_slot(1), 0.0);
        assert!(apply_changes(&mut dup, &[ParamChange::new("comp.ratio", 3.0)]).is_ok());
    }
}
