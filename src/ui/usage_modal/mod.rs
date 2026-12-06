//! Modal "Uso de tokens" (docs/tokens.md, docs/DESIGN.md e maquete): tokens por hora e dia, por
//! tipo de cobrança, com filtros de agente, projeto e modelo. Mesmo tamanho e moldura das
//! configurações. O cálculo fica em `snapshot` (em cache); o desenho só lê o resumo.

mod chart;
mod fmt;
mod panels;
mod snapshot;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, Ui,
    UiBuilder, Vec2, pos2,
};

use crate::app::{Action, PrumoApp, UsageState};
use crate::model::{Provider, Thread, UsageEvent, UsageWindow, WindowKind};
use crate::projects;
use crate::ui::settings::{select_width, settings_modal_size};
use crate::ui::style;
use crate::ui::widgets::{self, SolarIcon};
use crate::usage_stats::{Dimension, Granularity, change_percent};
use snapshot::{Cached, Query, Snapshot};

/// Por quanto tempo a mensagem da exportação fica na tela.
const NOTICE_TIME: Duration = Duration::from_secs(8);

/// A janela semanal de cada agente com cota lida, para a projeção. O Claude e o Codex têm um
/// grupo só; o Antigravity tem um por família de modelos, e a janela leva o nome do grupo.
fn weekly_quotas(usage: &HashMap<Provider, UsageState>) -> Vec<(Provider, UsageWindow)> {
    let mut out = Vec::new();
    for provider in [Provider::Claude, Provider::Codex, Provider::Antigravity] {
        let Some(Ok(result)) = usage.get(&provider).and_then(|u| u.result.as_ref()) else {
            continue;
        };
        let groups: Vec<_> = if provider == Provider::Antigravity {
            result.groups.iter().collect()
        } else {
            result
                .groups
                .iter()
                .find(|g| g.name.is_none())
                .or_else(|| result.groups.first())
                .into_iter()
                .collect()
        };
        for group in groups {
            let weekly = group
                .windows
                .iter()
                .find(|w| w.kind == WindowKind::Weekly && w.label == "Semanal")
                .or_else(|| group.windows.iter().find(|w| w.kind == WindowKind::Weekly));
            let Some(weekly) = weekly else { continue };
            let mut window = weekly.clone();
            if provider == Provider::Antigravity
                && let Some(name) = &group.name
            {
                window.label = format!("{name} · {}", window.label);
            }
            out.push((provider, window));
        }
    }
    out
}

/// Abre o diálogo de salvar e grava o CSV do período mostrado. `None` se o usuário cancelou;
/// senão a mensagem e se deu certo.
fn export_csv(snapshot: &Snapshot) -> Option<(String, bool)> {
    let name = format!(
        "uso-de-tokens-{}.csv",
        chrono::Local::now().format("%Y-%m-%d")
    );
    let path: PathBuf = rfd::FileDialog::new()
        .set_title("Exportar uso de tokens")
        .set_file_name(name)
        .add_filter("CSV", &["csv"])
        .save_file()?;
    Some(
        match std::fs::write(&path, crate::usage_stats::to_csv(&snapshot.buckets)) {
            Ok(()) => {
                let file = path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                (format!("CSV salvo em {file}"), true)
            }
            Err(e) => (format!("Não foi possível salvar o CSV: {e}"), false),
        },
    )
}

/// Estado do modal: aberto ou não, escolhas do usuário e o último resumo calculado.
#[derive(Default)]
pub struct UsageModal {
    pub open: bool,
    query: Query,
    /// Aba da quebra "Onde foi o gasto".
    breakdown: Dimension,
    cache: Option<Cached>,
    /// Resultado da última exportação (mensagem, deu certo, quando), mostrado por alguns segundos.
    notice: Option<(String, bool, Instant)>,
}

impl UsageModal {
    /// Total de tokens do último resumo calculado (para os testes).
    #[cfg(test)]
    pub(crate) fn total_tokens(&self) -> Option<u64> {
        self.cache.as_ref().map(|c| c.snapshot.total.tokens.total())
    }
}

impl PrumoApp {
    /// Junta os eventos do Claude e do Codex para o modal e invalida o resumo em cache.
    pub(crate) fn set_usage_events(&mut self, claude: &[UsageEvent], codex: Vec<UsageEvent>) {
        let mut all = Vec::with_capacity(claude.len() + codex.len());
        all.extend_from_slice(claude);
        all.extend(codex);
        self.usage_events = Arc::new(all);
        self.usage_generation += 1;
    }

