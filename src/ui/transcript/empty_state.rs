//! Estado vazio de uma conversa nova: projeto, alterações do Git, seletor de agente e issues.

use eframe::egui::{self, Color32, RichText};

use crate::app::{Action, PrumoApp};
use crate::chat::session::ChatSession;
use crate::i18n::{Language, chat as chat_i18n};
use crate::model::Provider;
use crate::projects::project_name;
use crate::ui::{style, widgets};

/// O que o estado vazio da conversa nova mostra além do projeto: branch e arquivos alterados, e
/// as issues abertas do GitHub.
pub(super) struct NewChatStart {
    project: std::path::PathBuf,
    git: Option<String>,
    issues: Vec<crate::sources::github::GithubIssue>,
}

impl PrumoApp {
    /// Só monta os dados com a conversa nova e vazia (o estado vazio é o único que os usa).
    pub(super) fn new_chat_start(&self, id: &str) -> Option<NewChatStart> {
        let chat = self.chats.get(id)?;
        if !chat.is_new || !chat.items().is_empty() {
            return None;
        }
        let project = self.current_project()?;
        let git = self
            .git
            .get(&chat.cwd)
            .and_then(crate::app::GitEntry::status)
            .and_then(|st| {
                let branch = st.branch.clone()?;
                let files = st.staged + st.unstaged + st.untracked + st.conflicts;
                let mut line = branch;
                if files > 0 {
                    line.push_str(&format!(
                        " · {}",
                        chat_i18n::files_label(self.config.language, files)
                    ));
                }
                if st.lines_added > 0 {
                    line.push_str(&format!(" · +{}", st.lines_added));
                }
                if st.lines_removed > 0 {
                    let sep = if st.lines_added > 0 { " " } else { " · " };
                    line.push_str(&format!("{sep}−{}", st.lines_removed));
                }
                Some(line)
            });
        let issues = self
            .github
            .get(&project)
            .and_then(|g| g.result.as_ref())
            .and_then(|r| r.as_ref().ok())
            .map(|snap| snap.issues.iter().take(3).cloned().collect())
            .unwrap_or_default();
        Some(NewChatStart {
            project,
            git,
            issues,
        })
    }
}

