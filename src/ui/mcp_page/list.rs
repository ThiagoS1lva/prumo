//! Lista, filtros, barra de ações e renderização de cada linha da página de MCPs.

use std::path::Path;
use std::time::Duration;

use eframe::egui::{self, CornerRadius, FontId, Margin, RichText, Stroke};

use crate::app::{Action, PrumoApp};
use crate::i18n::{Language, mcp as i18n};
use crate::model::Provider;
use crate::sources::mcp::{self, McpScope, McpServer, McpStatus, McpTransport};
use crate::sources::mcp_probe::{self, ProbeResult};
use crate::ui::{style, widgets};

use super::editor::McpEditorState;
use super::opencode;
use super::state::{TestKey, TestState, can_test, test_key};
use super::{command_preview, mcp_list_height, paint_status_dot, status_color};

const COMMAND_PREVIEW_CHARS: usize = 72;
const NAME_RESERVED: f32 = 440.0;

impl PrumoApp {
    pub(super) fn mcp_list_ui(&mut self, ui: &mut egui::Ui, cwd: &Path, ctx: &egui::Context) {
        let lang = self.config.language;
        // Barra: busca, filtro por provider, reler, Verificar conexões e Novo.
        let busy = self.mcp.busy.is_some();
        let editing = self.mcp.editor.is_some();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.mcp.search)
                    .hint_text(lang.t(
                        "Buscar por nome, comando ou URL",
                        "Search by name, command, or URL",
                    ))
                    .desired_width((ui.available_width() - 600.0).max(120.0)),
            );
            ui.add_space(4.0);
            let options = std::iter::once((None, lang.t("Todos", "All"))).chain(
                self.mcp
                    .providers()
                    .iter()
                    .map(|p| (Some(*p), p.label())),
            );
            for (opt, label) in options {
                let active = self.mcp.filter_provider == opt;
                if style::segment(ui, label, active).clicked() {
                    self.mcp.filter_provider = opt;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::primary_button(ui, lang.t("Novo", "New"), !busy && !editing).clicked() {
                    self.mcp.editor = Some(McpEditorState::new_empty(self.mcp.filter_provider));
                    self.mcp.feedback = None;
                }
                if style::secondary_button(ui, "Computer use")
                    .on_hover_text(lang.t(
                        "Preenche o formulário com o servidor MCP que controla o Windows (mouse, teclado e apps)",
                        "Fills the form with the MCP server that controls Windows (mouse, keyboard, apps)",
                    ))
                    .clicked()
                    && !busy
                    && !editing
                {
                    self.mcp.editor = Some(McpEditorState::computer_use());
                    self.mcp.feedback = None;
                }
                if style::secondary_button(ui, lang.t("Verificar conexões", "Check connections"))
                    .on_hover_text(lang.t(
                        "Roda `claude mcp list` em segundo plano para checar a saúde",
                        "Runs `claude mcp list` in the background to check health",
                    ))
                    .clicked()
                    && !busy
                {
                    self.mcp.spawn_check_health(cwd.to_path_buf(), ctx);
                }
                if style::icon_button_small(
                    ui,
                    widgets::SolarIcon::Refresh,
                    lang.t("Reler a lista", "Reload list"),
                )
                .clicked()
                    && !busy
                {
                    self.mcp.request_refresh(self.selected_cwd(), ctx);
                }
            });
        });
        ui.add_space(8.0);

        let query = self.mcp.search.trim().to_ascii_lowercase();
        let filtered: Vec<McpServer> = self
            .mcp
            .servers
            .iter()
            .filter(|s| {
                if let Some(p) = self.mcp.filter_provider
                    && s.provider != p
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                s.name.to_ascii_lowercase().contains(&query)
                    || s.transport.summary().to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let mut action: Option<RowAction> = None;

        // Altura fixa (o resto da página, que tem tamanho fixo): evita o bug clássico de
        // `ScrollArea` com `auto_shrink` dentro de `egui::Modal` encolher ao filtrar 1 item e
        // ficar travado ao voltar para Todos. O formulário entra no topo da mesma rolagem.
        let list_height = mcp_list_height(ui.available_height());
        egui::ScrollArea::vertical()
            .id_salt(("mcp_modal_lista", self.mcp.filter_provider))
            .min_scrolled_height(list_height)
            .max_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_height(list_height);
                if self.mcp.editor.is_some() {
                    egui::Frame::new()
                        .fill(style::BG_SURFACE)
                        .stroke(Stroke::new(1.0, style::prumo_line()))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.mcp_editor_ui(ui, cwd, ctx);
                        });
                    ui.add_space(10.0);
                }
                if self.mcp.sync.view.is_some() {
                    self.mcp_sync_card(ui, ctx);
                    ui.add_space(10.0);
                }
                if filtered.is_empty() {
                    ui.label(
                        RichText::new(if self.mcp.servers.is_empty() {
                            lang.t(
                                "Nenhum servidor MCP encontrado. Clique em \"Novo\" para adicionar.",
                                "No MCP servers found. Click \"New\" to add one.",
                            )
                        } else {
                            lang.t(
                                "Nenhum servidor MCP corresponde ao filtro.",
                                "No MCP servers match the filter.",
                            )
                        })
                        .color(style::TEXT_MUTED),
                    );
                    return;
                }
                style::card_frame()
                    .inner_margin(Margin::symmetric(0, 2))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (i, s) in filtered.iter().enumerate() {
                            if i > 0 {
                                let r = ui.available_rect_before_wrap();
                                ui.painter().hline(
                                    r.x_range(),
                                    r.top(),
                                    Stroke::new(1.0, style::BORDER),
                                );
                            }
                            ui.push_id(
                                ("mcp_linha", s.provider, s.scope.claude_flag(), &s.name),
                                |ui| {
                                    if let Some(a) = self.mcp_row(ui, s) {
                                        action = Some(a);
                                    }
                                },
                            );
                        }
                    });
            });

        // O teste não escreve em nada: vale mesmo com outra operação em andamento.
        match &action {
            Some(RowAction::Test(s)) => {
                self.mcp.spawn_test(s.clone(), cwd.to_path_buf(), ctx);
                return;
            }
            Some(RowAction::CancelTest(key)) => {
                self.mcp.cancel_test(key);
                return;
            }
            // Só a config do Prumo: vale para as próximas conversas.
            Some(RowAction::ToggleExclusive(name)) => {
                self.actions.push(Action::ToggleMcpExclusive(name.clone()));
                return;
            }
            Some(RowAction::ToggleGlobal(name)) => {
                self.actions.push(Action::ToggleMcpGlobal(name.clone()));
                return;
            }
            _ => {}
        }
        let busy = self.mcp.busy.is_some();
        match action {
            _ if busy => {}
            Some(
                RowAction::Test(_)
                | RowAction::CancelTest(_)
                | RowAction::ToggleExclusive(_)
                | RowAction::ToggleGlobal(_),
            ) => {}
            None => {}
            Some(RowAction::Edit(s)) => {
                self.mcp.editor = Some(McpEditorState::from_server(&s));
                self.mcp.feedback = None;
            }
            Some(RowAction::Copy(s, targets)) => {
                self.mcp.spawn_save(
                    vec![(s.name, s.transport)],
                    targets,
                    McpScope::User,
                    None,
                    cwd.to_path_buf(),
                    ctx,
                );
            }
            Some(RowAction::ToggleAgy(name, enabled)) => {
                self.mcp
                    .spawn_agy_toggle(name, enabled, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::ToggleOpencode(s, enabled)) => {
                self.mcp
                    .spawn_opencode_toggle(s, enabled, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::AuthOpencode(name)) => {
                self.mcp.spawn_opencode_auth(name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::LogoutOpencode(name)) => {
                self.mcp.spawn_opencode_logout(name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::Remove(prov, scope, name)) => {
                self.mcp
                    .spawn_remove(prov, scope, name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::Login(name)) => {
                self.mcp.spawn_claude_login(name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::LoginCodex(name)) => {
                self.mcp.spawn_codex_login(name, cwd.to_path_buf(), ctx);
            }
            Some(RowAction::Logout(name)) => {
                self.mcp.spawn_claude_logout(name, cwd.to_path_buf(), ctx);
            }
        }
    }

    /// Mostra o provedor dono do cadastro e as ações disponíveis para ele.
    fn mcp_row(&mut self, ui: &mut egui::Ui, s: &McpServer) -> Option<RowAction> {
        let lang = self.config.language;
        let status = self.mcp.effective_status(s).clone();
        let status_tip = match &status {
            McpStatus::Error(err) => i18n::error_prefix(lang, err),
            other => other.label_for(lang).to_string(),
        };
        // Oferece cópia aos provedores que ainda não têm um servidor com este nome.
        let missing: Vec<_> = self
            .mcp
            .providers()
            .iter()
            .copied()
            .filter(|p| {
                *p != s.provider
                    && !self
                        .mcp
                        .servers
                        .iter()
                        .any(|o| o.provider == *p && o.name == s.name)
            })
            .collect();
        let mut action = None;
        // Hub de MCPs ligado: stdio do Claude/Codex é compartilhado, salvo os marcados. Os de
        // escopo de projeto (`.mcp.json`) o Claude sobe sozinho, sem passar pelo hub.
        let shareable = self.config.mcp_shared
            && matches!(s.provider, Provider::Claude | Provider::Codex)
            && s.scope != McpScope::Project
            && matches!(s.transport, McpTransport::Stdio { .. });
        let exclusive = self.config.mcp_exclusive.contains(&s.name);
        let global = !exclusive && self.config.mcp_global.contains(&s.name);

        egui::Frame::new()
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    paint_status_dot(ui, status_color(&status), &status_tip);
                    // O nome é cortado: comprido, ele empurraria a linha para fora do modal.
                    let name_width = (ui.available_width() - NAME_RESERVED).max(80.0);
                    ui.scope(|ui| {
                        ui.set_max_width(name_width);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&s.name)
                                    .font(FontId::new(13.0, egui::FontFamily::Monospace))
                                    .color(style::TEXT_PRIMARY),
                            )
                            .truncate(),
                        );
                    });
                    style::pill(ui, s.provider.label(), style::TEXT_SECONDARY);
                    style::pill(ui, s.transport.kind_label(), style::TEXT_SECONDARY);
                    if s.scope != McpScope::User {
                        let scope = opencode::scope_label(s.provider, s.scope, lang);
                        style::pill(ui, scope, style::TEXT_MUTED);
                    }
                    if shareable && exclusive {
                        style::pill(
                            ui,
                            lang.t("instância própria", "own instance"),
                            style::TEXT_MUTED,
                        );
                    } else if shareable && global {
                        style::pill(ui, lang.t("global", "global"), style::TEXT_MUTED);
                    }
                    match &status {
                        McpStatus::Error(_) => {
                            style::pill(ui, lang.t("Erro", "Error"), style::RED)
                                .on_hover_text(&status_tip);
                        }
                        McpStatus::NeedsAuth => {
                            style::pill(
                                ui,
                                lang.t("Precisa autenticar", "Needs authentication"),
                                style::AMBER,
                            );
                        }
                        _ => {}
                    }
                    if !s.tools.is_empty() {
                        ui.label(
                            RichText::new(format!("{} tools", s.tools.len()))
                                .size(11.5)
                                .color(style::TEXT_MUTED),
                        )
                        .on_hover_text(s.tools.join("\n"));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirming = self.mcp.confirm_remove.as_ref()
                            == Some(&(s.provider, s.scope, s.name.clone()));
                        if confirming {
                            if style::ghost_button_small(ui, lang.t("Cancelar", "Cancel")).clicked()
                            {
                                self.mcp.confirm_remove = None;
                            }
                            if style::danger_button(ui, lang.t("Remover", "Remove")).clicked() {
                                action =
                                    Some(RowAction::Remove(s.provider, s.scope, s.name.clone()));
                            }
                            return;
                        }

                        let more = style::icon_button_small(
                            ui,
                            widgets::SolarIcon::More,
                            lang.t("Mais ações", "More actions"),
                        );
                        egui::Popup::menu(&more).show(|ui| {
                            ui.set_min_width(180.0);
                            let blocked = mcp::edit_block_reason_for(s, lang);
                            let edit = ui.add_enabled(
                                blocked.is_none(),
                                egui::Button::new(lang.t("Editar", "Edit")),
                            );
                            if let Some(reason) = blocked {
                                edit.on_disabled_hover_text(reason);
                            } else if edit.clicked() {
                                action = Some(RowAction::Edit(s.clone()));
                            }
                            let mut copyable = Vec::new();
                            for &target in &missing {
                                let blocked = mcp::copy_block_reason_for(s, target, lang);
                                let label = i18n::copy_to(lang, target.label());
                                let button =
                                    ui.add_enabled(blocked.is_none(), egui::Button::new(label));
                                if let Some(reason) = blocked {
                                    button.on_disabled_hover_text(reason);
                                    continue;
                                }
                                copyable.push(target);
                                if button.on_hover_text(copy_hint(s, target, lang)).clicked() {
                                    action = Some(RowAction::Copy(s.clone(), vec![target]));
                                }
                            }
                            if copyable.len() > 1
                                && ui.button(lang.t("Copiar para todos", "Copy to all")).clicked()
                            {
                                action = Some(RowAction::Copy(s.clone(), copyable));
                            }
                            if shareable {
                                let (global_label, global_tip) = if global {
                                    (
                                        lang.t("Compartilhar por projeto", "Share per project"),
                                        lang.t(
                                            "Uma instância por projeto, usada por todas as conversas dele",
                                            "One instance per project, shared by its conversations",
                                        ),
                                    )
                                } else {
                                    (
                                        lang.t(
                                            "Instância global (todos os projetos)",
                                            "Global instance (all projects)",
                                        ),
                                        lang.t(
                                            "Para MCPs que não dependem da pasta (APIs remotas, docs): um único processo para todos os projetos",
                                            "For folder-independent MCPs (remote APIs, docs): one process across all projects",
                                        ),
                                    )
                                };
                                if ui
                                    .button(global_label)
                                    .on_hover_text(global_tip)
                                    .clicked()
                                {
                                    action = Some(RowAction::ToggleGlobal(s.name.clone()));
                                }

                                let (excl_label, excl_tip) = if exclusive {
                                    (
                                        lang.t(
                                            "Compartilhar entre conversas",
                                            "Share across conversations",
                                        ),
                                        lang.t(
                                            "Uma instância por projeto, usada por todas as conversas",
                                            "One instance per project, used by every conversation",
                                        ),
                                    )
                                } else {
                                    (
                                        lang.t(
                                            "Instância própria por conversa",
                                            "Own instance per conversation",
                                        ),
                                        lang.t(
                                            "Para MCPs com estado (navegador, terminal): cada conversa sobe a sua cópia",
                                            "For stateful MCPs (browser, terminal): each conversation starts its own copy",
                                        ),
                                    )
                                };
                                if ui.button(excl_label).on_hover_text(excl_tip).clicked() {
                                    action = Some(RowAction::ToggleExclusive(s.name.clone()));
                                }
                            }
                            if is_claude_remote(s)
                                && ui
                                    .button(lang.t("Sair da conta", "Sign out"))
                                    .on_hover_text(lang.t(
                                        "Limpa as credenciais OAuth deste MCP",
                                        "Clears OAuth credentials for this MCP",
                                    ))
                                    .clicked()
                            {
                                action = Some(RowAction::Logout(s.name.clone()));
                            }
                            if s.provider == Provider::Opencode
                                && matches!(s.transport, McpTransport::Http { .. })
                                && ui
                                    .button(lang.t("Sair da conta", "Sign out"))
                                    .on_hover_text(lang.t(
                                        "Roda `opencode mcp logout`, que apaga as credenciais OAuth deste MCP",
                                        "Runs `opencode mcp logout`, which clears this MCP's OAuth credentials",
                                    ))
                                    .clicked()
                            {
                                action = Some(RowAction::LogoutOpencode(s.name.clone()));
                            }
                            ui.separator();
                            if ui
                                .button(RichText::new(lang.t("Remover", "Remove")).color(style::RED))
                                .clicked()
                            {
                                self.mcp.confirm_remove =
                                    Some((s.provider, s.scope, s.name.clone()));
                            }
                        });

                        if matches!(s.provider, Provider::Antigravity | Provider::Opencode) {
                            let mut on = s.enabled;
                            if style::toggle(ui, &mut on)
                                .on_hover_text(if s.enabled {
                                    lang.t("Desligar", "Disable")
                                } else {
                                    lang.t("Ligar", "Enable")
                                })
                                .changed()
                            {
                                action = Some(if s.provider == Provider::Opencode {
                                    RowAction::ToggleOpencode(s.clone(), on)
                                } else {
                                    RowAction::ToggleAgy(s.name.clone(), on)
                                });
                            }
                        }
                        if s.provider == Provider::Opencode
                            && matches!(status, McpStatus::NeedsAuth)
                            && style::secondary_button(
                                ui,
                                RichText::new(lang.t("Autenticar", "Authenticate")).size(12.0),
                            )
                            .on_hover_text(lang.t(
                                "Abre o `opencode mcp auth` num terminal",
                                "Opens `opencode mcp auth` in a terminal",
                            ))
                            .clicked()
                        {
                            action = Some(RowAction::AuthOpencode(s.name.clone()));
                        }
                        if is_claude_remote(s)
                            && matches!(status, McpStatus::NeedsAuth)
                            && style::secondary_button(
                                ui,
                                RichText::new(lang.t("Autenticar", "Authenticate")).size(12.0),
                            )
                            .on_hover_text(lang.t(
                                "Roda `claude mcp login`",
                                "Runs `claude mcp login`",
                            ))
                            .clicked()
                        {
                            action = Some(RowAction::Login(s.name.clone()));
                        }
                    });
                });
                // Segredos mascarados também no hover.
                let summary = mcp::mask_command(&s.transport.summary());
                let key = test_key(s);
                let running = matches!(self.mcp.tests.get(&key), Some(TestState::Running { .. }));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if running {
                            if style::ghost_button_small(ui, lang.t("Cancelar", "Cancel")).clicked()
                            {
                                action = Some(RowAction::CancelTest(key.clone()));
                            }
                        } else if can_test(s)
                            && style::ghost_button_small(ui, lang.t("Conectar", "Connect"))
                                .on_hover_text(lang.t(
                                    "Inicia o servidor com esta configuração e mostra se responde",
                                    "Starts the server with this configuration and checks if it responds",
                                ))
                                .clicked()
                        {
                            action = Some(RowAction::Test(s.clone()));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(command_preview(&summary, COMMAND_PREVIEW_CHARS))
                                        .monospace()
                                        .size(11.5)
                                        .color(style::TEXT_MUTED),
                                )
                                .truncate(),
                            )
                            .on_hover_text(summary);
                        });
                    });
                });
                if let Some(state) = self.mcp.tests.get(&key) {
                    test_result_ui(ui, state, lang);
                    // No Claude com o status "precisa autenticar", o botão já está na linha de cima.
                    let claude = is_claude_remote(s) && !matches!(status, McpStatus::NeedsAuth);
                    let codex = s.provider == Provider::Codex
                        && matches!(s.transport, McpTransport::Http { .. });
                    if matches!(state, TestState::Done(ProbeResult::NeedsLogin))
                        && (claude || codex)
                    {
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            let (hint, next) = if codex {
                                (
                                    lang.t(
                                        "Roda `codex mcp login` e abre o navegador",
                                        "Runs `codex mcp login` and opens the browser",
                                    ),
                                    RowAction::LoginCodex(s.name.clone()),
                                )
                            } else {
                                (
                                    lang.t("Roda `claude mcp login`", "Runs `claude mcp login`"),
                                    RowAction::Login(s.name.clone()),
                                )
                            };
                            if style::secondary_button(
                                ui,
                                RichText::new(lang.t("Autenticar", "Authenticate")).size(12.0),
                            )
                            .on_hover_text(hint)
                            .clicked()
                            {
                                action = Some(next);
                            }
                        });
                    }
                }
            });
        action
    }
}