    pub(crate) fn usage_modal(&mut self, ctx: &egui::Context) {
        let size = settings_modal_size(ctx.content_rect().size());
        let now = Utc::now();
        let mut modal = std::mem::take(&mut self.usage_modal);
        let generation = self.usage_generation;
        let quotas = weekly_quotas(&self.usage);
        if !modal
            .cache
            .as_ref()
            .is_some_and(|c| c.is_fresh(generation, &modal.query, &quotas, now))
        {
            modal.cache = Some(Cached::compute(
                &self.usage_events,
                generation,
                &modal.query,
                quotas,
                now,
            ));
        }
        // A janela anda com o relógio: reabre o cálculo no próximo minuto.
        ctx.request_repaint_after(Duration::from_secs(30));

        // O modal é do app, não de um agente: usa a cor do Prumo (não puxa para um provider).
        let accent = style::PRUMO;
        let loading = !self.threads_loaded;
        let threads = &self.threads;
        let mut close = false;
        let mut export = false;
        let response = egui::Modal::new(egui::Id::unique("uso_tokens"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(
                egui::Frame::new()
                    .fill(style::BG_PANEL)
                    .stroke(Stroke::new(1.0, style::BORDER_STRONG))
                    .corner_radius(CornerRadius::same(14)),
            )
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let close_rect = egui::Rect::from_min_size(
                    pos2(rect.right() - 40.0, rect.top() + 12.0),
                    Vec2::splat(28.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(close_rect), |ui| {
                    if style::icon_button(ui, SolarIcon::Close, "Fechar (Esc)").clicked() {
                        close = true;
                    }
                });
                let content = egui::Rect::from_min_max(
                    pos2(rect.left() + 28.0, rect.top() + 22.0),
                    pos2(rect.right() - 28.0, rect.bottom() - 14.0),
                );
                ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
                    ui.set_clip_rect(rect);
                    header(ui, &mut modal, rect, &mut export);
                    let snapshot = modal.cache.as_ref().map(|c| &c.snapshot);
                    if let Some(snapshot) = snapshot {
                        egui::ScrollArea::vertical()
                            .id_salt("uso_tokens_corpo")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                body(
                                    ui,
                                    snapshot,
                                    (&mut modal.query, &mut modal.breakdown),
                                    threads,
                                    accent,
                                    loading,
                                );
                            });
                    }
                });
            });
        if export && let Some(cache) = &modal.cache {
            modal.notice = export_csv(&cache.snapshot).map(|(m, ok)| (m, ok, Instant::now()));
        }
        if modal
            .notice
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed() > NOTICE_TIME)
        {
            modal.notice = None;
        } else if modal.notice.is_some() {
            ctx.request_repaint_after(NOTICE_TIME);
        }
        self.usage_modal = modal;
        if close || response.should_close() {
            self.actions.push(Action::CloseUsage);
        }
    }
}

