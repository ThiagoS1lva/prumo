//! Loop principal de desenho (`eframe::App`), layout, atalhos globais e seleção de citação.

use std::time::Duration;

use eframe::egui;

use crate::chat::session::ChatSession;
use crate::model::Provider;
use crate::ui::md_viewer::FileLink;

use super::{Action, PrumoApp, SidebarMode};

impl PrumoApp {
    fn intercept_file_links(&mut self, ctx: &egui::Context) {
        let active_id = self.selected().map(|(_, id)| id.clone());
        let active_cwd = active_id.as_deref().and_then(|id| self.active_cwd(id));
        let mut open_file: Option<FileLink> = None;
        ctx.output_mut(|o| {
            o.commands.retain(|cmd| {
                if let egui::OutputCommand::OpenUrl(open) = cmd
                    && let Some(link) = crate::ui::md_viewer::resolve_file_link(
                        &open.url,
                        active_cwd.as_deref(),
                        active_id.as_deref(),
                    )
                {
                    open_file = Some(link);
                    return false;
                }
                true
            });
        });
        if let Some(link) = open_file {
            self.md_viewer.open_link(link);
            self.bring_markdown_to_front();
            ctx.request_repaint();
        }
    }

    pub(super) fn bring_markdown_to_front(&mut self) {
        self.changes.show_markdown = true;
        self.side_pane = Some(crate::ui::side_pane::SidePane::Files);
    }
}

