//! Desenho dos painéis de conversa: a área central dividida, o divisor arrastável, o foco por
//! clique e o botão de fechar. Com um painel só, desenha exatamente como antes.

use eframe::egui;

use crate::model::Provider;
use crate::ui::{style, widgets};

use super::panes::{
    Dir, DropZone, PaneDrag, Side, ThreadDrag, can_split_rect, drop_zone, zone_rect,
};
use super::{Action, PrumoApp};

/// Altura da faixa com o botão de fechar no alto de cada painel.
const PANE_BAR_HEIGHT: f32 = 24.0;

impl PrumoApp {
    pub(super) fn central(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let area = ui.available_rect_before_wrap();
        let rects = if self.workspace.pane_count() == 1 {
            self.draw_pane(ui, ctx);
            vec![(0, area)]
        } else {
            self.draw_split(ui, ctx, area)
        };
        self.workspace.set_rects(&rects);
        self.drag_overlay(ctx, &rects);
    }

    /// Vários painéis: divide `area`, desenha cada um e devolve as áreas (índice, retângulo).
    fn draw_split(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        area: egui::Rect,
    ) -> Vec<(usize, egui::Rect)> {
        let base = ui.scope_id().with("paineis");
        let rects = self.workspace.arrange(area, base, &mut |id, handle, dir| {
            divider(ui, id, handle, dir)
        });
        let pressed = ctx.input(|i| {
            i.pointer
                .primary_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        let mut focus = self.workspace.focused_index();
        if let Some(p) = pressed
            && let Some(&(idx, _)) = rects.iter().find(|(_, r)| r.contains(p))
        {
            focus = idx;
        }
        self.workspace.set_drawing_focus(Some(focus));
        let shared_folder = self.panes_share_folder();
        for &(idx, rect) in &rects {
            // Os painéis e o que mora neles leem "a conversa em foco": durante o desenho de um
            // painel, o foco é ele; o foco de verdade volta no fim.
            self.workspace.set_focus(idx);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min))
                    .scope_id(base.with(("painel", idx))),
            );
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            let title = self.pane_title(idx);
            if pane_bar(&mut child, idx, title, shared_folder) {
                self.actions.push(Action::ClosePane(idx));
            }
            self.draw_pane(&mut child, ctx);
            let focused = idx == focus;
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(8),
                egui::Stroke::new(
                    if focused { 1.5 } else { 1.0 },
                    if focused {
                        style::PRUMO
                    } else {
                        style::BORDER_STRONG
                    },
                ),
                egui::StrokeKind::Inside,
            );
        }
        self.workspace.set_focus(focus);
        self.workspace.set_drawing_focus(None);
        ui.advance_cursor_after_rect(area);
        rects
    }

    /// `Ctrl+Alt+setas` leva o foco ao painel vizinho (e ao compositor dele); `Ctrl+Shift+W`
    /// fecha o painel em foco quando há mais de um.
    pub(super) fn pane_shortcuts(&mut self, ctx: &egui::Context) {
        if self.workspace.pane_count() < 2 {
            return;
        }
        let nav = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
        let side = ctx.input_mut(|i| {
            [
                (egui::Key::ArrowLeft, Side::Left),
                (egui::Key::ArrowRight, Side::Right),
                (egui::Key::ArrowUp, Side::Up),
                (egui::Key::ArrowDown, Side::Down),
            ]
            .into_iter()
            .find(|(key, _)| i.consume_key(nav, *key))
            .map(|(_, side)| side)
        });
        if let Some(side) = side
            && self.workspace.focus_toward(side).is_some()
            && let Some((_, id)) = self.selected().cloned()
        {
            crate::ui::transcript::request_keys::focus_composer(ctx, &id);
        }
        let close = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        if ctx.input_mut(|i| i.consume_key(close, egui::Key::W)) {
            self.actions
                .push(Action::ClosePane(self.workspace.focused_index()));
        }
    }

    /// Todos os painéis têm conversa e trabalham na mesma pasta (o risco é dois agentes editarem
    /// os mesmos arquivos).
    pub(super) fn panes_share_folder(&self) -> bool {
        let folders: Vec<Option<String>> = self
            .workspace
            .panes()
            .iter()
            .map(|p| {
                let (_, id) = p.conversation.as_ref()?;
                self.active_cwd(id).map(|cwd| crate::projects::norm(&cwd))
            })
            .collect();
        folders.len() > 1 && folders[0].is_some() && folders.iter().all(|f| *f == folders[0])
    }

    /// Conversa da sidebar ou painel (pelo cabeçalho) arrastado sobre o chat: realça a zona de
    /// soltura sob o ponteiro e, ao soltar, pede a ação. `Esc` cancela (o egui descarta o payload).
    fn drag_overlay(&mut self, ctx: &egui::Context, rects: &[(usize, egui::Rect)]) {
        let thread = egui::DragAndDrop::payload::<ThreadDrag>(ctx);
        let pane = egui::DragAndDrop::payload::<PaneDrag>(ctx);
        if thread.is_none() && pane.is_none() {
            return;
        }
        let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else {
            return;
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("arrastar_conversa"),
        ));
        let released = ctx.input(|i| i.pointer.any_released());
        let over = rects.iter().find(|(_, r)| r.contains(pos));
        let title = if let Some(drag) = &thread {
            let conversation = (drag.provider, drag.id.clone());
            let already_open = self.workspace.pane_with(&conversation).is_some();
            if let Some(&(idx, rect)) = over {
                let zone = if already_open {
                    DropZone::Center
                } else {
                    drop_zone(rect, pos, self.workspace.can_split())
                };
                let empty = self.workspace.panes()[idx].conversation.is_none();
                let label = match zone {
                    _ if already_open => "Ir para a conversa aberta",
                    DropZone::Center if empty => "Abrir aqui",
                    DropZone::Center if !can_split_rect(rect, self.workspace.can_split()) => {
                        "Substituir (sem espaço para dividir)"
                    }
                    DropZone::Center => "Substituir esta conversa",
                    side => zone_label(side, "Abrir"),
                };
                paint_zone(&painter, rect, zone, label);
                if released && let Some(drag) = egui::DragAndDrop::take_payload::<ThreadDrag>(ctx) {
                    self.actions.push(Action::PlaceInPane(
                        drag.provider,
                        drag.id.clone(),
                        idx,
                        zone,
                    ));
                }
            }
            drag.title.clone()
        } else {
            let drag = pane.expect("um dos dois payloads existe");
            // Sobre o próprio painel não há o que mover; sobre os outros vale a mesma divisão.
            if let Some(&(idx, rect)) = over
                && idx != drag.from
            {
                let zone = drop_zone(rect, pos, true);
                let label = match zone {
                    DropZone::Center => "Trocar de lugar",
                    side => zone_label(side, "Mover"),
                };
                paint_zone(&painter, rect, zone, label);
                if released && egui::DragAndDrop::take_payload::<PaneDrag>(ctx).is_some() {
                    self.actions.push(Action::MovePane(drag.from, idx, zone));
                }
            }
            drag.title.clone()
        };
        // Etiqueta com o título junto ao ponteiro, para o arrasto não parecer vazio.
        let galley =
            painter.layout_no_wrap(title, egui::FontId::proportional(13.0), style::TEXT_PRIMARY);
        let chip = egui::Rect::from_min_size(
            pos + egui::vec2(14.0, 14.0),
            galley.size() + egui::vec2(16.0, 8.0),
        );
        painter.rect_filled(chip, 6, style::BG_SURFACE);
        painter.rect_stroke(
            chip,
            6,
            egui::Stroke::new(1.0, style::BORDER_STRONG),
            egui::StrokeKind::Inside,
        );
        painter.galley(chip.min + egui::vec2(8.0, 4.0), galley, style::TEXT_PRIMARY);
    }

    /// Título da conversa do painel `idx` (para a etiqueta do arrasto).
    fn pane_title(&self, idx: usize) -> String {
        let Some((_, id)) = &self.workspace.panes()[idx].conversation else {
            return "Painel vazio".into();
        };
        self.chats
            .get(id)
            .and_then(|c| c.title.clone())
            .or_else(|| {
                self.threads
                    .iter()
                    .find(|t| t.id == *id)
                    .map(|t| t.title.clone())
            })
            .unwrap_or_else(|| "Conversa".into())
    }

    /// Conversa solta num painel: divide ou substitui conforme a zona (e nunca duplica a sessão).
    pub(super) fn place_in_pane(
        &mut self,
        provider: Provider,
        id: String,
        target: usize,
        zone: DropZone,
    ) {
        self.multi_selected.clear();
        self.workspace.place((provider, id), target, zone);
        self.md_viewer.close();
    }

    pub(super) fn close_pane(&mut self, idx: usize) {
        if self.workspace.close(idx) {
            self.md_viewer.close();
        }
    }

    /// Abre a conversa ao lado da que está em foco (ou leva o foco até ela, se já estiver aberta).
    pub(super) fn open_in_pane(&mut self, provider: Provider, id: String) {
        self.multi_selected.clear();
        self.workspace.open_beside((provider, id));
        self.md_viewer.close();
    }
}

