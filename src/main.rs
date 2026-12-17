//! Oximerge: Meld-style two- and three-way comparison of files and folders
//! that follows the HyDE wallbash theme like the other Oxi apps.

mod app;
mod diff;
mod dirs;
mod sysfont;
mod theme;
mod views;

use std::path::PathBuf;

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// The named file in the per-user oximerge config folder.
pub fn config_file(name: &str) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("oximerge").join(name)
}

const USAGE: &str = "usage:\n  oximerge [left] [right]            compare two files or folders\n  oximerge <left> <middle> <right>   three-way merge into the middle\n  oximerge --screenshot <file.png>   draw the window, save it as PNG, exit";

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let shot_at = args.iter().position(|a| a == "--screenshot");
    let shot = shot_at.and_then(|k| args.get(k + 1)).map(PathBuf::from);
    let paths: Vec<String> = args.iter().enumerate().filter(|(i, a)| !a.starts_with("--") && shot_at.is_none_or(|k| *i != k + 1)).map(|(_, a)| a.clone()).take(3).collect();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Oximerge")
        .with_app_id(env!("CARGO_PKG_NAME"))
        .with_inner_size([1400.0, 860.0])
        .with_min_inner_size([900.0, 520.0])
        .with_drag_and_drop(true)
        .with_icon(std::sync::Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../oximerge.png")).unwrap_or_default()));
    if shot.is_some() {
        // A check takes the picture without taking focus from what you're doing.
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(eframe::egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(env!("CARGO_PKG_NAME"), options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, shot, paths)))))
}
