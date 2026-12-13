//! Card de cotas e contexto no canto superior direito: um bloco por provider, barras com o
//! tracinho visível do ritmo (pace) e, na base do mesmo card, a barra de contexto da conversa.

use chrono::Utc;
use eframe::egui::{self, Align2, CornerRadius, FontId, Rect, RichText, Sense, Stroke, pos2};

use crate::app::{Action, PrumoApp};
use crate::i18n::{self, Language};
use crate::model::{Provider, Spend, WindowKind, cost_since};
use crate::sources::mcp::{McpServer, McpStatus};
use crate::time_fmt;
use crate::ui::{mcp_page, style, widgets};

impl PrumoApp {
    pub(crate) fn usage_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let now = Utc::now();
        let selected_chat = self.selected().and_then(|(_, id)| self.chats.get(id));
        let selected_context = selected_chat.and_then(|c| c.context);
        let selected_breakdown = selected_chat.and_then(|c| c.context_breakdown.clone());
        // OpenCode: o custo acumulado que o ACP informa (`usage_update`) vale mais que o do banco.
        let live_cost = selected_chat
            .and_then(|c| c.live_stats())
            .and_then(|s| s.cost_usd);

        // O cartão é o do painel lateral (`panel_frame` em `App::ui`).
        egui::Frame::new().show(ui, |ui| {
                ui.set_width(ui.available_width());

                style::side_header(ui, |ui| {
                    {
                        if style::icon_button_small(
                            ui,
                            widgets::SolarIcon::Close,
                            lang.t("Fechar cotas", "Close quotas"),
                        )
                        .clicked()
                        {
                            self.side_pane = None;
                        }
                        if style::icon_button_small(
                            ui,
                            widgets::SolarIcon::Refresh,
                            lang.t("Consultar as cotas agora", "Refresh quotas now"),
                        )
                        .clicked()
                        {
                            self.actions.push(Action::RefreshUsage);
                        }
                        let latest = self
                            .usage
                            .values()
                            .chain(self.agy_account_usage.values())
                            .filter_map(|s| s.at)
                            .max();
                        if let Some(at) = latest {
                            let ago = time_fmt::compact_since_for(lang, at, now);
                            let text = i18n::usage::short_ago(lang, &ago);
                            ui.label(RichText::new(text).size(11.0).color(style::TEXT_MUTED));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            style::side_title(ui, lang.t("Cotas", "Quotas"));
                        });
                    }
                });

                // Cabeçalho fixo; o resto rola quando passa da altura do painel.
                egui::ScrollArea::vertical()
                    .id_salt("painel_cotas")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let has_extra_agy = !self.config.agy_accounts.is_empty();
                        let mut entries: Vec<(
                            Provider,
                            Option<&str>,
                            String,
                            Option<&crate::app::UsageState>,
                        )> = Vec::new();
                        let providers = Provider::chat_providers(self.opencode_executable.is_some());
                        for &provider in providers {
                            let title = if provider == Provider::Antigravity && has_extra_agy {
                                format!(
                                    "{} · {}",
                                    provider.label(),
                                    lang.t("Padrão", "Default")
                                )
                            } else {
                                provider.label().to_string()
                            };
                            entries.push((provider, None, title, self.usage.get(&provider)));
                            if provider == Provider::Antigravity {
                                for acc in &self.config.agy_accounts {
                                    entries.push((
                                        Provider::Antigravity,
                                        Some(acc.id.as_str()),
                                        format!("{} · {}", provider.label(), acc.label),
                                        self.agy_account_usage.get(&acc.id),
                                    ));
                                }
                            }
                        }

                        for (provider, account_id, title, state) in entries {
                            ui.add_space(6.0);
                            let header = ui.horizontal(|ui| {
                                let (rect, _) =
                                    ui.allocate_exact_size(egui::Vec2::splat(13.0), Sense::hover());
                                widgets::paint_logo(ui, provider, rect);
                                ui.label(
                                    RichText::new(&title)
                                        .size(12.5)
                                        .color(style::TEXT_SECONDARY),
                                );
                                if state.is_none_or(|s| s.loading) {
                                    ui.add(egui::Spinner::new().size(10.0));
                                }
                            });

                            let Some(result) = state.and_then(|s| s.result.as_ref()) else {
                                continue;
                            };
                            match result {
                                Ok(usage) => {
                                    if let Some(details) = &usage.details {
                                        header.response.on_hover_text(details);
                                    }
                                    for group in &usage.groups {
                                        if let Some(name) = &group.name {
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new(name)
                                                    .size(11.0)
                                                    .color(style::TEXT_MUTED),
                                            );
                                        }
                                        for window in &group.windows {
                                            let extra = (provider == Provider::Claude)
                                                .then_some(window.resets_at)
                                                .flatten()
                                                .zip(window.kind.duration())
                                                .map(|(reset, duration)| {
                                                    let since = reset - duration;
                                                    let usd = cost_since(&self.claude_costs, since);
                                                    match lang {
                                                        Language::PtBr => format!(
                                                            "Gasto nesta janela: {} (equivalente em API, sessões desta máquina)",
                                                            widgets::usd(usd)
                                                        ),
                                                        Language::En => format!(
                                                            "Spent in this window: {} (API equivalent, sessions on this machine)",
                                                            widgets::usd(usd)
                                                        ),
                                                    }
                                                });
                                            crate::ui::usage_bar::usage_bar(
                                                ui,
                                                lang,
                                                crate::ui::usage_bar::BarPlace {
                                                    provider,
                                                    account: account_id,
                                                    group: group.name.as_deref(),
                                                },
                                                window,
                                                now,
                                                extra.as_deref(),
                                            );
                                        }
                                    }
                                    if let Some(spend) = usage.spend {
                                        spend_rows(ui, spend, lang);
                                    }
                                }
                                Err(err) => {
                                    let resp = ui.add(
                                        egui::Label::new(RichText::new(&err.message).color(style::RED))
                                            .wrap(),
                                    );
                                    if let Some(raw) = &err.raw {
                                        resp.on_hover_text(raw);
                                    }
                                    if err.needs_login {
                                        ui.add_space(4.0);
                                        let label = match lang {
                                            Language::PtBr => format!("Entrar no {}", provider.label()),
                                            Language::En => format!("Sign in to {}", provider.label()),
                                        };
                                        if style::secondary_button(ui, label.as_str()).clicked() {
                                            self.actions.push(Action::OpenSettings(Some(
                                                crate::ui::settings::SettingsPage::for_provider(provider),
                                            )));
                                        }
                                    }
                                }
                            }
                        }

