//! Painel de cotas no rodapé da sidebar: um bloco por provider, uma barra por janela.

use chrono::Utc;
use eframe::egui::{self, RichText};

use crate::app::{Action, PrumoApp};
use crate::model::{Provider, cost_since};
use crate::time_fmt;
use crate::ui::{style, widgets};

impl PrumoApp {
    pub(crate) fn usage_panel(&mut self, ui: &mut egui::Ui) {
        let now = Utc::now();
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Cotas").strong().color(style::TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::ghost_button(
                    ui,
                    RichText::new("Atualizar")
                        .size(11.5)
                        .color(style::TEXT_SECONDARY),
                )
                .on_hover_text("Consultar as cotas agora")
                .clicked()
                {
                    self.actions.push(Action::RefreshUsage);
                }
                let latest = self.usage.values().filter_map(|s| s.at).max();
                if let Some(at) = latest {
                    let ago = time_fmt::compact_since(at, now);
                    let text = if ago == "agora" {
                        "agora".to_string()
                    } else {
                        format!("há {ago}")
                    };
                    ui.label(RichText::new(text).size(11.0).color(style::TEXT_MUTED));
                }
            });
        });

        for provider in [Provider::Claude, Provider::Antigravity] {
            ui.add_space(4.0);
            let state = self.usage.get(&provider);
            let header = ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                widgets::paint_logo(ui, provider, rect);
                ui.label(provider.label());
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
                            ui.label(RichText::new(name).weak().small());
                        }
                        for window in &group.windows {
                            // Gasto equivalente em API da janela (só Claude, sessões desta máquina).
                            let extra = (provider == Provider::Claude)
                                .then_some(window.resets_at)
                                .flatten()
                                .map(|reset| {
                                    let since = reset - window.kind.duration();
                                    let usd = cost_since(&self.claude_costs, since);
                                    format!(
                                        "Gasto nesta janela: {} (equivalente em API, sessões desta máquina)",
                                        crate::ui::widgets::usd(usd)
                                    )
                                });
                            widgets::usage_bar(ui, window, now, extra.as_deref());
                        }
                    }
                }
                Err(err) => {
                    let resp = ui.colored_label(style::RED, &err.message);
                    if let Some(raw) = &err.raw {
                        resp.on_hover_text(raw);
                    }
                }
            }
        }
    }
}
