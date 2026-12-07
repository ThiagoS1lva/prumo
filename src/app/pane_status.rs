//! Faixa de status no pé da área de conversas: um chip por conversa aberta (em qualquer painel ou
//! aba) com o agente, o título e o estado. Clicar leva o foco até a conversa. Só aparece com
//! mais de uma conversa aberta e mais de um painel ou aba.

use eframe::egui;

use crate::ui::style;

use super::pane_tabs::{TabStatus, paint_check, truncated_galley};
use super::panes::Conversation;
use super::{Action, PrumoApp};

/// Altura da faixa e espaço entre ela e os painéis.
pub(super) const STRIP_HEIGHT: f32 = 40.0;
pub(super) const STRIP_GAP: f32 = 8.0;
const CHIP_HEIGHT: f32 = 26.0;
const CHIP_MIN_WIDTH: f32 = 96.0;
const CHIP_MAX_WIDTH: f32 = 300.0;

/// Uma conversa aberta, para a faixa.
struct Chip {
    conversation: Conversation,
    title: String,
    status: TabStatus,
    /// É a conversa à vista no painel em foco.
    current: bool,
}

/// Como o estado aparece no chip (texto e cor); `None` quando nada está acontecendo.
fn state_label(status: TabStatus) -> Option<(String, egui::Color32)> {
    match status {
        TabStatus::Idle => None,
        TabStatus::Running => Some(("Rodando".into(), style::TEXT_SECONDARY)),
        TabStatus::Awaiting(1) => Some(("Aguardando você".into(), style::AMBER)),
        TabStatus::Awaiting(n) => Some((format!("Aguardando você ({n})"), style::AMBER)),
        TabStatus::Error => Some(("Erro".into(), style::RED)),
        TabStatus::Done => Some(("Concluído".into(), style::GREEN)),
    }
}

/// Resumo à direita: só as contagens que não são zero, cada uma na cor do estado.
fn summary_job(chips: &[Chip]) -> egui::text::LayoutJob {
    let count = |f: fn(&TabStatus) -> bool| chips.iter().filter(|c| f(&c.status)).count();
    let parts = [
        (
            count(|s| matches!(s, TabStatus::Awaiting(_))),
            "aguardando",
            style::AMBER,
        ),
        (
            count(|s| matches!(s, TabStatus::Running)),
            "rodando",
            style::TEXT_SECONDARY,
        ),
        (count(|s| matches!(s, TabStatus::Error)), "erro", style::RED),
        (
            count(|s| matches!(s, TabStatus::Done)),
            "concluído",
            style::GREEN,
        ),
    ];
    let mut job = egui::text::LayoutJob::default();
    let font = egui::FontId::proportional(11.5);
    let mut first = true;
    for (n, word, color) in parts {
        if n == 0 {
            continue;
        }
        if !first {
            job.append(
                " · ",
                0.0,
                egui::TextFormat::simple(font.clone(), style::TEXT_MUTED),
            );
        }
        first = false;
        job.append(
            &format!("{n} {word}"),
            0.0,
            egui::TextFormat::simple(font.clone(), color),
        );
    }
    if first {
        job.append(
            "nada em andamento",
            0.0,
            egui::TextFormat::simple(font, style::TEXT_MUTED),
        );
    }
    job
}

impl PrumoApp {
    /// A faixa vale com 2+ conversas abertas e mais de um painel ou aba.
    pub(super) fn shows_status_strip(&self) -> bool {
        self.workspace.needs_chrome()
            && self.workspace.open_conversations().iter().flatten().count() >= 2
    }

    /// Uma conversa por chip, na ordem dos painéis e das abas (a ordem não muda com o estado,
    /// para o chip não fugir de baixo do mouse).
    fn status_chips(&self) -> Vec<Chip> {
        let focused = self.workspace.focused_index();
        let mut chips = Vec::new();
        for (idx, pane) in self.workspace.panes().iter().enumerate() {
            for k in 0..pane.tab_count() {
                let Some(conversation) = pane.tab_conversation(k) else {
                    continue;
                };
                chips.push(Chip {
                    title: self.conversation_title(&conversation.1),
                    status: self.tab_status(&conversation.1),
                    current: idx == focused && k == pane.active_tab(),
                    conversation: conversation.clone(),
                });
            }
        }
        chips
    }

