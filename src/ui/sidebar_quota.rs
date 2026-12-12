//! Bloco de cotas no pé da sidebar: duas linhas do agente ativo e a janela mais cheia dos outros.
//!
//! Os percentuais seguem o painel de Cotas: mostram o que **resta** da janela.

use chrono::{DateTime, Utc};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, RichText, Sense, Stroke, Ui,
    Vec2, pos2,
};

use crate::i18n::{self, Language};
use crate::model::{Provider, ProviderUsage, UsageGroup, UsageWindow, WindowKind};
use crate::pace::{self, PaceStatus};
use crate::time_fmt;
use crate::ui::{style, widgets};

/// O que se sabe da cota de um provider.
#[derive(Clone, Copy)]
pub enum UsageView<'a> {
    /// Ainda sem a primeira sondagem.
    Loading,
    /// A última sondagem falhou e não há dado anterior.
    Failed,
    Ready(&'a ProviderUsage),
}

/// Uma linha do bloco.
#[derive(Debug, PartialEq)]
pub struct QuotaRow<'a> {
    pub provider: Provider,
    /// "Sessão" ou "Semana"; com dado ausente, vazio.
    pub label: &'static str,
    pub window: Option<&'a UsageWindow>,
    /// Texto no lugar da barra quando não há janela ("Lendo…", "Indisponível").
    pub placeholder: Option<&'static str>,
    /// Terceira linha: a janela mais cheia do outro agente.
    pub other: bool,
}

/// A janela com menos cota sobrando, ignorando as não iniciadas. No empate, a semanal (dura
/// mais para voltar).
pub fn fullest_window(usage: &ProviderUsage) -> Option<&UsageWindow> {
    usage
        .groups
        .iter()
        .flat_map(|g| &g.windows)
        .filter(|w| !w.not_started)
        .max_by(|a, b| {
            a.used_percent
                .total_cmp(&b.used_percent)
                .then_with(|| (a.kind == WindowKind::Weekly).cmp(&(b.kind == WindowKind::Weekly)))
        })
}

/// Grupo do Antigravity que vale para o modelo da conversa: o da família do modelo
/// (`gemini-…` → "Gemini", `claude-…`/`gpt-…` → "Claude/GPT"). Sem modelo ou sem grupo que
/// combine, o grupo com a janela mais cheia.
pub fn agy_group<'a>(usage: &'a ProviderUsage, model: Option<&str>) -> Option<&'a UsageGroup> {
    let family = model
        .and_then(|m| m.split(['-', '_', ' ']).next())
        .map(str::to_lowercase)
        .filter(|f| !f.is_empty());
    if let Some(family) = family
        && let Some(group) = usage.groups.iter().find(|g| {
            g.name.as_deref().is_some_and(|n| {
                n.to_lowercase()
                    .split('/')
                    .any(|part| part.trim() == family)
            })
        })
    {
        return Some(group);
    }
    usage.groups.iter().max_by(|a, b| {
        let worst = |g: &UsageGroup| {
            g.windows
                .iter()
                .filter(|w| !w.not_started)
                .map(|w| w.used_percent)
                .fold(0.0, f64::max)
        };
        worst(a).total_cmp(&worst(b))
    })
}

fn kind_label(kind: WindowKind, lang: Language) -> &'static str {
    match kind {
        WindowKind::Session => lang.t("Sessão", "Session"),
        WindowKind::Weekly => lang.t("Semana", "Week"),
        WindowKind::Monthly => lang.t("Mês", "Month"),
    }
}

fn placeholder_row(
    provider: Provider,
    view: UsageView<'_>,
    other: bool,
    lang: Language,
) -> QuotaRow<'_> {
    QuotaRow {
        provider,
        label: "",
        window: None,
        placeholder: Some(match view {
            UsageView::Failed => lang.t("Indisponível", "Unavailable"),
            _ => lang.t("Lendo…", "Loading…"),
        }),
        other,
    }
}