/// Estado vazio de uma conversa nova: "O que vamos fazer em *projeto*?", branch e alterações,
/// o seletor de agentes (troca a cor de assinatura na hora) e as issues abertas.
pub(super) fn empty_new_chat(
    ui: &mut egui::Ui,
    id: &str,
    chat: &ChatSession,
    start: Option<&NewChatStart>,
    opencode: bool,
    actions: &mut Vec<Action>,
    lang: Language,
) {
    let project = project_name(
        start
            .map(|start| start.project.as_path())
            .unwrap_or(&chat.cwd),
    );
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        widgets::monogram(ui, &project, 36.0);
        ui.add_space(12.0);
        let font = egui::FontId::new(20.0, style::bold_family());
        let mut title = egui::text::LayoutJob::default();
        let plain = |c| egui::TextFormat::simple(font.clone(), c);
        title.append(
            lang.t("O que vamos fazer em ", "What are we building in "),
            0.0,
            plain(style::TEXT_PRIMARY),
        );
        title.append(&project, 0.0, plain(style::accent(ui)));
        title.append("?", 0.0, plain(style::TEXT_PRIMARY));
        ui.label(title);
        ui.add_space(4.0);
        let sub = start.and_then(|s| s.git.clone()).unwrap_or_else(|| {
            lang.t(
                "Escolha o agente e escreva abaixo para começar.",
                "Choose an agent and type below to get started.",
            )
            .into()
        });
        ui.label(RichText::new(sub).size(12.5).color(style::TEXT_SECONDARY));
        ui.add_space(16.0);

        let providers = Provider::chat_providers(opencode);
        let count = providers.len() as f32;
        let seg_h = 34.0;
        let gap = 4.0;
        let margins = 10.0;
        let gaps = gap * (count - 1.0);
        let seg_w = ((ui.available_width() - gaps - margins) / count).clamp(24.0, 132.0);
        let pill_w = seg_w * count + gaps + margins;
        let pad_x = ((ui.available_width() - pill_w) / 2.0).max(0.0);
        let target = providers
            .iter()
            .position(|&provider| provider == chat.provider)
            .unwrap_or(0);
        let slide = ui.ctx().animate_value_with_time(
            ui.make_persistent_id(("seg_pill_slide", id)),
            target as f32,
            0.16,
        );
        ui.horizontal(|ui| {
            ui.add_space(pad_x);
            egui::Frame::new()
                .fill(style::BG_PANEL)
                .stroke(egui::Stroke::new(1.0, style::BORDER))
                .corner_radius(10)
                .inner_margin(4)
                .show(ui, |ui| {
                    let (total_rect, _) = ui.allocate_exact_size(
                        egui::vec2(seg_w * count + gaps, seg_h),
                        egui::Sense::hover(),
                    );
                    if ui.is_rect_visible(total_rect) {
                        let active_x = total_rect.min.x + (seg_w + gap) * slide;
                        let active_rect = egui::Rect::from_min_size(
                            egui::pos2(active_x, total_rect.min.y),
                            egui::vec2(seg_w, seg_h),
                        );
                        ui.painter().rect_filled(active_rect, 7.0, style::BG_ACTIVE);
                        ui.painter().rect_stroke(
                            active_rect,
                            7.0,
                            egui::Stroke::new(1.0, style::accent_line(ui)),
                            egui::StrokeKind::Inside,
                        );
                    }

                    for (index, provider) in providers.iter().copied().enumerate() {
                        let rect = egui::Rect::from_min_size(
                            total_rect.min + egui::vec2(index as f32 * (seg_w + gap), 0.0),
                            egui::vec2(seg_w, seg_h),
                        );
                        let resp = ui
                            .interact(
                                rect,
                                ui.scope_id().with(("seg_provider", id, provider)),
                                egui::Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        let active = chat.provider == provider;
                        if resp.clicked() && !active {
                            actions.push(Action::SwitchNewChatProvider(id.into(), provider));
                        }
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        if !active && resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                7.0,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                            );
                        }
                        let color = if active {
                            style::TEXT_PRIMARY
                        } else {
                            style::TEXT_SECONDARY
                        };
                        let label = ui.painter().layout_no_wrap(
                            provider.label().into(),
                            egui::FontId::proportional(13.5),
                            color,
                        );
                        if seg_w < 84.0 {
                            widgets::paint_logo(
                                ui,
                                provider,
                                egui::Rect::from_center_size(
                                    rect.center(),
                                    egui::Vec2::splat(16.0),
                                ),
                            );
                            resp.on_hover_text(provider.label());
                            continue;
                        }
                        let show_icon = label.size().x + 32.0 <= seg_w;
                        let icon_space = if show_icon { 24.0 } else { 0.0 };
                        let content_x = rect.center().x - (label.size().x + icon_space) / 2.0;
                        if show_icon {
                            let icon = egui::Rect::from_center_size(
                                egui::pos2(content_x + 8.0, rect.center().y),
                                egui::Vec2::splat(16.0),
                            );
                            widgets::paint_logo(ui, provider, icon);
                        }
                        ui.painter().galley(
                            egui::pos2(
                                content_x + icon_space,
                                rect.center().y - label.size().y / 2.0,
                            ),
                            label,
                            color,
                        );
                    }
                });
        });
    });

    if let Some(start) = start
        && !start.issues.is_empty()
    {
        ui.add_space(28.0);
        ui.label(
            RichText::new(lang.t("Issues abertas", "Open issues"))
                .size(11.5)
                .color(style::TEXT_MUTED),
        );
        ui.add_space(6.0);
        let now = chrono::Utc::now();
        for issue in &start.issues {
            crate::ui::github_panel::issue_card(ui, lang, &start.project, issue, now, actions);
            ui.add_space(4.0);
        }
    }
}
