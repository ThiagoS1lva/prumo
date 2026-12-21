//! Catálogos de modelos: o do OpenCode (uma leitura por executável e diretório, fora da thread de
//! desenho) e o "Atualizar" das Configurações para todos os providers.
use super::PrumoApp;
use crate::model::Provider;
use crate::sources::opencode_api::{self, Catalog};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

pub(super) type Cache = HashMap<(PathBuf, PathBuf), Entry>;

#[derive(Default)]
pub(super) struct Entry {
    data: Option<Arc<Catalog>>,
    request: Option<Receiver<Option<Catalog>>>,
    updated: Option<Instant>,
    /// A última leitura falhou: tenta de novo em 15 s, mantendo o catálogo anterior.
    failed: bool,
}

impl PrumoApp {
    /// Relê os modelos de um provider: Claude, Antigravity e Codex pelo worker; no OpenCode,
    /// descarta os catálogos guardados, e a próxima consulta de cada pasta lê de novo.
    pub(crate) fn refresh_models(&mut self, provider: Provider) {
        if provider == Provider::Opencode {
            self.opencode_catalogs.clear();
        } else {
            self.workers.refresh_models(provider);
        }
    }

    pub(crate) fn retry_opencode_catalog(&mut self, id: &str) {
        if let (Some(bin), Some(dir)) = (self.opencode_executable.clone(), self.active_cwd(id)) {
            self.opencode_catalogs.remove(&(bin, dir));
        }
    }

    pub(crate) fn opencode_catalog(
        &mut self,
        ctx: &eframe::egui::Context,
        id: &str,
    ) -> (Option<Arc<Catalog>>, bool) {
        match self.active_cwd(id) {
            Some(cwd) => self.opencode_catalog_at(ctx, cwd),
            None => (None, false),
        }
    }

    /// Catálogo de uma pasta (as Configurações usam a do projeto selecionado).
    pub(crate) fn opencode_catalog_at(
        &mut self,
        ctx: &eframe::egui::Context,
        cwd: PathBuf,
    ) -> (Option<Arc<Catalog>>, bool) {
        let Some(binary) = self.opencode_executable.clone() else {
            return (None, false);
        };
        let entry = self
            .opencode_catalogs
            .entry((binary.clone(), cwd.clone()))
            .or_default();
        if let Some(rx) = &entry.request {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return (entry.data.clone(), true),
                result => {
                    let fresh = result.ok().flatten();
                    entry.failed = fresh.is_none();
                    if let Some(catalog) = fresh {
                        entry.data = Some(Arc::new(catalog));
                    }
                    entry.request = None;
                    entry.updated = Some(Instant::now());
                }
            }
        }
        let ttl = Duration::from_secs(if entry.failed || entry.data.is_none() {
            15
        } else {
            300
        });
        if !cfg!(test) && entry.updated.is_none_or(|t| t.elapsed() >= ttl) {
            let (tx, rx) = mpsc::channel();
            entry.request = Some(rx);
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("catalogo-opencode".into())
                .spawn(move || {
                    let _ = tx.send(opencode_api::load(&binary, &cwd));
                    ctx.request_repaint();
                });
        }
        (entry.data.clone(), entry.request.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Action, Config, Workers};
    use crate::model::Provider;
    use crate::sources::opencode_api::Model;
    use eframe::egui;