impl eframe::App for PrumoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_updates();
        let ctx = ui.ctx().clone();
        self.poll_worktrees(&ctx);
        self.sync_worktree_changes();
        self.sync_github_worker(&ctx);
        self.sync_git_panel();
        self.poll_chats(&ctx);
        self.poll_orchestration(&ctx);
        self.keep_awake.update(self.running_chats() > 0);
        self.images.poll(&ctx);
        self.poll_attachments(&ctx);
        self.poll_gh_bridge(&ctx);
        self.poll_file_index(&ctx);
        self.mcp.poll(&ctx);
        if !self.mcp.connected.is_empty() {
            ctx.request_repaint();
        }
        let lang = self.config.language;
        if self.account.poll(&ctx, lang) {
            self.workers.refresh_usage();
        }
        if self.agy_account.poll(lang) {
            self.workers.refresh_usage();
        }
        self.poll_opencode_account(&ctx);
        self.poll_opencode_threads();
        if self.codex_account.poll(&ctx, lang) {
            self.codex_skills.clear();
            self.workers.refresh_usage();
        }
        crate::ui::style::set_active_provider(
            ui,
            crate::ui::style::active_provider(
                self.selected().map(|(p, _)| *p),
                self.config.last_provider,
            ),
        );

        // Fechar com chat rodando ou terminal aberto pede confirmação.
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && (self.running_chats() > 0 || self.terminal_panel.open_count() > 0)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        self.side_pane = crate::ui::side_pane::follow_files(
            self.side_pane,
            self.files_open_before,
            (self.changes.open, self.md_viewer.open),
        );
        self.files_open_before = (self.changes.open, self.md_viewer.open);
        if !self.config.orchestration_enabled
            && self.side_pane == Some(crate::ui::side_pane::SidePane::Orchestration)
        {
            self.side_pane = None;
        }
        if self.side_pane != Some(crate::ui::side_pane::SidePane::Terminal) {
            self.terminal_panel.hide(&ctx);
        }
        self.workspace_width = ui.available_width();
        if !self.cli_login.capture(ui) {
            self.global_shortcuts(&ctx, self.projects_sidebar_fits(self.workspace_width));
        }

        self.titlebar(ui);

        // Moldura: faixa de ícones sobre o fundo, e sidebar, conversa e painel lateral como
        // cartões com `GAP` entre eles (veja docs/DESIGN.md, seção 5).
        use crate::ui::style::{BG_BASE, GAP, panel_frame};
        let gap = GAP as i8;
        let workspace_width = ui.available_width();
        let projects_fit = self.projects_sidebar_fits(workspace_width);
        egui::Panel::left("faixa")
            .exact_size(crate::ui::rail::RAIL_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(BG_BASE))
            .show(ui, |ui| self.rail(ui, projects_fit));

        // Em janelas estreitas o painel direito ocupa temporariamente o espaço da lista.
        let show_projects = matches!(
            self.sidebar_mode(),
            SidebarMode::Expanded | SidebarMode::Compact
        ) && self.projects_sidebar_fits(workspace_width);
        if show_projects {
            self.sidebar_panel(ui);
        }

        // Um só painel lateral, declarado antes da conversa para ficar na extrema direita.
        let pane = self.side_pane;
        if let Some(pane) = pane {
            use crate::ui::side_pane::SidePane;
            egui::Panel::right("painel_lateral")
                .resizable(true)
                .default_size(400.0)
                .size_range(
                    MIN_SIDE_PANE..=(ui.available_width() - MIN_CENTER).clamp(MIN_SIDE_PANE, 780.0),
                )
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(BG_BASE).inner_margin(egui::Margin {
                    left: gap,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    panel_frame()
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.side_pane_toolbar(ui, 0.0, false);
                            match pane {
                                SidePane::Files => {
                                    if self.changes.open
                                        && !self.changes.show_markdown
                                        && self.selected_worktree_unavailable()
                                    {
                                        ui.weak(lang.t("Pasta indisponível", "Folder unavailable"));
                                    } else {
                                        self.side_panel(ui);
                                    }
                                }
                                SidePane::Github => self.github_panel(ui),
                                SidePane::Usage => self.usage_panel(ui),
                                SidePane::Orchestration => self.orchestration_panel(ui),
                                SidePane::Terminal => {
                                    let project = self.current_working_directory();
                                    let interactive = !self.settings_open
                                        && !self.usage_modal.open
                                        && !self.processes_modal.open
                                        && !self.confirm_close
                                        && self.confirm_delete.is_none()
                                        && !self.allow_close
                                        && !self.worktrees_open();
                                    if self.selected_worktree_unavailable() {
                                        self.terminal_panel.hide(ui.ctx());
                                        ui.weak(lang.t("Pasta indisponível", "Folder unavailable"));
                                    } else {
                                        self.terminal_panel.show_for(
                                            ui,
                                            project,
                                            interactive,
                                            self.config.language,
                                        );
                                    }
                                }
                            }
                        });
                });
        }

        // Modais: o último mostrado no quadro fica por cima e recebe o Esc. As confirmações vêm
        // depois das configurações para aparecer sobre elas.
        if self.settings_open {
            self.settings(ui.ctx());
        }
        if self.usage_modal.open {
            self.usage_modal(ui.ctx());
        }
        if self.processes_modal.open {
            self.processes_modal(ui.ctx());
        }
        if !self.confirm_close && self.confirm_delete.is_none() {
            self.terminal_panel
                .stop_dialog_for(&ctx, self.config.language);
        }
        if self.confirm_close {
            self.close_dialog(&ctx);
        }
        if self.confirm_delete.is_some() {
            self.delete_dialog(&ctx);
        }
        self.tab_close_dialog(&ctx);
        self.worktrees_dialog(&ctx);

        self.sync_panes_config(&ctx);
        self.workspace.clear_rects();
        let central = egui::Frame::new().fill(BG_BASE).inner_margin(egui::Margin {
            left: if show_projects { 0 } else { 2 },
            right: if pane.is_some() { 0 } else { gap },
            top: 0,
            bottom: gap,
        });
        egui::CentralPanel::default().frame(central).show(ui, |ui| {
            panel_frame()
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    if pane.is_none() && !self.toolbar_in_header() {
                        // Mesmo alinhamento de quando a barra está dentro do painel direito.
                        ui.add_space(4.0);
                        self.side_pane_toolbar(ui, 6.0, true);
                    }
                    self.central(ui, &ctx);
                });
        });

        self.images.viewer_ui(&ctx, self.config.language);
        self.intercept_file_links(&ctx);
        self.check_quote_selection(&ctx);
        self.quote_menu(&ctx);
        self.quote_popover(&ctx);

        self.apply_actions(&ctx);
        self.apply_orchestration_commands(&ctx);
        self.cli_login.show(&ctx);
        // Os tempos relativos ("26m", "reseta em 2d 17h") andam sozinhos.
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_orchestration();
        self.flush_panes_config();
        self.terminal_panel.shutdown();
    }
}

pub(super) const MIN_CENTER: f32 = 380.0;
pub(super) const MIN_SIDE_PANE: f32 = 320.0;
pub(super) const MIN_SIDEBAR: f32 = 220.0;
pub(super) const COMPACT_SIDEBAR: f32 = 56.0;
pub(super) const DEFAULT_SIDEBAR: f32 = 264.0;

