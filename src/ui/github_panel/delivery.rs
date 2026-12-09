//! Estado local da branch e ações de envio no painel GitHub.

use std::path::Path;

use eframe::egui::{self, RichText};

use crate::app::{Action, GitPushEntry};
use crate::i18n::{Language, git_github as i18n};
use crate::sources::git::{GitStatus, PushOutcome, PushRequest, PushTarget};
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
    let can_publish = !git.publish_remotes.is_empty();
    if (git.upstream.is_none() || git.ahead + git.behind == 0)
        && result.is_none()
        && !busy
        && !can_publish
    {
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
        let outcome = result.and_then(|r| r.as_ref().ok()).copied();
        let title = match outcome {
            Some(PushOutcome::Sent) => lang.t("Commits enviados", "Commits pushed").to_owned(),
            Some(PushOutcome::Published | PushOutcome::PublishedWithoutUpstream) => {
                lang.t("Branch publicada", "Branch published").to_owned()
            }
            None if busy => {
                if feedback
                    .is_some_and(|entry| matches!(entry.request.target, PushTarget::Publish(_)))
                {
                    lang.t("Publicando branch…", "Publishing branch…")
                        .to_owned()
                } else {
                    lang.t("Enviando commits…", "Pushing commits…").to_owned()
                }
            }
            None if can_publish => lang.t("Branch local", "Local branch").to_owned(),
            None => match (git.ahead, git.behind) {
                (0, _) => lang
                    .t("Branch atrás do remoto", "Branch behind remote")
                    .to_owned(),
                (_, 0) => i18n::commits_to_push(lang, git.ahead),
                _ => lang.t("Branch divergente", "Branch diverged").to_owned(),
            },
        };
        ui.label(RichText::new(title).strong());
        let destination = if (busy || result.is_some())
            && let Some(entry) = feedback
        {
            Some(entry.request.destination())
        } else {
            git.upstream.clone()
        };
        if let Some(destination) = destination {
            ui.label(format!(
                "{} {destination}",
                lang.t("Destino", "Destination")
            ));
        }
        if outcome == Some(PushOutcome::PublishedWithoutUpstream) {
            ui.label(lang.t(
                "Publicado. Falta configurar o upstream local.",
                "Published. The local upstream still needs to be configured.",
            ));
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
            && outcome.is_none()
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
        if can_publish && !busy && outcome.is_none() {
            show_publication(ui, lang, git, project, actions);
        }
        if !git.outgoing_commits.is_empty() {
            egui::CollapsingHeader::new(lang.t("Ver commits", "View commits"))
                .id_salt("outgoing_commits")
                .show(ui, |ui| {
                    for commit in &git.outgoing_commits {
                        ui.label(commit);
                    }
                    if git.ahead as usize > git.outgoing_commits.len() {
                        ui.label(match lang {
                            Language::PtBr => {
                                format!("{} de {} commits", git.outgoing_commits.len(), git.ahead)
                            }
                            Language::En => {
                                format!("{} of {} commits", git.outgoing_commits.len(), git.ahead)
                            }
                        });
                    }
                });
        }
    });
}

fn show_publication(
    ui: &mut egui::Ui,
    lang: Language,
    git: &GitStatus,
    project: &Path,
    actions: &mut Vec<Action>,
) {
    let multiple = git.publish_remotes.len() > 1;
    if multiple {
        ui.label(lang.t(
            "Escolha o remoto para publicar",
            "Choose a remote to publish to",
        ));
    }
    for remote in &git.publish_remotes {
        let Some(request) = PushRequest::publish(git, remote) else {
            continue;
        };
        ui.label(format!(
            "{} {}",
            lang.t("Destino", "Destination"),
            request.destination()
        ));
        let label = if multiple {
            format!("{} {remote}", lang.t("Publicar em", "Publish to"))
        } else {
            lang.t("Publicar branch", "Publish branch").to_owned()
        };
        if style::primary_button(ui, &label, true).clicked() {
            actions.push(Action::PushGit(project.to_path_buf(), request));
        }
    }
}
