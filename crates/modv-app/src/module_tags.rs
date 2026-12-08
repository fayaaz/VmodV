//! Global module tag overrides persisted beside the engine state.
//!
//! The registry seeds every module with descriptive tags (renderer baseline,
//! ISF `CATEGORIES`, name words and curated extras). Edits from the module
//! info window are stored here — app-wide, not per project — in
//! `<userData>/vmodv-module-tags.json`:
//!
//! ```json
//! { "version": 1, "modules": { "Spore Grove": ["mushroom", "spore"] } }
//! ```
//!
//! A module with no override keeps its registry tags. Removing every tag from
//! a module removes its entry, so the registry values come back.
//!
//! The file is written atomically (tmp + rename) like `scenes.json`: a crash
//! mid-write must not leave a truncated tag database behind.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use modv_renderers::module_tags::normalise_tags;

/// File name under the user-data directory.
pub const MODULE_TAGS_STORAGE_FILENAME: &str = "vmodv-module-tags.json";

/// Current on-disk schema version.
const STORAGE_VERSION: u64 = 1;

/// Persisted tag overrides keyed by module name.
pub type ModuleTagOverrides = BTreeMap<String, Vec<String>>;

/// `<userData>/vmodv-module-tags.json` for a state file in `user_data`.
pub fn storage_path(user_data: &Path) -> PathBuf {
    user_data.join(MODULE_TAGS_STORAGE_FILENAME)
}

/// Read the tag overrides, or an empty map when the file is absent.
///
/// A malformed file is ignored with a warning rather than failing startup or
/// discarding the registry's own tags.
pub fn load(path: &Path) -> ModuleTagOverrides {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(error) => {
            eprintln!(
                "ui: WARN could not read module tags {}: {error}",
                path.display()
            );
            return BTreeMap::new();
        }
    };
    match parse(&bytes) {
        Ok(overrides) => overrides,
        Err(error) => {
            eprintln!(
                "ui: WARN could not parse module tags {}: {error}",
                path.display()
            );
            BTreeMap::new()
        }
    }
}

/// Parse a tag database from JSON bytes.
pub fn parse(bytes: &[u8]) -> Result<ModuleTagOverrides, serde_json::Error> {
    let value: Value = serde_json::from_slice(bytes)?;
    let Some(root) = value.as_object() else {
        return Ok(BTreeMap::new());
    };
    // Accept both the versioned shape and a bare `{ "Module": [tags] }` map so
    // a hand-written file (and a future shape bump) still loads.
    let modules = match root.get("modules") {
        Some(Value::Object(modules)) => modules,
        _ => root,
    };
    let mut overrides = BTreeMap::new();
    for (name, tags) in modules {
        let Some(tags) = tags.as_array() else {
            continue;
        };
        let tags: Vec<String> = tags
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        let tags = normalise_tags(tags);
        if !tags.is_empty() {
            overrides.insert(name.clone(), tags);
        }
    }
    Ok(overrides)
}

/// Serialise the tag overrides as the versioned document.
pub fn to_bytes(overrides: &ModuleTagOverrides) -> Vec<u8> {
    let mut modules = Map::new();
    for (name, tags) in overrides {
        let tags = normalise_tags(tags);
        if !tags.is_empty() {
            modules.insert(
                name.clone(),
                Value::Array(tags.into_iter().map(Value::String).collect()),
            );
        }
    }
    let document = Value::Object(Map::from_iter([
        ("version".to_string(), Value::from(STORAGE_VERSION)),
        ("modules".to_string(), Value::Object(modules)),
    ]));
    serde_json::to_vec_pretty(&document).unwrap_or_default()
}

/// Write the tag overrides atomically, creating the parent directory.
pub fn save(path: &Path, overrides: &ModuleTagOverrides) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&tmp, to_bytes(overrides))?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "modv-module-tags-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_dir("round-trip");
        let path = storage_path(&dir);
        let mut overrides = ModuleTagOverrides::new();
        overrides.insert(
            "Spore Grove".to_string(),
            vec!["mushroom".to_string(), "spore".to_string()],
        );
        overrides.insert("Ball".to_string(), vec!["circle".to_string()]);

        save(&path, &overrides).expect("saved");
        assert_eq!(load(&path), overrides);
        assert!(
            !dir.join(format!("{MODULE_TAGS_STORAGE_FILENAME}.tmp"))
                .exists(),
            "the tmp file must be renamed over the target"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_loads_as_no_overrides() {
        let dir = temp_dir("missing");
        assert!(load(&storage_path(&dir)).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn malformed_file_is_ignored() {
        let dir = temp_dir("malformed");
        let path = storage_path(&dir);
        std::fs::write(&path, b"{not json").expect("written");
        assert!(load(&path).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_normalises_and_accepts_a_bare_module_map() {
        let dir = temp_dir("bare");
        let path = storage_path(&dir);
        std::fs::write(
            &path,
            br#"{"Spore Grove":[" Mushroom ","", "MUSHROOM", "spore"]}"#,
        )
        .expect("written");
        let overrides = load(&path);
        assert_eq!(
            overrides.get("Spore Grove"),
            Some(&vec!["Mushroom".to_string(), "spore".to_string()])
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn empty_entries_are_not_persisted() {
        let mut overrides = ModuleTagOverrides::new();
        overrides.insert("Ball".to_string(), Vec::new());
        let bytes = to_bytes(&overrides);
        let value: Value = serde_json::from_slice(&bytes).expect("json");
        assert!(
            value["modules"]
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
        );
    }
}
