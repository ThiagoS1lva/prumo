//! Configurações › OpenCode: conta, executável e padrões das conversas novas.
use super::{divider, group, page_title, row, row_text, select_width};
use crate::app::{Action, OpencodeAction, PrumoApp};
use crate::i18n::{self, settings as text};
use crate::model::Provider;
use crate::sources::opencode_api::Catalog;
use crate::ui::style;
use eframe::egui::{self, RichText, Ui};
use std::path::PathBuf;

/// Abaixo desta largura, título em cima e controle embaixo (painel estreito).
const NARROW: f32 = 420.0;

/// Linha de configuração que empilha em painéis estreitos.
fn field(ui: &mut Ui, title: &str, desc: Option<&str>, control: impl FnOnce(&mut Ui)) {
    if ui.available_width() >= NARROW {
        return row(ui, title, desc, control);
    }
    ui.add_space(8.0);
    ui.label(RichText::new(title).size(13.5).color(style::TEXT_PRIMARY));
    if let Some(desc) = desc {
        ui.add(egui::Label::new(RichText::new(desc).size(12.0).color(style::TEXT_MUTED)).wrap());
    }
    ui.horizontal_wrapped(control);
    ui.add_space(8.0);
}

fn choose(
    ui: &mut Ui,
    id: &str,
    current: &Option<String>,
    options: &[(Option<String>, String)],
) -> Option<Option<String>> {
    let width = if ui.available_width() >= NARROW {
        180.0
    } else {
        (ui.available_width() - 24.0).max(80.0)
    };
    select_width(ui, id, current, options, width)
}

/// Opções `[(None, padrão), ...]`, mantendo o valor salvo mesmo fora do catálogo.
fn options(
    default: &str,
    current: &Option<String>,
    items: impl Iterator<Item = (String, String)>,
) -> Vec<(Option<String>, String)> {
    let mut list = vec![(None, default.to_owned())];
    list.extend(items.map(|(value, label)| (Some(value), label)));
    if let Some(value) = current
        && !list.iter().any(|(v, _)| v.as_ref() == Some(value))
    {
        list.push((Some(value.clone()), value.clone()));
    }
    list
}

impl PrumoApp {
    pub(super) fn page_opencode(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(ui, "OpenCode", text::opencode_intro(lang));
        ui.add_space(16.0);
        if self.opencode_executable.is_some() {
            self.opencode_account_group(ui);
        }
        self.opencode_binary_group(ui);
        if self.opencode_executable.is_some() {
            self.opencode_defaults_group(ui);
        }
    }

