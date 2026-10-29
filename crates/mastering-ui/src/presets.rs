//! Presets (ADR 0004 §3.6, É11): factory presets built into the
//! plugin, user presets as JSON files, and the header browser.
//!
//! One format for everything: [`Preset`] JSON. The factory JSON files
//! below are also the source of the `.trucepreset` files Logic lists
//! (generated into `mastering-plugin/presets/`, checked by a test).
//! User presets are read and written on the UI thread only, when the
//! browser opens or the user saves; a bad file is reported, never fatal.

use std::path::{Path, PathBuf};

use mastering_protocol::{EngineState, ParamId, Preset};

use crate::ParamAccess;

/// egui id source of the preset name field ("Save as").
pub const NAME_FIELD: &str = "sonder-preset-name";

/// Factory presets: file stem and JSON, in menu order. The first one is
/// the default (Logic lists it first).
pub const FACTORY_JSON: [(&str, &str); 8] = [
    ("01-init", include_str!("../factory-presets/01-init.json")),
    (
        "02-gentle-glue",
        include_str!("../factory-presets/02-gentle-glue.json"),
    ),
    (
        "03-streaming-safe",
        include_str!("../factory-presets/03-streaming-safe.json"),
    ),
    (
        "04-loud-modern",
        include_str!("../factory-presets/04-loud-modern.json"),
    ),
    (
        "05-warm-tilt",
        include_str!("../factory-presets/05-warm-tilt.json"),
    ),
    (
        "06-de-ess-and-tame",
        include_str!("../factory-presets/06-de-ess-and-tame.json"),
    ),
    (
        "07-wide-and-solid",
        include_str!("../factory-presets/07-wide-and-solid.json"),
    ),
    (
        "08-multiband-sheen",
        include_str!("../factory-presets/08-multiband-sheen.json"),
    ),
];

/// The factory presets, parsed.
///
/// # Panics
/// If a built-in file does not parse (caught by the tests).
#[must_use]
pub fn factory() -> Vec<Preset> {
    FACTORY_JSON
        .iter()
        .map(|(stem, json)| {
            Preset::from_json(json)
                .unwrap_or_else(|e| panic!("factory preset {stem}: {e}"))
                .preset
        })
        .collect()
}

/// Where user presets live: `~/Library/Application Support/DuckDSP/
/// Sonder/Presets` on macOS (ADR 0004 §3.6), the platform's data folder
/// elsewhere. `None` without a home folder.
#[must_use]
pub fn default_user_dir() -> Option<PathBuf> {
    let env = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else if cfg!(windows) {
        env("APPDATA")?
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))?
    };
    Some(base.join("DuckDSP/Sonder/Presets"))
}

/// The current parameter values, as a state.
#[must_use]
pub fn read_state(params: &dyn ParamAccess) -> EngineState {
    let mut s = EngineState::default();
    for id in ParamId::all() {
        s.set(id, params.get_plain(id));
    }
    s
}

/// Whether two states are the same setting. Values cross the host as
/// normalized numbers, so a round trip may move them by a rounding step.
#[must_use]
pub fn same_setting(a: &EngineState, b: &EngineState) -> bool {
    a.values()
        .iter()
        .zip(b.values())
        .all(|(x, y)| (x - y).abs() <= 1e-6 * x.abs().max(1.0))
}

/// Apply a whole state as one gesture: every parameter that changes is
/// begun, set, then ended together, so the host records one edit.
pub fn apply_state(params: &dyn ParamAccess, state: &EngineState) {
    apply_where(params, state, |_| true);
}

/// [`apply_state`] restricted to the parameters `keep` accepts.
pub fn apply_where(params: &dyn ParamAccess, state: &EngineState, keep: impl Fn(ParamId) -> bool) {
    let changed: Vec<ParamId> = ParamId::all()
        .filter(|&id| keep(id) && params.get_plain(id) != state.get(id))
        .collect();
    for &id in &changed {
        params.begin_edit(id);
    }
    for &id in &changed {
        params.set_plain(id, state.get(id));
    }
    for &id in &changed {
        params.end_edit(id);
    }
}

