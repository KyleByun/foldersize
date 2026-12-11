#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app;
mod drives;
mod index;
mod scan;
mod settings;
mod theme;
mod ui;

use std::path::PathBuf;

/// Window icon, and the Dock tile on macOS. `assets/make-icon.py` writes it.
const ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");

fn default_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

fn main() -> eframe::Result<()> {
    let settings = settings::Settings::load();
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| settings.start_folder())
        .or_else(default_root)
        .unwrap_or_else(|| PathBuf::from("."));

    // The app id matches `foldersize.desktop`, so GNOME/KDE tie the window to its
    // launcher (dock pinning, taskbar grouping) instead of showing an unnamed window.
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1240.0, 800.0])
        .with_min_inner_size([settings::WINDOW_MIN_W, settings::WINDOW_MIN_H])
        .with_app_id("foldersize")
        .with_title("FolderSize");
    // Window icon on Windows/Linux; macOS takes it as the Dock tile too, because
    // eframe applies it to NSApp (winit's own window icon is a no-op there).
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
        viewport = viewport.with_icon(icon);
    }
    if let Some(window) = settings.window_state() {
        viewport = viewport
            .with_inner_size([window.width, window.height])
            .with_position([window.x, window.y]);
        if window.maximized {
            viewport = viewport.with_maximized(true);
        }
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "FolderSize",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, root, settings)))),
    )
}
