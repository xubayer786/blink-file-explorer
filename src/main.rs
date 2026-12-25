#![windows_subsystem = "windows"]
//! Blink - a lightning fast, Windows 11 style file explorer in Rust.

mod app;
mod config;
mod convert;
mod fsmodel;
mod icons;
mod media;
mod pdf;
mod preview;
mod settings;
mod shell;
mod theme;
mod update;
mod util;
mod view;

use std::path::PathBuf;

/// Normalises an argument the shell passed us. `"C:\"` arrives as `C:"` because of
/// CRT quoting rules, so repair that.
fn clean_arg(a: &str) -> String {
    let mut s = a.trim().to_string();
    if s.ends_with('"') {
        s.pop();
        if s.len() == 2 && s.ends_with(':') {
            s.push('\\');
        }
    }
    let s = s.trim_matches('"').replace('/', "\\");
    if s.len() == 2 && s.ends_with(':') {
        return s + "\\";
    }
    s
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--set-default") {
        let _ = shell::set_default_explorer();
        return;
    }
    if args.iter().any(|a| a == "--unset-default") {
        shell::unset_default_explorer();
        return;
    }
    // `--settings` or `--settings=N` opens Blink on the Settings page (category N).
    let settings_cat: Option<usize> = args.iter().find_map(|a| {
        if a == "--settings" {
            Some(0)
        } else {
            a.strip_prefix("--settings=").and_then(|n| n.parse().ok())
        }
    });
    let mut start: Option<PathBuf> = None;
    let mut select: Option<PathBuf> = None;
    for a in &args {
        let a = clean_arg(a);
        let l = a.to_lowercase();
        if let Some(rest) = l.strip_prefix("/select,") {
            let p = PathBuf::from(clean_arg(&a[a.len() - rest.len()..]));
            start = p.parent().map(|x| x.to_path_buf());
            select = Some(p);
        } else if a.starts_with("::") || l.starts_with("shell:") {
            // Virtual shell folders (Control Panel, Recycle Bin, ...) stay with Windows Explorer.
            shell::open_in_real_explorer(&a);
            return;
        } else if a.starts_with('/') || a.starts_with("--") || a.is_empty() {
            continue;
        } else {
            let p = PathBuf::from(&a);
            if p.is_file() {
                start = p.parent().map(|x| x.to_path_buf());
                select = Some(p);
            } else {
                start = Some(p);
            }
        }
    }
    shell::refresh_default_registration();
    let cfg = config::Config::load();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Blink File Explorer")
        .with_app_id("Blink.FileExplorer")
        .with_inner_size(cfg.window_size)
        .with_min_inner_size([560.0, 380.0])
        .with_decorations(false)
        .with_drag_and_drop(true)
        .with_maximized(cfg.maximized)
        .with_icon(std::sync::Arc::new(app::app_icon()));
    let options = eframe::NativeOptions { viewport, centered: true, vsync: true, ..Default::default() };
    let _ = eframe::run_native(
        "Blink",
        options,
        Box::new(move |cc| {
            let mut app = app::BlinkApp::new(cc, cfg, start, select);
            if let Some(c) = settings_cat {
                app.open_settings(Some(c));
            }
            Ok(Box::new(app))
        }),
    );
}
