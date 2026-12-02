//! Card do GitHub no canto superior direito (mesmo visual do card de Cotas):
//! mostra PR da branch, checks, review e últimas execuções do Actions do projeto selecionado.

use chrono::Utc;
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Margin, RichText, Sense, Stroke, Vec2,
};

use crate::app::{Action, PrumoApp};
use crate::chat::session::Quote;
use crate::projects::project_name;
use crate::sources::github::{
    CiState, GithubError, GithubIssue, GithubSnapshot, ReviewDecision, WorkflowRun,
};
use crate::time_fmt;
use crate::ui::{style, widgets};

const MAX_RUNS_SHOWN: usize = 6;
const MAX_ISSUES_SHOWN: usize = 6;
const MAX_ISSUE_BODY_CHARS: usize = 3_000;

impl PrumoApp {
    pub(crate) fn github_panel(&mut self, ui: &mut egui::Ui) {
        let now = Utc::now();
        let project = self.current_project();

        egui::Frame::new()
            .fill(style::BG_SIDEBAR)
            .stroke(Stroke::new(1.0, style::BORDER))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                let state = project.as_ref().and_then(|p| self.github.get(p));
                let loading = state.is_some_and(|s| s.loading);
                let updated_at = state.and_then(|s| s.at);

                // Cabeçalho: "GitHub" + "há X" + Atualizar + Fechar.
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("GitHub")
                            .size(13.0)
                            .strong()
                            .color(style::TEXT_PRIMARY),
                    );
                    if loading {
                        ui.add(egui::Spinner::new().size(10.0));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::solar_icon_button(
                            ui,
                            widgets::SolarIcon::Close,
                            13.0,
                            egui::vec2(20.0, 20.0),
                            style::TEXT_MUTED,
                            style::TEXT_PRIMARY,
                        )
                        .on_hover_text("Fechar GitHub")
                        .clicked()
                        {
                            self.show_github_panel = false;
                        }
                        if let Some(proj) = &project
                            && self.config.is_github_enabled_for(proj)
                            && style::ghost_button(
                                ui,
                                RichText::new("Atualizar")
                                    .size(11.5)
                                    .color(style::TEXT_SECONDARY),
                            )
                            .on_hover_text("Consultar PR e CI agora")
                            .clicked()
                        {
                            self.actions.push(Action::RefreshGithub(proj.clone()));
                        }
                        if let Some(at) = updated_at {
                            let ago = time_fmt::compact_since(at, now);
                            let text = if ago == "agora" {
                                "agora".to_string()
                            } else {
                                format!("há {ago}")
                            };
                            ui.label(RichText::new(text).size(11.0).color(style::TEXT_MUTED));
                        }
                    });
                });

                let Some(project) = project else {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Selecione uma conversa ou adicione um projeto.")
                            .size(12.0)
                            .color(style::TEXT_MUTED),
                    );
                    return;
                };

                let proj_name = project_name(&project);
                let branch = self
                    .git
                    .get(&project)
                    .and_then(|g| g.status())
                    .and_then(|s| s.branch.clone());

                // Linha do projeto e branch.
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    widgets::monogram(ui, &proj_name, 16.0);
                    ui.label(
                        RichText::new(&proj_name)
                            .size(12.0)
                            .strong()
                            .color(style::TEXT_PRIMARY),
                    );
                    if let Some(b) = &branch {
                        ui.label(RichText::new("·").size(12.0).color(style::TEXT_MUTED));
                        ui.add(
                            egui::Label::new(
                                RichText::new(b).size(11.5).color(style::TEXT_SECONDARY),
                            )
                            .truncate(),
                        );
                    }
                });

                if !self.config.github_enabled {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Integração com o GitHub está desligada nas configurações.")
                            .size(12.0)
                            .color(style::TEXT_MUTED),
                    );
                    ui.add_space(6.0);
                    if style::ghost_button(
                        ui,
                        RichText::new("Ligar nas configurações")
                            .size(11.5)
                            .color(style::accent(ui)),
                    )
                    .clicked()
                    {
                        self.actions.push(Action::OpenSettings);
                    }
                    return;
                }

                if !self.config.is_github_enabled_for(&project) {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("GitHub desligado para este projeto.")
                            .size(12.0)
                            .color(style::TEXT_MUTED),
                    );
                    ui.add_space(6.0);
                    if style::ghost_button(
                        ui,
                        RichText::new("Ligar neste projeto")
                            .size(11.5)
                            .color(style::accent(ui)),
                    )
                    .clicked()
                    {
                        self.actions
                            .push(Action::ToggleProjectGithub(project.clone()));
                    }
                    return;
                }

                let Some(result) = state.and_then(|s| s.result.as_ref()) else {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(if loading {
                            "Consultando GitHub…"
                        } else {
                            "Aguardando primeira leitura…"
                        })
                        .size(12.0)
                        .color(style::TEXT_MUTED),
                    );
                    return;
                };

                let log_loading = self.gh_log_loading;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, |ui| match result {
                        Ok(snap) => {
                            show_snapshot(ui, &project, snap, log_loading, now, &mut self.actions);
                            ui.add_space(10.0);
                            project_footer(ui, &project, &mut self.actions);
                        }
                        Err(err) => {
                            show_error(ui, err);
                            ui.add_space(8.0);
                            project_footer(ui, &project, &mut self.actions);
                        }
                    });
            });
    }
}

