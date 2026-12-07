//! Painéis de conversa: o estado de tela de cada conversa aberta (qual é, a transcrição lida do
//! disco, a área onde o "Citar" vale e as alturas medidas) e a árvore que os dispõe na tela.
//! Veja `docs/v0.17.md`.

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::chat::attachment::PendingAttachment;
use crate::chat::codex_protocol::SkillInvocation;
use crate::chat::session::Quote;
use crate::model::Provider;
use crate::transcript::Transcript;
use crate::ui::transcript::TranscriptLayout;

use super::PrumoApp;

/// Quantos painéis cabem ao mesmo tempo.
pub const MAX_PANES: usize = 2;
/// Espaço entre dois painéis, onde fica a alça do divisor.
pub const DIVIDER: f32 = 8.0;
/// Largura mínima de um painel (a janela estreita encolhe os dois por igual abaixo disso).
pub const MIN_PANE_WIDTH: f32 = 320.0;

/// Conversa mostrada num painel: provider e id.
pub type Conversation = (Provider, String);

/// O que a sidebar leva ao arrastar uma conversa (o payload de arrastar e soltar do egui).
#[derive(Debug, Clone)]
pub struct ThreadDrag {
    pub provider: Provider,
    pub id: String,
    pub title: String,
}

/// Onde, dentro de um painel, a conversa arrastada foi solta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropZone {
    /// Divide e abre a conversa à esquerda do painel.
    Left,
    /// Substitui a conversa do painel.
    Center,
    /// Divide e abre a conversa à direita do painel.
    Right,
}

/// Zona sob o ponteiro: terços esquerdo e direito dividem; o meio substitui. Sem espaço para
/// dividir (máximo de painéis), o painel inteiro substitui.
pub fn drop_zone(rect: egui::Rect, pos: egui::Pos2, can_split: bool) -> DropZone {
    if !can_split {
        return DropZone::Center;
    }
    let t = (pos.x - rect.left()) / rect.width().max(1.0);
    if t < 0.3 {
        DropZone::Left
    } else if t > 0.7 {
        DropZone::Right
    } else {
        DropZone::Center
    }
}

/// Área que a conversa vai ocupar se soltar nesta zona (para o realce durante o arrasto).
pub fn zone_rect(rect: egui::Rect, zone: DropZone) -> egui::Rect {
    let half = rect.width() / 2.0;
    match zone {
        DropZone::Left => egui::Rect::from_min_size(rect.min, egui::vec2(half, rect.height())),
        DropZone::Right => {
            egui::Rect::from_min_max(egui::pos2(rect.left() + half, rect.top()), rect.max)
        }
        DropZone::Center => rect,
    }
}

/// Compositor de uma conversa que ainda não tem `ChatSession` (só o histórico foi aberto):
/// rascunho, citações e anexos ficam no painel, para cada painel ter o seu.
#[derive(Default)]
pub struct IdleComposer {
    pub draft: String,
    pub draft_skill: Option<(String, SkillInvocation)>,
    pub quotes: Vec<Quote>,
    pub attachments: Vec<PendingAttachment>,
}

/// Uma área de conversa: tudo o que a tela guarda por conversa aberta.
#[derive(Default)]
pub struct Pane {
    /// Compositor usado enquanto a conversa não tem `ChatSession`.
    pub idle: IdleComposer,
    /// Conversa mostrada neste painel.
    pub conversation: Option<Conversation>,
    /// Transcrição lida do arquivo (conversas sem `ChatSession`).
    pub transcript: Option<Transcript>,
    /// Área da transcrição no quadro atual (filtra seleções fora da conversa).
    pub transcript_rect: Option<egui::Rect>,
    /// Alturas medidas dos itens da transcrição (pula os fora da tela) e Markdown já formatado.
    pub layout: TranscriptLayout,
}

/// Como os painéis se dividem na tela: uma folha é um painel (índice em `Workspace::panes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Layout {
    Leaf(usize),
    /// Dois lados, um ao lado do outro. `ratio` é a fatia do lado esquerdo.
    Split {
        ratio: f32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// Áreas de uma divisão: o lado esquerdo, a alça do divisor e o lado direito.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitRects {
    pub a: egui::Rect,
    pub handle: egui::Rect,
    pub b: egui::Rect,
    /// Fatia do lado esquerdo depois de respeitar a largura mínima.
    pub ratio: f32,
}