    #[test]
    fn opencode_pastas_e_agentes_independentes() {
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let root = std::env::temp_dir();
        let mut app = PrumoApp::with_workers(&ctx, Config::default(), root.clone(), workers);
        let bin = std::env::current_exe().unwrap();
        app.opencode_executable = Some(bin.clone());
        let oc = Provider::Opencode;
        let a = app.new_chat(oc, root.clone());
        let b = app.new_chat(oc, root.join("outra"));
        let mut data = Catalog {
            agents: vec![
                ("plan".into(), "Plan".into()),
                ("editor".into(), "Editor".into()),
            ],
            ..Default::default()
        };
        for n in 0..162 {
            data.models.insert(
                format!("local/m{n}"),
                Model {
                    label: format!("Modelo {n}"),
                    variants: vec!["high".into()],
                },
            );
        }
        app.opencode_catalogs.insert(
            (bin, root),
            Entry {
                data: Some(Arc::new(data)),
                ..Entry::default()
            },
        );
        assert!(app.opencode_catalog(&ctx, &b).0.is_none());
        assert_eq!(app.opencode_catalog(&ctx, &a).0.unwrap().models.len(), 162);
        app.set_selected(Some((oc, a.clone())));
        app.actions.extend([
            Action::PickChatModel(a.clone(), oc, Some("local/m1".into())),
            Action::SetChatModelEffort(a.clone(), Some("local/m1".into()), Some("high".into())),
            Action::SetChatMode(a.clone(), "editor".into()),
            Action::SetChatMode(a.clone(), "plan".into()),
        ]);
        app.apply_actions(&ctx);
        assert_eq!(app.chats[&a].previous_agent.as_deref(), Some("editor"));
        assert_eq!(app.chats[&a].effort.as_deref(), Some("high"));
        assert_eq!(app.chats[&b].model, None);
        assert!(app.chats[&b].mode.is_empty());
        app.config.favorite_models = vec!["opencode:local/m3".into()];
        let shortcut = || egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
                egui::Event::Key {
                    key: egui::Key::Num1,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
            ],
            ..Default::default()
        };
        app.workspace.set_drawing_focus(Some(1));
        let mut frame = ctx.run_ui(shortcut(), |ui| app.handle_favorite_shortcuts(ui, &b));
        frame.textures_delta.clear();
        assert!(app.actions.is_empty());
        app.workspace.set_drawing_focus(None);
        let mut frame = ctx.run_ui(shortcut(), |ui| app.handle_favorite_shortcuts(ui, &a));
        frame.textures_delta.clear();
        assert!(
            matches!(app.actions.first(),Some(Action::PickChatModel(id,Provider::Opencode,Some(model))) if id==&a && model=="local/m3")
        );
        app.actions.clear();
        for width in [320., 740.] {
            app.open_chat_model_picker = Some(a.clone());
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 680.),
                )),
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| app.draw_pane(ui, &ctx));
            frame.textures_delta.clear();
            assert!(app.open_chat_model_picker.is_none());
        }
        app.actions.push(Action::PickChatModel(
            a.clone(),
            oc,
            Some("local/m2".into()),
        ));
        app.apply_actions(&ctx);
        assert!(app.config.opencode_effort.is_none());
        assert!(app.chats[&a].effort.is_none());
        assert!(!app.chats[&a].uses_working_directory());
        app.opencode_executable = Some(std::env::temp_dir().join("outro.exe"));
        assert!(app.opencode_catalog(&ctx, &a).0.is_none());
    }

    #[test]
    fn opencode_falha_ao_recarregar_mantem_catalogo_anterior() {
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let root = std::env::temp_dir();
        let mut app = PrumoApp::with_workers(&ctx, Config::default(), root.clone(), workers);
        let bin = std::env::current_exe().unwrap();
        app.opencode_executable = Some(bin.clone());
        let a = app.new_chat(Provider::Opencode, root.clone());
        let mut data = Catalog::default();
        data.models.insert(
            "local/m".into(),
            Model {
                label: "M".into(),
                variants: vec![],
            },
        );
        let (tx, rx) = mpsc::channel();
        tx.send(None).unwrap();
        app.opencode_catalogs.insert(
            (bin.clone(), root.clone()),
            Entry {
                data: Some(Arc::new(data)),
                request: Some(rx),
                ..Entry::default()
            },
        );
        let (catalog, loading) = app.opencode_catalog(&ctx, &a);
        assert_eq!(catalog.unwrap().models.len(), 1);
        assert!(!loading);
        assert!(app.opencode_catalogs[&(bin, root)].failed);
    }

    #[test]
    fn atualizar_modelos_do_opencode_descarta_os_catalogos() {
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let root = std::env::temp_dir();
        let mut app = PrumoApp::with_workers(&ctx, Config::default(), root.clone(), workers);
        let bin = std::env::current_exe().unwrap();
        app.opencode_catalogs.insert((bin, root), Entry::default());
        app.refresh_models(Provider::Codex);
        assert_eq!(app.opencode_catalogs.len(), 1, "só o do OpenCode descarta");
        app.refresh_models(Provider::Opencode);
        assert!(app.opencode_catalogs.is_empty());
    }
}
