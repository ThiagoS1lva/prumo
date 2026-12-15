// Sem janela de console no build de release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod app;
mod chat;
mod config;
mod i18n;
mod identity;
mod keep_awake;
mod mcp_hub;
mod model;
// Núcleo da orquestração ainda sem ligação com o app (etapa 0 do `docs/orquestracao.md`).
#[allow(dead_code)]
mod orchestration;
mod pace;
mod process_job;
mod projects;
mod sources;
mod terminal;
mod time_fmt;
mod transcript;
mod ui;
mod updater;
mod usage_stats;
mod worker;

use eframe::egui;

fn main() -> eframe::Result {
    // Ponte stdio→hub dos MCPs compartilhados (`mcp_hub::bridge`): sai antes de abrir janela.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--mcp-bridge") {
        std::process::exit(mcp_hub::run_bridge(args.next().as_deref()));
    }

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

#[cfg(test)]
mod tests {
    /// Trava contra arquivos monolíticos: qualquer arquivo novo em `src/` deve ficar em até
    /// 800 linhas, e os legados listados aqui não podem crescer e devem sair da lista conforme
    /// forem componentizados.
    #[test]
    fn arquivos_em_src_respeitam_limite_de_linhas() {
        const MAX_LINES: usize = 800;
        const LEGACY_CAPS: &[(&str, usize)] = &[];

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut dirs = vec![root.join("src")];
        let mut seen_legacy = std::collections::HashSet::new();

        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let lines = std::fs::read_to_string(&path).unwrap().lines().count();
                if let Some(&(_, cap)) = LEGACY_CAPS.iter().find(|(p, _)| *p == rel) {
                    seen_legacy.insert(rel.clone());
                    assert!(
                        lines > MAX_LINES,
                        "{rel} já caiu para {lines} linhas (<= {MAX_LINES}); remova de LEGACY_CAPS"
                    );
                    assert!(
                        lines <= cap,
                        "{rel} cresceu para {lines} linhas (teto legado: {cap}); componentize antes"
                    );
                } else {
                    assert!(
                        lines <= MAX_LINES,
                        "{rel} tem {lines} linhas (máximo permitido: {MAX_LINES}); quebre em submódulos"
                    );
                }
            }
        }

        for &(rel, _) in LEGACY_CAPS {
            assert!(
                seen_legacy.contains(rel),
                "{rel} não existe mais em src/; remova de LEGACY_CAPS"
            );
        }
    }
}
