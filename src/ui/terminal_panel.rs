//! Interface do PowerShell integrado. A grade e o cursor refletem o estado VT da sessão.

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::{self, FontId, Rect, Ui, vec2};
use portable_pty::PtySize;

use super::terminal_view::{clipboard_text, input, paint, paste};
use crate::i18n::{Language, git_github as i18n};
use crate::terminal::embedded::{Session, Status};
use crate::ui::style;
use crate::ui::terminal_selection::{self, Selection};

#[derive(Default)]
pub(crate) struct TerminalPanel {
    sessions: HashMap<String, Session>,
    visible_project: Option<String>,
    confirm_stop: Option<PathBuf>,
}

fn screen_id() -> egui::Id {
    egui::Id::unique("embedded-terminal-screen")
}

impl TerminalPanel {
    pub fn has_focus(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|memory| memory.has_focus(screen_id()))
    }

    pub fn hide(&mut self, ctx: &egui::Context) {
        if self.visible_project.take().is_some() {
            ctx.memory_mut(|memory| memory.surrender_focus(screen_id()));
        }
    }

    pub fn shutdown(&mut self) {
        for session in self.sessions.values_mut() {
            session.stop();
        }
        for session in self.sessions.values_mut() {
            session.wait();
        }
    }

    pub fn open_count(&self) -> usize {
        self.sessions
            .values()
            .filter(|session| session.status().is_open())
            .count()
    }

    pub(crate) fn is_open_in(&self, path: &std::path::Path) -> bool {
        let parent = crate::projects::norm(path);
        self.sessions.iter().any(|(cwd, session)| {
            crate::projects::is_within(cwd, &parent) && session.status().is_open()
        })
    }

    #[cfg(all(test, windows))]
    pub(crate) fn insert_test_session(&mut self, project: &std::path::Path, ctx: egui::Context) {
        self.sessions.insert(
            crate::projects::norm(project),
            Session::test_shell(std::env::temp_dir(), "Start-Sleep -Seconds 60", ctx),
        );
    }

    #[cfg(all(test, windows))]
    pub(crate) fn insert_test_script(
        &mut self,
        project: &std::path::Path,
        script: &str,
        ctx: egui::Context,
    ) {
        self.sessions.insert(
            crate::projects::norm(project),
            Session::test_shell(project.to_path_buf(), script, ctx),
        );
    }

    #[cfg(all(test, windows))]
    pub(crate) fn test_contains(&self, project: &std::path::Path, text: &str) -> bool {
        self.sessions
            .get(&crate::projects::norm(project))
            .is_some_and(|terminal| terminal.test_contains(text))
    }

    pub fn confirming_stop(&self) -> bool {
        self.confirm_stop.is_some()
    }

    #[allow(dead_code)]
    pub fn stop_dialog(&mut self, ctx: &egui::Context) {
        self.stop_dialog_for(ctx, Language::PtBr);
    }

    pub fn stop_dialog_for(&mut self, ctx: &egui::Context, lang: Language) {
        let Some(project) = self.confirm_stop.as_ref() else {
            return;
        };
        let mut confirmed = false;
        let response = egui::Modal::new(egui::Id::unique("encerrar_terminal")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(lang.t("Encerrar terminal?", "Stop terminal?"));
            ui.add_space(8.0);
            ui.label(i18n::stop_terminal_body(
                lang,
                &crate::projects::project_name(project),
            ));
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                confirmed = style::danger_button(ui, lang.t("Encerrar", "Stop")).clicked();
                style::ghost_button(
                    ui,
                    egui::RichText::new(lang.t("Cancelar", "Cancel")).color(style::TEXT_SECONDARY),
                )
                .clicked()
            })
            .inner
        });
        if confirmed {
            if let Some(session) = self.sessions.get_mut(&crate::projects::norm(project)) {
                session.stop();
            }
            self.confirm_stop = None;
        } else if response.inner || response.should_close() {
            self.confirm_stop = None;
        }
    }

    #[allow(dead_code)]
    pub fn show(&mut self, ui: &mut Ui, project: Option<PathBuf>, interactive: bool) {
        self.show_for(ui, project, interactive, Language::PtBr);
    }

    pub fn show_for(
        &mut self,
        ui: &mut Ui,
        project: Option<PathBuf>,
        interactive: bool,
        lang: Language,
    ) {
        let Some(project) = project else {
            self.hide(ui.ctx());
            ui.weak(lang.t(
                "Selecione um projeto para abrir o terminal",
                "Select a project to open the terminal",
            ));
            return;
        };
        let interactive = interactive && !self.confirming_stop();
        if !interactive {
            self.hide(ui.ctx());
        }
        let key = crate::projects::norm(&project);
        let status = self.sessions.get(&key).map(Session::status);
        if status.is_none() && !interactive {
            return;
        }
        let newly_visible = interactive && self.visible_project.as_ref() != Some(&key);
        if newly_visible {
            self.visible_project = Some(key.clone());
        }
        let mut restart = false;
        let header_size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        let header_layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(header_size, header_layout, |ui| {
            if interactive {
                match status {
                    Some(Status::Starting | Status::Running) => {
                        if style::ghost_button_small(
                            ui,
                            lang.t("Encerrar terminal", "Stop terminal"),
                        )
                        .clicked()
                        {
                            self.confirm_stop = Some(project.clone());
                        }
                    }
                    Some(Status::Exited(_) | Status::Failed(_)) => {
                        restart = style::ghost_button_small(
                            ui,
                            lang.t("Iniciar terminal", "Start terminal"),
                        )
                        .clicked();
                    }
                    _ => {}
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label("PowerShell");
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(crate::projects::project_name(&project)).weak(),
                    )
                    .truncate(),
                )
                .on_hover_text(project.display().to_string());
            });
        });
        let active = self.sessions.entry(key);
        let font = FontId::monospace(12.0);
        let pitch =
            ui.fonts_mut(|fonts| vec2(fonts.glyph_width(&font, 'M'), fonts.row_height(&font)));
        egui::Frame::new()
            .fill(style::BG_CODE)
            .corner_radius(6)
            .inner_margin(egui::Margin::same(7))
            .show(ui, |ui| {
                let area = ui.available_size();
                let size = PtySize {
                    rows: ((area.y / pitch.y).floor() as u16).clamp(2, 240),
                    cols: ((area.x / pitch.x).floor() as u16).clamp(2, 400),
                    ..Default::default()
                };
                let session = active
                    .or_insert_with(|| Session::start_for(&project, size, ui.ctx().clone(), lang));
                if restart {
                    *session = Session::start_for(&project, size, ui.ctx().clone(), lang);
                }
                session.resize(size);

                let (rect, _) = ui.allocate_exact_size(area, egui::Sense::hover());
                let response = ui.interact(rect, screen_id(), egui::Sense::click_and_drag());
                let accepts_input = matches!(session.status(), Status::Starting | Status::Running);
                if interactive && accepts_input && (response.clicked() || newly_visible || restart)
                {
                    response.request_focus();
                }
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Terminal, true, "PowerShell")
                });
                let mut has_focus =
                    interactive && self.confirm_stop.is_none() && response.has_focus();
                let scroll = if response.hovered() && interactive {
                    let delta = ui.input_mut(|input| {
                        let delta = input.smooth_scroll_delta.y;
                        input.smooth_scroll_delta.y = 0.0;
                        delta
                    });
                    ui.data_mut(|data| {
                        let remainder =
                            data.get_temp_mut_or_default::<f32>(response.id.with("scroll"));
                        *remainder += delta / pitch.y;
                        let lines = *remainder as i32;
                        *remainder -= lines as f32;
                        lines
                    })
                } else {
                    0
                };
                // Seleção do mouse: arrastar marca, clicar solta; rolar ou digitar também solta.
                let selection_id = response.id.with("selection");
                let mut selection: Option<Selection> = ui
                    .data(|data| data.get_temp::<Option<Selection>>(selection_id))
                    .flatten();
                if interactive && accepts_input && self.confirm_stop.is_none() {
                    let cell =
                        |pos| terminal_selection::cell_at(rect, pitch, pos, size.rows, size.cols);
                    if response.drag_started()
                        && let Some(pos) = response.interact_pointer_pos()
                    {
                        selection = Some(Selection::new(cell(pos)));
                    } else if response.dragged()
                        && let Some(pos) = response.interact_pointer_pos()
                        && let Some(current) = selection.as_mut()
                    {
                        current.head = cell(pos);
                    } else if response.clicked() || scroll != 0 {
                        selection = None;
                    }
                } else if scroll != 0 {
                    selection = None;
                }
                let view = session.snapshot(scroll);
                let selected_text = selection.map(|s| {
                    let (start, end) = s.ordered();
                    session.text_between(start, end)
                });
                if interactive && accepts_input && response.secondary_clicked() {
                    if let Some(text) = selected_text.clone() {
                        ui.ctx().copy_text(text);
                        selection = None;
                    } else if let Some(text) = clipboard_text() {
                        let mut bytes = Vec::new();
                        paste(&mut bytes, &text, view.bracketed_paste);
                        session.send(bytes);
                    }
                    response.request_focus();
                }
                if has_focus && !matches!(view.status, Status::Starting | Status::Running) {
                    has_focus = false;
                    response.surrender_focus();
                }
                if has_focus {
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            response.id,
                            egui::EventFilter {
                                tab: true,
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                escape: true,
                            },
                        )
                    });
                    let mut copied = None;
                    let (bytes, leave) = input(ui, &view, selected_text.as_deref(), &mut copied);
                    if leave {
                        has_focus = false;
                        response.surrender_focus();
                    }
                    if let Some(text) = copied {
                        ui.ctx().copy_text(text);
                        selection = None;
                    }
                    if !bytes.is_empty() {
                        if selection.take().is_some() {
                            ui.ctx().request_repaint();
                        }
                        session.send(bytes);
                        ui.ctx().request_repaint();
                    }
                }
                ui.data_mut(|data| data.insert_temp(selection_id, selection));
                paint(ui, rect, pitch, &font, &view, has_focus);
                if let Some(selection) = selection {
                    terminal_selection::paint(ui, rect, pitch, selection, size.rows, size.cols);
                }
                match view.status {
                    Status::Starting => {
                        status_area(ui, rect, |ui| {
                            ui.weak(lang.t("Abrindo PowerShell…", "Opening PowerShell…"));
                        });
                    }
                    Status::Stopping => {
                        status_area(ui, rect, |ui| {
                            ui.weak(lang.t("Encerrando terminal…", "Stopping terminal…"));
                        });
                    }
                    Status::Exited(_) | Status::Failed(_) => {
                        status_area(ui, rect, |ui| {
                            let message = match &view.status {
                                Status::Failed(error) => error.as_str(),
                                _ => lang.t("Sessão encerrada", "Session ended"),
                            };
                            ui.label(message);
                        });
                    }
                    Status::Running => {}
                }
            });
    }
}

