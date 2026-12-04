// Sem janela de console no build de release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod app;
mod chat;
mod config;
mod identity;
mod model;
mod pace;
mod projects;
mod sources;
mod terminal;
mod time_fmt;
mod transcript;
mod ui;
mod updater;
mod worker;

use eframe::egui;

fn main() -> eframe::Result {
    // Precisa ser a primeira coisa: na instalação/atualização o Velopack roda hooks e pode encerrar
    // o processo aqui.
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(false)
        .run();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Prumo")
            .with_decorations(false)
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([640.0, 420.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
                    .expect("ícone embutido inválido"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "Prumo",
        options,
        Box::new(|cc| Ok(Box::new(app::PrumoApp::new(cc)))),
    )
}
