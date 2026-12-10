//! Revisão e ações de sincronização da branch no painel GitHub.

use std::path::Path;

use eframe::egui::{self, RichText};

use crate::app::{Action, GitPushEntry, GitRemoteEntry};
use crate::i18n::{Language, git_github as i18n};
use crate::sources::SourceError;
use crate::sources::git::{GitStatus, PushOutcome, PushRequest, RemoteReview};
use crate::ui::style;

pub(super) fn show_delivery(
    ui: &mut egui::Ui,
    lang: Language,
    git: &GitStatus,
    push: Option<&GitPushEntry>,
    remote: Option<&GitRemoteEntry>,
    project: &Path,
    actions: &mut Vec<Action>,
) {
    let pushing = push.is_some_and(|entry| entry.result.is_none());
    let busy = pushing || remote.is_some_and(|state| state.loading);
    let current = remote.and_then(|state| state.current(git));
    let shown = remote
        .and_then(|state| state.review.as_deref())
        .filter(|review| {
            git.branch.as_ref() == Some(&review.branch)
                && git.upstream.as_ref() == Some(&review.upstream)
        });
    let conflicted = git.conflicts > 0;
    let push_result = push.and_then(|entry| entry.result_for(git));

    ui.add_space(8.0);
    style::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let title = if pushing {
            lang.t("Enviando ao remoto…", "Pushing to remote…")
                .to_owned()
        } else if remote.is_some_and(|state| state.pulling) {
            lang.t("Trazendo commits…", "Pulling commits…").to_owned()
        } else if remote.is_some_and(|state| state.loading) {
            lang.t("Consultando o remoto…", "Checking the remote…")
                .to_owned()
        } else if conflicted {
            lang.t("Resolva os conflitos locais", "Resolve local conflicts")
                .to_owned()
        } else if git.upstream.is_none() {
            lang.t("Branch sem upstream", "Branch has no upstream")
                .to_owned()
        } else {
            match current.map(|r| (r.ahead, r.behind)) {
                Some((0, 0)) => lang.t("Em dia", "Up to date").to_owned(),
                Some((_, 0)) => i18n::commits_to_push(lang, git.ahead),
                Some((0, _)) => lang
                    .t("Commits disponíveis para Pull", "Commits available to pull")
                    .to_owned(),
                Some(_) => lang
                    .t("Branch divergente", "Branch has diverged")
                    .to_owned(),
                None if shown.is_some() => lang
                    .t("Contagens desatualizadas", "Counts are out of date")
                    .to_owned(),
                None => lang
                    .t("Estado remoto desconhecido", "Remote status unknown")
                    .to_owned(),
            }
        };
        ui.label(RichText::new(title).strong());
        if let Some(upstream) = &git.upstream {
            ui.label(format!("{} {upstream}", lang.t("Upstream", "Upstream")));
        }

        let push_request = current.and_then(|_| PushRequest::from_status(git));
        let pull_review = current.filter(|r| r.ahead == 0 && r.behind > 0 && !conflicted);
        ui.horizontal_wrapped(|ui| {
            let label = |verb: &str, count| match count {
                Some(count) => format!("{verb} ({count})"),
                None => verb.to_owned(),
            };
            if style::primary_button(
                ui,
                &label("Push", shown.map(|r| r.ahead)),
                !busy && push_request.is_some(),
            )
            .clicked()
                && let Some(request) = push_request
            {
                actions.push(Action::PushGit(project.to_path_buf(), request));
            }
            if style::primary_button(
                ui,
                &label("Pull", shown.map(|r| r.behind)),
                !busy && pull_review.is_some(),
            )
            .clicked()
                && let Some(review) = pull_review
            {
                actions.push(Action::PullGit(
                    project.to_path_buf(),
                    Box::new(review.clone()),
                ));
            }
        });

        if let Some(result) = push_result {
            match result {
                Ok(outcome) => {
                    let text = match outcome {
                        PushOutcome::Sent => lang.t("Commits enviados", "Commits pushed"),
                        PushOutcome::Published => lang.t("Branch publicada", "Branch published"),
                        PushOutcome::PublishedWithoutUpstream => lang.t(
                            "Publicado. Falta configurar o upstream local.",
                            "Published. The local upstream still needs to be configured.",
                        ),
                    };
                    ui.label(text);
                }
                Err(error) => show_error(ui, lang.t("Falha no envio", "Push failed"), error),
            }
        }
        if let Some(result) = remote.and_then(|state| state.pull_result_for(git)) {
            match result {
                Ok(()) => {
                    ui.label(lang.t("Commits recebidos", "Commits pulled"));
                }
                Err(error) => show_error(ui, lang.t("Falha no Pull", "Pull failed"), error),
            }
        }
        if let Some(error) = remote.and_then(|state| state.error.as_ref()) {
            show_error(
                ui,
                lang.t("Falha ao consultar o remoto", "Remote check failed"),
                error,
            );
        }

        let outgoing = lang.t("Commits a enviar", "Outgoing commits");
        let incoming = lang.t("Commits a trazer", "Incoming commits");
        if let Some(review) = shown {
            commit_list(
                ui,
                lang,
                "outgoing_commits",
                outgoing,
                review.ahead,
                &review.outgoing,
            );
            commit_list(
                ui,
                lang,
                "incoming_commits",
                incoming,
                review.behind,
                &review.incoming,
            );
        }
        if let Some(review) = current.filter(|r| r.ahead > 0 && r.behind > 0)
            && style::ghost_button(ui, lang.t("Investigar no chat", "Investigate in chat"))
                .clicked()
        {
            actions.push(Action::PrefillChat(
                project.to_path_buf(),
                divergence_prompt(lang, review, outgoing, incoming),
                None,
            ));
        }
        if git.upstream.is_none() && !git.publish_remotes.is_empty() {
            commit_list(
                ui,
                lang,
                "publication_commits",
                outgoing,
                0,
                &git.outgoing_commits,
            );
            if !busy {
                show_publication(ui, lang, git, project, actions);
            }
        }
        if git.is_dirty()
            && style::ghost_button(ui, lang.t("Ver alterações", "View changes")).clicked()
        {
            actions.push(Action::OpenChanges(project.to_path_buf()));
        }
    });
}

