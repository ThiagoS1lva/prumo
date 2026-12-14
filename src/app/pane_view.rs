//! Desenho dos painéis de conversa: a área central dividida, o divisor arrastável, o foco por
//! clique e o botão de fechar. Com um painel só, desenha exatamente como antes.

use eframe::egui;

use crate::i18n::Language;
use crate::model::Provider;
use crate::ui::style;

use super::pane_status::{STRIP_GAP, STRIP_HEIGHT};
use super::pane_tabs::{BarEvent, PANE_BAR_HEIGHT, pane_bar, truncated_galley};
use super::panes::{Dir, DropZone, PaneDrag, Side, ThreadDrag, drop_zone, zone_rect};
use super::{Action, PrumoApp};

impl PrumoApp {
    pub(super) fn central(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let area = ui.available_rect_before_wrap();
        let rects = if !self.workspace.needs_chrome() {
            self.draw_pane(ui, ctx);
            vec![(0, area)]
        } else if self.shows_status_strip() {
            // A faixa de status fica no pé; os painéis dividem o que sobra.
            let strip = egui::Rect::from_min_max(
                egui::pos2(area.left(), area.bottom() - STRIP_HEIGHT),
                area.max,
            );
            let panes_area = egui::Rect::from_min_max(
                area.min,
                egui::pos2(area.right(), strip.top() - STRIP_GAP),
            );
            let rects = self.draw_split(ui, ctx, panes_area);
            self.status_strip(ui, strip);
            ui.advance_cursor_after_rect(area);
            rects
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
            let tabs = self.tab_infos(idx);
            let active = self.workspace.panes()[idx].active_tab();
            // A faixa encosta no conteúdo: sem o espaço entre itens depois dela.
            let gap = child.spacing().item_spacing.y;
            child.spacing_mut().item_spacing.y = 0.0;
            let (bar, _) = child.allocate_exact_size(
                egui::vec2(child.available_width(), PANE_BAR_HEIGHT),
                egui::Sense::hover(),
            );
            child.spacing_mut().item_spacing.y = gap;
            let lang = self.config.language;
            let action = match pane_bar(&mut child, lang, bar, idx, &tabs, active, shared_folder) {
                BarEvent::None => None,
                BarEvent::ClosePane => Some(Action::ClosePane(idx)),
                BarEvent::Activate(k) => Some(Action::ActivateTab(idx, k)),
                BarEvent::CloseTab(k) => Some(Action::CloseTab(idx, k)),
                BarEvent::NewTab => Some(Action::NewTab(idx)),
            };
            self.actions.extend(action);
            self.draw_pane(&mut child, ctx);
            let focused = idx == focus;
            if rects.len() > 1 {
                ui.painter().rect_stroke(
                    rect,
                    egui::CornerRadius::same(8),
                    egui::Stroke::new(
                        1.0,
                        if focused {
                            style::PRUMO.gamma_multiply(0.55)
                        } else {
                            style::BORDER_STRONG
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
            }
        }
        self.workspace.set_focus(focus);
        self.workspace.set_drawing_focus(None);
        ui.advance_cursor_after_rect(area);
        rects
    }

    /// `Ctrl+Alt+setas` leva o foco ao painel vizinho (e ao compositor dele); `Ctrl+Shift+W`
    /// fecha a aba em foco (ou o painel, se ele tem uma aba só) quando há o que fechar.
    pub(super) fn pane_shortcuts(&mut self, ctx: &egui::Context) {
        if !self.workspace.needs_chrome() {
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
            let pane = self.workspace.focused_index();
            let tabs = self.workspace.focused().tab_count();
            self.actions.push(if tabs > 1 {
                Action::CloseTab(pane, self.workspace.focused().active_tab())
            } else {
                Action::ClosePane(pane)
            });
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
        let lang = self.config.language;
        let released = ctx.input(|i| i.pointer.any_released());
        let over = rects.iter().find(|(_, r)| r.contains(pos));
        let (title, provider) = if let Some(drag) = &thread {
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
                    _ if already_open => {
                        lang.t("Ir para a conversa aberta", "Go to open conversation")
                    }
                    DropZone::Center if empty => lang.t("Abrir aqui", "Open here"),
                    DropZone::Center => lang.t("Abrir em nova aba", "Open in new tab"),
                    side => zone_label(lang, side, true),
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
            (drag.title.clone(), Some(drag.provider))
        } else {
            let drag = pane.expect("um dos dois payloads existe");
            // Sobre o próprio painel não há o que mover; sobre os outros vale a mesma divisão.
            if let Some(&(idx, rect)) = over
                && idx != drag.from
            {
                let zone = drop_zone(rect, pos, true);
                let label = match zone {
                    DropZone::Center => lang.t("Trocar de lugar", "Swap panes"),
                    side => zone_label(lang, side, false),
                };
                paint_zone(&painter, rect, zone, label);
                if released && egui::DragAndDrop::take_payload::<PaneDrag>(ctx).is_some() {
                    self.actions.push(Action::MovePane(drag.from, idx, zone));
                }
            }
            let provider = self.workspace.panes()[drag.from]
                .conversation
                .as_ref()
                .map(|c| c.0);
            (drag.title.clone(), provider)
        };
        paint_drag_card(&painter, pos, &title, provider);
    }

    /// Conversa solta num painel: divide, ou abre numa aba nova se for no centro (e nunca
    /// duplica a sessão).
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

/// Rótulo de uma zona de borda: "Abrir à esquerda", "Mover para cima"...
fn zone_label(lang: Language, zone: DropZone, open: bool) -> &'static str {
    match (zone, open) {
        (DropZone::Left, true) => lang.t("Abrir à esquerda", "Open on left"),
        (DropZone::Right, true) => lang.t("Abrir à direita", "Open on right"),
        (DropZone::Top, true) => lang.t("Abrir acima", "Open above"),
        (DropZone::Bottom, true) => lang.t("Abrir abaixo", "Open below"),
        (DropZone::Left, false) => lang.t("Mover para a esquerda", "Move left"),
        (DropZone::Right, false) => lang.t("Mover para a direita", "Move right"),
        (DropZone::Top, false) => lang.t("Mover para cima", "Move up"),
        _ => lang.t("Mover para baixo", "Move down"),
    }
}

/// Realça a área que a conversa vai ocupar se soltar na zona, com o rótulo no meio dela.
/// Cartão da conversa flutuando junto ao ponteiro (como o item da sidebar "solto" da lista):
/// sombra, ponto do agente e título cortado.
fn paint_drag_card(
    painter: &egui::Painter,
    pos: egui::Pos2,
    title: &str,
    provider: Option<Provider>,
) {
    // O ponteiro fica no centro do cartão.
    let card = egui::Rect::from_center_size(pos, egui::vec2(250.0, 38.0));
    painter.add(
        egui::Shadow {
            offset: [0, 6],
            blur: 16,
            spread: 0,
            color: egui::Color32::from_black_alpha(110),
        }
        .as_shape(card, 10),
    );
    painter.rect_filled(card, 10, style::BG_SURFACE);
    painter.rect_stroke(
        card,
        10,
        egui::Stroke::new(1.0, style::BORDER_STRONG),
        egui::StrokeKind::Inside,
    );
    let mid = card.center().y;
    let dot = provider.map_or(style::TEXT_MUTED, style::accent_of);
    painter.circle_filled(egui::pos2(card.left() + 16.0, mid), 4.5, dot);
    let galley = truncated_galley(
        painter,
        title,
        13.0,
        style::TEXT_PRIMARY,
        card.width() - 42.0,
    );
    painter.galley(
        egui::pos2(card.left() + 30.0, mid - galley.size().y / 2.0),
        galley,
        style::TEXT_PRIMARY,
    );
}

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