impl PrumoApp {
    fn projects_sidebar_fits(&self, workspace_width: f32) -> bool {
        self.sidebar_fits(workspace_width, self.config.sidebar_compact)
    }

    /// A sidebar na forma pedida cabe ao lado do painel direito (se ele estiver aberto).
    fn sidebar_fits(&self, workspace_width: f32, compact: bool) -> bool {
        let min_sidebar = if compact {
            COMPACT_SIDEBAR
        } else {
            MIN_SIDEBAR
        };
        self.side_pane.is_none()
            || workspace_width
                >= crate::ui::rail::RAIL_WIDTH + min_sidebar + MIN_CENTER + MIN_SIDE_PANE
    }

    /// Mostra a sidebar na forma pedida (aberta ou compacta). Se ela não cabe ao lado do painel
    /// direito, fecha o painel: a conta usa a forma nova, não a atual (a aberta precisa de mais
    /// espaço que a compacta).
    pub(crate) fn show_sidebar_form(&mut self, compact: bool) {
        let changed = !self.config.sidebar_visible || self.config.sidebar_compact != compact;
        self.config.sidebar_visible = true;
        self.config.sidebar_compact = compact;
        if !self.sidebar_fits(self.workspace_width, compact) {
            self.side_pane = None;
        }
        if changed {
            self.save_config();
        }
    }

