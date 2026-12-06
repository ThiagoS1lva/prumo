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

#[cfg(test)]
mod tests {
    /// Trava contra arquivos monolíticos: qualquer arquivo novo em `src/` deve ficar em até
    /// 800 linhas, e os legados listados aqui não podem crescer e devem sair da lista conforme
    /// forem componentizados.
    #[test]
    fn arquivos_em_src_respeitam_limite_de_linhas() {
        const MAX_LINES: usize = 800;
        const LEGACY_CAPS: &[(&str, usize)] = &[
            ("src/app.rs", 3193),
            ("src/ui/composer.rs", 2313),
            ("src/sources/mcp.rs", 2187),
            ("src/ui/mcp_page.rs", 1910),
            ("src/sources/mcp_apply.rs", 1349),
            ("src/chat/acp.rs", 1270),
            ("src/sources/mcp_probe.rs", 1228),
            ("src/worker.rs", 1088),
            ("src/ui/settings.rs", 1082),
            ("src/sources/claude_transcript.rs", 986),
            ("src/ui/changes_panel.rs", 985),
            ("src/sources/github.rs", 936),
            ("src/sources/git.rs", 914),
            ("src/chat/codex.rs", 911),
            ("src/sources/mcp_sync.rs", 808),
        ];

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
