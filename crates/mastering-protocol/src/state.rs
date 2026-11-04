//! Engine state: plain values of every parameter.
//!
//! The only exchange format between plugin, offline renderer, presets
//! and (phase 3) the agent. In memory it is a fixed-size array, so it
//! can be copied on the audio thread without allocating. On disk it is
//! JSON keyed by stable parameter keys, with a schema version and
//! migrations (feature `serde`).

use crate::{ALL_PARAMS, PARAM_COUNT, ParamId};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineState {
    values: [f64; PARAM_COUNT],
}

impl Default for EngineState {
    fn default() -> Self {
        let mut values = [0.0; PARAM_COUNT];
        for (v, p) in values.iter_mut().zip(ALL_PARAMS) {
            *v = p.kind.default_plain();
        }
        Self { values }
    }
}

impl EngineState {
    /// Whether section module `m` is in the chain (schema 7). A removed
    /// module is processed as bypassed.
    #[must_use]
    pub fn in_chain(&self, m: crate::ChainModule) -> bool {
        self.get(ParamId::in_chain(m)) >= 0.5
    }

    #[inline]
    #[must_use]
    pub fn get(&self, id: ParamId) -> f64 {
        self.values[id.index()]
    }

    /// Set a plain value, sanitized against the parameter's spec
    /// (clamped, discrete kinds snapped, non-finite → default).
    #[inline]
    pub fn set(&mut self, id: ParamId, plain: f64) {
        self.values[id.index()] = id.spec().kind.sanitize(plain);
    }

    /// All values, indexed by [`ParamId::index`].
    #[must_use]
    pub fn values(&self) -> &[f64; PARAM_COUNT] {
        &self.values
    }
}

#[cfg(feature = "serde")]
pub use json::{LoadedPreset, LoadedState, Preset, StateError};

#[cfg(feature = "serde")]
mod json {
    use std::collections::BTreeMap;
    use std::fmt;

    use serde::{Deserialize, Serialize};

    use super::EngineState;
    use crate::{PARAM_SCHEMA_VERSION, ParamId};

    /// On-disk layout. Enum and bool values are stored as their plain
    /// number (variant index, 0/1).
    #[derive(Serialize, Deserialize)]
    struct StateFile {
        schema_version: u32,
        params: BTreeMap<String, f64>,
    }

    /// Result of a successful load, with what had to be adjusted.
    #[derive(Debug, Clone, PartialEq)]
    pub struct LoadedState {
        pub state: EngineState,
        /// Schema version found in the file, before migration.
        pub from_version: u32,
        /// Keys not known by this version: ignored.
        pub unknown_keys: Vec<String>,
        /// Keys whose value was out of range or not a valid step, and
        /// was clamped or snapped.
        pub adjusted_keys: Vec<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum StateError {
        /// Not valid JSON, or not the expected layout.
        Parse(String),
        /// Saved by a newer version of the software.
        FutureVersion { found: u32, supported: u32 },
        /// Version older than any migration knows.
        UnsupportedVersion(u32),
    }