/// Faixa fina no alto de cada painel (só com mais de um): botão de fechar e, se os painéis
/// trabalham na mesma pasta, um aviso discreto. Arrastar a faixa move o painel. Devolve se
/// clicou em fechar.
fn pane_bar(ui: &mut egui::Ui, idx: usize, title: String, shared_folder: bool) -> bool {
    let bar = egui::Rect::from_min_size(
        ui.cursor().min,
        egui::vec2(ui.available_width(), PANE_BAR_HEIGHT),
    );
    // Registrada antes dos botões, para o de fechar ficar por cima dela.
    let grip = ui
        .interact(
            bar,
            ui.scope_id().with("arrastar_painel"),
            egui::Sense::drag(),
        )
        .on_hover_cursor(egui::CursorIcon::Grab);
    grip.dnd_set_drag_payload(PaneDrag { from: idx, title });
    let mut close = false;
    ui.allocate_ui_with_layout(
        egui::vec2(bar.width(), PANE_BAR_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.add_space(4.0);
            close =
                style::icon_button_small(ui, widgets::SolarIcon::Close, "Fechar painel").clicked();
            if shared_folder {
                ui.label(
                    egui::RichText::new("Mesma pasta do outro painel")
                        .size(11.5)
                        .color(style::AMBER),
                )
                .on_hover_text(
                    "Os dois agentes trabalham na mesma pasta e podem editar os mesmos arquivos.",
                );
            }
        },
    );
    close
}

