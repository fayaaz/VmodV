//! The persisted "internal rendering resolution" for the VmodV shell.
//!
//! Every module, Group target, canvas and scene in the compositor renders at
//! full output size, which is correct for a GPU with headroom but wasteful
//! for the raymarched corpus (see `resources/isf/Back The Way You Came.fs`).
//! The user-facing escape hatch is a single scale factor applied to the
//! compositor's internal targets: the window still presents at full size
//! (the present pass samples the main texture with bilinear filtering), the
//! image just gets a little softer, and the frame rate recovers the pixel
//! count.
//!
//! Everything here is pure or filesystem-simple so it is unit-testable:
//! no GPU, no window, no egui. The JSON document lives in the shared userData
//! directory as `<userData>/vmodv-render.json` and is written atomically
//! (tmp + rename), like [`crate::audio_settings`].

use std::path::Path;

/// The persisted render-scale choice inside the shared userData directory.
pub const RENDER_SETTINGS_FILENAME: &str = "vmodv-render.json";

/// The smallest admitted scale. Below a quarter of the output resolution the
/// scenes stop reading as 3D scenes at all, so it is not offered.
pub const MIN_SCALE: f32 = 0.25;
/// The largest admitted scale: full output resolution (the default).
pub const MAX_SCALE: f32 = 1.0;
pub const DEFAULT_FPS: f64 = 60.0;
pub const MIN_FPS: f64 = 1.0;
pub const MAX_FPS: f64 = 1000.0;

fn default_fps() -> f64 {
    DEFAULT_FPS
}

/// Persisted render/performance settings.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RenderSettings {
    /// Linear scale of the internal targets (width and height).
    pub scale: f32,
    /// Render/present FPS limit.
    #[serde(default = "default_fps")]
    pub target_fps: f64,
    /// Virtual shader clock FPS (default 60). Shaders advance at this rate.
    #[serde(default = "default_fps")]
    pub shader_fps: f64,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            scale: MAX_SCALE,
            target_fps: DEFAULT_FPS,
            shader_fps: DEFAULT_FPS,
        }
    }
}

impl RenderSettings {
    /// Build a settings document, clamped to admitted ranges.
    pub fn new(scale: f32, target_fps: f64, shader_fps: f64) -> Self {
        Self {
            scale: Self::clamp_scale(scale),
            target_fps: Self::clamp_fps(target_fps),
            shader_fps: Self::clamp_fps(shader_fps),
        }
    }

    /// Backward-compatible constructor.
    pub fn from_scale(scale: f32) -> Self {
        Self::new(scale, DEFAULT_FPS, DEFAULT_FPS)
    }

    /// Clamp a proposed scale into the admitted range; non-finite values
    /// (NaN from a corrupt UI, infinities) fall back to full resolution.
    pub fn clamp_scale(scale: f32) -> f32 {
        if !scale.is_finite() {
            MAX_SCALE
        } else {
            scale.clamp(MIN_SCALE, MAX_SCALE)
        }
    }

    pub fn clamp_fps(fps: f64) -> f64 {
        if !fps.is_finite() || fps <= 0.0 {
            DEFAULT_FPS
        } else {
            fps.clamp(MIN_FPS, MAX_FPS)
        }
    }