/// Factory and user presets, and the one last loaded.
#[derive(Debug, Clone)]
pub struct PresetLibrary {
    factory: Vec<Preset>,
    user_dir: Option<PathBuf>,
    user: Vec<Preset>,
    /// Last preset loaded or saved from the browser.
    current: Option<Preset>,
    /// Problem found by the last scan or save, shown in the browser.
    message: Option<String>,
    /// Name typed in the "Save as" field.
    pub(crate) save_name: String,
    /// User preset the "Save as" field would replace, waiting for the
    /// user to confirm.
    pub(crate) confirm_replace: Option<String>,
    /// User preset waiting for the user to confirm its deletion.
    pub(crate) confirm_delete: Option<String>,
}

impl Default for PresetLibrary {
    fn default() -> Self {
        Self::new(default_user_dir())
    }
}

impl PresetLibrary {
    /// A library with the factory presets and user presets in `user_dir`
    /// (not read until [`PresetLibrary::scan`]).
    #[must_use]
    pub fn new(user_dir: Option<PathBuf>) -> Self {
        Self {
            factory: factory(),
            user_dir,
            user: Vec::new(),
            current: None,
            message: None,
            save_name: String::new(),
            confirm_replace: None,
            confirm_delete: None,
        }
    }

    #[must_use]
    pub fn factory_presets(&self) -> &[Preset] {
        &self.factory
    }

    #[must_use]
    pub fn user_presets(&self) -> &[Preset] {
        &self.user
    }

    #[must_use]
    pub fn user_dir(&self) -> Option<&Path> {
        self.user_dir.as_deref()
    }