fn show_error(ui: &mut egui::Ui, label: &str, error: &SourceError) {
    let details = match error.raw.as_deref() {
        Some(raw) if !raw.is_empty() => format!("{}\n{raw}", error.message),
        _ => error.message.clone(),
    };
    ui.label(RichText::new(label).color(style::RED))
        .on_hover_text(details);
}

fn commit_list(
    ui: &mut egui::Ui,
    lang: Language,
    id: &str,
    title: &str,
    total: u32,
    commits: &[String],
) {
    if commits.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(title)
        .id_salt(id)
        .show(ui, |ui| {
            let row_height = ui.text_style_height(&egui::TextStyle::Body);
            egui::ScrollArea::vertical().max_height(180.0).show_rows(
                ui,
                row_height,
                commits.len(),
                |ui, range| {
                    for commit in &commits[range] {
                        ui.add(egui::Label::new(commit).truncate())
                            .on_hover_text(commit);
                    }
                },
            );
            if total as usize > commits.len() {
                let of = lang.t("de", "of");
                ui.label(format!("{} {of} {total}", commits.len()));
            }
        });
}

fn divergence_prompt(
    lang: Language,
    review: &RemoteReview,
    outgoing: &str,
    incoming: &str,
) -> String {
    let intro = lang.t(
        "Investigue a divergência e proponha opções para sincronizar a branch. Aguarde minha escolha antes de alterar o repositório.",
        "Investigate the divergence and suggest ways to synchronize the branch. Wait for my choice before changing the repository.",
    );
    format!(
        "{intro}\n\nBranch `{}` · upstream `{}`\n\n{outgoing} ({})\n{}\n\n{incoming} ({})\n{}",
        review.branch,
        review.upstream,
        review.ahead,
        review.outgoing[..review.outgoing.len().min(20)].join("\n"),
        review.behind,
        review.incoming[..review.incoming.len().min(20)].join("\n"),
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mostra_acoes_e_contagens_no_painel_estreito_em_pt_e_en() {
        let review = RemoteReview::incoming_example();
        let git = GitStatus {
            branch: Some(review.branch.clone()),
            head_oid: Some(review.head.clone()),
            upstream: Some(review.upstream.clone()),
            behind: review.behind,
            ..Default::default()
        };
        let mut remote = GitRemoteEntry::default();
        remote.review = Some(Box::new(review));
        for (lang, title) in [
            (Language::PtBr, "Commits disponíveis para Pull"),
            (Language::En, "Commits available to pull"),
        ] {
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(280.0, 400.0));
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    show_delivery(
                        ui,
                        lang,
                        &git,
                        None,
                        Some(&remote),
                        Path::new("example"),
                        &mut Vec::new(),
                    )
                },
            );
            out.textures_delta.clear();
            for label in ["Push (0)", "Pull (1)", title] {
                assert!(out.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                        if text.galley.text() == label && screen.contains_rect(text.visual_bounding_rect()))
                }), "rótulo fora do painel: {label}");
            }
        }
    }
}
