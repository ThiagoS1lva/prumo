//! Busca dentro do arquivo aberto na visualização de código.

use std::ops::Range;

use eframe::egui;
use regex::RegexBuilder;

use super::code::Jump;
use crate::i18n::Language;
use crate::ui::{style, widgets::SolarIcon};

const MAX_MATCHES: usize = 5000;

#[derive(Default)]
pub struct Find {
    query: String,
    pub matches: Vec<Range<u32>>,
    current: usize,
}

impl Find {
    pub fn current(&self) -> Option<usize> {
        (!self.matches.is_empty()).then_some(self.current)
    }

    /// Refaz a busca (texto digitado ou arquivo recarregado), sem diferenciar maiúsculas.
    pub fn search(&mut self, text: &str) {
        self.matches.clear();
        if !self.query.is_empty()
            && let Ok(re) = RegexBuilder::new(&regex::escape(&self.query))
                .case_insensitive(true)
                .build()
        {
            self.matches.extend(
                re.find_iter(text)
                    .take(MAX_MATCHES)
                    .map(|m| m.start() as u32..m.end() as u32),
            );
        }
        self.current = self.current.min(self.matches.len().saturating_sub(1));
    }

    fn step(&mut self, back: bool) {
        let n = self.matches.len();
        if n > 0 {
            self.current = (self.current + if back { n - 1 } else { 1 }) % n;
        }
    }

    fn jump(&self) -> Option<Jump> {
        self.matches.get(self.current).map(|m| Jump::Byte(m.start))
    }

    fn count(&self) -> String {
        match self.matches.len() {
            0 => "0/0".into(),
            MAX_MATCHES => format!("{}/{MAX_MATCHES}+", self.current + 1),
            n => format!("{}/{n}", self.current + 1),
        }
    }

    /// Campo "Buscar no arquivo", contagem e setas. Enter avança, Shift+Enter volta e Esc limpa.
    pub fn show(&mut self, ui: &mut egui::Ui, text: &str, lang: Language) -> Option<Jump> {
        let id = ui.make_persistent_id("busca_no_arquivo");
        // O egui tira o foco no começo do quadro do Esc: vale o foco do quadro anterior. O Esc é
        // sempre consumido aqui, senão chegaria à conversa e interromperia o turno.
        let focus_id = id.with("foco");
        let had_focus = ui.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
        let esc =
            had_focus && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let clear = esc && !self.query.is_empty();
        if clear {
            self.query.clear();
            self.search(text);
        }
        let mut jump = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let buttons = if self.query.is_empty() { 0.0 } else { 130.0 };
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .id(id)
                    .hint_text(lang.t("Buscar no arquivo", "Find in file"))
                    .desired_width((ui.available_width() - buttons).max(60.0)),
            );
            if field.changed() {
                self.current = 0;
                self.search(text);
                jump = self.jump();
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if enter {
                self.step(ui.input(|i| i.modifiers.shift));
                jump = self.jump();
            }
            if enter || clear {
                field.request_focus();
            }
            let focused = enter || clear || field.has_focus();
            ui.data_mut(|d| d.insert_temp(focus_id, focused));
            if self.query.is_empty() {
                return;
            }
            ui.label(
                egui::RichText::new(self.count())
                    .size(11.0)
                    .color(style::TEXT_MUTED),
            );
            for (icon, tip, back) in [
                (SolarIcon::ArrowUp, lang.t("Anterior", "Previous"), true),
                (SolarIcon::ArrowDown, lang.t("Próximo", "Next"), false),
            ] {
                if style::icon_button_small(ui, icon, tip).clicked() {
                    self.step(back);
                    jump = self.jump();
                }
            }
        });
        jump
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busca_ignora_maiusculas_e_da_a_volta() {
        let text = "SELECT a;\nselect 'AÇÃO';\nSelect (1);";
        let mut find = Find {
            query: "select".into(),
            ..Default::default()
        };
        find.search(text);
        assert_eq!(find.matches, vec![0..6, 10..16, 27..33]);
        find.step(true);
        assert_eq!(
            (find.current(), find.count().as_str()),
            (Some(2), "3/3"),
            "voltar do primeiro vai para o último"
        );
        find.step(false);
        assert_eq!(find.current(), Some(0));

        // Texto comum, não expressão regular; e o arquivo que encolheu não deixa índice solto.
        find.query = "(1)".into();
        find.search(text);
        assert_eq!(find.matches.len(), 1);
        find.query = "ação".into();
        find.search(text);
        assert_eq!(find.matches.len(), 1);
        find.search("");
        assert_eq!((find.current(), find.count().as_str()), (None, "0/0"));
    }
}
