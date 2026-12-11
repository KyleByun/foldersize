//! User settings that survive restarts: the start folder behaviour and the three
//! font regions (folder tree, chart, file list).
//!
//! Stored as `config.json` next to the executable, so a copied build carries its
//! settings with it. Set `FOLDERSIZE_CONFIG` to use another file.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FONT_MIN: f32 = 9.0;
pub const FONT_MAX: f32 = 28.0;
/// Body text size the UI was designed at; font sizes are relative to it.
pub const FONT_DEFAULT: f32 = 14.0;
/// Smallest content area the window can be restored to.
pub const WINDOW_MIN_W: f32 = 880.0;
pub const WINDOW_MIN_H: f32 = 560.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontPref {
    /// System font family; `None` keeps the built-in font plus the CJK fallback.
    pub family: Option<String>,
    pub size: f32,
}

impl Default for FontPref {
    fn default() -> Self {
        Self {
            family: None,
            size: FONT_DEFAULT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// Outer top-left corner of the window, in points of the monitor space.
    pub x: f32,
    pub y: f32,
    /// Size of the content area (without the window decoration).
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: 100.0,
            y: 100.0,
            width: 1240.0,
            height: 800.0,
            maximized: false,
        }
    }
}

impl WindowState {
    /// Rejects impossible values so a hand-edited file cannot open the window off-screen.
    fn sanitized(self) -> Option<Self> {
        if !self.x.is_finite() || !self.y.is_finite() {
            return None;
        }
        if !self.width.is_finite() || !self.height.is_finite() {
            return None;
        }
        // Anything smaller than half the minimum is a corrupt entry, not a user choice.
        if self.width < WINDOW_MIN_W * 0.5 || self.height < WINDOW_MIN_H * 0.5 {
            return None;
        }
        Some(Self {
            x: self.x.clamp(-20_000.0, 20_000.0),
            y: self.y.clamp(-20_000.0, 20_000.0),
            width: self.width.clamp(WINDOW_MIN_W, 20_000.0),
            height: self.height.clamp(WINDOW_MIN_H, 20_000.0),
            maximized: self.maximized,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub start_in_last_folder: bool,
    pub last_folder: Option<PathBuf>,
    pub tree_font: FontPref,
    pub chart_font: FontPref,
    pub list_font: FontPref,
    pub window: Option<WindowState>,
}

pub fn clamp_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(FONT_MIN, FONT_MAX)
    } else {
        FONT_DEFAULT
    }
}

/// `config.json` beside the running executable, because a copied build then carries its
/// settings with it. The one exception is a macOS `.app`, whose bundle is not a place to
/// write user data: there the file lives in Application Support instead.
fn config_path() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("FOLDERSIZE_CONFIG") {
        return Some(PathBuf::from(custom));
    }
    let exe = std::env::current_exe().ok()?;
    if is_inside_app_bundle(&exe) {
        return macos_app_support_config();
    }
    Some(exe.parent()?.join("config.json"))
}

/// `…/FolderSize.app/Contents/MacOS/foldersize` is a bundled run; a plain binary is not.
#[cfg(target_os = "macos")]
fn is_inside_app_bundle(exe: &Path) -> bool {
    let Some(mac_os) = exe.parent() else {
        return false;
    };
    let Some(contents) = mac_os.parent() else {
        return false;
    };
    let Some(bundle) = contents.parent() else {
        return false;
    };
    mac_os.file_name().is_some_and(|name| name == "MacOS")
        && contents.file_name().is_some_and(|name| name == "Contents")
        && bundle
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

#[cfg(not(target_os = "macos"))]
fn is_inside_app_bundle(_exe: &Path) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn macos_app_support_config() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("FolderSize")
            .join("config.json"),
    )
}

#[cfg(not(target_os = "macos"))]
fn macos_app_support_config() -> Option<PathBuf> {
    None
}

pub fn location() -> Option<PathBuf> {
    config_path()
}

impl Settings {
    pub fn load() -> Self {
        config_path()
            .and_then(|path| read_file(&path))
            .unwrap_or_default()
    }