    /// Desenha a faixa em `rect`; clicar num chip pede para levar a conversa à vista.
    pub(super) fn status_strip(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let chips = self.status_chips();
        let painter = ui.painter_at(rect);
        let base = ui.scope_id().with("faixa_status");
        painter.rect_filled(rect, 10, style::BG_PANEL);
        painter.rect_stroke(
            rect,
            10,
            egui::Stroke::new(1.0, style::BORDER_STRONG),
            egui::StrokeKind::Inside,
        );
        let mid = rect.center().y;

        let label = painter.layout_no_wrap(
            "AGENTES".into(),
            egui::FontId::proportional(11.0),
            style::TEXT_MUTED,
        );
        let mut left = rect.left() + 12.0;
        painter.galley(
            egui::pos2(left, mid - label.size().y / 2.0),
            label.clone(),
            style::TEXT_MUTED,
        );
        left += label.size().x + 12.0;

        let summary = painter.layout_job(summary_job(&chips));
        let summary_left = rect.right() - 12.0 - summary.size().x;
        painter.galley(
            egui::pos2(summary_left, mid - summary.size().y / 2.0),
            summary,
            style::TEXT_MUTED,
        );
        let right = summary_left - 12.0;

        let gap = 6.0;
        let n = chips.len().max(1) as f32;
        let width = ((right - left - gap * (n - 1.0)) / n).clamp(CHIP_MIN_WIDTH, CHIP_MAX_WIDTH);
        let mut x = left;
        for (i, chip) in chips.iter().enumerate() {
            let chip_rect = egui::Rect::from_min_size(
                egui::pos2(x, mid - CHIP_HEIGHT / 2.0),
                egui::vec2(width.min(right - x), CHIP_HEIGHT),
            );
            x += width + gap;
            if chip_rect.width() < CHIP_MIN_WIDTH * 0.6 {
                break;
            }
            if draw_chip(ui, &painter, base.with(("chip", i)), chip_rect, chip) {
                self.actions.push(Action::RevealConversation(
                    chip.conversation.0,
                    chip.conversation.1.clone(),
                ));
            }
        }
    }
}

/// Um chip: ponto do agente, título (cortado se preciso) e o estado. Devolve se foi clicado.
fn draw_chip(
    ui: &egui::Ui,
    painter: &egui::Painter,
    id: egui::Id,
    rect: egui::Rect,
    chip: &Chip,
) -> bool {
    let resp = ui
        .interact(rect, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let state = state_label(chip.status);
    let awaiting = matches!(chip.status, TabStatus::Awaiting(_));
    let (fill, stroke) = if chip.current {
        (style::BG_SURFACE, style::PRUMO.gamma_multiply(0.55))
    } else if awaiting {
        (
            style::AMBER.gamma_multiply(0.1),
            style::AMBER.gamma_multiply(0.55),
        )
    } else {
        (style::BG_SURFACE, style::BORDER_STRONG)
    };
    let fill = if resp.hovered() && !awaiting && !chip.current {
        style::BG_HOVER
    } else {
        fill
    };
    painter.rect_filled(rect, 13, fill);
    painter.rect_stroke(
        rect,
        13,
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    let mid = rect.center().y;
    painter.circle_filled(
        egui::pos2(rect.left() + 14.0, mid),
        4.5,
        style::accent_of(chip.conversation.0),
    );

    // O estado fica à direita, separado do título por um traço.
    let mut right = rect.right() - 10.0;
    if let Some((text, color)) = &state {
        let galley = painter.layout_no_wrap(text.clone(), egui::FontId::proportional(11.5), *color);
        right -= galley.size().x;
        let text_pos = egui::pos2(right, mid - galley.size().y / 2.0);
        painter.galley(text_pos, galley, *color);
        right -= 6.0;
        match chip.status {
            TabStatus::Running => {
                let t = ui.input(|i| i.time) as f32;
                let alpha = 0.35 + 0.65 * (0.5 + 0.5 * (t * 4.5).sin());
                painter.circle_filled(
                    egui::pos2(right - 4.0, mid),
                    3.5,
                    style::PRUMO.gamma_multiply(alpha),
                );
                ui.ctx().request_repaint();
                right -= 12.0;
            }
            TabStatus::Error => {
                painter.circle_filled(egui::pos2(right - 4.0, mid), 3.5, style::RED);
                right -= 12.0;
            }
            TabStatus::Done => {
                paint_check(painter, egui::pos2(right - 5.0, mid), style::GREEN);
                right -= 13.0;
            }
            _ => {}
        }
        right -= 4.0;
        painter.vline(
            right,
            egui::Rangef::new(mid - 7.0, mid + 7.0),
            (1.0, style::BORDER_STRONG),
        );
        right -= 8.0;
    }
    let title = truncated_galley(
        painter,
        &chip.title,
        12.5,
        if chip.current || awaiting {
            style::TEXT_PRIMARY
        } else {
            style::TEXT_SECONDARY
        },
        (right - (rect.left() + 26.0)).max(10.0),
    );
    painter.galley(
        egui::pos2(rect.left() + 26.0, mid - title.size().y / 2.0),
        title,
        style::TEXT_PRIMARY,
    );
    let hover = match &state {
        Some((text, _)) => format!("{} · {text}", chip.title),
        None => chip.title.clone(),
    };
    resp.on_hover_text(hover).clicked()
}
