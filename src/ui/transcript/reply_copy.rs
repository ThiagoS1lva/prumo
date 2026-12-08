//! Cópia de um turno em Markdown, a partir dos itens antes dos filtros de exibição.

use std::time::Duration;

use eframe::egui;

use crate::i18n::{Language, chat};
use crate::sources::claude_transcript::Item;
use crate::ui::{style, widgets::SolarIcon};

const FEEDBACK: Duration = Duration::from_secs(2);

pub(super) struct CopyReply<'a> {
    pub visible_index: usize,
    pub turn_start: usize,
    pub items: &'a [Item],
}

impl CopyReply<'_> {
    pub(super) fn markdown(&self) -> String {
        let mut markdown = String::new();
        for item in self.items {
            if let Item::Assistant { text } = item
                && !text.trim().is_empty()
            {
                if !markdown.is_empty() {
                    markdown.push_str("\n\n");
                }
                markdown.push_str(text);
            }
        }
        markdown
    }
}

#[derive(Default)]
pub(super) struct CopyFeedback {
    copied: Option<(usize, f64)>,
}

impl CopyFeedback {
    pub(super) fn button(&mut self, ui: &mut egui::Ui, reply: &CopyReply<'_>, lang: Language) {
        let now = ui.input(|input| input.time);
        let copied = self
            .copied
            .is_some_and(|(turn, until)| turn == reply.turn_start && now < until);
        let icon = if copied {
            SolarIcon::Check
        } else {
            SolarIcon::Copy
        };
        let label = chat::copy_reply(lang, copied);
        let response = style::icon_button_small(ui, icon, label);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect,
                5,
                egui::Stroke::new(1.0, style::TEXT_SECONDARY),
                egui::StrokeKind::Inside,
            );
        }
        if response.clicked() {
            ui.ctx().copy_text(reply.markdown());
            self.copied = Some((reply.turn_start, now + FEEDBACK.as_secs_f64()));
            ui.ctx().request_repaint();
        } else if copied && let Some((_, until)) = self.copied {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(until - now));
        }
    }
}