fn show_error(ui: &mut egui::Ui, err: &GithubError) {
    ui.add_space(8.0);
    let color = match err {
        GithubError::NotGithub(_) | GithubError::NoRemote => style::TEXT_SECONDARY,
        _ => style::AMBER,
    };
    let resp = ui.label(RichText::new(err.message()).size(12.0).color(color));
    if let Some(detail) = err.detail() {
        resp.on_hover_text(detail);
    }
}

fn show_snapshot(
    ui: &mut egui::Ui,
    project: &std::path::Path,
    snap: &GithubSnapshot,
    log_loading: Option<u64>,
    now: chrono::DateTime<Utc>,
    actions: &mut Vec<Action>,
) {
    // Link do repositório.
    ui.add_space(4.0);
    let repo_link = ui
        .add(
            egui::Label::new(
                RichText::new(snap.repo.slug())
                    .size(11.0)
                    .color(style::TEXT_MUTED),
            )
            .sense(Sense::click()),
        )
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Abrir repositório no GitHub");
    if repo_link.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(snap.repo.url()));
    }

    // Seção PR da branch.
    ui.add_space(8.0);
    section_label(ui, "Pull request");
    ui.add_space(4.0);
    if let Some(pr) = &snap.pr {
        egui::Frame::new()
            .fill(style::BG_SURFACE)
            .stroke(Stroke::new(1.0, style::BORDER))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(9, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let num = ui
                        .add(
                            egui::Label::new(
                                RichText::new(format!("#{}", pr.number))
                                    .size(12.0)
                                    .strong()
                                    .color(style::accent(ui)),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Abrir PR no GitHub");
                    if num.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(pr.url.clone()));
                    }
                    if pr.is_draft {
                        pill(ui, "Rascunho", style::TEXT_MUTED);
                    }
                    if let Some(dec) = pr.review_decision {
                        let color = match dec {
                            ReviewDecision::Approved => style::GREEN,
                            ReviewDecision::ChangesRequested => style::RED,
                            ReviewDecision::ReviewRequired => style::AMBER,
                        };
                        pill(ui, dec.label(), color);
                    }
                });
                ui.add_space(3.0);
                let title = ui
                    .add(
                        egui::Label::new(
                            RichText::new(&pr.title)
                                .size(12.0)
                                .color(style::TEXT_PRIMARY),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if title.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(pr.url.clone()));
                }
                if let Some(summary) = pr.checks.summary() {
                    ui.add_space(4.0);
                    let color = pr.checks.state().map_or(style::TEXT_MUTED, ci_color);
                    ui.horizontal(|ui| {
                        status_dot(ui, color);
                        ui.label(RichText::new(summary).size(11.5).color(color));
                    });
                }
            });
    } else {
        let msg = match &snap.branch {
            Some(b) => format!("Sem PR para `{b}`"),
            None => "Sem PR para o HEAD atual".into(),
        };
        ui.label(RichText::new(msg).size(12.0).color(style::TEXT_MUTED));
        if let Some(branch) = &snap.branch {
            ui.add_space(4.0);
            if style::ghost_button(
                ui,
                RichText::new("Pedir ao agente para abrir o PR")
                    .size(11.5)
                    .color(style::accent(ui)),
            )
            .on_hover_text(
                "Preenche o compositor com o pedido de abertura de PR (não envia sozinho)",
            )
            .clicked()
            {
                actions.push(Action::PrefillChat(
                    project.to_path_buf(),
                    format!(
                        "Abra um Pull Request para a branch `{branch}` no GitHub. Revise os commits da branch e escreva um título e descrição claros."
                    ),
                    None,
                ));
            }
        }
    }

    // Seção CI (Actions).
    ui.add_space(10.0);
    let branch_runs = snap.branch_runs();
    let (runs, showing_all) = if !branch_runs.is_empty() {
        (branch_runs, false)
    } else {
        (snap.runs.iter().collect(), true)
    };
    section_label(
        ui,
        if showing_all {
            "CI · Recentes no repositório"
        } else {
            "CI · Actions"
        },
    );
    ui.add_space(4.0);

    if runs.is_empty() {
        ui.label(
            RichText::new("Nenhuma execução recente.")
                .size(12.0)
                .color(style::TEXT_MUTED),
        );
    } else {
        for run in runs.into_iter().take(MAX_RUNS_SHOWN) {
            run_row(ui, project, run, showing_all, log_loading, now, actions);
        }
    }

    // Seção Issues atribuídas ao usuário.
    ui.add_space(10.0);
    section_label(ui, "Issues atribuídas");
    ui.add_space(4.0);
    if snap.issues.is_empty() {
        ui.label(
            RichText::new("Nenhuma issue aberta atribuída a você.")
                .size(12.0)
                .color(style::TEXT_MUTED),
        );
    } else {
        for issue in snap.issues.iter().take(MAX_ISSUES_SHOWN) {
            issue_card(ui, project, issue, now, actions);
            ui.add_space(4.0);
        }
    }
}

