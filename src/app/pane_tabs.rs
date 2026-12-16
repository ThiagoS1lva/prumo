//! Faixa de cabeçalho de cada painel: abas das conversas, botão de nova aba, aviso de mesma pasta
//! e botão de fechar o painel. A própria faixa é a alça de arrastar o painel (etapa 7).

use eframe::egui;

use crate::model::Provider;
use crate::ui::{style, widgets};

use super::PrumoApp;
use super::panes::PaneDrag;

/// Altura da faixa no alto de cada painel.
pub(super) const PANE_BAR_HEIGHT: f32 = 30.0;
const TAB_HEIGHT: f32 = 27.0;
const TAB_MIN_WIDTH: f32 = 60.0;
const TAB_MAX_WIDTH: f32 = 190.0;
const GRIP_WIDTH: f32 = 26.0;

/// O que a aba mostra além do título.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabStatus {
    Idle,
    /// O agente está trabalhando.
    Running,
    /// Há pedidos de aprovação ou perguntas esperando o usuário (quantos).
    Awaiting(usize),
    Error,
    /// Terminou um turno que o usuário ainda não viu.
    Done,
}

/// Dados de uma aba para desenhar a faixa.
pub(super) struct TabInfo {
    pub title: String,
    /// `None` numa aba vazia (tela de nova conversa).
    pub provider: Option<Provider>,
    pub status: TabStatus,
}

/// O que o usuário fez na faixa neste quadro.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum BarEvent {
    None,
    ClosePane,
    Activate(usize),
    CloseTab(usize),
    NewTab,
}

impl PrumoApp {
    /// Título da conversa aberta, sem o bloco interno da orquestração.
    pub(crate) fn live_chat_title(&self, id: &str) -> Option<String> {
        self.chats
            .get(id)
            .and_then(|c| crate::orchestration::teams::clean_title(c.title.as_ref()))
    }

    pub(super) fn conversation_title(&self, id: &str) -> String {
        self.live_chat_title(id)
            .or_else(|| {
                self.threads
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.title.clone())
            })
            .unwrap_or_else(|| self.config.language.t("Conversa", "Conversation").into())
    }

    /// Estado do agente da conversa: o que mais pede a atenção do usuário vence.
    pub(super) fn tab_status(&self, id: &str) -> TabStatus {
        let Some(chat) = self.chats.get(id) else {
            return TabStatus::Idle;
        };
        if !chat.approvals.is_empty() {
            TabStatus::Awaiting(chat.approvals.len())
        } else if chat.error.is_some() {
            TabStatus::Error
        } else if chat.running {
            TabStatus::Running
        } else if chat.unseen {
            TabStatus::Done
        } else {
            TabStatus::Idle
        }
    }

    /// As abas do painel `idx`, na ordem da faixa.
    pub(super) fn tab_infos(&self, idx: usize) -> Vec<TabInfo> {
        let pane = &self.workspace.panes()[idx];
        (0..pane.tab_count())
            .map(|k| match pane.tab_conversation(k) {
                Some((provider, id)) => TabInfo {
                    title: self.conversation_title(id),
                    provider: Some(*provider),
                    status: self.tab_status(id),
                },
                None => TabInfo {
                    title: crate::i18n::common::new_conversation(self.config.language).into(),
                    provider: None,
                    status: TabStatus::Idle,
                },
            })
            .collect()
    }

    /// Pede para fechar a aba. Com a conversa rodando, pergunta antes (o agente não para, mas o
    /// usuário deixa de vê-lo). Na última aba do painel, fecha o painel.
    pub(super) fn request_close_tab(&mut self, pane: usize, tab: usize) {
        let running = self
            .workspace
            .panes()
            .get(pane)
            .and_then(|p| p.tab_conversation(tab))
            .is_some_and(|(_, id)| self.chats.get(id).is_some_and(|c| c.running));
        if running {
            self.tab_close_confirm = Some((pane, tab));
        } else {
            self.close_tab_now(pane, tab);
        }
    }

    fn close_tab_now(&mut self, pane: usize, tab: usize) {
        if self.workspace.close_tab(pane, tab) {
            self.md_viewer.close();
        }
    }

    /// Confirmação de fechar uma aba cuja conversa está rodando.
    pub(super) fn tab_close_dialog(&mut self, ctx: &egui::Context) {
        let Some((pane, tab)) = self.tab_close_confirm else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let lang = self.config.language;
        let dialog = egui::Modal::new(egui::Id::unique("fechar_aba")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(lang.t("Fechar a aba?", "Close the tab?"));
            ui.add_space(8.0);
            ui.label(lang.t(
                "Esta conversa está rodando. Fechar a aba não encerra o agente: ele continua \
                 em segundo plano e a conversa segue na barra lateral.",
                "This conversation is running. Closing the tab does not stop the agent: it \
                 keeps working in the background and the conversation stays in the sidebar.",
            ));
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::danger_button(ui, lang.t("Fechar aba", "Close tab")).clicked() {
                    confirm = true;
                }
                if style::ghost_button(
                    ui,
                    egui::RichText::new(crate::i18n::common::cancel(lang))
                        .color(style::TEXT_SECONDARY),
                )
                .clicked()
                {
                    cancel = true;
                }
            });
        });
        if confirm {
            self.tab_close_confirm = None;
            self.close_tab_now(pane, tab);
        } else if cancel || dialog.should_close() {
            self.tab_close_confirm = None;
        }
    }
}