/// Rótulo de uma zona de borda: "Abrir à esquerda", "Mover para cima"...
fn zone_label(zone: DropZone, verb: &str) -> &'static str {
    match (zone, verb) {
        (DropZone::Left, "Abrir") => "Abrir à esquerda",
        (DropZone::Right, "Abrir") => "Abrir à direita",
        (DropZone::Top, "Abrir") => "Abrir acima",
        (DropZone::Bottom, "Abrir") => "Abrir abaixo",
        (DropZone::Left, _) => "Mover para a esquerda",
        (DropZone::Right, _) => "Mover para a direita",
        (DropZone::Top, _) => "Mover para cima",
        _ => "Mover para baixo",
    }
}

/// Realça a área que a conversa vai ocupar se soltar na zona, com o rótulo no meio dela.
fn paint_zone(painter: &egui::Painter, rect: egui::Rect, zone: DropZone, label: &str) {
    let target = zone_rect(rect, zone).shrink(4.0);
    painter.rect_filled(target, 8, style::PRUMO.gamma_multiply(0.16));
    painter.rect_stroke(
        target,
        8,
        egui::Stroke::new(1.5, style::PRUMO),
        egui::StrokeKind::Inside,
    );
    painter.text(
        target.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(15.0),
        style::TEXT_PRIMARY,
    );
}

/// Alça entre dois painéis: devolve quanto o usuário a arrastou neste quadro, ao longo da
/// direção da divisão (horizontal para painéis lado a lado, vertical para empilhados).
fn divider(ui: &egui::Ui, id: egui::Id, handle: egui::Rect, dir: Dir) -> f32 {
    let (cursor, line) = match dir {
        Dir::Row => (
            egui::CursorIcon::ResizeHorizontal,
            egui::vec2(2.0, handle.height()),
        ),
        Dir::Column => (
            egui::CursorIcon::ResizeVertical,
            egui::vec2(handle.width(), 2.0),
        ),
    };
    let resp = ui
        .interact(handle, id, egui::Sense::drag())
        .on_hover_cursor(cursor);
    if resp.hovered() || resp.dragged() {
        ui.painter().rect_filled(
            egui::Rect::from_center_size(handle.center(), line),
            1,
            style::BORDER_STRONG,
        );
    }
    if resp.dragged() {
        match dir {
            Dir::Row => resp.drag_delta().x,
            Dir::Column => resp.drag_delta().y,
        }
    } else {
        0.0
    }
}