fn status_area(ui: &mut Ui, rect: Rect, contents: impl FnOnce(&mut Ui)) {
    let mut area = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    egui::Frame::new()
        .fill(style::BG_CODE)
        .show(&mut area, contents);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers};

    #[cfg(windows)]
    #[test]
    fn grade_do_terminal_ocupa_o_painel_abaixo_do_cabecalho() {
        for window_size in [vec2(640.0, 420.0), vec2(1100.0, 980.0)] {
            let ctx = egui::Context::default();
            let mut panel = TerminalPanel::default();
            let project = std::env::temp_dir();
            panel.insert_test_session(&project, ctx.clone());
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, window_size)),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::Panel::right("painel_direito_teste")
                    .exact_size(320.0)
                    .show(ui, |ui| {
                        ui.label("Barra de abas");
                        panel.show(ui, Some(project.clone()), true);
                    });
            });
            output.textures_delta.clear();
            let grid = ctx.read_response(screen_id()).unwrap().interact_rect;
            assert!(
                grid.top() < 90.0,
                "a grade deve aparecer sob o cabeçalho: {grid:?}"
            );
            assert!(
                grid.height() > window_size.y - 110.0,
                "a grade deve preencher o painel: {grid:?}"
            );
            panel.shutdown();
        }
    }

    #[cfg(windows)]
    #[test]
    fn confirmar_encerramento_fecha_so_o_terminal_do_projeto() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut panel = TerminalPanel::default();
        let projects = [PathBuf::from("projeto-1"), PathBuf::from("projeto-2")];
        for project in &projects {
            panel.insert_test_session(project, ctx.clone());
        }
        let render = |panel: &mut TerminalPanel, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    panel.stop_dialog(ui.ctx());
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        render(&mut panel, vec![]);

        for label in ["Cancelar", "Encerrar"] {
            panel.confirm_stop = Some(projects[0].clone());
            render(&mut panel, vec![]);
            let target = render(&mut panel, vec![])
                .into_iter()
                .find_map(|shape| match shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("botão da confirmação");
            render(&mut panel, vec![Event::PointerMoved(target)]);
            for pressed in [true, false] {
                render(
                    &mut panel,
                    vec![Event::PointerButton {
                        pos: target,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
            assert!(!panel.confirming_stop());
            if label == "Cancelar" {
                assert_eq!(panel.open_count(), 2);
            }
        }
        assert!(matches!(
            panel.sessions["projeto-1"].status(),
            Status::Stopping | Status::Exited(_)
        ));
        panel.sessions.get_mut("projeto-1").unwrap().wait();
        assert!(matches!(
            panel.sessions["projeto-1"].status(),
            Status::Exited(_)
        ));
        assert_eq!(panel.open_count(), 1);
        panel.shutdown();
        assert_eq!(panel.open_count(), 0);
    }
}