                        // Divisória + barra de contexto logo abaixo, no mesmo card.
                        ui.add_space(8.0);
                        let line_rect = ui.available_rect_before_wrap();
                        ui.painter().hline(
                            line_rect.x_range(),
                            line_rect.top(),
                            Stroke::new(1.0, style::BORDER),
                        );
                        ui.add_space(8.0);
                        // Contexto num cartão, com o gasto estimado da conversa aberta.
                        let cost = live_cost.or_else(|| {
                            self.selected()
                                .and_then(|(_, id)| self.threads.iter().find(|t| &t.id == id))
                                .and_then(|t| t.cost_usd)
                        });
                        style::card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            context_row(ui, selected_context, selected_breakdown.as_ref(), lang);
                            if let Some(cost) = cost {
                                ui.add_space(2.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(lang.t(
                                            "Gasto estimado da conversa",
                                            "Estimated conversation cost",
                                        ))
                                        .size(12.0)
                                        .color(style::TEXT_SECONDARY),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(widgets::usd(cost))
                                                    .size(12.0)
                                                    .color(style::TEXT_PRIMARY),
                                            );
                                        },
                                    );
                                });
                            }
                        });

                        // Divisória + seção compacta de MCPs logo abaixo de Contexto.
                        ui.add_space(8.0);
                        let mcp_line = ui.available_rect_before_wrap();
                        ui.painter().hline(
                            mcp_line.x_range(),
                            mcp_line.top(),
                            Stroke::new(1.0, style::BORDER),
                        );
                        ui.add_space(8.0);
                        self.mcp_panel_section(ui);
                    });
            });
    }

    fn mcp_panel_section(&mut self, ui: &mut egui::Ui) {
        let lang = self.config.language;
        let ctx = ui.ctx().clone();
        let selected_cwd = self.selected_cwd();
        let selected_provider = self.selected().map(|(p, _)| *p);
        self.mcp.ensure_loaded(selected_cwd.clone(), &ctx);

        let visible: Vec<McpServer> = self
            .mcp
            .servers
            .iter()
            .filter(|s| selected_provider.is_none_or(|p| s.provider == p))
            .cloned()
            .collect();

        let active_count = visible
            .iter()
            .filter(|s| match s.provider {
                Provider::Claude => {
                    s.enabled
                        && selected_cwd
                            .as_deref()
                            .is_none_or(|cwd| !self.config.is_claude_mcp_disabled(cwd, &s.name))
                }
                Provider::Antigravity => {
                    s.enabled
                        || selected_cwd.as_deref().is_some_and(|cwd| {
                            self.config.is_agy_mcp_enabled_for_project(cwd, &s.name)
                        })
                }
                Provider::Opencode => false,
                Provider::Codex => s.enabled,
            })
            .count();

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("MCP")
                    .size(12.5)
                    .strong()
                    .color(style::TEXT_PRIMARY),
            );
            if self.mcp.loading || self.mcp.busy.is_some() {
                ui.add(egui::Spinner::new().size(10.0));
            } else if !visible.is_empty() {
                let lbl = i18n::usage::active_count(lang, active_count);
                ui.label(RichText::new(lbl).size(11.0).color(style::TEXT_MUTED));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::ghost_button(
                    ui,
                    RichText::new(lang.t("Configurar", "Configure"))
                        .size(11.5)
                        .color(style::TEXT_SECONDARY),
                )
                .on_hover_text(lang.t(
                    "Servidores MCP nas configurações",
                    "MCP servers in settings",
                ))
                .clicked()
                {
                    self.actions.push(Action::OpenSettings(Some(
                        crate::ui::settings::SettingsPage::Mcp,
                    )));
                }
            });
        });

        ui.add_space(4.0);

        if visible.is_empty() {
            let empty_text = if self.mcp.loading {
                lang.t("Carregando servidores MCP...", "Loading MCP servers...")
            } else {
                lang.t("Nenhum MCP configurado", "No MCP configured")
            };
            ui.label(
                RichText::new(empty_text)
                    .size(11.5)
                    .color(style::TEXT_MUTED),
            );
            return;
        }

        let busy = self.mcp.busy.is_some();
        egui::ScrollArea::vertical()
            .id_salt("mcp_cotas_lista")
            .max_height(160.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for s in &visible {
                    let is_active = match s.provider {
                        Provider::Claude => {
                            s.enabled
                                && selected_cwd.as_deref().is_none_or(|cwd| {
                                    !self.config.is_claude_mcp_disabled(cwd, &s.name)
                                })
                        }
                        Provider::Antigravity => {
                            s.enabled
                                || selected_cwd.as_deref().is_some_and(|cwd| {
                                    self.config.is_agy_mcp_enabled_for_project(cwd, &s.name)
                                })
                        }
                        Provider::Opencode => false,
                        Provider::Codex => s.enabled,
                    };
                    let project_only_agy = s.provider == Provider::Antigravity
                        && !s.enabled
                        && is_active;

                    let base_status = self.mcp.effective_status(s);
                    let dot_color = if !is_active {
                        style::TEXT_MUTED
                    } else if project_only_agy {
                        style::ACCENT_ANTIGRAVITY
                    } else {
                        mcp_page::status_color(base_status)
                    };

                    let mut tip = format!(
                        "{} · {} ({})\n{}",
                        s.provider.label(),
                        s.transport.kind_label(),
                        s.scope.label(),
                        s.transport.summary()
                    );
                    if !s.tools.is_empty() {
                        tip.push_str(&match lang {
                            Language::PtBr => format!("\n{} ferramenta(s) em cache", s.tools.len()),
                            Language::En => format!("\n{} cached tool(s)", s.tools.len()),
                        });
                    }
                    if s.provider == Provider::Codex {
                        tip.push_str(lang.t(
                            "\nNo Codex ainda não há controle por projeto.",
                            "\nCodex does not support per-project control yet.",
                        ));
                    }
                    if s.provider == Provider::Antigravity && s.enabled {
                        tip.push_str(lang.t(
                            "\nAtivo globalmente no Antigravity (desmarcar desativa globalmente para permitir uso só por projeto).",
                            "\nEnabled globally in Antigravity (unchecking disables globally to allow per-project use only).",
                        ));
                    } else if project_only_agy {
                        tip.push_str(lang.t(
                            "\nInjetado só neste projeto via ACP.",
                            "\nInjected only in this project via ACP.",
                        ));
                    } else if let McpStatus::Error(err) = base_status {
                        tip.push_str(&format!("\n{}: {err}", lang.t("Erro", "Error")));
                    }

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let mut checked = is_active;
                        let can_toggle = !busy
                            && s.provider != Provider::Codex
                            && (selected_cwd.is_some() || s.provider == Provider::Antigravity)
                            && !(s.provider == Provider::Claude && !s.enabled);
                        let cb = ui
                            .add_enabled_ui(can_toggle, |ui| style::toggle(ui, &mut checked))
                            .inner
                            .on_hover_text(&tip);
                        if cb.changed() {
                            match s.provider {
                                Provider::Claude => {
                                    if let Some(cwd) = &selected_cwd {
                                        self.actions.push(Action::ToggleProjectClaudeMcp(
                                            cwd.clone(),
                                            s.name.clone(),
                                        ));
                                    }
                                }
                                Provider::Antigravity => {
                                    if !s.enabled {
                                        if let Some(cwd) = &selected_cwd {
                                            self.actions.push(Action::ToggleProjectAgyMcp(
                                                cwd.clone(),
                                                s.name.clone(),
                                            ));
                                        } else {
                                            self.actions.push(Action::ToggleGlobalAgyMcp(
                                                s.name.clone(),
                                                true,
                                            ));
                                        }
                                    } else {
                                        self.actions.push(Action::ToggleGlobalAgyMcp(
                                            s.name.clone(),
                                            false,
                                        ));
                                    }
                                }
                                Provider::Codex | Provider::Opencode => {}
                            }
                        }

                        mcp_page::paint_status_dot(ui, dot_color, &tip);

                        let name_color = if is_active {
                            style::TEXT_PRIMARY
                        } else {
                            style::TEXT_MUTED
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(&s.name).size(12.0).color(name_color),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&tip);

                        if project_only_agy {
                            ui.label(
                                RichText::new("proj")
                                    .size(10.0)
                                    .color(style::TEXT_SECONDARY),
                            );
                        } else if !s.tools.is_empty() {
                            ui.label(
                                RichText::new(format!("{}", s.tools.len()))
                                    .size(10.5)
                                    .color(style::TEXT_MUTED),
                            );
                        }
                    });
                }
            });
    }
}