fn issue_card(
    ui: &mut egui::Ui,
    project: &std::path::Path,
    issue: &GithubIssue,
    now: chrono::DateTime<Utc>,
    actions: &mut Vec<Action>,
) {
    egui::Frame::new()
        .fill(style::BG_SURFACE)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let num = ui
                    .add(
                        egui::Label::new(
                            RichText::new(format!("#{}", issue.number))
                                .size(11.5)
                                .strong()
                                .color(style::accent(ui)),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Abrir issue no GitHub");
                if num.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(issue.url.clone()));
                }
                for label in issue.labels.iter().take(2) {
                    pill(ui, label, style::TEXT_SECONDARY);
                }
                if let Some(at) = issue.updated_at {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(time_fmt::compact_since(at, now))
                                .size(10.5)
                                .color(style::TEXT_MUTED),
                        );
                    });
                }
            });
            ui.add_space(2.0);
            let title = ui
                .add(
                    egui::Label::new(
                        RichText::new(&issue.title)
                            .size(12.0)
                            .color(style::TEXT_PRIMARY),
                    )
                    .sense(Sense::click()),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            if title.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(issue.url.clone()));
            }
            ui.add_space(4.0);
            if style::ghost_button(
                ui,
                RichText::new("Começar conversa")
                    .size(11.0)
                    .color(style::accent(ui)),
            )
            .on_hover_text("Abre uma conversa nova preenchida com o contexto desta issue")
            .clicked()
            {
                let (prompt, quote) = build_issue_chat(issue);
                actions.push(Action::StartIssueChat {
                    project: project.to_path_buf(),
                    prompt,
                    quote,
                });
            }
        });
}