    impl fmt::Display for StateError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Parse(e) => write!(f, "invalid state file: {e}"),
                Self::FutureVersion { found, supported } => write!(
                    f,
                    "state schema version {found} is newer than this build ({supported})"
                ),
                Self::UnsupportedVersion(v) => write!(f, "unsupported state schema version {v}"),
            }
        }
    }

    impl std::error::Error for StateError {}

    /// One migration step per schema version: `MIGRATIONS[v - 1]`
    /// rewrites a version `v` map into version `v + 1` and returns the
    /// keys it dropped. Pure functions, each covered by a test.
    type Migration = fn(&mut BTreeMap<String, f64>) -> Vec<String>;
    const MIGRATIONS: [Migration; (PARAM_SCHEMA_VERSION - 1) as usize] =
        [v1_to_v2, v2_to_v3, v3_to_v4, v4_to_v5, v5_to_v6, v6_to_v7];

    /// v1 → v2: EQ added. v1 keys keep their meaning; new keys take
    /// their defaults by being absent.
    fn v1_to_v2(_params: &mut BTreeMap<String, f64>) -> Vec<String> {
        Vec::new()
    }

    /// v2 → v3: chain order, compressor and limiter added, neutral by
    /// default (both modules bypassed). v2 keys keep their meaning; new
    /// keys take their defaults by being absent. A v2 file cannot carry
    /// them: if one does (hand-edited, or written by a pre-release
    /// build), they are dropped and reported as unknown, so a phase 1
    /// state always loads with both modules bypassed.
    fn v2_to_v3(params: &mut BTreeMap<String, f64>) -> Vec<String> {
        let mut dropped = drop_added_after(params, 2);
        // Retired in v4, so no longer among the parameters.
        let key = crate::LEGACY_CHAIN_ORDER.key;
        if params.remove(key).is_some() {
            dropped.push(key.to_owned());
        }
        dropped
    }

    /// v3 → v4 (ADR 0006 §3.1): `chain.order` becomes the five chain
    /// slots, the pair in its order and the modules v3 did not have after
    /// it; the other v3 keys keep their meaning. Keys introduced in v4 are
    /// dropped and reported, like v2 → v3 does.
    fn v3_to_v4(params: &mut BTreeMap<String, f64>) -> Vec<String> {
        let dropped = drop_added_after(params, 3);
        let legacy = &crate::LEGACY_CHAIN_ORDER;
        let order = params
            .remove(legacy.key)
            .map_or(crate::ChainOrder::EqThenComp, |v| {
                crate::ChainOrder::from_plain(legacy.kind.sanitize(v))
            });
        for (slot, m) in order.slots().iter().enumerate() {
            params.insert(
                ParamId::chain_slot(slot).spec().key.to_owned(),
                f64::from(*m as u8),
            );
        }
        dropped
    }

    /// v4 → v5: `global.bypass_match` added (default on). v4 keys keep
    /// their meaning; a v4 file cannot carry the new key, so it is
    /// dropped and reported if present.
    fn v4_to_v5(params: &mut BTreeMap<String, f64>) -> Vec<String> {
        drop_added_after(params, 4)
    }

    /// v5 → v6: module trims and the plugin dither added (0 dB, off: a
    /// v5 file sounds the same). v5 keys keep their meaning.
    fn v5_to_v6(params: &mut BTreeMap<String, f64>) -> Vec<String> {
        drop_added_after(params, 5)
    }

    /// v6 → v7: chain membership added (every module in: a v6 file
    /// sounds and looks the same). v6 keys keep their meaning.
    fn v6_to_v7(params: &mut BTreeMap<String, f64>) -> Vec<String> {
        drop_added_after(params, 6)
    }

    /// Remove the keys a file at schema `version` cannot carry; return them.
    fn drop_added_after(params: &mut BTreeMap<String, f64>, version: u32) -> Vec<String> {
        let mut dropped = Vec::new();
        for id in ParamId::added_after(version) {
            let key = id.spec().key;
            if params.remove(key).is_some() {
                dropped.push(key.to_owned());
            }
        }
        dropped
    }

    /// Check the version, migrate, and build a state from a key map.
    fn load_params(
        from_version: u32,
        mut params: BTreeMap<String, f64>,
    ) -> Result<LoadedState, StateError> {
        if from_version > PARAM_SCHEMA_VERSION {
            return Err(StateError::FutureVersion {
                found: from_version,
                supported: PARAM_SCHEMA_VERSION,
            });
        }
        if from_version == 0 {
            return Err(StateError::UnsupportedVersion(from_version));
        }
        let mut unknown_keys = Vec::new();
        for step in &MIGRATIONS[(from_version - 1) as usize..] {
            unknown_keys.extend(step(&mut params));
        }

        let mut state = EngineState::default();
        let mut adjusted_keys = Vec::new();
        for (key, value) in params {
            match ParamId::from_key(&key) {
                Some(id) => {
                    state.set(id, value);
                    if state.get(id) != value {
                        adjusted_keys.push(key);
                    }
                }
                None => unknown_keys.push(key),
            }
        }
        Ok(LoadedState {
            state,
            from_version,
            unknown_keys,
            adjusted_keys,
        })
    }

    fn params_of(state: &EngineState) -> BTreeMap<String, f64> {
        ParamId::all()
            .map(|id| (id.spec().key.to_owned(), state.get(id)))
            .collect()
    }

    /// A named state (ADR 0004 §3.6). One format for the plugin, the
    /// offline renderer and the agent; migrated like [`EngineState`].
    #[derive(Debug, Clone, PartialEq)]
    pub struct Preset {
        pub name: String,
        pub author: String,
        pub description: String,
        pub state: EngineState,
    }

    #[derive(Serialize, Deserialize)]
    struct PresetFile {
        schema_version: u32,
        name: String,
        #[serde(default)]
        author: String,
        #[serde(default)]
        description: String,
        params: BTreeMap<String, f64>,
    }

    /// Result of a successful preset load, with what had to be adjusted.
    #[derive(Debug, Clone, PartialEq)]
    pub struct LoadedPreset {
        pub preset: Preset,
        pub from_version: u32,
        pub unknown_keys: Vec<String>,
        pub adjusted_keys: Vec<String>,
    }

    impl Preset {
        /// Serialize to pretty JSON: metadata, schema version, every
        /// parameter by key.
        ///
        /// # Panics
        /// Never in practice: the layout is plain strings and finite numbers.
        #[must_use]
        pub fn to_json(&self) -> String {
            let file = PresetFile {
                schema_version: PARAM_SCHEMA_VERSION,
                name: self.name.clone(),
                author: self.author.clone(),
                description: self.description.clone(),
                params: params_of(&self.state),
            };
            serde_json::to_string_pretty(&file).expect("preset serializes")
        }

        /// Parse a preset written by this or an earlier version, with the
        /// same rules as [`EngineState::from_json`].
        ///
        /// # Errors
        /// Malformed JSON, or a schema version this build cannot read.
        pub fn from_json(json: &str) -> Result<LoadedPreset, StateError> {
            let file: PresetFile =
                serde_json::from_str(json).map_err(|e| StateError::Parse(e.to_string()))?;
            let loaded = load_params(file.schema_version, file.params)?;
            Ok(LoadedPreset {
                preset: Self {
                    name: file.name,
                    author: file.author,
                    description: file.description,
                    state: loaded.state,
                },
                from_version: loaded.from_version,
                unknown_keys: loaded.unknown_keys,
                adjusted_keys: loaded.adjusted_keys,
            })
        }
    }

    impl EngineState {
        /// Serialize to pretty JSON keyed by parameter key.
        ///
        /// # Panics
        /// Never in practice: the layout is plain strings and finite numbers.
        #[must_use]
        pub fn to_json(&self) -> String {
            let file = StateFile {
                schema_version: PARAM_SCHEMA_VERSION,
                params: params_of(self),
            };
            serde_json::to_string_pretty(&file).expect("state serializes")
        }

        /// Parse JSON written by this or an earlier version. Missing keys
        /// take their default, unknown keys are reported and ignored,
        /// out-of-range values are clamped and reported.
        ///
        /// # Errors
        /// Malformed JSON, or a schema version this build cannot read.
        pub fn from_json(json: &str) -> Result<LoadedState, StateError> {
            let file: StateFile =
                serde_json::from_str(json).map_err(|e| StateError::Parse(e.to_string()))?;
            load_params(file.schema_version, file.params)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EqField, FilterType};

    #[test]
    fn default_matches_specs() {
        let s = EngineState::default();
        for id in ParamId::all() {
            assert_eq!(
                s.get(id),
                id.spec().kind.default_plain(),
                "{}",
                id.spec().key
            );
        }
    }

    #[test]
    fn set_sanitizes() {
        let mut s = EngineState::default();
        s.set(ParamId::OUTPUT_GAIN, 99.0);
        assert_eq!(s.get(ParamId::OUTPUT_GAIN), 24.0);
        s.set(ParamId::OUTPUT_GAIN, f64::NAN);
        assert_eq!(s.get(ParamId::OUTPUT_GAIN), 0.0);
        let freq = ParamId::eq(7, EqField::Freq);
        s.set(freq, 5.0);
        assert_eq!(s.get(freq), 20.0);
        let ty = ParamId::eq(3, EqField::Type);
        s.set(ty, 3.4);
        assert_eq!(s.get(ty), FilterType::LowPass as u8 as f64);
    }

    #[cfg(feature = "serde")]
    mod json {
        use super::*;
        use crate::{
            CompField, CompressorSettings, EQ_BAND_COUNT, EQ_BAND_PARAMS, LimiterField,
            LimiterSettings, PARAM_COUNT, PARAM_SCHEMA_VERSION, Preset, Slope, StateError,
        };

        fn sample() -> EngineState {
            let mut s = EngineState::default();
            s.set(ParamId::OUTPUT_GAIN, -7.5);
            s.set(ParamId::EQ_BYPASS, 1.0);
            s.set(ParamId::eq(0, EqField::Enabled), 1.0);
            s.set(
                ParamId::eq(0, EqField::Type),
                FilterType::HighPass as u8 as f64,
            );
            s.set(ParamId::eq(0, EqField::Freq), 31.5);
            s.set(ParamId::eq(0, EqField::Slope), Slope::Db48 as u8 as f64);
            s.set(ParamId::eq(4, EqField::Gain), -2.25);
            s.set(ParamId::eq(4, EqField::Q), 1.4);
            s
        }

        #[test]
        fn round_trip_is_exact() {
            let s = sample();
            let json = s.to_json();
            let loaded = EngineState::from_json(&json).unwrap();
            assert_eq!(loaded.state, s);
            assert_eq!(loaded.from_version, PARAM_SCHEMA_VERSION);
            assert!(loaded.unknown_keys.is_empty());
            assert!(loaded.adjusted_keys.is_empty());
            // Every parameter is written, by key.
            assert_eq!(
                json.matches("\"eq.band").count(),
                EQ_BAND_COUNT * EQ_BAND_PARAMS
            );
            // schema_version, params, then one line per parameter.
            assert_eq!(json.matches("\": ").count(), PARAM_COUNT + 2);
            assert!(json.contains("\"output.gain_db\": -7.5"));
        }

        #[test]
        fn v1_state_migrates() {
            let v1 = r#"{"schema_version":1,"params":{"output.gain_db":-7.5,"global.bypass":1}}"#;
            let loaded = EngineState::from_json(v1).unwrap();
            assert_eq!(loaded.from_version, 1);
            assert_eq!(loaded.state.get(ParamId::OUTPUT_GAIN), -7.5);
            assert_eq!(loaded.state.get(ParamId::GLOBAL_BYPASS), 1.0);
            let mut expected = EngineState::default();
            expected.set(ParamId::OUTPUT_GAIN, -7.5);
            expected.set(ParamId::GLOBAL_BYPASS, 1.0);
            assert_eq!(loaded.state, expected);
        }

        /// A phase 1 state (schema 2) loads with every phase 2 module
        /// neutral, whatever the phase 2 values would otherwise be.
        #[test]
        fn v2_state_migrates_with_new_modules_off() {
            let v2 = r#"{"schema_version":2,"params":{"output.gain_db":-3,"eq.band1.enabled":1,"eq.band1.freq_hz":80}}"#;
            let loaded = EngineState::from_json(v2).unwrap();
            assert_eq!(loaded.from_version, 2);
            assert!(loaded.unknown_keys.is_empty() && loaded.adjusted_keys.is_empty());
            let s = loaded.state;
            assert_eq!(s.get(ParamId::OUTPUT_GAIN), -3.0);
            assert_eq!(s.get(ParamId::eq(0, EqField::Freq)), 80.0);
            assert!(CompressorSettings::from_state(&s).bypass);
            assert!(LimiterSettings::from_state(&s).bypass);
            for id in ParamId::all().filter(|id| id.spec().since == 3) {
                assert_eq!(
                    s.get(id),
                    id.spec().kind.default_plain(),
                    "{}",
                    id.spec().key
                );
            }
        }

        /// A v2 file carrying phase 2 keys (hand-edited, pre-release
        /// build): they are dropped and reported, the modules stay off.
        #[test]
        fn v2_state_drops_phase2_keys() {
            let v2 = r#"{"schema_version":2,"params":{"output.gain_db":-3,"comp.bypass":0,"comp.ratio":8,"limiter.bypass":0,"chain.order":1}}"#;
            let loaded = EngineState::from_json(v2).unwrap();
            let mut unknown = loaded.unknown_keys.clone();
            unknown.sort();
            assert_eq!(
                unknown,
                ["chain.order", "comp.bypass", "comp.ratio", "limiter.bypass"]
            );
            let s = loaded.state;
            assert_eq!(s.get(ParamId::OUTPUT_GAIN), -3.0);
            assert!(CompressorSettings::from_state(&s).bypass);
            assert!(LimiterSettings::from_state(&s).bypass);
            assert_eq!(s.get(ParamId::comp(CompField::Ratio)), 2.0);
            assert_eq!(crate::chain_order(&s), crate::ChainModule::CANONICAL);
            // The same keys in a v3 file are kept, the order migrated.
            let v3 = v2.replace("\"schema_version\":2", "\"schema_version\":3");
            let loaded = EngineState::from_json(&v3).unwrap();
            assert!(loaded.unknown_keys.is_empty());
            assert!(!CompressorSettings::from_state(&loaded.state).bypass);
            assert_eq!(
                crate::chain_order(&loaded.state),
                crate::ChainOrder::CompThenEq.slots()
            );
        }

        /// v3 → v4: both values of `chain.order`, its absence, and v4 keys
        /// in a v3 file.
        #[test]
        fn v3_chain_order_becomes_slots() {
            for (order, want) in [
                (Some(0.0), crate::ChainOrder::EqThenComp),
                (Some(1.0), crate::ChainOrder::CompThenEq),
                (Some(7.0), crate::ChainOrder::CompThenEq),
                (None, crate::ChainOrder::EqThenComp),
            ] {
                let mut json = r#"{"schema_version":3,"params":{"comp.bypass":0"#.to_owned();
                if let Some(v) = order {
                    json.push_str(&format!(r#","chain.order":{v}"#));
                }
                json.push_str("}}");
                let loaded = EngineState::from_json(&json).unwrap();
                assert!(loaded.unknown_keys.is_empty(), "{json}");
                assert!(crate::slots_are_unique(&loaded.state));
                assert_eq!(crate::chain_order(&loaded.state), want.slots(), "{json}");
                // Written back, the file is v4 and has no chain.order.
                let out = loaded.state.to_json();
                assert!(!out.contains("chain.order\""), "{out}");
                assert_eq!(EngineState::from_json(&out).unwrap().state, loaded.state);
            }
            let v3 = r#"{"schema_version":3,"params":{"chain.order":1,"chain.slot1":4}}"#;
            let loaded = EngineState::from_json(v3).unwrap();
            assert_eq!(loaded.unknown_keys, ["chain.slot1"]);
            assert_eq!(
                crate::chain_order(&loaded.state),
                crate::ChainOrder::CompThenEq.slots()
            );
            // A v4 file keeps its slots, even out of canonical order.
            let v4 = r#"{"schema_version":4,"params":{"chain.slot1":4,"chain.slot5":0,"chain.order":1}}"#;
            let loaded = EngineState::from_json(v4).unwrap();
            assert_eq!(loaded.unknown_keys, ["chain.order"]);
            assert_eq!(loaded.state.get(ParamId::chain_slot(0)), 4.0);
        }

        #[test]
        fn a_v5_file_loads_unchanged_with_neutral_trims_and_no_dither() {
            let v5 = r#"{"schema_version":5,"params":{"output.gain_db":-2,"trim.eq_db":6,"output.dither":1}}"#;
            let loaded = EngineState::from_json(v5).unwrap();
            assert_eq!(loaded.from_version, 5);
            // A v5 file cannot carry them: dropped, defaults kept.
            assert_eq!(loaded.unknown_keys, ["trim.eq_db", "output.dither"]);
            let mut want = EngineState::default();
            want.set(ParamId::OUTPUT_GAIN, -2.0);
            assert_eq!(loaded.state, want);
            for m in crate::ChainModule::ALL {
                assert_eq!(loaded.state.get(ParamId::trim(m)), 0.0);
            }
            assert_eq!(loaded.state.get(ParamId::DITHER), 0.0);
            // And they round-trip at v6.
            let mut s = EngineState::default();
            s.set(ParamId::trim(crate::ChainModule::Imager), -3.5);
            s.set(ParamId::DITHER, 2.0);
            assert_eq!(EngineState::from_json(&s.to_json()).unwrap().state, s);
        }

        #[test]
        fn a_v6_file_loads_with_every_module_in_the_chain() {
            let v6 = r#"{"schema_version":6,"params":{"trim.eq_db":1.5,"comp.in_chain":0}}"#;
            let loaded = EngineState::from_json(v6).unwrap();
            assert_eq!(loaded.unknown_keys, ["comp.in_chain"]);
            let mut want = EngineState::default();
            want.set(ParamId::trim(crate::ChainModule::Eq), 1.5);
            assert_eq!(loaded.state, want);
            for m in crate::ChainModule::ALL {
                assert_eq!(loaded.state.get(ParamId::in_chain(m)), 1.0);
                assert!(loaded.state.in_chain(m));
            }
            let mut s = EngineState::default();
            s.set(ParamId::in_chain(crate::ChainModule::Exciter), 0.0);
            assert_eq!(EngineState::from_json(&s.to_json()).unwrap().state, s);
        }

        #[test]
        fn preset_round_trips_with_metadata() {
            let mut state = sample();
            state.set(ParamId::comp(CompField::Bypass), 0.0);
            state.set(ParamId::comp(CompField::Ratio), 3.5);
            state.set(ParamId::limiter(LimiterField::Ceiling), -0.3);
            let p = Preset {
                name: "Gentle glue".into(),
                author: "DuckDSP".into(),
                description: "2 dB of compression, -0.3 dBTP".into(),
                state,
            };
            let json = p.to_json();
            let loaded = Preset::from_json(&json).unwrap();
            assert_eq!(loaded.preset, p);
            assert_eq!(loaded.from_version, PARAM_SCHEMA_VERSION);
            // The state part reads as a plain state file too.
            assert_eq!(EngineState::from_json(&json).unwrap().state, state);
            // Author and description are optional; a v2 preset migrates.
            let v2 = r#"{"schema_version":2,"name":"Old","params":{"output.gain_db":-1}}"#;
            let old = Preset::from_json(v2).unwrap();
            assert_eq!(old.preset.name, "Old");
            assert_eq!(old.preset.author, "");
            assert_eq!(old.from_version, 2);
            assert_eq!(old.preset.state.get(ParamId::OUTPUT_GAIN), -1.0);
            assert!(matches!(
                Preset::from_json(r#"{"schema_version":3,"params":{}}"#),
                Err(StateError::Parse(_))
            ));
        }

        #[test]
        fn unknown_and_out_of_range_keys_are_reported() {
            let json = r#"{"schema_version":2,"params":{
                "output.gain_db":40,"eq.band2.slope":2.6,"eq.band9.freq_hz":100,"exciter.drive":4}}"#;
            let loaded = EngineState::from_json(json).unwrap();
            assert_eq!(loaded.state.get(ParamId::OUTPUT_GAIN), 24.0);
            assert_eq!(loaded.state.get(ParamId::eq(1, EqField::Slope)), 3.0);
            assert_eq!(loaded.unknown_keys, ["eq.band9.freq_hz", "exciter.drive"]);
            assert_eq!(loaded.adjusted_keys, ["eq.band2.slope", "output.gain_db"]);
        }

        #[test]
        fn bad_files_are_errors_not_panics() {
            let future = format!(
                r#"{{"schema_version":{},"params":{{}}}}"#,
                PARAM_SCHEMA_VERSION + 1
            );
            assert_eq!(
                EngineState::from_json(&future),
                Err(StateError::FutureVersion {
                    found: PARAM_SCHEMA_VERSION + 1,
                    supported: PARAM_SCHEMA_VERSION
                })
            );
            assert_eq!(
                EngineState::from_json(r#"{"schema_version":0,"params":{}}"#),
                Err(StateError::UnsupportedVersion(0))
            );
            for bad in [
                "",
                "{",
                "[]",
                r#"{"params":{}}"#,
                r#"{"schema_version":2,"params":{"output.gain_db":"x"}}"#,
            ] {
                assert!(
                    matches!(EngineState::from_json(bad), Err(StateError::Parse(_))),
                    "{bad}"
                );
            }
        }
    }
}