    /// Painel da esquerda, na forma compacta (coluna fixa) ou aberta (redimensionável). As duas
    /// formas usam o mesmo id `"sidebar"`. A troca anima a largura (150 ms) com o cartão vazio;
    /// o conteúdo da forma nova entra quando a animação termina.
    fn sidebar_panel(&mut self, ui: &mut egui::Ui) {
        use crate::ui::style::{BG_BASE, GAP, panel_frame};
        let gap = GAP as i8;
        let outer = egui::Frame::new().fill(BG_BASE).inner_margin(egui::Margin {
            left: 0,
            right: gap,
            top: 0,
            bottom: gap,
        });
        let reserve_pane = if self.side_pane.is_some() {
            MIN_SIDE_PANE
        } else {
            0.0
        };
        let sidebar_max =
            (ui.available_width() - MIN_CENTER - reserve_pane).clamp(MIN_SIDEBAR, 480.0);
        let width = self.config.sidebar_width.unwrap_or(DEFAULT_SIDEBAR);
        let open_width = width.clamp(MIN_SIDEBAR, sidebar_max);
        let panel_id = ui.scope_id().with("sidebar");
        let t = ui.ctx().animate_bool_with_time(
            egui::Id::unique("sidebar_compact_anim"),
            self.config.sidebar_compact,
            0.15,
        );

        if 0.0 < t && t < 1.0 {
            let animated = open_width + (COMPACT_SIDEBAR - open_width) * t;
            self.sidebar_anim = Some(animated);
            egui::Panel::left("sidebar")
                .exact_size(animated)
                .resizable(false)
                .show_separator_line(false)
                .frame(outer)
                .show(ui, |ui| {
                    panel_frame().show(ui, |ui| ui.set_min_size(ui.available_size()));
                });
            return;
        }
        self.sidebar_anim = None;
        if t >= 1.0 {
            egui::Panel::left("sidebar")
                .exact_size(COMPACT_SIDEBAR)
                .resizable(false)
                .show_separator_line(false)
                .frame(outer)
                .show(ui, |ui| {
                    panel_frame()
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.sidebar_compact(ui);
                        });
                });
            return;
        }
        // Fora do arrasto da borda, o painel fica na largura salva. O egui guarda a última largura
        // desenhada, que pode ter vindo da forma compacta, da animação ou de uma janela mais
        // estreita; sem isso, essa largura seria lida como um arrasto e gravada no lugar da salva.
        let resize_id = panel_id.with("__resize");
        let resizing = ui.ctx().dragged_id() == Some(resize_id);
        if !resizing
            && !self.sidebar_resizing
            && egui::containers::panel::PanelState::load(ui.ctx(), panel_id)
                .is_none_or(|s| (s.size().x - open_width).abs() > 0.5)
        {
            ui.ctx().data_mut(|d| {
                d.insert_persisted(
                    panel_id,
                    egui::containers::panel::PanelState {
                        outer_rect: egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(open_width, 0.0),
                        ),
                    },
                )
            });
        }
        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(width)
            .size_range(MIN_SIDEBAR..=sidebar_max)
            .show_separator_line(false)
            .frame(outer)
            .show(ui, |ui| {
                panel_frame()
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.sidebar(ui);
                    });
            });
        // A largura só é gravada ao soltar a borda, nunca a cada quadro do arrasto.
        if resizing {
            self.sidebar_resizing = true;
        } else if std::mem::take(&mut self.sidebar_resizing)
            && let Some(state) = egui::containers::panel::PanelState::load(ui.ctx(), panel_id)
        {
            let drawn = state.size().x;
            if (drawn - open_width).abs() > 0.5 {
                self.config.sidebar_width = Some(drawn);
                self.save_config();
            }
        }
    }

    pub(crate) fn toggle_projects_sidebar(&mut self, projects_fit: bool) {
        if projects_fit {
            self.config.sidebar_visible = !self.config.sidebar_visible;
        } else {
            self.config.sidebar_visible = true;
            self.side_pane = None;
        }
        self.save_config();
    }

    /// Alterna entre a sidebar aberta e a compacta (`Ctrl+Shift+B`), mostrando-a se estiver
    /// escondida.
    pub(crate) fn toggle_sidebar_compact(&mut self) {
        self.show_sidebar_form(!self.config.sidebar_compact);
    }

    /// Desenha a conversa do painel em foco (ou a tela inicial, sem conversa).
    pub(super) fn draw_pane(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let thread = self.selected_thread().cloned();
        match self.selected().cloned() {
            Some((Provider::Claude | Provider::Codex | Provider::Opencode, id))
                if thread.is_some() || self.chats.contains_key(&id) =>
            {
                if let Some(thread) = &thread
                    && self
                        .workspace
                        .focused()
                        .transcript
                        .as_ref()
                        .is_none_or(|t| t.id != thread.id)
                {
                    self.workspace.focused_mut().transcript =
                        Some(crate::transcript::Transcript::new(
                            thread,
                            self.config.codex_binary.clone(),
                        ));
                }
                self.conversation(ui, &id, thread.as_ref());
            }
            Some((Provider::Antigravity, id))
                if thread.is_some() || self.chats.contains_key(&id) =>
            {
                if !self.chats.contains_key(&id)
                    && let Some(thread) = &thread
                {
                    let has_local = self
                        .workspace
                        .focused()
                        .transcript
                        .as_ref()
                        .is_some_and(|t| t.id == thread.id)
                        || crate::sources::agy_transcript::find_transcript_file(
                            &thread.id,
                            thread.account_id.as_deref(),
                        )
                        .is_some();
                    if has_local {
                        if self
                            .workspace
                            .focused()
                            .transcript
                            .as_ref()
                            .is_none_or(|t| t.id != thread.id)
                        {
                            self.workspace.focused_mut().transcript =
                                Some(crate::transcript::Transcript::new(
                                    thread,
                                    self.config.codex_binary.clone(),
                                ));
                        }
                    } else if self.worktree_available(&id) {
                        let mut session = ChatSession::new_antigravity(
                            id.clone(),
                            self.active_cwd(&id).unwrap_or_else(|| thread.cwd.clone()),
                            false,
                            Vec::new(),
                            self.config.agy_model.clone(),
                            self.config.agy_effort.clone(),
                            self.config.agy_permission_mode.clone(),
                            thread.account_id.clone(),
                        );
                        self.apply_project_mcp(&mut session);
                        session.start_load(ctx);
                        self.chats.insert(id.clone(), session);
                    }
                }
                self.conversation(ui, &id, thread.as_ref());
            }
            _ => self.detail(ui),
        }
    }

    /// Atalhos que valem com qualquer painel aberto ou fechado.
    fn global_shortcuts(&mut self, ctx: &egui::Context, projects_fit: bool) {
        if self.confirm_close
            || self.terminal_panel.confirming_stop()
            || (!self.settings_open
                && !self.usage_modal.open
                && !self.processes_modal.open
                && self.terminal_panel.has_focus(ctx))
        {
            return;
        }
        let (ctrl_shift_b, ctrl_b, ctrl_n, ctrl_comma, ctrl_f, ctrl_shift_g) = ctx.input_mut(|i| {
            (
                // Antes do `COMMAND`+B: o `consume_key` ignora o Shift extra e casaria os dois.
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::B,
                ),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::B),
                i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::N),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma),
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::G,
                ),
            )
        });
        if ctrl_shift_b {
            self.toggle_sidebar_compact();
        }
        if ctrl_b {
            self.toggle_projects_sidebar(projects_fit);
        }
        // A busca fica na sidebar aberta: Ctrl+F mostra, expande e foca (no `search_box`).
        if ctrl_f {
            self.show_sidebar_form(false);
        }
        self.pane_shortcuts(ctx);
        if ctrl_n && let Some(cwd) = self.new_chat_cwd() {
            self.actions
                .push(Action::NewChat(self.config.last_provider, cwd));
        }
        if ctrl_comma {
            self.actions.push(Action::OpenSettings(None));
        }
        if ctrl_shift_g {
            self.actions.push(Action::ToggleChanges(None));
        }
        if !self.settings_open
            && !self.usage_modal.open
            && !self.processes_modal.open
            && let Some((_, id)) = self.selected().cloned()
            && let Some(chat) = self.chats.get_mut(&id)
            && let Some(answer) = crate::ui::transcript::request_keys::request_shortcuts(ctx, chat)
        {
            self.actions.push(Action::AnswerApproval(id, 0, answer));
        }
    }
}