/// As linhas do bloco para o agente ativo. `agy_model` é o modelo da conversa do Antigravity
/// aberta (escolhe o grupo de cota).
pub fn sidebar_quota_rows<'a>(
    active: Provider,
    agy_model: Option<&str>,
    claude: UsageView<'a>,
    agy: UsageView<'a>,
    codex: UsageView<'a>,
    lang: Language,
) -> Vec<QuotaRow<'a>> {
    let (main_view, others) = match active {
        Provider::Claude => (
            claude,
            [(Provider::Antigravity, agy), (Provider::Codex, codex)],
        ),
        Provider::Antigravity => (agy, [(Provider::Claude, claude), (Provider::Codex, codex)]),
        Provider::Opencode => return vec![],
        Provider::Codex => (
            codex,
            [(Provider::Claude, claude), (Provider::Antigravity, agy)],
        ),
    };
    let main = active;
    let mut rows = Vec::with_capacity(3);
    match main_view {
        UsageView::Ready(usage) => {
            let windows = main_windows(main, usage, agy_model);
            if windows.is_empty() {
                rows.push(placeholder_row(main, UsageView::Failed, false, lang));
            }
            rows.extend(windows.into_iter().take(2).map(|w| QuotaRow {
                provider: main,
                label: kind_label(w.kind, lang),
                window: Some(w),
                placeholder: None,
                other: false,
            }));
        }
        view => rows.push(placeholder_row(main, view, false, lang)),
    }
    let (other, other_view) = choose_other(others);
    match other_view {
        UsageView::Ready(usage) => match fullest_window(usage) {
            Some(w) => rows.push(QuotaRow {
                provider: other,
                label: kind_label(w.kind, lang),
                window: Some(w),
                placeholder: None,
                other: true,
            }),
            // Todas não iniciadas: nada gasto, mostra a primeira.
            None => {
                if let Some(w) = usage.groups.iter().flat_map(|g| &g.windows).next() {
                    rows.push(QuotaRow {
                        provider: other,
                        label: kind_label(w.kind, lang),
                        window: Some(w),
                        placeholder: None,
                        other: true,
                    });
                }
            }
        },
        view => rows.push(placeholder_row(other, view, true, lang)),
    }
    rows
}

fn main_windows<'a>(
    provider: Provider,
    usage: &'a ProviderUsage,
    agy_model: Option<&str>,
) -> Vec<&'a UsageWindow> {
    match provider {
        Provider::Claude => usage
            .groups
            .first()
            .map(|group| {
                let session = group.windows.iter().find(|w| w.kind == WindowKind::Session);
                let weekly = group
                    .windows
                    .iter()
                    .find(|w| w.kind == WindowKind::Weekly && w.label == "Semanal")
                    .or_else(|| group.windows.iter().find(|w| w.kind == WindowKind::Weekly));
                session.into_iter().chain(weekly).collect()
            })
            .unwrap_or_default(),
        Provider::Antigravity => agy_group(usage, agy_model)
            .map(|group| group.windows.iter().collect())
            .unwrap_or_default(),
        Provider::Opencode => vec![],
        Provider::Codex => usage
            .groups
            .iter()
            .find(|group| group.name.is_none())
            .or_else(|| usage.groups.first())
            .map(|group| group.windows.iter().collect())
            .unwrap_or_default(),
    }
}

fn choose_other<'a>(candidates: [(Provider, UsageView<'a>); 2]) -> (Provider, UsageView<'a>) {
    let mut selected = candidates[0];
    let mut fullest = None;
    for candidate in candidates {
        if let UsageView::Ready(usage) = candidate.1
            && let Some(window) = fullest_window(usage)
            && fullest.is_none_or(|percent: f64| window.used_percent > percent)
        {
            selected = candidate;
            fullest = Some(window.used_percent);
        } else if fullest.is_none() && matches!(candidate.1, UsageView::Loading) {
            selected = candidate;
        }
    }
    selected
}