/// Divide `rect` em dois lados com a alça no meio. Cada lado fica com ao menos `min` de largura;
/// se não couber, os dois dividem o espaço por igual.
pub fn split_rects(rect: egui::Rect, ratio: f32, min: f32) -> SplitRects {
    let total = (rect.width() - DIVIDER).max(0.0);
    let min = min.min(total / 2.0);
    let a_width = (total * ratio).clamp(min, total - min);
    let a = egui::Rect::from_min_size(rect.min, egui::vec2(a_width, rect.height()));
    let handle = egui::Rect::from_min_size(
        egui::pos2(a.right(), rect.top()),
        egui::vec2(DIVIDER, rect.height()),
    );
    let b = egui::Rect::from_min_max(egui::pos2(handle.right(), rect.top()), rect.max);
    let ratio = if total > 0.0 { a_width / total } else { 0.5 };
    SplitRects {
        a,
        handle,
        b,
        ratio,
    }
}

impl Layout {
    /// Troca a folha `target` por uma divisão com ela e `new`; `new_first` põe `new` à esquerda.
    fn split_leaf(&mut self, target: usize, new: usize, new_first: bool) -> bool {
        match self {
            Layout::Leaf(i) if *i == target => {
                let (old, new) = (Layout::Leaf(target), Layout::Leaf(new));
                let (a, b) = if new_first { (new, old) } else { (old, new) };
                *self = Layout::Split {
                    ratio: 0.5,
                    a: Box::new(a),
                    b: Box::new(b),
                };
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split { a, b, .. } => {
                a.split_leaf(target, new, new_first) || b.split_leaf(target, new, new_first)
            }
        }
    }

    /// Tira a folha `idx`; a divisão que a continha some e o irmão ocupa o espaço. `None` se a
    /// árvore inteira era essa folha.
    fn remove(self, idx: usize) -> Option<Layout> {
        match self {
            Layout::Leaf(i) => (i != idx).then_some(Layout::Leaf(i)),
            Layout::Split { ratio, a, b } => match (a.remove(idx), b.remove(idx)) {
                (Some(a), Some(b)) => Some(Layout::Split {
                    ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (a, b) => a.or(b),
            },
        }
    }

    /// Depois de apagar o painel `removed` do vetor, os índices maiores descem uma casa.
    fn shift_after(&mut self, removed: usize) {
        match self {
            Layout::Leaf(i) => {
                if *i > removed {
                    *i -= 1;
                }
            }
            Layout::Split { a, b, .. } => {
                a.shift_after(removed);
                b.shift_after(removed);
            }
        }
    }

    /// Calcula a área de cada painel dentro de `rect`. `divider` recebe o id e a alça de cada
    /// divisor e devolve quanto o usuário o arrastou em pixels (a UI faz a interação; os testes
    /// passam um valor fixo).
    fn arrange(
        &mut self,
        rect: egui::Rect,
        id: egui::Id,
        divider: &mut dyn FnMut(egui::Id, egui::Rect) -> f32,
        out: &mut Vec<(usize, egui::Rect)>,
    ) {
        match self {
            Layout::Leaf(i) => out.push((*i, rect)),
            Layout::Split { ratio, a, b } => {
                let total = (rect.width() - DIVIDER).max(1.0);
                let first = split_rects(rect, *ratio, MIN_PANE_WIDTH);
                let delta = divider(id, first.handle);
                *ratio = first.ratio + delta / total;
                let rects = split_rects(rect, *ratio, MIN_PANE_WIDTH);
                *ratio = rects.ratio;
                a.arrange(rects.a, id.with(0), divider, out);
                b.arrange(rects.b, id.with(1), divider, out);
            }
        }
    }
}

/// Os painéis abertos, como se dispõem e qual está em foco. Sempre tem ao menos um painel.
pub struct Workspace {
    panes: Vec<Pane>,
    layout: Layout,
    focused: usize,
    /// Foco de verdade enquanto os painéis são desenhados (durante o desenho de um painel,
    /// `focused` aponta para ele). `None` fora do desenho.
    drawing_focus: Option<usize>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            panes: vec![Pane::default()],
            layout: Layout::Leaf(0),
            focused: 0,
            drawing_focus: None,
        }
    }
}

impl Workspace {
    pub fn focused(&self) -> &Pane {
        &self.panes[self.focused]
    }