fn build_issue_chat(issue: &GithubIssue) -> (String, Option<Quote>) {
    let prompt = format!(
        "Vamos trabalhar na issue #{}: \"{}\". Analise o problema e proponha um plano antes de editar.",
        issue.number, issue.title
    );
    let body = issue.body.trim();
    if body.is_empty() {
        return (format!("{prompt}\n{}", issue.url), None);
    }
    let truncated = if body.chars().count() > MAX_ISSUE_BODY_CHARS {
        let mut s: String = body.chars().take(MAX_ISSUE_BODY_CHARS).collect();
        s.push_str("\n… (descrição truncada)");
        s
    } else {
        body.to_string()
    };
    let quote = Quote {
        text: truncated,
        comment: format!("Issue #{}: {}", issue.number, issue.url),
    };
    (prompt, Some(quote))
}

fn run_row(
    ui: &mut egui::Ui,
    project: &std::path::Path,
    run: &WorkflowRun,
    show_branch: bool,
    log_loading: Option<u64>,
    now: chrono::DateTime<Utc>,
    actions: &mut Vec<Action>,
) {
    let color = run.ci_state().map_or(style::TEXT_MUTED, ci_color);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::click());
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{} ({}) · {} — abrir no GitHub",
            run.workflow_name,
            run.head_branch,
            run.status_label()
        ));
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), style::BG_SURFACE_HOVER);
        }
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(6.0, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        status_dot(&mut child, color);
        child.add_space(2.0);
        let label = if show_branch {
            format!("{} · {}", run.workflow_name, run.head_branch)
        } else {
            run.workflow_name.clone()
        };
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(at) = run.created_at {
                let ago = time_fmt::compact_since(at, now);
                ui.label(RichText::new(ago).size(10.5).color(style::TEXT_MUTED));
            }
            ui.label(RichText::new(run.status_label()).size(11.0).color(color));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(RichText::new(label).size(12.0).color(style::TEXT_PRIMARY))
                        .truncate(),
                );
            });
        });
    }
    if resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(run.url.clone()));
    }
    if run.is_failed() {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            if style::ghost_button(
                ui,
                RichText::new("Ver no GitHub")
                    .size(11.0)
                    .color(style::TEXT_SECONDARY),
            )
            .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(run.url.clone()));
            }
            if log_loading == Some(run.id) {
                ui.add(egui::Spinner::new().size(10.0));
                ui.label(
                    RichText::new("Baixando log…")
                        .size(11.0)
                        .color(style::TEXT_MUTED),
                );
            } else if style::ghost_button(
                ui,
                RichText::new("Corrigir no chat")
                    .size(11.0)
                    .color(style::accent(ui)),
            )
            .on_hover_text("Baixa o log de falha e insere no compositor para você revisar e enviar")
            .clicked()
            {
                actions.push(Action::FixCiInChat {
                    project: project.to_path_buf(),
                    run_id: run.id,
                    workflow: run.workflow_name.clone(),
                    branch: run.head_branch.clone(),
                    url: run.url.clone(),
                });
            }
        });
        ui.add_space(2.0);
    }
}

fn project_footer(ui: &mut egui::Ui, project: &std::path::Path, actions: &mut Vec<Action>) {
    ui.separator();
    ui.add_space(4.0);
    if style::ghost_button(
        ui,
        RichText::new("Desligar GitHub neste projeto")
            .size(11.0)
            .color(style::TEXT_MUTED),
    )
    .on_hover_text("Desativa consultas do `gh` só nesta pasta (útil para repositórios com SSO).")
    .clicked()
    {
        actions.push(Action::ToggleProjectGithub(project.to_path_buf()));
    }
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(10.5)
            .strong()
            .color(style::TEXT_MUTED),
    );
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.5).color(color));
        });
}

fn status_dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().circle_filled(rect.center(), 3.5, color);
    }
}

pub(crate) fn ci_color(state: CiState) -> Color32 {
    match state {
        CiState::Success => style::GREEN,
        CiState::Pending => style::AMBER,
        CiState::Failure => style::RED,
    }
}
