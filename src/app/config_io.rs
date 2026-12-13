//! Gravação do `config.toml` pela UI e o aviso de quando ele não foi lido por inteiro.

use super::PrumoApp;
use crate::config::LoadProblem;
use crate::i18n::settings as i18n;

impl PrumoApp {
    pub(super) fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.status = Some(format!("Não foi possível salvar a configuração: {e}"));
        }
        self.regroup();
    }

    /// Avisa no painel principal e numa notificação (o painel fica escondido atrás de uma
    /// conversa aberta) que a configuração não foi lida por inteiro.
    pub(super) fn report_config_problem(&mut self, problem: &LoadProblem) {
        let lang = self.config.language;
        let backup = problem.backup.as_ref().map(|b| b.display().to_string());
        let message = i18n::config_load_problem(
            lang,
            &problem.error,
            problem.line,
            backup.as_deref(),
            &problem.dropped,
        );
        crate::alerts::show(
            &self.toast_app_id,
            crate::alerts::Alert {
                title: i18n::config_load_problem_title(lang).into(),
                body: message.clone(),
            },
        );
        self.status = Some(message);
    }
}