    fn opencode_account_group(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        let Some(binary) = self.opencode_executable.clone() else {
            return;
        };
        self.opencode_account.ensure_loaded(ui.ctx(), &binary, lang);
        let busy = self.opencode_account.busy.is_some();
        let (mut login, mut logout) = (false, false);
        group(ui, Some(text::account_group(lang)), |ui| {
            match &self.opencode_account.status {
                None => field(ui, text::checking_account(lang), None, |ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                }),
                Some(Ok(list)) if !list.is_empty() => {
                    let names: Vec<_> = list.iter().map(|i| i.name.as_str()).collect();
                    field(ui, text::connected(lang), Some(&names.join(" · ")), |ui| {
                        logout = ui
                            .add_enabled_ui(!busy, |ui| {
                                style::secondary_button(ui, text::sign_out(lang))
                            })
                            .inner
                            .clicked();
                        login = ui
                            .add_enabled_ui(!busy, |ui| {
                                style::secondary_button(ui, text::opencode_add_account(lang))
                            })
                            .inner
                            .clicked();
                    });
                }
                Some(Ok(_)) => field(
                    ui,
                    text::disconnected(lang),
                    Some(text::opencode_signed_out(lang)),
                    |ui| login = style::primary_button(ui, text::sign_in(lang), !busy).clicked(),
                ),
                Some(Err(error)) => {
                    let message = error.message.clone();
                    field(ui, text::account_read_error(lang), Some(&message), |ui| {
                        login = style::primary_button(ui, text::sign_in(lang), !busy).clicked()
                    });
                }
            }
            if let Some(message) = self.opencode_account.busy {
                divider(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.set_min_height(36.0);
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(
                        RichText::new(message)
                            .size(12.0)
                            .color(style::TEXT_SECONDARY),
                    );
                });
            } else if let Some((message, failed)) = &self.opencode_account.feedback {
                divider(ui);
                let color = if *failed { style::RED } else { style::GREEN };
                ui.add(egui::Label::new(RichText::new(message).size(12.0).color(color)).wrap());
            }
        });
        if login {
            self.actions
                .push(Action::Opencode(OpencodeAction::Login(None)));
        }
        if logout {
            self.actions.push(Action::Opencode(OpencodeAction::Logout));
        }
    }

    fn opencode_binary_group(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        let key = ui.scope_id().with("opencode_binary");
        let configured = self.config.opencode_binary.as_deref();
        let mut draft = ui
            .data_mut(|data| data.get_temp::<String>(key))
            .unwrap_or_else(|| {
                configured
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            });
        group(ui, Some(lang.t("Executável", "Executable")), |ui| {
            let response = if ui.available_width() < NARROW {
                ui.label(text::opencode_path(lang));
                ui.add(egui::Label::new(text::opencode_hint(lang)).wrap());
                ui.add(egui::TextEdit::singleline(&mut draft).desired_width(f32::INFINITY))
            } else {
                row_text(
                    ui,
                    text::opencode_path(lang),
                    Some(text::opencode_hint(lang)),
                    &mut draft,
                )
            };
            if response.changed() {
                ui.data_mut(|data| data.insert_temp(key, draft.clone()));
            }
            let refresh = ui.button(text::opencode_check(lang)).clicked();
            let mut current = configured.map(PathBuf::from);
            let set = |path: Option<PathBuf>| Action::Opencode(OpencodeAction::SetBinary(path));
            if (response.lost_focus() || refresh)
                && ui.data(|data| data.get_temp::<String>(key).is_some())
            {
                current = (!draft.trim().is_empty()).then(|| PathBuf::from(draft.trim()));
                ui.data_mut(|data| data.remove::<String>(key));
                if current.as_deref() != configured {
                    self.actions.push(set(current.clone()));
                }
            }
            if refresh && current.as_deref() == configured {
                self.actions.push(set(current.clone()));
            }
            if let Some(path) = &self.opencode_executable {
                if current.as_ref().is_some_and(|p| p != path) {
                    ui.label(text::opencode_fallback(lang));
                }
                ui.add(egui::Label::new(path.display().to_string()).wrap());
            } else {
                ui.label(text::opencode_missing(lang));
            }
            ui.add_space(6.0);
        });
    }

    fn opencode_defaults_group(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        let cwd = self.selected_cwd().or_else(|| std::env::current_dir().ok());
        let (catalog, loading) = match cwd {
            Some(cwd) => self.opencode_catalog_at(ui.ctx(), cwd),
            None => (None, false),
        };
        let catalog = catalog.as_deref();
        let model = self.config.opencode_model.clone();
        let effort = self.config.opencode_effort.clone();
        let agent = self.config.opencode_agent.clone();
        let mut next = None;
        // O catálogo é por pasta e não guarda hora nem erro: só lendo e quantos modelos.
        let status = crate::sources::cli_models::Status {
            loading,
            count: catalog.map_or(0, |c| c.models.len()),
            ..Default::default()
        };
        group(ui, Some(text::new_conversations_group(lang)), |ui| {
            self.models_refresh_row(ui, Provider::Opencode, status);
            let models = options(
                i18n::chat::opencode_default(lang),
                &model,
                catalog.into_iter().flat_map(|c| &c.models).map(|(id, m)| {
                    let origin = id.split_once('/').map_or("", |(p, _)| p);
                    (id.clone(), format!("{origin} · {}", m.label))
                }),
            );
            field(ui, i18n::common::model(lang), None, |ui| {
                if let Some(value) = choose(ui, "opencode_model_default", &model, &models) {
                    // Outro modelo tem outras variantes: o esforço volta ao padrão.
                    let effort = effort.clone().filter(|_| value == model);
                    next = Some((value, effort, agent.clone()));
                }
            });
            let variants = variants(catalog, model.as_deref());
            if !variants.is_empty() || effort.is_some() {
                divider(ui);
                let efforts = options(
                    i18n::common::default_label(lang),
                    &effort,
                    variants.into_iter().map(|v| (v.clone(), v)),
                );
                field(ui, i18n::common::effort(lang), None, |ui| {
                    if let Some(value) = choose(ui, "opencode_effort_default", &effort, &efforts) {
                        next = Some((model.clone(), value, agent.clone()));
                    }
                });
            }
            divider(ui);
            let agents = options(
                i18n::chat::opencode_default(lang),
                &agent,
                catalog
                    .into_iter()
                    .flat_map(|c| &c.agents)
                    .map(|(id, name)| (id.clone(), name.clone())),
            );
            field(ui, lang.t("Agente", "Agent"), None, |ui| {
                if let Some(value) = choose(ui, "opencode_agent_default", &agent, &agents) {
                    next = Some((model.clone(), effort.clone(), value));
                }
            });
            if catalog.is_none() {
                ui.add(
                    egui::Label::new(
                        RichText::new(i18n::chat::catalog_status(lang, loading))
                            .size(12.0)
                            .color(style::TEXT_MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(6.0);
            }
        });
        if let Some((model, effort, agent)) = next {
            self.actions
                .push(Action::Opencode(OpencodeAction::SetDefaults {
                    model,
                    effort,
                    agent,
                }));
        }
    }
}

fn variants(catalog: Option<&Catalog>, model: Option<&str>) -> Vec<String> {
    catalog
        .zip(model)
        .and_then(|(c, m)| c.models.get(m))
        .map(|m| m.variants.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::i18n::Language;
    use crate::sources::account::OpencodeIntegration;
    use crate::worker::Workers;

    #[test]
    fn configuracao_cabe_em_painel_estreito_nos_dois_idiomas() {
        let integration = OpencodeIntegration {
            id: "provedor-a".into(),
            name: "Provedor A com um nome bem comprido".into(),
            connections: 1,
        };
        for language in [Language::PtBr, Language::En] {
            for status in [Ok(vec![integration.clone()]), Ok(vec![])] {
                let ctx = egui::Context::default();
                let (workers, _updates) = Workers::with_test_updates();
                let config = Config {
                    language,
                    opencode_model: Some("local/salvo".into()),
                    opencode_effort: Some("high".into()),
                    ..Config::default()
                };
                let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
                let bin = std::env::current_exe().unwrap();
                app.opencode_executable = Some(bin.clone());
                app.opencode_account.ensure_loaded(&ctx, &bin, language);
                app.opencode_account.inject_status(&bin, status.clone());
                assert!(app.opencode_account.poll().is_empty());
                assert!(app.opencode_account.status.is_some());
                for width in [320., 548.] {
                    let mut out = ctx.run_ui(Default::default(), |ui| {
                        let rect =
                            egui::Rect::from_min_size(egui::Pos2::ZERO, [width, 900.].into());
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                        app.page_opencode(&mut child);
                        assert!(
                            child.min_rect().width() <= width + 1.,
                            "{width}: {:?}",
                            child.min_rect()
                        );
                    });
                    out.textures_delta.clear();
                }
            }
        }
    }

    #[test]
    fn opcoes_mantem_valor_salvo_fora_do_catalogo() {
        let list = options(
            "Padrão",
            &Some("local/antigo".into()),
            [("local/novo".to_owned(), "Novo".to_owned())].into_iter(),
        );
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].0, None);
        assert_eq!(list[2].0.as_deref(), Some("local/antigo"));
    }
}