/// Título, frase de apoio e a barra de controles; termina com o divisor do cabeçalho.
fn header(ui: &mut Ui, modal: &mut UsageModal, modal_rect: egui::Rect, export: &mut bool) {
    ui.label(
        RichText::new("Uso de tokens")
            .font(FontId::new(20.0, style::bold_family()))
            .color(style::TEXT_PRIMARY),
    );
    ui.add_space(2.0);
    ui.label(
        RichText::new(
            "Lido das conversas locais do Claude e do Codex, só leitura. O valor em US$ é o \
             custo equivalente em API, não o que a assinatura cobra.",
        )
        .size(12.5)
        .color(style::TEXT_MUTED),
    );
    ui.add_space(12.0);

    let mut query = modal.query.clone();
    let options = modal.cache.as_ref().map(|c| c.snapshot.options.clone());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        seg_group(ui, |ui| {
            for (g, label) in [(Granularity::Hour, "Hora"), (Granularity::Day, "Dia")] {
                if style::segment(ui, label, query.granularity == g).clicked() {
                    query.set_granularity(g);
                }
            }
        });
        seg_group(ui, |ui| {
            for &(count, label) in Query::periods(query.granularity) {
                if style::segment(ui, label, query.count == count).clicked() {
                    query.count = count;
                }
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if style::secondary_button(ui, "Exportar CSV").clicked() {
                *export = true;
            }
            let options = options.unwrap_or_default();
            let models = choices(
                &options.models,
                &query.model,
                "Todos os modelos",
                str::to_string,
            );
            if let Some(v) = select_width(ui, "uso_modelo", &query.model, &models, 150.0) {
                query.model = v;
            }
            let projects = choices(
                &options.projects,
                &query.project,
                "Todos os projetos",
                |p| projects::project_name(Path::new(p)),
            );
            if let Some(v) = select_width(ui, "uso_projeto", &query.project, &projects, 160.0) {
                query.project = v;
            }
            let providers = [
                (None, "Todos os agentes".to_string()),
                (Some(Provider::Claude), "Claude".to_string()),
                (Some(Provider::Codex), "Codex".to_string()),
            ];
            if let Some(v) = select_width(ui, "uso_agente", &query.provider, &providers, 150.0) {
                query.provider = v;
            }
        });
    });
    modal.query = query;
    if let Some((message, ok, _)) = &modal.notice {
        ui.add_space(6.0);
        let color = if *ok { style::GREEN } else { style::RED };
        ui.label(RichText::new(message).size(11.5).color(color));
    }

    ui.add_space(12.0);
    ui.painter().hline(
        modal_rect.x_range(),
        ui.cursor().top(),
        Stroke::new(1.0, style::BORDER),
    );
    ui.add_space(14.0);
}

/// Lista do filtro: "Todos" + itens, mantendo a escolha atual mesmo se sumiu da janela.
fn choices(
    items: &[String],
    current: &Option<String>,
    all_label: &str,
    label: impl Fn(&str) -> String,
) -> Vec<(Option<String>, String)> {
    let mut out = vec![(None, all_label.to_string())];
    out.extend(items.iter().map(|i| (Some(i.clone()), label(i))));
    if let Some(c) = current
        && !items.contains(c)
    {
        out.push((Some(c.clone()), label(c)));
    }
    out
}

/// Caixa dos segmentos (Hora/Dia, períodos), como o `.seg` da maquete.
pub(super) fn seg_group(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(style::BG_BASE)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                add(ui);
            });
        });
}

fn body(
    ui: &mut Ui,
    s: &Snapshot,
    (query, tab): (&mut Query, &mut Dimension),
    threads: &[Thread],
    accent: Color32,
    loading: bool,
) {
    ui.spacing_mut().item_spacing.y = 14.0;
    stat_cards(ui, s);
    card(ui, |ui| {
        chart_header(ui, query, accent);
        ui.add_space(10.0);
        if s.is_empty() {
            let msg = if loading {
                "Lendo as conversas…"
            } else {
                "Sem uso neste período com esses filtros."
            };
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 230.0), Sense::hover());
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                FontId::proportional(13.0),
                style::TEXT_MUTED,
            );
        } else {
            chart::stacked_bars(
                ui,
                &s.buckets,
                query.granularity,
                accent,
                query.hide_cache_read,
                230.0,
            );
        }
    });
    let gap = ui.spacing().item_spacing.y;
    let (left, right) = (
        (ui.available_width() - gap) * 0.56,
        (ui.available_width() - gap) * 0.44,
    );
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(Vec2::new(left, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(left);
            panels::heatmap_card(ui, &s.heatmap, s.heatmap_days, accent);
        });
        ui.allocate_ui_with_layout(Vec2::new(right, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(right);
            panels::breakdown_card(ui, tab, s.breakdown(*tab));
        });
    });
    panels::ranking_card(ui, &s.sessions, threads);
    panels::projection_card(ui, &s.projections);
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter()
            .circle_filled(dot.center(), 3.0, style::TEXT_MUTED);
        ui.label(
            RichText::new(
                "Antigravity não expõe tokens: aparece como atividade (passos) nas conversas, \
                 sem valor em tokens ou US$.",
            )
            .size(11.5)
            .color(style::TEXT_MUTED),
        );
    });
    if s.total.unpriced > 0 {
        ui.add_space(2.0);
        ui.label(
            RichText::new(format!(
                "{} respostas de modelos sem preço conhecido (ex.: codex-auto-review) ficam fora                  do custo. O custo do Codex ignora a tarifa de contexto longo (acima de 272K).",
                fmt::thousands(s.total.unpriced as u64)
            ))
            .size(11.5)
            .color(style::TEXT_MUTED),
        );
    }
}