    /// Problem found by the last scan or save.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Read the user folder again. A missing folder is an empty list;
    /// unreadable files are skipped and named in [`Self::message`].
    pub fn scan(&mut self) {
        self.user.clear();
        self.message = None;
        let Some(dir) = &self.user_dir else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut bad = Vec::new();
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        for path in paths {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|j| Preset::from_json(&j).map_err(|e| e.to_string()))
            {
                Ok(p) => self.user.push(p.preset),
                Err(_) => bad.push(name),
            }
        }
        self.user.sort_by_key(|p| p.name.to_lowercase());
        if !bad.is_empty() {
            self.message = Some(format!(
                "Fichier(s) illisible(s) ignoré(s) : {}",
                bad.join(", ")
            ));
        }
    }

    /// Save `state` as a user preset named `name` (replacing one of the
    /// same name), creating the folder if needed.
    ///
    /// # Errors
    /// Empty name, no user folder, or a file system error; the message
    /// is also kept for the browser.
    pub fn save(&mut self, name: &str, state: &EngineState) -> Result<(), String> {
        let result = self.write(name.trim(), state);
        self.scan();
        if let Err(e) = &result {
            self.message = Some(e.clone());
        }
        result
    }

    fn write(&mut self, name: &str, state: &EngineState) -> Result<(), String> {
        if name.is_empty() {
            return Err("Donne un nom au preset.".into());
        }
        self.write_preset(Preset {
            name: name.to_owned(),
            author: String::new(),
            description: String::new(),
            state: *state,
        })
    }

    fn write_preset(&mut self, preset: Preset) -> Result<(), String> {
        let dir = self
            .user_dir
            .as_ref()
            .ok_or("Dossier des presets introuvable.")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join(format!("{}.json", file_stem(&preset.name)));
        std::fs::write(&path, preset.to_json()).map_err(|e| format!("{}: {e}", path.display()))?;
        self.current = Some(preset);
        Ok(())
    }

    /// The user preset whose file `name` would write, if any.
    #[must_use]
    pub fn user_preset_named(&self, name: &str) -> Option<&Preset> {
        let stem = file_stem(name);
        self.user.iter().find(|p| file_stem(&p.name) == stem)
    }

    /// The last loaded preset when it is a user preset and `state` no
    /// longer matches it: what the header's Save button writes.
    #[must_use]
    pub fn modified_user_preset(&self, state: &EngineState) -> Option<&Preset> {
        let c = self.current.as_ref()?;
        if same_setting(&c.state, state) {
            return None;
        }
        self.user_preset_named(&c.name)
    }

    /// Writes `state` over the last loaded user preset, keeping its name,
    /// author and description.
    ///
    /// # Errors
    /// No modified user preset loaded, or a file system error.
    pub fn save_current(&mut self, state: &EngineState) -> Result<(), String> {
        let Some(old) = self.modified_user_preset(state).cloned() else {
            return Err("Aucun preset utilisateur modifié à enregistrer.".into());
        };
        let preset = Preset {
            state: *state,
            ..old
        };
        let result = self.write_preset(preset);
        self.scan();
        if let Err(e) = &result {
            self.message = Some(e.clone());
        }
        result
    }

    /// Deletes the user preset `name` (its file); factory presets cannot
    /// be deleted.
    ///
    /// # Errors
    /// No such user preset, or a file system error.
    pub fn delete(&mut self, name: &str) -> Result<(), String> {
        let result = (|| {
            self.user_preset_named(name)
                .ok_or_else(|| format!("Pas de preset utilisateur « {name} »."))?;
            let dir = self
                .user_dir
                .as_ref()
                .ok_or("Dossier des presets introuvable.")?;
            let path = dir.join(format!("{}.json", file_stem(name)));
            std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))
        })();
        if result.is_ok() && self.current.as_ref().is_some_and(|c| c.name == name) {
            self.current = None;
        }
        self.scan();
        if let Err(e) = &result {
            self.message = Some(e.clone());
        }
        result
    }

    /// Load `preset` into the host as one gesture and remember it.
    pub fn load(&mut self, params: &dyn ParamAccess, preset: &Preset) {
        apply_state(params, &preset.state);
        self.current = Some(preset.clone());
    }

    /// Every preset in menu order: factory, then user.
    fn all(&self) -> impl Iterator<Item = &Preset> {
        self.factory.iter().chain(&self.user)
    }

    /// Name to show for `state`: the preset it matches (the last loaded
    /// first), else the last loaded one marked as modified.
    #[must_use]
    pub fn label(&self, state: &EngineState) -> String {
        if let Some(c) = &self.current
            && same_setting(&c.state, state)
        {
            return c.name.clone();
        }
        if let Some(p) = self.all().find(|p| same_setting(&p.state, state)) {
            return p.name.clone();
        }
        match &self.current {
            Some(c) => format!("{} *", c.name),
            None => "Custom".into(),
        }
    }

    /// The preset `step` places after (or before) the one `state`
    /// matches, wrapping around; from a modified state, the neighbour of
    /// the last loaded one.
    #[must_use]
    pub fn neighbour(&self, state: &EngineState, step: isize) -> Option<Preset> {
        let all: Vec<&Preset> = self.all().collect();
        if all.is_empty() {
            return None;
        }
        let at = all
            .iter()
            .position(|p| same_setting(&p.state, state))
            .or_else(|| {
                let c = self.current.as_ref()?;
                all.iter().position(|p| p.name == c.name)
            });
        let n = all.len().cast_signed();
        let next = match at {
            Some(i) => (i.cast_signed() + step).rem_euclid(n),
            None if step < 0 => n - 1,
            None => 0,
        };
        Some(all[next.cast_unsigned()].clone())
    }
}

/// File name for a preset name: letters, digits, spaces, `-` and `_`
/// kept, anything else replaced, so a name cannot leave the folder.
#[must_use]
pub fn file_stem(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "preset".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_presets_parse_cleanly() {
        let mut names = Vec::new();
        for (stem, json) in FACTORY_JSON {
            let loaded = Preset::from_json(json).unwrap();
            assert!(
                loaded.unknown_keys.is_empty(),
                "{stem}: {:?}",
                loaded.unknown_keys
            );
            assert!(
                loaded.adjusted_keys.is_empty(),
                "{stem}: {:?}",
                loaded.adjusted_keys
            );
            assert_eq!(
                loaded.from_version,
                mastering_protocol::PARAM_SCHEMA_VERSION,
                "{stem}"
            );
            names.push(loaded.preset.name);
        }
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "duplicate names");
        assert_eq!(
            factory()[0].state,
            EngineState::default(),
            "Init is the default state"
        );
    }

    #[test]
    fn file_stems_stay_in_the_folder() {
        assert_eq!(file_stem("My Master 2"), "My Master 2");
        assert_eq!(file_stem("../../etc/passwd"), "______etc_passwd");
        assert_eq!(file_stem("  "), "preset");
    }
}