    pub fn focused_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.focused]
    }

    pub fn focused_index(&self) -> usize {
        self.focused
    }

    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }

    /// Guarda qual painel tem o foco de verdade durante o desenho (ou `None` ao terminar).
    pub fn set_drawing_focus(&mut self, real: Option<usize>) {
        self.drawing_focus = real;
    }

    /// O painel que está sendo desenhado é o que o usuário focou? Atalhos sem alvo (Esc para
    /// interromper, Ctrl+V sem campo em foco) só valem para ele, senão agiriam em todos os painéis.
    pub fn drawn_pane_is_focused(&self) -> bool {
        self.drawing_focus.is_none_or(|real| real == self.focused)
    }

    /// Algum painel mostra a conversa `id`?
    pub fn shows(&self, id: &str) -> bool {
        self.panes
            .iter()
            .any(|p| p.conversation.as_ref().is_some_and(|(_, c)| c == id))
    }

    pub fn set_focus(&mut self, idx: usize) {
        if idx < self.panes.len() {
            self.focused = idx;
        }
    }

    pub fn panes(&self) -> &[Pane] {
        &self.panes
    }

    #[cfg(test)]
    pub fn panes_mut(&mut self) -> &mut [Pane] {
        &mut self.panes
    }

    /// Painel cuja transcrição contém o ponto (no quadro atual).
    pub fn pane_containing(&self, pos: egui::Pos2) -> Option<&Pane> {
        self.panes
            .iter()
            .find(|p| p.transcript_rect.is_some_and(|r| r.contains(pos)))
    }

    /// Índice do painel que mostra a conversa `id`, ou o em foco se nenhum a mostra.
    fn pane_index_for(&self, id: &str) -> usize {
        self.panes
            .iter()
            .position(|p| p.conversation.as_ref().is_some_and(|(_, c)| c == id))
            .unwrap_or(self.focused)
    }

    /// Compositor ocioso da conversa `id` (o do painel que a mostra).
    pub fn idle(&self, id: &str) -> &IdleComposer {
        &self.panes[self.pane_index_for(id)].idle
    }

    pub fn idle_mut(&mut self, id: &str) -> &mut IdleComposer {
        let idx = self.pane_index_for(id);
        &mut self.panes[idx].idle
    }

    /// Listas de anexos de todos os painéis (o preparo de uma imagem termina em qualquer uma).
    pub fn idle_attachment_lists_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut Vec<PendingAttachment>> {
        self.panes.iter_mut().map(|p| &mut p.idle.attachments)
    }

    /// Painel que já mostra a conversa: uma conversa só pode estar em um lugar.
    pub fn pane_with(&self, conversation: &Conversation) -> Option<usize> {
        self.panes
            .iter()
            .position(|p| p.conversation.as_ref() == Some(conversation))
    }

    /// Esquece a área de todas as transcrições; cada painel a preenche de novo ao desenhar.
    pub fn clear_rects(&mut self) {
        for pane in &mut self.panes {
            pane.transcript_rect = None;
        }
    }

    pub fn can_split(&self) -> bool {
        self.panes.len() < MAX_PANES
    }

    /// Mostra a conversa no painel `target`, conforme a zona onde foi solta, e dá o foco a ela.
    /// Se já estiver aberta em algum painel, só leva o foco até ele (nunca duplica a sessão).
    /// Sem espaço para dividir, a conversa substitui a do painel. Devolve o painel que a mostra.
    pub fn place(&mut self, conversation: Conversation, target: usize, zone: DropZone) -> usize {
        if let Some(idx) = self.pane_with(&conversation) {
            self.focused = idx;
            return idx;
        }
        let target = target.min(self.panes.len() - 1);
        if zone != DropZone::Center && self.can_split() {
            let new = self.panes.len();
            self.panes.push(Pane {
                conversation: Some(conversation),
                ..Pane::default()
            });
            self.layout.split_leaf(target, new, zone == DropZone::Left);
            self.focused = new;
            return new;
        }
        let pane = &mut self.panes[target];
        pane.conversation = Some(conversation);
        pane.transcript = None;
        self.focused = target;
        target
    }

    /// Painel que ocupa o lugar de uma conversa nova "ao lado": um painel vazio à direita do que
    /// está em foco ou, no máximo de painéis, o que não está em foco, esvaziado.
    pub fn open_empty_beside(&mut self) -> usize {
        if self.can_split() {
            let new = self.panes.len();
            self.panes.push(Pane::default());
            self.layout.split_leaf(self.focused, new, false);
            self.focused = new;
            return new;
        }
        let target = self.other_pane();
        let pane = &mut self.panes[target];
        pane.conversation = None;
        pane.transcript = None;
        self.focused = target;
        target
    }

    /// Mostra a conversa ao lado da que está em foco e dá o foco a ela. Se já estiver aberta,
    /// só leva o foco até ela. Com o máximo de painéis, ocupa o painel que não está em foco.
    pub fn open_beside(&mut self, conversation: Conversation) -> usize {
        if self.can_split() {
            return self.place(conversation, self.focused, DropZone::Right);
        }
        let target = self.other_pane();
        self.place(conversation, target, DropZone::Center)
    }

    /// Um painel que não é o em foco (o próprio, se houver só um).
    fn other_pane(&self) -> usize {
        (0..self.panes.len())
            .find(|&i| i != self.focused)
            .unwrap_or(self.focused)
    }

    /// Fecha o painel `idx` (o último que sobra não fecha). Devolve se fechou.
    pub fn close(&mut self, idx: usize) -> bool {
        if self.panes.len() <= 1 || idx >= self.panes.len() {
            return false;
        }
        let layout = std::mem::replace(&mut self.layout, Layout::Leaf(0));
        let mut layout = layout.remove(idx).unwrap_or(Layout::Leaf(0));
        layout.shift_after(idx);
        self.layout = layout;
        self.panes.remove(idx);
        self.focused = if self.focused > idx {
            self.focused - 1
        } else {
            self.focused.min(self.panes.len() - 1)
        };
        true
    }

    /// Calcula a área de cada painel (índice, retângulo) dentro de `rect`.
    pub fn arrange(
        &mut self,
        rect: egui::Rect,
        id: egui::Id,
        divider: &mut dyn FnMut(egui::Id, egui::Rect) -> f32,
    ) -> Vec<(usize, egui::Rect)> {
        let mut out = Vec::with_capacity(self.panes.len());
        self.layout.arrange(rect, id, divider, &mut out);
        out
    }

    /// A conversa `old` passou a se chamar `new` (a sessão ganhou o id definitivo).
    pub fn rename_conversation(&mut self, old: &Conversation, new: Conversation) {
        for pane in &mut self.panes {
            if pane.conversation.as_ref() == Some(old) {
                pane.conversation = Some(new.clone());
            }
        }
    }

    /// Conversas abertas, na ordem dos painéis.
    pub fn open_conversations(&self) -> Vec<Option<Conversation>> {
        self.panes.iter().map(|p| p.conversation.clone()).collect()
    }

    /// Esvazia os painéis cuja conversa foi apagada.
    pub fn drop_conversations(&mut self, gone: impl Fn(&Conversation) -> bool) {
        for pane in &mut self.panes {
            if pane.conversation.as_ref().is_some_and(&gone) {
                pane.conversation = None;
                pane.transcript = None;
            }
        }
    }
}

impl PrumoApp {
    /// Conversa do painel em foco: a que a sidebar marca e a que os atalhos e painéis laterais
    /// seguem.
    pub fn selected(&self) -> Option<&Conversation> {
        self.workspace.focused().conversation.as_ref()
    }

    /// Mostra a conversa no painel em foco, ou leva o foco ao painel que já a mostra.
    pub fn set_selected(&mut self, conversation: Option<Conversation>) {
        if let Some(conv) = &conversation
            && let Some(idx) = self.workspace.pane_with(conv)
        {
            self.workspace.set_focus(idx);
            return;
        }
        self.workspace.focused_mut().conversation = conversation;
    }
}

mod saved;
#[cfg(test)]
pub use saved::SavedPane;
pub use saved::SavedPanes;

#[cfg(test)]
mod tests;