/// Tooltip da terceira linha: todas as janelas do outro agente.
fn other_tooltip(provider: Provider, view: UsageView<'_>, lang: Language) -> String {
    let mut lines = vec![format!(
        "{} · {}",
        provider.label(),
        lang.t("janela mais cheia", "fullest window")
    )];
    if let UsageView::Ready(usage) = view {
        for g in &usage.groups {
            for w in &g.windows {
                let name = match &g.name {
                    Some(n) => format!("{n} · {}", w.label),
                    None => w.label.clone(),
                };
                let value = if w.not_started {
                    lang.t("não iniciada", "not started").to_string()
                } else {
                    format!(
                        "{:.0}% {}",
                        100.0 - w.used_percent,
                        lang.t("restante", "remaining")
                    )
                };
                lines.push(format!("{name}: {value}"));
            }
        }
    }
    lines.join("\n")
}

/// O que foi clicado no bloco de cotas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaClick {
    None,
    /// O bloco: abre o painel de Cotas.
    Panel,
    /// O botão "Uso": abre o modal de uso de tokens.
    Usage,
}

/// Botão "Uso" do cabeçalho do bloco (docs/design/maquete.html): 22 px, ícone e texto.
fn usage_button(ui: &Ui, rect: Rect, resp: &egui::Response, lang: Language) {
    let hovered = resp.hovered();
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(6),
        if hovered {
            style::BG_HOVER
        } else {
            style::BG_SURFACE
        },
        Stroke::new(1.0, style::BORDER_STRONG),
        egui::StrokeKind::Inside,
    );
    let icon = Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(13.0));
    widgets::paint_solar_icon(ui, widgets::SolarIcon::Chart, icon, style::TEXT_SECONDARY);
    painter.text(
        pos2(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        lang.t("Uso", "Usage"),
        FontId::new(12.0, style::bold_family()),
        style::TEXT_PRIMARY,
    );
}

