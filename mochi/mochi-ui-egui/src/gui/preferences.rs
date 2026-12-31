//! Window preferences kept between launches: appearance, motion and text size.
//!
//! The live egui context owns the current values. Mochi saves them when they change, whichever
//! control or zoom shortcut changed them. The file holds no keys, paths or network state.

use eframe::egui::{self, Theme, ThemePreference};
use norito::json::Value;
use std::{io, path::Path};

/// The largest preference file worth reading; anything longer is not one Mochi wrote.
const MAX_BYTES: u64 = 4096;
/// Text sizes the settings menu and the saved file accept.
const ZOOM: std::ops::RangeInclusive<f32> = 0.7..=2.0;

/// What a developer chose for this window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Preferences {
    pub(super) theme: ThemePreference,
    pub(super) reduce_motion: bool,
    pub(super) zoom: f32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            reduce_motion: false,
            zoom: 1.0,
        }
    }
}

impl Preferences {
    /// The values the window currently uses.
    pub(super) fn of(context: &egui::Context) -> Self {
        Self {
            theme: context.options(|options| options.theme_preference),
            reduce_motion: context.style_of(Theme::Light).animation_time <= 0.0,
            zoom: context.zoom_factor(),
        }
    }

    pub(super) fn apply(self, context: &egui::Context) {
        context.set_theme(self.theme);
        set_reduced_motion(context, self.reduce_motion);
        context.set_zoom_factor(self.zoom);
    }

    /// Read saved preferences. A missing, oversized or damaged file means the defaults: a
    /// window must open even when its preferences cannot be read.
    pub(super) fn load(path: &Path) -> Self {
        std::fs::metadata(path)
            .ok()
            .filter(|metadata| metadata.is_file() && metadata.len() <= MAX_BYTES)
            .and_then(|_| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    fn parse(text: &str) -> Self {
        let defaults = Self::default();
        let Ok(value) = norito::json::from_str::<Value>(text) else {
            return defaults;
        };
        Self {
            theme: match value.get("theme").and_then(Value::as_str) {
                Some("light") => ThemePreference::Light,
                Some("dark") => ThemePreference::Dark,
                _ => ThemePreference::System,
            },
            reduce_motion: value
                .get("reduce_motion")
                .and_then(Value::as_bool)
                .unwrap_or(defaults.reduce_motion),
            zoom: value
                .get("zoom")
                .and_then(Value::as_f64)
                .map(|zoom| zoom as f32)
                .filter(|zoom| ZOOM.contains(zoom))
                .unwrap_or(defaults.zoom),
        }
    }

    fn to_json(self) -> String {
        let theme = match self.theme {
            ThemePreference::System => "system",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        };
        format!(
            "{{\"theme\":\"{theme}\",\"reduce_motion\":{},\"zoom\":{:.2}}}\n",
            self.reduce_motion, self.zoom
        )
    }

    /// Replace the saved preferences in one step, so an interrupted save keeps the old file.
    pub(super) fn save(self, path: &Path) -> io::Result<()> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let staged = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&staged, self.to_json())?;
        std::fs::rename(&staged, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&staged);
        })
    }
}

/// egui's animation time drives every transition; zero settles them at once.
pub(super) fn set_reduced_motion(context: &egui::Context, reduced: bool) {
    let duration = if reduced {
        0.0
    } else {
        egui::Style::default().animation_time
    };
    context.all_styles_mut(|style| style.animation_time = duration);
}

/// The text size one step from `zoom`, in tenths and within the accepted range.
pub(super) fn zoom_step(zoom: f32, larger: bool) -> f32 {
    let step = if larger { 1.0 } else { -1.0 };
    (((zoom * 10.0).round() + step) / 10.0).clamp(*ZOOM.start(), *ZOOM.end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_preferences_return_and_damaged_files_mean_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mochi").join("preferences.json");
        assert_eq!(Preferences::load(&path), Preferences::default());
        let chosen = Preferences {
            theme: ThemePreference::Dark,
            reduce_motion: true,
            zoom: 1.2,
        };
        chosen.save(&path).unwrap();
        assert_eq!(Preferences::load(&path), chosen);
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1,
            "saving leaves no staged file"
        );
        for damaged in ["", "not json", "[]", "{\"zoom\":90,\"theme\":\"neon\"}"] {
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(Preferences::load(&path), Preferences::default());
        }
        std::fs::write(&path, " ".repeat(5000)).unwrap();
        assert_eq!(Preferences::load(&path), Preferences::default());
    }

    #[test]
    fn preferences_follow_the_window_they_were_applied_to() {
        let context = egui::Context::default();
        let chosen = Preferences {
            theme: ThemePreference::Light,
            reduce_motion: true,
            zoom: 1.1,
        };
        chosen.apply(&context);
        // egui adopts a new text size at the start of the next frame.
        let _ =
            super::super::tests::run_headless_frame(&context, egui::RawInput::default(), |_| {});
        assert_eq!(Preferences::of(&context), chosen);
        set_reduced_motion(&context, false);
        assert!(!Preferences::of(&context).reduce_motion);
    }

    #[test]
    fn text_size_steps_by_tenths_within_its_range() {
        assert!((zoom_step(1.0, true) - 1.1).abs() < 1e-6);
        assert!((zoom_step(1.1, false) - 1.0).abs() < 1e-6);
        assert!((zoom_step(2.0, true) - 2.0).abs() < 1e-6);
        assert!((zoom_step(0.7, false) - 0.7).abs() < 1e-6);
    }
}