/// Cor do uso da janela de contexto: âmbar a partir de 50% e vermelho a partir de 80%; abaixo
/// disso, `base`. Vale para a barra do painel de cotas e para o anel do compositor.
/// Gasto estimado do OpenCode: 5 h, 7 dias e 30 dias em US$, sem barra nem ritmo (não há o
/// limite do plano para virar percentual).
fn spend_rows(ui: &mut egui::Ui, spend: Spend, lang: Language) {
    if spend.is_empty() {
        ui.label(
            RichText::new(lang.t("Sem dados de cota", "No quota data"))
                .size(12.0)
                .color(style::TEXT_SECONDARY),
        )
        .on_hover_text(lang.t(
            "As mensagens deste PC não registram custo (modelos grátis ou plano sem custo por mensagem).",
            "Messages on this PC have no cost recorded (free models or a plan without per-message cost).",
        ));
        return;
    }
    let windows = [
        (WindowKind::Session, lang.t("Últimas 5 h", "Last 5 h")),
        (WindowKind::Weekly, lang.t("Últimos 7 dias", "Last 7 days")),
        (
            WindowKind::Monthly,
            lang.t("Últimos 30 dias", "Last 30 days"),
        ),
    ];
    for (kind, label) in windows {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(12.0).color(style::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(widgets::usd(spend.get(kind)))
                        .size(12.0)
                        .color(style::TEXT_PRIMARY),
                );
            });
        });
    }
    style::pill(ui, lang.t("estimado", "estimated"), style::TEXT_MUTED).on_hover_text(lang.t(
        "Soma do custo das mensagens deste PC. Não é a cota do plano.",
        "Sum of message costs on this PC. Not the plan quota.",
    ));
}

