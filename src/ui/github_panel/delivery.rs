//! Estado local da branch e ações de envio no painel GitHub.

use std::path::Path;

use eframe::egui::{self, RichText};

use crate::app::{Action, GitPushEntry};
use crate::i18n::{Language, git_github as i18n};
use crate::sources::git::{GitStatus, PushRequest};
use crate::ui::style;

pub(super) fn show_delivery(
    ui: &mut egui::Ui,
    lang: Language,
    git: &GitStatus,
    feedback: Option<&GitPushEntry>,
    project: &Path,
    actions: &mut Vec<Action>,
) {
    let busy = feedback.is_some_and(|entry| entry.result.is_none());
    let result = feedback.and_then(|entry| entry.result_for(git));
    if (git.upstream.is_none() || git.ahead + git.behind == 0) && result.is_none() && !busy {
        if git.is_dirty()
            && style::ghost_button(ui, lang.t("Ver alterações", "View changes")).clicked()
        {
            actions.push(Action::OpenChanges(project.to_path_buf()));
        }
        return;
    }
    ui.add_space(8.0);
    style::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let title = if let Some(Ok(())) = result {
            lang.t("Commits enviados", "Commits pushed").to_owned()
        } else if busy {
            lang.t("Enviando commits…", "Pushing commits…").to_owned()
        } else {
            match (git.ahead, git.behind) {
                (0, _) => lang
                    .t("Branch atrás do remoto", "Branch behind remote")
                    .to_owned(),
                (_, 0) => i18n::commits_to_push(lang, git.ahead),
                _ => lang.t("Branch divergente", "Branch diverged").to_owned(),
            }
        };
        ui.label(RichText::new(title).strong());
        if let Some(upstream) = &git.upstream {
            ui.label(format!("{} {upstream}", lang.t("Destino", "Destination")));
        }
        if git.behind > 0 {
            ui.label(match lang {
                Language::PtBr => format!("{} a enviar · {} a trazer", git.ahead, git.behind),
                Language::En => format!("{} to push · {} to pull", git.ahead, git.behind),
            });
        }
        if let Some(Err(error)) = result {
            ui.label(RichText::new(lang.t("Falha no envio", "Push failed")).color(style::RED))
                .on_hover_text(match &error.raw {
                    Some(raw) if !raw.is_empty() => format!("{}\n{raw}", error.message),
                    _ => error.message.clone(),
                });
        }
        if let Some(request) = PushRequest::from_status(git)
            && !matches!(result, Some(Ok(())))
        {
            let label = if matches!(result, Some(Err(_))) {
                lang.t("Tentar novamente", "Try again").to_owned()
            } else {
                i18n::push_button(lang, git.ahead)
            };
            if style::primary_button(ui, &label, !busy).clicked() {
                actions.push(Action::PushGit(project.to_path_buf(), request));
            }
        }
        if !git.outgoing_commits.is_empty() {
            egui::CollapsingHeader::new(lang.t("Ver commits", "View commits"))
                .id_salt("outgoing_commits")
                .show(ui, |ui| {
                    for commit in &git.outgoing_commits {
                        ui.label(commit);
                    }
                });
        }
    });
}