/// Desenha o bloco e devolve o que foi clicado.
pub fn quota_block(
    ui: &mut Ui,
    rows: &[QuotaRow<'_>],
    other_views: &[(Provider, UsageView<'_>)],
    updated: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    lang: Language,
) -> QuotaClick {
    let row_h = 18.0;
    let pad = 10.0;
    let header_h = 16.0;
    let height = pad * 2.0 + header_h + 6.0 + rows.len() as f32 * row_h + 8.0;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(lang.t("Cotas e contexto", "Quotas and context"));
    if !ui.is_rect_visible(rect) {
        return if resp.clicked() {
            QuotaClick::Panel
        } else {
            QuotaClick::None
        };
    }
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.1);
    let painter = ui.painter().clone();
    painter.rect(
        rect,
        CornerRadius::same(8),
        style::lerp_color(style::BG_BASE, style::BG_SURFACE, hover_t),
        Stroke::new(
            1.0,
            style::lerp_color(style::BORDER, style::BORDER_STRONG, hover_t),
        ),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(pad);
    painter.text(
        pos2(inner.left(), inner.top() + header_h / 2.0),
        Align2::LEFT_CENTER,
        lang.t("Cotas", "Quotas"),
        FontId::new(11.5, style::bold_family()),
        style::TEXT_MUTED,
    );
    // O botão vem depois do bloco: o egui entrega o clique ao último widget sob o ponteiro.
    let btn_w = match lang {
        Language::PtBr => 46.0,
        Language::En => 62.0,
    };
    let button = Rect::from_min_size(
        pos2(inner.right() - btn_w, inner.top() + header_h / 2.0 - 11.0),
        Vec2::new(btn_w, 22.0),
    );
    let button_resp = ui
        .interact(button, resp.id.with("uso"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(lang.t(
            "Uso de tokens por hora, dia e projeto",
            "Token usage by hour, day, and project",
        ));
    usage_button(ui, button, &button_resp, lang);
    if let Some(at) = updated {
        let ago = time_fmt::compact_since_for(lang, at, now);
        let text = i18n::usage::short_ago(lang, &ago);
        painter.text(
            pos2(button.left() - 8.0, inner.top() + header_h / 2.0),
            Align2::RIGHT_CENTER,
            text,
            FontId::proportional(11.0),
            style::TEXT_MUTED,
        );
    }

    let mut y = inner.top() + header_h + 6.0;
    for row in rows {
        if row.other {
            // Tracejado separando o outro agente.
            y += 4.0;
            let mut x = inner.left();
            while x < inner.right() {
                painter.line_segment(
                    [pos2(x, y), pos2((x + 3.0).min(inner.right()), y)],
                    Stroke::new(1.0, style::BORDER_STRONG),
                );
                x += 6.0;
            }
            y += 4.0;
        }
        let row_rect = Rect::from_min_size(pos2(inner.left(), y), Vec2::new(inner.width(), row_h));
        paint_row(ui, &painter, row_rect, row, now, lang);
        if row.other {
            let view = other_views
                .iter()
                .find(|(provider, _)| *provider == row.provider)
                .map(|(_, view)| *view)
                .unwrap_or(UsageView::Loading);
            ui.interact(row_rect, resp.id.with("outro"), Sense::hover())
                .on_hover_text(other_tooltip(row.provider, view, lang));
        }
        y += row_h;
    }
    if button_resp.clicked() {
        QuotaClick::Usage
    } else if resp.clicked() {
        QuotaClick::Panel
    } else {
        QuotaClick::None
    }
}

fn paint_row(
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    row: &QuotaRow<'_>,
    now: DateTime<Utc>,
    lang: Language,
) {
    let cy = rect.center().y;
    widgets::paint_logo(
        ui,
        row.provider,
        Rect::from_center_size(pos2(rect.left() + 6.0, cy), Vec2::splat(12.0)),
    );
    let font = FontId::proportional(11.5);
    let mono = FontId::monospace(11.0);
    let label_left = rect.left() + 18.0;
    let Some(window) = row.window else {
        painter.text(
            pos2(label_left, cy),
            Align2::LEFT_CENTER,
            row.placeholder.unwrap_or(""),
            font,
            style::TEXT_MUTED,
        );
        return;
    };
    painter.text(
        pos2(label_left, cy),
        Align2::LEFT_CENTER,
        row.label,
        font.clone(),
        style::TEXT_SECONDARY,
    );
    let bar_left = label_left + 50.0;
    let pct_w = 34.0;
    if window.not_started {
        painter.text(
            pos2(rect.right(), cy),
            Align2::RIGHT_CENTER,
            lang.t("Não iniciada", "Not started"),
            font,
            style::TEXT_MUTED,
        );
        return;
    }
    let remaining = (100.0 - window.used_percent).clamp(0.0, 100.0);
    let pace = pace::compute(window, now);
    let color = if window.used_percent >= 90.0 {
        style::RED
    } else if matches!(pace.map(|p| p.status), Some(PaceStatus::Ahead)) {
        style::AMBER
    } else {
        style::TEXT_SECONDARY
    };
    let bar = Rect::from_min_max(
        pos2(bar_left, cy - 2.0),
        pos2(rect.right() - pct_w - 6.0, cy + 2.0),
    );
    painter.rect_filled(bar, CornerRadius::same(2), style::BG_ACTIVE);
    let mut fill = bar;
    fill.set_right(bar.left() + bar.width() * (remaining as f32 / 100.0));
    if fill.width() > 0.5 {
        painter.rect_filled(fill, CornerRadius::same(2), color);
    }
    if let Some(p) = pace {
        let x = bar.left() + bar.width() * (p.window_remaining_percent() as f32 / 100.0);
        painter.line_segment(
            [pos2(x, bar.top() - 2.0), pos2(x, bar.bottom() + 2.0)],
            Stroke::new(1.5, style::TEXT_PRIMARY),
        );
    }
    let pct_color: Color32 = if color == style::TEXT_SECONDARY {
        style::TEXT_PRIMARY
    } else {
        color
    };
    painter.text(
        pos2(rect.right(), cy),
        Align2::RIGHT_CENTER,
        format!("{remaining:.0}%"),
        mono,
        pct_color,
    );
}

/// Linha de status no pé: indicador clicável de processos + memória (com ponto de status dos
/// providers no tooltip) à esquerda e versão à direita. Devolve `true` quando o usuário clica
/// para abrir o modal de processos.
pub fn status_line(
    ui: &mut Ui,
    claude: UsageView<'_>,
    agy: UsageView<'_>,
    codex: UsageView<'_>,
    processes: &crate::process_job::ProcessSnapshot,
    lang: Language,
) -> bool {
    let ok = |v: UsageView<'_>| matches!(v, UsageView::Ready(_));
    let loading = |v: UsageView<'_>| matches!(v, UsageView::Loading);
    let (color, provider_tip) = match (ok(claude), ok(agy), ok(codex)) {
        (true, true, true) => (
            style::GREEN,
            lang.t(
                "Claude, Antigravity e Codex conectados",
                "Claude, Antigravity & Codex connected",
            ),
        ),
        _ if loading(claude) || loading(agy) || loading(codex) => {
            (style::TEXT_MUTED, lang.t("Conectando…", "Connecting…"))
        }
        (false, true, true) => (
            style::AMBER,
            lang.t("Claude indisponível", "Claude unavailable"),
        ),
        (true, false, true) => (
            style::AMBER,
            lang.t("Antigravity indisponível", "Antigravity unavailable"),
        ),
        (true, true, false) => (
            style::AMBER,
            lang.t("Codex indisponível", "Codex unavailable"),
        ),
        _ => (
            style::RED,
            lang.t(
                "Um ou mais providers indisponíveis",
                "One or more providers unavailable",
            ),
        ),
    };
    let count = processes.processes.len();
    let mem = crate::ui::processes_modal::format_memory(processes.total_memory_bytes);
    let label = if count == 0 {
        lang.t("Processos", "Processes").to_string()
    } else {
        format!("{count} proc · {mem}")
    };
    let tooltip = format!(
        "{}\n{provider_tip}",
        lang.t(
            "Ver processos ativos do Prumo",
            "View active Prumo processes",
        )
    );
    let mut open_processes = false;
    egui::containers::Sides::new()
        .shrink_left()
        .truncate()
        .show(
            ui,
            |ui| {
                let resp = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.0, color);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&label).size(11.5).color(style::TEXT_MUTED),
                            )
                            .selectable(false),
                        );
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tooltip);
                if resp.clicked() {
                    open_processes = true;
                }
            },
            |ui| {
                ui.label(
                    RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                        .font(FontId::monospace(10.5))
                        .color(style::TEXT_MUTED),
                );
            },
        );
    open_processes
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Local;

    fn claude() -> ProviderUsage {
        crate::sources::claude_usage::parse(
            include_str!("../../tests/fixtures/usage/claude-usage.json"),
            Local::now(),
        )
        .unwrap()
    }

    fn agy() -> ProviderUsage {
        crate::sources::agy_usage::parse(include_str!("../../tests/fixtures/usage/agy-usage.json"))
            .unwrap()
    }

    fn window(kind: WindowKind, used: f64, not_started: bool) -> UsageWindow {
        UsageWindow {
            label: kind_label(kind, Language::PtBr).into(),
            kind,
            used_percent: used,
            resets_at: None,
            not_started,
        }
    }

    #[test]
    fn janela_mais_cheia_ignora_nao_iniciada_e_desempata_pela_semanal() {
        let usage = ProviderUsage {
            groups: vec![UsageGroup {
                name: None,
                windows: vec![
                    window(WindowKind::Session, 40.0, false),
                    window(WindowKind::Weekly, 40.0, false),
                    window(WindowKind::Session, 95.0, true),
                ],
            }],
            details: None,
            spend: None,
        };
        let w = fullest_window(&usage).unwrap();
        assert_eq!(w.kind, WindowKind::Weekly);
        assert_eq!(w.used_percent, 40.0);
    }

    #[test]
    fn grupo_do_antigravity_segue_a_familia_do_modelo() {
        let usage = agy();
        let name = |m: Option<&str>| agy_group(&usage, m).and_then(|g| g.name.clone());
        assert_eq!(name(Some("gemini-4-hydrogen")).as_deref(), Some("Gemini"));
        assert_eq!(
            name(Some("claude-sonnet-5-5")).as_deref(),
            Some("Claude/GPT")
        );
        assert_eq!(name(Some("gpt-6")).as_deref(), Some("Claude/GPT"));
        // Sem modelo: o grupo com a janela mais cheia (na fixture, Claude/GPT com 80% na semana).
        assert_eq!(name(None).as_deref(), Some("Claude/GPT"));
    }

    #[test]
    fn linhas_com_claude_ativo() {
        let (c, a) = (claude(), agy());
        let rows = sidebar_quota_rows(
            Provider::Claude,
            None,
            UsageView::Ready(&c),
            UsageView::Ready(&a),
            UsageView::Failed,
            Language::PtBr,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter()
                .map(|r| (r.provider, r.label, r.other))
                .collect::<Vec<_>>(),
            vec![
                (Provider::Claude, "Sessão", false),
                (Provider::Claude, "Semana", false),
                (Provider::Antigravity, "Semana", true),
            ]
        );
        // A mais cheia do Antigravity na fixture: semanal do Claude/GPT (80% restante).
        assert!((rows[2].window.unwrap().used_percent - 20.0).abs() < 1.0);
    }

    #[test]
    fn linhas_com_antigravity_ativo_e_janela_nao_iniciada() {
        let (c, a) = (claude(), agy());
        let rows = sidebar_quota_rows(
            Provider::Antigravity,
            Some("claude-sonnet-5-5"),
            UsageView::Ready(&c),
            UsageView::Ready(&a),
            UsageView::Failed,
            Language::PtBr,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].provider, Provider::Antigravity);
        assert_eq!(rows[0].label, "Sessão");
        // A sessão do Claude/GPT na fixture não começou (reset em 1970).
        assert!(rows[0].window.unwrap().not_started);
        assert_eq!(rows[1].label, "Semana");
        assert_eq!(rows[2].provider, Provider::Claude);
        assert!(rows[2].other);
    }

    #[test]
    fn linhas_com_codex_ativo() {
        let (c, a) = (claude(), agy());
        let codex = crate::sources::codex_usage::parse(include_str!(
            "../../tests/fixtures/usage/codex-ratelimits.json"
        ))
        .unwrap();
        let rows = sidebar_quota_rows(
            Provider::Codex,
            None,
            UsageView::Ready(&c),
            UsageView::Ready(&a),
            UsageView::Ready(&codex),
            Language::PtBr,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].provider, Provider::Codex);
        assert_eq!(rows[0].label, "Sessão");
        assert_eq!(rows[1].label, "Semana");
        assert!(rows[2].other);
    }

    #[test]
    fn dados_ausentes_viram_linha_de_espera() {
        let c = claude();
        let rows = sidebar_quota_rows(
            Provider::Antigravity,
            None,
            UsageView::Ready(&c),
            UsageView::Loading,
            UsageView::Failed,
            Language::PtBr,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].placeholder, Some("Lendo…"));
        assert!(!rows[0].other);
        assert!(rows[1].other);

        let rows = sidebar_quota_rows(
            Provider::Claude,
            None,
            UsageView::Failed,
            UsageView::Loading,
            UsageView::Failed,
            Language::PtBr,
        );
        assert_eq!(rows[0].placeholder, Some("Indisponível"));
        assert_eq!(rows[1].placeholder, Some("Lendo…"));
    }
}
