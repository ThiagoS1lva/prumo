// Sem janela de console no build de release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod identity;
mod model;
mod pace;
mod projects;
mod sources;
mod terminal;
mod time_fmt;
mod ui;
mod worker;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Prumo")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Prumo",
        options,
        Box::new(|cc| Ok(Box::new(app::PrumoApp::new(cc)))),
    )
}