pub(crate) fn context_color(frac: f32, base: egui::Color32) -> egui::Color32 {
    if frac >= 0.80 {
        style::RED
    } else if frac >= 0.50 {
        style::AMBER
    } else {
        base
    }
}

/// Linha de contexto na base do card: `Contexto  [====------]  357k / 1m`.
fn context_row(
    ui: &mut egui::Ui,
    context: Option<(u64, u64)>,
    breakdown: Option<&crate::chat::backend::ContextBreakdown>,
    lang: Language,
) {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::hover());
    let target = context
        .filter(|&(_, max)| max > 0)
        .map(|(used, max)| (used as f32 / max as f32).clamp(0.0, 1.0))
        .unwrap_or(0.0);
    let anim =
        ui.ctx()
            .animate_value_with_time(ui.make_persistent_id("contexto_bar"), target, 0.22);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let font = FontId::proportional(12.5);
        painter.text(
            pos2(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            lang.t("Contexto", "Context"),
            font.clone(),
            style::TEXT_SECONDARY,
        );

        let right_text = match context {
            Some((used, max)) => format!("{} / {}", compact_tokens(used), compact_tokens(max)),
            None => "—".into(),
        };
        let right_color = if context.is_none() {
            style::TEXT_MUTED
        } else {
            context_color(target, style::TEXT_PRIMARY)
        };
        let right_galley = painter.layout_no_wrap(right_text, font, right_color);
        let right_pos = pos2(
            rect.right() - right_galley.size().x,
            rect.center().y - right_galley.size().y / 2.0,
        );

        let bar_left = rect.left() + 62.0;
        let bar_right = (right_pos.x - 10.0).max(bar_left + 20.0);
        let bar = Rect::from_min_max(
            pos2(bar_left, rect.center().y - 3.0),
            pos2(bar_right, rect.center().y + 3.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), style::BG_ACTIVE);
        if anim > 0.002 {
            let mut fill = bar;
            fill.set_right(bar.left() + bar.width() * anim);
            let fill_color = context_color(target, style::TEXT_SECONDARY);
            painter.rect_filled(fill, CornerRadius::same(2), fill_color);
        }
        painter.galley(right_pos, right_galley, right_color);
    }

    if let Some((used, max)) = context {
        let pct = if max == 0 {
            0.0
        } else {
            (used as f64 / max as f64) * 100.0
        };
        let mut tip = match lang {
            Language::PtBr => format!(
                "Contexto: {} de {} tokens ({pct:.0}%)",
                thousands(used, lang),
                thousands(max, lang),
            ),
            Language::En => format!(
                "Context: {} of {} tokens ({pct:.0}%)",
                thousands(used, lang),
                thousands(max, lang),
            ),
        };
        if let Some(b) = breakdown {
            if !b.categories.is_empty() {
                tip.push('\n');
                for (name, tokens) in &b.categories {
                    tip.push_str(&format!("\n• {name}: {}", compact_tokens(*tokens)));
                }
            }
            if !b.mcp_tools.is_empty() {
                let mut top = b.mcp_tools.clone();
                top.sort_by_key(|a| std::cmp::Reverse(a.1));
                tip.push_str(lang.t("\n\nFerramentas MCP:", "\n\nMCP tools:"));
                for (name, tokens) in top.into_iter().take(5) {
                    tip.push_str(&format!("\n• {name}: {}", compact_tokens(tokens)));
                }
            }
            if !b.memory_files.is_empty() {
                let mut top = b.memory_files.clone();
                top.sort_by_key(|a| std::cmp::Reverse(a.1));
                tip.push_str(lang.t("\n\nArquivos de memória:", "\n\nMemory files:"));
                for (path, tokens) in top.into_iter().take(5) {
                    tip.push_str(&format!("\n• {path}: {}", compact_tokens(tokens)));
                }
            }
        }
        resp.on_hover_text(tip);
    } else {
        resp.on_hover_text(lang.t(
            "Uso da janela de contexto aparece após o primeiro turno.",
            "Context window usage appears after the first turn.",
        ));
    }
}