/// Desenha a faixa do painel `idx` em `bar` e devolve o que o usuário fez nela. Arrastar a faixa
/// (fora das abas e dos botões) move o painel.
pub(super) fn pane_bar(
    ui: &mut egui::Ui,
    lang: crate::i18n::Language,
    bar: egui::Rect,
    idx: usize,
    tabs: &[TabInfo],
    active: usize,
    shared_folder: bool,
) -> BarEvent {
    let base = ui.scope_id().with("faixa");
    let mut event = BarEvent::None;
    // Registrada antes das abas e dos botões, para eles ficarem por cima dela.
    let grip = ui
        .interact(bar, base.with("arrastar"), egui::Sense::drag())
        .on_hover_cursor(egui::CursorIcon::Grab);
    grip.dnd_set_drag_payload(PaneDrag {
        from: idx,
        title: tabs
            .get(active)
            .map(|t| t.title.clone())
            .unwrap_or_default(),
    });
    let painter = ui.painter_at(bar);
    painter.rect_filled(
        bar,
        egui::CornerRadius {
            nw: 8,
            ne: 8,
            sw: 0,
            se: 0,
        },
        style::BG_BASE,
    );
    painter.hline(bar.x_range(), bar.bottom() - 0.5, (1.0, style::BORDER));
    for row in 0..3 {
        for col in 0..2 {
            painter.circle_filled(
                egui::pos2(
                    bar.left() + 10.0 + col as f32 * 5.0,
                    bar.center().y - 5.0 + row as f32 * 5.0,
                ),
                1.2,
                style::TEXT_MUTED,
            );
        }
    }

    // Fechar o painel, no canto direito; o aviso de mesma pasta fica à esquerda dele.
    let close_rect = egui::Rect::from_center_size(
        egui::pos2(bar.right() - 16.0, bar.center().y),
        egui::vec2(22.0, 22.0),
    );
    let close = ui
        .scope_builder(egui::UiBuilder::new().max_rect(close_rect), |ui| {
            style::icon_button_small(
                ui,
                widgets::SolarIcon::Close,
                lang.t("Fechar painel", "Close pane"),
            )
        })
        .inner
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if close.clicked() {
        event = BarEvent::ClosePane;
    }
    let mut right = close_rect.left() - 4.0;
    if shared_folder {
        let dot = egui::Rect::from_center_size(
            egui::pos2(right - 6.0, bar.center().y),
            egui::vec2(12.0, 12.0),
        );
        painter.circle_filled(dot.center(), 3.5, style::AMBER);
        ui.interact(dot, base.with("mesma_pasta"), egui::Sense::hover())
            .on_hover_text(lang.t(
                "Os dois agentes trabalham na mesma pasta e podem editar os mesmos arquivos.",
                "Both agents work in the same folder and may edit the same files.",
            ));
        right = dot.left() - 4.0;
    }

    // Abas, e logo depois delas o botão de nova aba.
    let left = bar.left() + GRIP_WIDTH;
    let plus_width = 24.0;
    let room = (right - left - plus_width).max(TAB_MIN_WIDTH);
    let tab_width = (room / tabs.len().max(1) as f32).clamp(TAB_MIN_WIDTH, TAB_MAX_WIDTH);
    let tabs_painter = ui.painter_at(egui::Rect::from_min_max(
        egui::pos2(left, bar.top()),
        egui::pos2(right, bar.bottom()),
    ));
    let mut x = left;
    for (k, info) in tabs.iter().enumerate() {
        let is_active = k == active;
        let height = if is_active {
            TAB_HEIGHT + 1.0
        } else {
            TAB_HEIGHT
        };
        let mut rect = egui::Rect::from_min_size(
            egui::pos2(x, bar.bottom() - height),
            egui::vec2(tab_width, height),
        );
        x += tab_width + 2.0;
        // Uma aba que passa da área dos botões é cortada, para não roubar o clique deles.
        rect.max.x = rect.max.x.min(right);
        if rect.width() < 30.0 {
            break;
        }
        let tab_event = draw_tab(
            ui,
            lang,
            &tabs_painter,
            base.with(("aba", k)),
            (rect, info),
            is_active,
            tabs.len() > 1,
        );
        if event == BarEvent::None {
            event = match tab_event {
                TabEvent::None => BarEvent::None,
                TabEvent::Activate => BarEvent::Activate(k),
                TabEvent::Close => BarEvent::CloseTab(k),
            };
        }
    }
    let plus = egui::Rect::from_center_size(
        egui::pos2((x + 12.0).min(right - 12.0), bar.center().y),
        egui::vec2(22.0, 22.0),
    );
    let plus_resp = ui
        .interact(plus, base.with("nova_aba"), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(lang.t("Nova conversa em uma aba", "New conversation in a tab"));
    if plus_resp.hovered() {
        painter.rect_filled(plus, 6, style::BG_HOVER);
    }
    painter.text(
        plus.center(),
        egui::Align2::CENTER_CENTER,
        "+",
        egui::FontId::proportional(16.0),
        style::TEXT_SECONDARY,
    );
    if plus_resp.clicked() && event == BarEvent::None {
        event = BarEvent::NewTab;
    }
    event
}

/// Texto de uma linha só, cortado com "…" quando passa de `max_width`.
pub(super) fn truncated_galley(
    painter: &egui::Painter,
    text: &str,
    size: f32,
    color: egui::Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// Um "✓" desenhado à mão (a fonte padrão do egui não tem o glifo).
pub(super) fn paint_check(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.6, color);
    let a = center + egui::vec2(-3.5, 0.5);
    let b = center + egui::vec2(-1.0, 3.0);
    let c = center + egui::vec2(3.5, -3.0);
    painter.line_segment([a, b], stroke);
    painter.line_segment([b, c], stroke);
}

enum TabEvent {
    None,
    Activate,
    Close,
}

/// Uma aba: ponto na cor do agente, título, estado e botão de fechar.
fn draw_tab(
    ui: &egui::Ui,
    lang: crate::i18n::Language,
    painter: &egui::Painter,
    id: egui::Id,
    (rect, info): (egui::Rect, &TabInfo),
    active: bool,
    closable: bool,
) -> TabEvent {
    let resp = ui
        .interact(rect, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let corner = egui::CornerRadius {
        nw: 7,
        ne: 7,
        sw: 0,
        se: 0,
    };
    let color = info.provider.map(style::accent_of);
    if active {
        painter.rect_filled(rect, corner, style::BG_PANEL);
        painter.rect_stroke(
            rect,
            corner,
            egui::Stroke::new(1.0, style::BORDER),
            egui::StrokeKind::Inside,
        );
        // O fundo da aba cobre o traço da base da faixa: a aba se funde com o painel.
        painter.hline(
            rect.x_range().shrink(1.0),
            rect.bottom() - 0.5,
            (1.5, style::BG_PANEL),
        );
        let line = egui::Rect::from_min_size(
            rect.min + egui::vec2(8.0, 0.0),
            egui::vec2(rect.width() - 16.0, 2.0),
        );
        painter.rect_filled(line, 1, color.unwrap_or(style::TEXT_MUTED));
    } else if resp.hovered() {
        painter.rect_filled(rect, corner, style::BG_HOVER);
    }

    let mid = rect.center().y + 1.0;
    let dot = egui::pos2(rect.left() + 12.0, mid);
    match color {
        Some(c) => {
            painter.circle_filled(dot, 4.5, c);
        }
        None => {
            painter.circle_stroke(dot, 4.0, (1.2, style::TEXT_MUTED));
        }
    }

    // Do fim para o começo: fechar, estado e o que sobra é o título.
    let mut right = rect.right() - 6.0;
    let mut close_resp = None;
    if closable {
        let x = egui::Rect::from_center_size(egui::pos2(right - 8.0, mid), egui::vec2(16.0, 16.0));
        let r = ui
            .interact(x, id.with("fechar"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(lang.t("Fechar aba", "Close tab"));
        if active || resp.hovered() || r.hovered() {
            if r.hovered() {
                painter.rect_filled(x, 4, style::BG_ACTIVE);
            }
            painter.text(
                x.center(),
                egui::Align2::CENTER_CENTER,
                "×",
                egui::FontId::proportional(14.0),
                if r.hovered() {
                    style::TEXT_PRIMARY
                } else {
                    style::TEXT_MUTED
                },
            );
        }
        close_resp = Some(r);
        right = x.left() - 4.0;
    }
    match info.status {
        TabStatus::Idle => {}
        TabStatus::Running => {
            let t = ui.input(|i| i.time) as f32;
            let alpha = 0.35 + 0.65 * (0.5 + 0.5 * (t * 4.5).sin());
            painter.circle_filled(
                egui::pos2(right - 5.0, mid),
                3.5,
                style::PRUMO.gamma_multiply(alpha),
            );
            ui.ctx().request_repaint();
            right -= 14.0;
        }
        TabStatus::Awaiting(n) => {
            let badge =
                egui::Rect::from_center_size(egui::pos2(right - 7.0, mid), egui::vec2(14.0, 14.0));
            painter.rect_filled(badge, 7, style::AMBER);
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                n.min(9).to_string(),
                egui::FontId::proportional(10.0),
                egui::Color32::from_rgb(0x1A, 0x12, 0x00),
            );
            right -= 18.0;
        }
        TabStatus::Error => {
            painter.circle_filled(egui::pos2(right - 5.0, mid), 3.5, style::RED);
            right -= 14.0;
        }
        TabStatus::Done => {
            paint_check(painter, egui::pos2(right - 6.0, mid), style::GREEN);
            right -= 15.0;
        }
    }
    let text_left = rect.left() + 24.0;
    let max_width = (right - text_left).max(10.0);
    let galley = truncated_galley(
        painter,
        &info.title,
        12.5,
        if active {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_SECONDARY
        },
        max_width,
    );
    painter.galley(
        egui::pos2(text_left, mid - galley.size().y / 2.0),
        galley,
        style::TEXT_PRIMARY,
    );

    if close_resp.is_some_and(|r| r.clicked()) || resp.middle_clicked() {
        TabEvent::Close
    } else if resp.clicked() {
        TabEvent::Activate
    } else {
        TabEvent::None
    }
}