    /// Read the document, treating a missing file as "nothing saved".
    pub fn read_from(path: &Path) -> Result<Option<Self>, String> {
        let path = crate::settings_compat::read_path(path);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(format!("could not read {}: {error}", path.display()));
            }
        };
        let settings: Self = serde_json::from_str(&text)
            .map_err(|error| format!("invalid JSON in {}: {error}", path.display()))?;
        Ok(Some(Self::new(
            settings.scale,
            settings.target_fps,
            settings.shader_fps,
        )))
    }

    /// Write the document atomically, creating the userData directory.
    pub fn write_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        }
        let temporary = path.with_extension("json.tmp");
        let document = Self::new(self.scale, self.target_fps, self.shader_fps);
        let text = serde_json::to_string_pretty(&document)
            .map_err(|error| format!("could not serialise render settings: {error}"))?;
        std::fs::write(&temporary, text)
            .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
        std::fs::rename(&temporary, path)
            .map_err(|error| format!("could not replace {}: {error}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_native_render_filename_is_read_as_a_fallback() {
        let directory = std::env::temp_dir().join(format!(
            "modv-render-settings-compat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("create temp dir");
        let current = directory.join(RENDER_SETTINGS_FILENAME);
        let legacy = directory.join("native-render.json");
        let saved = RenderSettings {
            scale: 0.5,
            target_fps: 60.0,
            shader_fps: 60.0,
        };
        saved.write_to(&legacy).expect("write legacy render");

        assert!(
            !current.exists(),
            "the fallback setup writes no current file"
        );
        let files: Vec<String> = std::fs::read_dir(&directory)
            .expect("read temp dir")
            .map(|entry| {
                entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(files, vec!["native-render.json"]);
        assert_eq!(
            RenderSettings::read_from(&current).expect("read legacy render"),
            Some(saved)
        );

        let current_saved = RenderSettings {
            scale: 0.75,
            target_fps: 60.0,
            shader_fps: 60.0,
        };
        current_saved
            .write_to(&current)
            .expect("write current render");
        assert_eq!(
            RenderSettings::read_from(&current).expect("read current render"),
            Some(current_saved),
            "the current file takes precedence over the legacy file"
        );
        assert_eq!(
            RenderSettings::read_from(&legacy).expect("read unchanged legacy"),
            Some(saved)
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn write_to_persists_only_clamped_finite_scales() {
        let path = temp_path("write-clamps-scale");
        for (scale, expected) in [
            (f32::NAN, MAX_SCALE),
            (f32::INFINITY, MAX_SCALE),
            (f32::NEG_INFINITY, MAX_SCALE),
            (-1.0, MIN_SCALE),
            (0.01, MIN_SCALE),
            (4.0, MAX_SCALE),
            (0.75, 0.75),
        ] {
            let _ = std::fs::remove_file(&path);
            RenderSettings {
                scale,
                target_fps: default_fps(),
                shader_fps: default_fps(),
            }
            .write_to(&path)
            .expect("the document writes");

            let text = std::fs::read_to_string(&path).expect("read raw document");
            let document: serde_json::Value =
                serde_json::from_str(&text).expect("written document is JSON");
            assert_eq!(
                document["scale"].as_f64(),
                Some(expected as f64),
                "scale {scale:?} must be persisted as {expected}"
            );
            assert_eq!(
                RenderSettings::read_from(&path).expect("written document reads back"),
                Some(RenderSettings {
                    scale: expected,
                    target_fps: 60.0,
                    shader_fps: 60.0
                })
            );
        }
        let _ = std::fs::remove_file(path);
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "modv-render-settings-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn a_missing_file_reads_as_nothing_saved() {
        let path = temp_path("missing");
        let _ = std::fs::remove_file(&path);
        assert_eq!(RenderSettings::read_from(&path), Ok(None));
    }

    #[test]
    fn a_written_document_round_trips() {
        let path = temp_path("round-trip");
        let _ = std::fs::remove_file(&path);
        RenderSettings::new(0.5, 60.0, 60.0)
            .write_to(&path)
            .expect("the document writes");
        let loaded = RenderSettings::read_from(&path)
            .expect("the document reads")
            .expect("the document exists");
        assert_eq!(loaded.scale, 0.5);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_out_of_range_scale_is_clamped_on_load() {
        let path = temp_path("clamped");
        std::fs::write(&path, r#"{"scale": 4.0}"#).expect("write the raw document");
        let loaded = RenderSettings::read_from(&path)
            .expect("the document reads")
            .expect("the document exists");
        assert_eq!(loaded.scale, MAX_SCALE);
        std::fs::write(&path, r#"{"scale": 0.01}"#).expect("write the raw document");
        let loaded = RenderSettings::read_from(&path)
            .expect("the document reads")
            .expect("the document exists");
        assert_eq!(loaded.scale, MIN_SCALE);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn invalid_json_is_an_error_naming_the_path() {
        let path = temp_path("invalid");
        std::fs::write(&path, "not json").expect("write the raw document");
        let error = RenderSettings::read_from(&path).expect_err("invalid JSON must error");
        assert!(
            error.contains(&path.display().to_string()),
            "the error names the file: {error}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_non_finite_scale_falls_back_to_full_resolution() {
        assert_eq!(RenderSettings::clamp_scale(f32::NAN), MAX_SCALE);
        assert_eq!(RenderSettings::clamp_scale(f32::INFINITY), MAX_SCALE);
        assert_eq!(RenderSettings::clamp_scale(-1.0), MIN_SCALE);
        assert_eq!(RenderSettings::clamp_scale(0.75), 0.75);
    }

    #[test]
    fn the_default_is_full_resolution() {
        assert_eq!(RenderSettings::default().scale, MAX_SCALE);
    }
}
