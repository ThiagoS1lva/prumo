use super::{group, page_title, row_text};
use crate::app::{Action, PrumoApp};
use crate::i18n::settings as text;
use crate::sources::opencode_bin;
use eframe::egui::{self, Ui};
use std::path::PathBuf;

impl PrumoApp {
    pub(super) fn page_opencode(&mut self, ui: &mut Ui) {
        let lang = self.config.language;
        page_title(ui, "OpenCode", text::opencode_intro(lang));
        ui.add_space(16.0);
        let key = ui.scope_id().with("opencode_binary");
        let configured = self.config.opencode_binary.as_deref();
        let mut draft = ui
            .data_mut(|data| data.get_temp::<String>(key))
            .unwrap_or_else(|| {
                configured
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            });
        group(ui, None, |ui| {
            let response = if ui.available_width() < 420.0 {
                ui.label(text::opencode_path(lang));
                ui.add(egui::Label::new(text::opencode_hint(lang)).wrap());
                ui.add(egui::TextEdit::singleline(&mut draft).desired_width(f32::INFINITY))
            } else {
                row_text(
                    ui,
                    text::opencode_path(lang),
                    Some(text::opencode_hint(lang)),
                    &mut draft,
                )
            };
            if response.changed() {
                ui.data_mut(|data| data.insert_temp(key, draft.clone()));
            }
            let refresh = ui.button(text::opencode_check(lang)).clicked();
            let mut current = configured.map(PathBuf::from);
            if (response.lost_focus() || refresh)
                && ui.data(|data| data.get_temp::<String>(key).is_some())
            {
                current = (!draft.trim().is_empty()).then(|| PathBuf::from(draft.trim()));
                ui.data_mut(|data| data.remove::<String>(key));
                if current.as_deref() != configured {
                    self.actions
                        .push(Action::SetOpencodeBinary(current.clone()));
                }
            }
            let cache = key.with("found");
            let found = ui
                .data_mut(|data| data.get_temp::<(Option<PathBuf>, Option<PathBuf>)>(cache))
                .filter(|(path, _)| !refresh && path == &current)
                .map(|(_, found)| found)
                .unwrap_or_else(|| {
                    let found = opencode_bin::find(current.as_deref());
                    ui.data_mut(|data| data.insert_temp(cache, (current.clone(), found.clone())));
                    found
                });
            if let Some(path) = found {
                if current.as_ref().is_some_and(|p| p != &path) {
                    ui.label(text::opencode_fallback(lang));
                }
                ui.add(egui::Label::new(path.display().to_string()).wrap());
            } else {
                ui.label(text::opencode_missing(lang));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::i18n::Language;
    use crate::worker::Workers;

    #[test]
    fn configuracao_cabe_em_painel_estreito_nos_dois_idiomas() {
        for language in [Language::PtBr, Language::En] {
            let ctx = egui::Context::default();
            let (workers, _updates) = Workers::with_test_updates();
            let config = Config {
                language,
                ..Config::default()
            };
            let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
            for width in [320., 548.] {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, [width, 600.].into());
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    app.page_opencode(&mut child);
                    assert!(
                        child.min_rect().width() <= width + 1.,
                        "{:?}",
                        child.min_rect()
                    );
                });
                out.textures_delta.clear();
            }
        }
    }
}