/// Cartão `BG_SURFACE` com borda, como `.ucard2` da maquete.
pub(super) fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(style::BG_SURFACE)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn chart_header(ui: &mut Ui, query: &mut Query, accent: Color32) {
    ui.horizontal(|ui| {
        let title = match query.granularity {
            Granularity::Hour => "Tokens por hora",
            Granularity::Day => "Tokens por dia",
        };
        ui.label(
            RichText::new(title)
                .font(FontId::new(13.0, style::bold_family()))
                .color(style::TEXT_PRIMARY),
        );
        ui.add_space(6.0);
        seg_group(ui, |ui| {
            for (hide, label) in [(false, "Tudo"), (true, "Sem cache lido")] {
                if style::segment(ui, label, query.hide_cache_read == hide).clicked() {
                    query.hide_cache_read = hide;
                }
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let items = [
                ("Cache lido", chart::CACHE_READ),
                ("Cache escrito", chart::CACHE_WRITE),
                ("Saída", accent),
                ("Entrada", chart::INPUT),
            ];
            for (name, color) in items {
                ui.label(RichText::new(name).size(11.5).color(style::TEXT_SECONDARY));
                let (sq, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                ui.painter().rect_filled(sq, CornerRadius::same(2), color);
            }
        });
    });
}

fn stat_cards(ui: &mut Ui, s: &Snapshot) {
    let (t, p) = (&s.total, &s.previous);
    let usd = if t.usd > 0.0 {
        widgets::usd(t.usd)
    } else {
        "—".to_string()
    };
    let cache = t
        .cache_ratio()
        .map_or_else(|| "—".to_string(), |r| format!("{:.0}%", r * 100.0));
    ui.columns(4, |cols| {
        stat_card(
            &mut cols[0],
            "Tokens",
            &fmt::tokens(t.tokens.total()),
            delta(s, t.tokens.total() as f64, p.tokens.total() as f64),
        );
        stat_card(
            &mut cols[1],
            "Custo equivalente",
            &usd,
            if t.usd > 0.0 {
                delta(s, t.usd, p.usd)
            } else {
                Foot::Text("sem preço conhecido")
            },
        );
        stat_card(
            &mut cols[2],
            "Respostas",
            &fmt::thousands(t.responses as u64),
            delta(s, t.responses as f64, p.responses as f64),
        );
        stat_card(
            &mut cols[3],
            "Cache reaproveitado",
            &cache,
            Foot::Text("da entrada total, sem custo cheio"),
        );
    });
}

/// Variação sobre o período anterior, só quando o histórico o cobre.
fn delta(s: &Snapshot, now: f64, before: f64) -> Foot {
    if s.previous_is_complete {
        Foot::Delta(change_percent(now, before))
    } else {
        Foot::Text("sem histórico do período anterior")
    }
}

enum Foot {
    Delta(Option<f64>),
    Text(&'static str),
}

fn stat_card(ui: &mut Ui, label: &str, value: &str, foot: Foot) {
    egui::Frame::new()
        .fill(style::BG_SURFACE)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(RichText::new(label).size(11.5).color(style::TEXT_MUTED));
            ui.label(
                RichText::new(value)
                    .font(FontId::new(22.0, style::bold_family()))
                    .color(style::TEXT_PRIMARY),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                match foot {
                    Foot::Delta(Some(pct)) => {
                        // Mais uso é atenção (âmbar); menos uso, alívio (verde).
                        let color = if pct > 0.5 {
                            style::AMBER
                        } else if pct < -0.5 {
                            style::GREEN
                        } else {
                            style::TEXT_SECONDARY
                        };
                        ui.label(
                            RichText::new(fmt::signed_percent(pct))
                                .font(FontId::monospace(11.5))
                                .color(color),
                        );
                        ui.label(
                            RichText::new("vs. período anterior")
                                .size(11.5)
                                .color(style::TEXT_MUTED),
                        );
                    }
                    Foot::Delta(None) => {
                        ui.label(
                            RichText::new("sem período anterior")
                                .size(11.5)
                                .color(style::TEXT_MUTED),
                        );
                    }
                    Foot::Text(text) => {
                        ui.label(RichText::new(text).size(11.5).color(style::TEXT_MUTED));
                    }
                }
            });
        });
}