    fn from_json(text: &str) -> Self {
        let mut settings: Self = serde_json::from_str(text).unwrap_or_default();
        settings.sanitize();
        settings
    }

    /// Drops unusable values so a hand-edited file cannot break the UI.
    fn sanitize(&mut self) {
        for (_, pref) in [
            ("tree", &mut self.tree_font),
            ("chart", &mut self.chart_font),
            ("list", &mut self.list_font),
        ] {
            pref.size = clamp_size(pref.size);
            if pref.family.as_deref().is_some_and(|name| name.trim().is_empty()) {
                pref.family = None;
            }
        }
        if self
            .last_folder
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            self.last_folder = None;
        }
        self.window = self.window.and_then(WindowState::sanitized);
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = config_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config.json".to_owned());
        let tmp = path.with_file_name(format!("{name}.tmp"));
        let mut file = fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    }

    /// Folder to open at startup when "start in the last folder" is enabled.
    pub fn start_folder(&self) -> Option<PathBuf> {
        if !self.start_in_last_folder {
            return None;
        }
        let path = self.last_folder.clone()?;
        path.is_dir().then_some(path)
    }

    /// Saved geometry for the main window, if one was recorded.
    pub fn window_state(&self) -> Option<WindowState> {
        self.window
    }

    /// Records the geometry of the main window so the next start reopens it as it was.
    pub fn set_window_state(&mut self, state: WindowState) {
        self.window = state.sanitized();
    }

    /// The three font regions, in settings/menu order.
    pub fn regions(&self) -> [(&'static str, &FontPref); 3] {
        [
            ("tree", &self.tree_font),
            ("chart", &self.chart_font),
            ("list", &self.list_font),
        ]
    }

    pub fn font_mut(&mut self, region: &str) -> &mut FontPref {
        match region {
            "tree" => &mut self.tree_font,
            "chart" => &mut self.chart_font,
            _ => &mut self.list_font,
        }
    }
}