/// Texto selecionado ao soltar o mouse, com posição final e origem do arraste.
pub struct SettledSelection {
    pub text: String,
    pub pos: egui::Pos2,
    pub origin: Option<egui::Pos2>,
}

pub type SelectionSink = std::sync::Arc<std::sync::Mutex<Option<SettledSelection>>>;

/// Distância mínima em pixels de arraste para abrir o popover de "Citar" (evita clique simples).
const QUOTE_MIN_DRAG_PX: f32 = 6.0;

/// Plugin registrado depois do `LabelSelectionState` para capturar `TextSelectionSettled`
/// somente quando houve arraste real do mouse (clicar + arrastar).
pub(super) struct QuoteSelectionPlugin {
    sink: SelectionSink,
    drag_start: Option<egui::Pos2>,
    max_drag_dist: f32,
}

impl QuoteSelectionPlugin {
    pub(super) fn new(sink: SelectionSink) -> Self {
        Self {
            sink,
            drag_start: None,
            max_drag_dist: 0.0,
        }
    }
}

impl egui::Plugin for QuoteSelectionPlugin {
    fn debug_name(&self) -> &'static str {
        "PrumoQuoteSelection"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let (pressed, down, released, pointer_pos, origin) = ui.ctx().input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.interact_pos().or(i.pointer.latest_pos()),
                i.pointer.press_origin(),
            )
        });

        if pressed {
            self.drag_start = pointer_pos;
            self.max_drag_dist = 0.0;
        }
        if (down || released)
            && let (Some(start), Some(cur)) = (self.drag_start, pointer_pos)
        {
            self.max_drag_dist = self.max_drag_dist.max(start.distance(cur));
        }

        let settled = ui.ctx().output(|o| {
            o.commands.iter().rev().find_map(|cmd| match cmd {
                egui::OutputCommand::TextSelectionSettled(s) => Some(s.clone()),
                _ => None,
            })
        });
        if let Some(text) = settled
            && !text.trim().is_empty()
            && self.max_drag_dist >= QUOTE_MIN_DRAG_PX
            && let Some(pos) = pointer_pos
        {
            *self.sink.lock().unwrap() = Some(SettledSelection {
                text,
                pos,
                origin: self.drag_start.or(origin),
            });
            ui.ctx().request_repaint();
        }

        if released || (!down && !pressed) {
            self.drag_start = None;
            self.max_drag_dist = 0.0;
        }
    }
}

/// Devolve o intervalo inclusivo de chaves entre `anchor` e `target` dentro de `ordered`.
pub(super) fn select_range(ordered: &[String], anchor: Option<&str>, target: &str) -> Vec<String> {
    let Some(t_idx) = ordered.iter().position(|k| k == target) else {
        return vec![target.to_string()];
    };
    let a_idx = anchor
        .and_then(|a| ordered.iter().position(|k| k == a))
        .unwrap_or(t_idx);
    let (lo, hi) = if a_idx <= t_idx {
        (a_idx, t_idx)
    } else {
        (t_idx, a_idx)
    };
    ordered[lo..=hi].to_vec()
}
