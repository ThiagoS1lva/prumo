//! Compositor do chat: texto, seletores de modelo, esforço e modo, barra de contexto e
//! Enviar/Parar. Enter envia, Shift+Enter quebra a linha, Esc interrompe.

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, RichText};

use crate::app::{Action, PrumoApp};
use crate::chat::session::SelectOption;
use crate::chat::{self, EFFORTS, MODELS, MODES};
use crate::model::Provider;
use crate::ui::style;

impl PrumoApp {
    pub(crate) fn composer(&mut self, ui: &mut egui::Ui, id: &str) {
        let (provider, model, effort, mode, running, context, outside, models, efforts) =
            match self.chats.get(id) {
                Some(c) => (
                    c.provider,
                    c.model.clone(),
                    c.effort.clone(),
                    c.mode.clone(),
                    c.running,
                    c.context,
                    c.changed_outside,
                    c.available_models(),
                    c.available_efforts(),
                ),
                None => (
                    Provider::Claude,
                    self.config.model.clone(),
                    self.config.effort.clone(),
                    self.config.permission_mode.clone(),
                    false,
                    None,
                    false,
                    MODELS
                        .iter()
                        .map(|(v, l)| SelectOption {
                            value: v.map(str::to_string),
                            label: (*l).to_string(),
                        })
                        .collect(),
                    EFFORTS
                        .iter()
                        .map(|(v, l)| SelectOption {
                            value: v.map(str::to_string),
                            label: (*l).to_string(),
                        })
                        .collect(),
                ),
            };
        if outside {
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, style::AMBER))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Conversa alterada fora do Prumo (no terminal?).")
                                .color(style::AMBER),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button("Ignorar")
                                .on_hover_text("Continuar daqui sem as mensagens de fora")
                                .clicked()
                            {
                                self.actions.push(Action::IgnoreOutsideChange(id.into()));
                            }
                            if ui
                                .button(RichText::new("Recarregar").strong())
                                .on_hover_text("Reler a conversa do arquivo e reabrir o chat")
                                .clicked()
                            {
                                self.actions.push(Action::ReloadChat(id.into()));
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
        let draft = match self.chats.get_mut(id) {
            Some(c) => &mut c.draft,
            None => &mut self.draft,
        };

        let hint = if running {
            "Mensagem para depois deste turno (vai para a fila)".to_string()
        } else {
            format!(
                "Mensagem para o {} (Enter envia, Shift+Enter quebra a linha)",
                provider.label()
            )
        };
        let edit = egui::TextEdit::multiline(draft)
            .id_salt(("compositor", id))
            .hint_text(hint)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
        let resp = ui.add(edit);
        // Com a conversa alterada por fora, enviar espera Recarregar ou Ignorar.
        let has_text = !draft.trim().is_empty() && !outside;
        let (enter, esc) = ui.input(|i| {
            (
                i.key_pressed(Key::Enter) && !i.modifiers.shift,
                i.key_pressed(Key::Escape),
            )
        });
        if resp.has_focus() && enter && has_text {
            self.actions.push(Action::SendChat(id.into()));
        }
        // Esc interrompe quando o foco está no compositor ou em lugar nenhum.
        let focus_elsewhere = ui.memory(|m| m.focused().is_some()) && !resp.has_focus();
        if esc && running && !focus_elsewhere {
            self.actions.push(Action::Interrupt(id.into()));
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let mut new_model = model.clone();
            let model_text = models
                .iter()
                .find(|o| o.value == model)
                .map(|o| o.label.as_str())
                .unwrap_or_else(|| chat::model_label(model.as_deref()));
            egui::ComboBox::from_id_salt(("modelo", id))
                .selected_text(model_text)
                .show_ui(ui, |ui| {
                    for opt in &models {
                        ui.selectable_value(&mut new_model, opt.value.clone(), &opt.label);
                    }
                });
            let mut new_effort = effort.clone();
            let effort_text = efforts
                .iter()
                .find(|o| o.value == effort)
                .map(|o| o.label.as_str())
                .unwrap_or_else(|| chat::effort_label(effort.as_deref()));
            egui::ComboBox::from_id_salt(("esforco", id))
                .selected_text(format!("Esforço: {effort_text}"))
                .show_ui(ui, |ui| {
                    for opt in &efforts {
                        ui.selectable_value(&mut new_effort, opt.value.clone(), &opt.label);
                    }
                });
            if new_model != model || new_effort != effort {
                self.actions
                    .push(Action::SetChatModelEffort(id.into(), new_model, new_effort));
            }
            let mut new_mode = mode.clone();
            egui::ComboBox::from_id_salt(("modo", id))
                .selected_text(chat::mode_label(&mode))
                .show_ui(ui, |ui| {
                    for (value, label) in MODES {
                        ui.selectable_value(&mut new_mode, value.to_string(), label);
                    }
                });
            if new_mode != mode {
                self.actions.push(Action::SetChatMode(id.into(), new_mode));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if running
                    && ui
                        .button(RichText::new("Parar").color(style::RED))
                        .on_hover_text("Interromper o turno (Esc)")
                        .clicked()
                {
                    self.actions.push(Action::Interrupt(id.into()));
                }
                let label = if running { "Pôr na fila" } else { "Enviar" };
                if ui
                    .add_enabled(has_text, egui::Button::new(RichText::new(label).strong()))
                    .clicked()
                {
                    self.actions.push(Action::SendChat(id.into()));
                }
                if let Some((used, max)) = context {
                    context_bar(ui, used, max);
                }
            });
        });
    }
}

/// Barrinha de uso da janela de contexto; âmbar acima de 80%.
fn context_bar(ui: &mut egui::Ui, used: u64, max: u64) {
    let fraction = if max == 0 {
        0.0
    } else {
        (used as f32 / max as f32).clamp(0.0, 1.0)
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(70.0, 6.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, ui.visuals().widgets.inactive.bg_fill);
    let mut fill = rect;
    fill.set_width(rect.width() * fraction);
    let color = if fraction > 0.8 {
        style::AMBER
    } else {
        ui.visuals().weak_text_color()
    };
    painter.rect_filled(fill, 3.0, color);
    resp.on_hover_text(format!(
        "Contexto: {} de {} tokens ({:.0}%)",
        thousands(used),
        thousands(max),
        fraction * 100.0
    ));
    ui.label(RichText::new("Contexto").weak().small());
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn separa_milhares() {
        assert_eq!(super::thousands(44_685), "44.685");
        assert_eq!(super::thousands(1_000_000), "1.000.000");
        assert_eq!(super::thousands(12), "12");
    }
}