/// O que um clique numa linha de servidor pede.
enum RowAction {
    Edit(McpServer),
    Copy(McpServer, Vec<Provider>),
    ToggleAgy(String, bool),
    ToggleOpencode(McpServer, bool),
    AuthOpencode(String),
    Remove(Provider, McpScope, String),
    Login(String),
    LoginCodex(String),
    Logout(String),
    LogoutOpencode(String),
    Test(McpServer),
    CancelTest(TestKey),
    ToggleExclusive(String),
    ToggleGlobal(String),
}

fn test_result_ui(ui: &mut egui::Ui, state: &TestState, lang: Language) {
    let line = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.add(egui::Label::new(RichText::new(text).size(11.5).color(color)).wrap());
        });
    };
    match state {
        TestState::Running { since, .. } => {
            line(
                ui,
                i18n::connecting_elapsed(lang, since.elapsed().as_secs()),
                style::TEXT_MUTED,
            );
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        TestState::Done(ProbeResult::Connected { tools }) => {
            line(ui, i18n::connected_tools(lang, *tools), style::GREEN);
        }
        TestState::Done(ProbeResult::NeedsLogin) => {
            line(
                ui,
                lang.t(
                    "Pede login ou a chave não foi aceita. O Prumo não usa o login do provider: se \
                     você já entrou por lá, ele continua valendo.",
                    "Requires login or the key was rejected. Prumo does not use the provider's \
                     login: if you already signed in there, it still applies.",
                )
                .into(),
                style::AMBER,
            );
        }
        TestState::Done(ProbeResult::NotTested(reason)) => {
            line(ui, i18n::not_tested(lang, reason), style::AMBER);
        }
        TestState::Done(ProbeResult::Failed(failure)) => {
            line(ui, mcp_probe::describe_for(failure, lang), style::RED);
            if !failure.output.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(failure.output.join("\n"))
                                .monospace()
                                .size(11.0)
                                .color(style::TEXT_MUTED),
                        )
                        .wrap(),
                    );
                });
            }
        }
        TestState::Done(ProbeResult::Cancelled) => {}
    }
}

/// Servidor remoto (HTTP/SSE) do Claude: os que têm login OAuth pelo `claude mcp login`.
fn is_claude_remote(s: &McpServer) -> bool {
    s.provider == Provider::Claude
        && matches!(
            s.transport,
            McpTransport::Http { .. } | McpTransport::Sse { .. }
        )
}

fn copy_hint(s: &McpServer, target: Provider, lang: Language) -> String {
    let opens_browser =
        target == Provider::Codex && matches!(s.transport, McpTransport::Http { .. });
    i18n::copy_hint(lang, target.label(), opens_browser)
}