fn read_file(path: &Path) -> Option<Settings> {
    let text = fs::read_to_string(path).ok()?;
    Some(Settings::from_json(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Settings {
        Settings {
            start_in_last_folder: true,
            last_folder: Some(PathBuf::from("/home/kyle/Pictures")),
            tree_font: FontPref {
                family: Some("Noto Sans CJK KR".to_owned()),
                size: 16.0,
            },
            chart_font: FontPref {
                family: None,
                size: 13.0,
            },
            list_font: FontPref {
                family: Some("Ubuntu".to_owned()),
                size: 15.0,
            },
            window: Some(WindowState {
                x: 855.0,
                y: 438.0,
                width: 1550.0,
                height: 1000.0,
                maximized: false,
            }),
        }
    }

    #[test]
    fn roundtrip_keeps_every_field() {
        let dir = std::env::temp_dir().join(format!("foldersize-cfg-{}", std::process::id()));
        let path = dir.join("config.json");
        let settings = sample();
        settings.save_to(&path).expect("write config");
        let text = fs::read_to_string(&path).expect("read config");
        assert_eq!(Settings::from_json(&text), settings);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn writes_json_next_to_the_named_file() {
        let dir = std::env::temp_dir().join(format!("foldersize-json-{}", std::process::id()));
        let path = dir.join("config.json");
        sample().save_to(&path).expect("write config");
        let text = fs::read_to_string(&path).expect("read config");
        assert!(text.starts_with('{'), "not a JSON object: {text}");
        assert!(text.contains("\"tree_font\""));
        assert!(text.trim_end().ends_with('}'));
        let tmp = dir.join("config.json.tmp");
        assert!(!tmp.exists(), "temporary file was left behind");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sizes_are_clamped() {
        let text = r#"{
            "tree_font": {"size": 400},
            "list_font": {"size": 1},
            "unknown": 1
        }"#;
        let loaded = Settings::from_json(text);
        assert_eq!(loaded.tree_font.size, FONT_MAX);
        assert_eq!(loaded.list_font.size, FONT_MIN);
        assert_eq!(loaded.chart_font.size, FONT_DEFAULT);
    }

    #[test]
    fn broken_json_falls_back_to_defaults() {
        assert_eq!(Settings::from_json("{ not json"), Settings::default());
        assert_eq!(Settings::from_json(""), Settings::default());
        // A type error rejects the whole file rather than applying half of it.
        assert_eq!(
            Settings::from_json(r#"{"chart_font": {"size": "big"}}"#),
            Settings::default()
        );
    }

    #[test]
    fn missing_fields_keep_their_defaults() {
        let loaded = Settings::from_json(r#"{"start_in_last_folder": true}"#);
        assert!(loaded.start_in_last_folder);
        assert_eq!(loaded.tree_font, FontPref::default());
        assert!(loaded.last_folder.is_none());
        assert!(loaded.window.is_none());
    }

    #[test]
    fn window_geometry_round_trips() {
        let mut settings = sample();
        settings.window = Some(WindowState {
            x: -1200.0,
            y: 40.0,
            width: 1500.0,
            height: 900.0,
            maximized: true,
        });
        let text = serde_json::to_string(&settings).expect("encode");
        let loaded = Settings::from_json(&text);
        assert_eq!(loaded.window, settings.window);
    }

    #[test]
    fn impossible_window_geometry_is_dropped() {
        let tiny = Settings::from_json(r#"{"window": {"width": 10, "height": 10}}"#);
        assert!(tiny.window.is_none());
        let broken = Settings::from_json(
            r#"{"window": {"x": 0, "y": 0, "width": 1000, "height": 700, "maximized": 3}}"#,
        );
        assert!(broken.window.is_none());
    }

    #[test]
    fn window_size_is_clamped_to_the_minimum() {
        let mut settings = Settings::default();
        settings.set_window_state(WindowState {
            x: 5.0,
            y: 5.0,
            width: 600.0,
            height: 400.0,
            maximized: false,
        });
        let window = settings.window.expect("kept");
        assert_eq!(window.width, WINDOW_MIN_W);
        assert_eq!(window.height, WINDOW_MIN_H);
    }

    #[test]
    fn start_folder_requires_enabled_flag_and_existing_dir() {
        let mut settings = sample();
        settings.last_folder = Some(std::env::temp_dir());
        assert!(settings.start_folder().is_some());
        settings.start_in_last_folder = false;
        assert!(settings.start_folder().is_none());
        settings.start_in_last_folder = true;
        settings.last_folder = Some(PathBuf::from("/definitely/not/here"));
        assert!(settings.start_folder().is_none());
    }

    #[test]
    fn special_characters_survive_json_encoding() {
        let mut settings = sample();
        settings.last_folder = Some(PathBuf::from("/tmp/a=b\\c\"d\ne"));
        settings.tree_font.family = Some("Malgun \"Gothic\"\\".to_owned());
        let dir = std::env::temp_dir().join(format!("foldersize-esc-{}", std::process::id()));
        let path = dir.join("config.json");
        settings.save_to(&path).expect("write config");
        let text = fs::read_to_string(&path).expect("read config");
        assert_eq!(Settings::from_json(&text), settings);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_real_bundle_counts_as_bundled() {
        assert!(is_inside_app_bundle(Path::new(
            "/Applications/FolderSize.app/Contents/MacOS/foldersize"
        )));
        assert!(is_inside_app_bundle(Path::new(
            "./dist/FolderSize.app/Contents/MacOS/foldersize"
        )));
        assert!(!is_inside_app_bundle(Path::new(
            "/Users/kyle/my/rust/foldersize/target/release/foldersize"
        )));
        assert!(!is_inside_app_bundle(Path::new(
            "/tmp/FolderSize.app/Contents/MacOS/helpers/foldersize"
        )));
        assert!(!is_inside_app_bundle(Path::new(
            "/tmp/FolderSize.app/Contents/foldersize"
        )));
        assert!(!is_inside_app_bundle(Path::new("foldersize")));
    }
}
