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
pub use json::{LoadedState, StateError};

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
    /// rewrites a version `v` map into version `v + 1`. Pure functions,
    /// each covered by a test.
    type Migration = fn(&mut BTreeMap<String, f64>);
    const MIGRATIONS: [Migration; (PARAM_SCHEMA_VERSION - 1) as usize] = [v1_to_v2];

    /// v1 → v2: EQ added. v1 keys keep their meaning; new keys take
    /// their defaults by being absent.
    fn v1_to_v2(_params: &mut BTreeMap<String, f64>) {}

    impl EngineState {
        /// Serialize to pretty JSON keyed by parameter key.
        ///
        /// # Panics
        /// Never in practice: the layout is plain strings and finite numbers.
        #[must_use]
        pub fn to_json(&self) -> String {
            let file = StateFile {
                schema_version: PARAM_SCHEMA_VERSION,
                params: ParamId::all()
                    .map(|id| (id.spec().key.to_owned(), self.get(id)))
                    .collect(),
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
            let mut file: StateFile =
                serde_json::from_str(json).map_err(|e| StateError::Parse(e.to_string()))?;
            let from_version = file.schema_version;
            if from_version > PARAM_SCHEMA_VERSION {
                return Err(StateError::FutureVersion {
                    found: from_version,
                    supported: PARAM_SCHEMA_VERSION,
                });
            }
            if from_version == 0 {
                return Err(StateError::UnsupportedVersion(from_version));
            }
            for step in &MIGRATIONS[(from_version - 1) as usize..] {
                step(&mut file.params);
            }

            let mut state = Self::default();
            let mut unknown_keys = Vec::new();
            let mut adjusted_keys = Vec::new();
            for (key, value) in file.params {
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
        use crate::{PARAM_COUNT, PARAM_SCHEMA_VERSION, Slope, StateError};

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
            assert_eq!(json.matches("\"eq.band").count(), PARAM_COUNT - 3);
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

        #[test]
        fn unknown_and_out_of_range_keys_are_reported() {
            let json = r#"{"schema_version":2,"params":{
                "output.gain_db":40,"eq.band2.slope":2.6,"eq.band9.freq_hz":100,"comp.ratio":4}}"#;
            let loaded = EngineState::from_json(json).unwrap();
            assert_eq!(loaded.state.get(ParamId::OUTPUT_GAIN), 24.0);
            assert_eq!(loaded.state.get(ParamId::eq(1, EqField::Slope)), 3.0);
            assert_eq!(loaded.unknown_keys, ["comp.ratio", "eq.band9.freq_hz"]);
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