pub fn compact_tokens(n: u64) -> String {
    if n >= 950_000 {
        let m = n as f64 / 1_000_000.0;
        if (m - m.round()).abs() < 0.08 {
            format!("{}m", m.round() as u64)
        } else {
            format!("{m:.1}m")
        }
    } else if n >= 1_000 {
        format!("{}k", (n + 500) / 1_000)
    } else {
        n.to_string()
    }
}

fn thousands(n: u64, lang: Language) -> String {
    let sep = match lang {
        Language::PtBr => '.',
        Language::En => ',',
    };
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> String {
        fn walk(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    out.push_str(t.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = String::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    #[test]
    fn opencode_no_painel_oficial_estimado_e_sem_dados() {
        use crate::app::UsageState;
        use crate::model::ProviderUsage;
        let ctx = egui::Context::default();
        let (workers, _updates) = crate::worker::Workers::with_test_updates();
        let mut app = PrumoApp::with_workers(
            &ctx,
            crate::config::Config::default(),
            std::env::temp_dir(),
            workers,
        );
        let official = crate::sources::opencode_usage::parse_limits(
            &serde_json::from_str(include_str!(
                "../../tests/fixtures/opencode/limites-simulado.json"
            ))
            .unwrap(),
        )
        .unwrap();
        let spend = |weekly: f64| ProviderUsage {
            spend: Some(Spend {
                session: 0.0,
                weekly,
                monthly: weekly,
            }),
            ..ProviderUsage::default()
        };
        let cases = [
            (official, "Mensal", "estimado"),
            (spend(3.5), "estimado", "Mensal"),
            (spend(0.0), "Sem dados de cota", "estimado"),
        ];
        for (usage, present, absent) in cases {
            for exe in [true, false] {
                app.opencode_executable = exe.then(|| std::env::current_exe().unwrap());
                app.usage.insert(
                    Provider::Opencode,
                    UsageState {
                        loading: false,
                        result: Some(Ok(usage.clone())),
                        at: None,
                    },
                );
                let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 2000.0));
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    app.usage_panel(&mut child);
                });
                out.textures_delta.clear();
                let text = texts(&out.shapes);
                assert_eq!(text.contains("OpenCode"), exe, "{text}");
                if exe {
                    assert!(text.contains(present), "{present}: {text}");
                    assert!(!text.contains(absent), "{absent}: {text}");
                }
            }
        }
    }

    #[test]
    fn contexto_fica_ambar_a_partir_de_50_e_vermelho_a_partir_de_80() {
        let base = style::TEXT_SECONDARY;
        assert_eq!(context_color(0.0, base), base);
        assert_eq!(context_color(0.49, base), base);
        assert_eq!(context_color(0.50, base), style::AMBER);
        assert_eq!(context_color(0.79, base), style::AMBER);
        assert_eq!(context_color(0.80, base), style::RED);
        assert_eq!(context_color(1.0, base), style::RED);
    }

    #[test]
    fn formata_tokens_compactos() {
        assert_eq!(compact_tokens(357_420), "357k");
        assert_eq!(compact_tokens(1_000_000), "1m");
        assert_eq!(compact_tokens(1_048_576), "1m");
        assert_eq!(compact_tokens(200_000), "200k");
        assert_eq!(compact_tokens(850), "850");
    }
}
