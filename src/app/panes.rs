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
pub const MAX_PANES: usize = 4;
/// Espaço entre dois painéis, onde fica a alça do divisor.
pub const DIVIDER: f32 = 8.0;
/// Largura mínima de um painel (a janela estreita encolhe os dois por igual abaixo disso).
pub const MIN_PANE_WIDTH: f32 = 320.0;
/// Altura mínima de um painel (cabe a faixa, um pedaço da transcrição e o compositor).
pub const MIN_PANE_HEIGHT: f32 = 240.0;

/// Conversa mostrada num painel: provider e id.
pub type Conversation = (Provider, String);

/// O que a sidebar leva ao arrastar uma conversa (o payload de arrastar e soltar do egui).
#[derive(Debug, Clone)]
pub struct ThreadDrag {
    pub provider: Provider,
    pub id: String,
    pub title: String,
}

/// O que o cabeçalho de um painel leva ao ser arrastado (o payload de arrastar e soltar do egui).
#[derive(Debug, Clone)]
pub struct PaneDrag {
    /// Índice do painel arrastado em `Workspace::panes`.
    pub from: usize,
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
    /// Divide e abre a conversa acima do painel.
    Top,
    /// Divide e abre a conversa abaixo do painel.
    Bottom,
}

impl DropZone {
    /// Direção da divisão que esta zona cria (`None` no centro, que só substitui).
    pub fn dir(self) -> Option<Dir> {
        match self {
            DropZone::Left | DropZone::Right => Some(Dir::Row),
            DropZone::Top | DropZone::Bottom => Some(Dir::Column),
            DropZone::Center => None,
        }
    }

    /// A conversa nova fica antes (à esquerda ou em cima) da que já estava?
    pub fn new_first(self) -> bool {
        matches!(self, DropZone::Left | DropZone::Top)
    }
}

/// Como uma divisão dispõe os dois lados.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Dir {
    /// Lado a lado (o divisor é uma linha vertical).
    #[default]
    Row,
    /// Um sobre o outro (o divisor é uma linha horizontal).
    Column,
}

impl Dir {
    fn extent(self, rect: egui::Rect) -> f32 {
        match self {
            Dir::Row => rect.width(),
            Dir::Column => rect.height(),
        }
    }

    /// Tamanho mínimo de um painel nesta direção.
    fn min_pane(self) -> f32 {
        match self {
            Dir::Row => MIN_PANE_WIDTH,
            Dir::Column => MIN_PANE_HEIGHT,
        }
    }

    /// O retângulo comporta dois painéis nesta direção sem espremê-los?
    pub fn fits(self, rect: egui::Rect) -> bool {
        self.extent(rect) >= 2.0 * self.min_pane() + DIVIDER
    }
}

/// Lado para onde o foco se move com `Ctrl+Alt+setas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// Painel vizinho de `from` no lado `side`: o mais próximo que está inteiro desse lado e
/// compartilha parte da borda (em empate, o mais alinhado).
pub fn neighbor(rects: &[(usize, egui::Rect)], from: usize, side: Side) -> Option<usize> {
    let cur = rects.iter().find(|(i, _)| *i == from)?.1;
    rects
        .iter()
        .filter(|(i, _)| *i != from)
        .filter_map(|&(i, r)| {
            let (gap, overlap, offset) = match side {
                Side::Right => (
                    r.left() - cur.right(),
                    r.top() < cur.bottom() && r.bottom() > cur.top(),
                    (r.center().y - cur.center().y).abs(),
                ),
                Side::Left => (
                    cur.left() - r.right(),
                    r.top() < cur.bottom() && r.bottom() > cur.top(),
                    (r.center().y - cur.center().y).abs(),
                ),
                Side::Down => (
                    r.top() - cur.bottom(),
                    r.left() < cur.right() && r.right() > cur.left(),
                    (r.center().x - cur.center().x).abs(),
                ),
                Side::Up => (
                    cur.top() - r.bottom(),
                    r.left() < cur.right() && r.right() > cur.left(),
                    (r.center().x - cur.center().x).abs(),
                ),
            };
            (overlap && gap >= -1.0).then_some((i, gap, offset))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)))
        .map(|(i, _, _)| i)
}

/// Zona sob o ponteiro: terços das bordas dividem; o meio substitui. Os lados têm preferência
/// nos cantos. Sem espaço para dividir (máximo de painéis, ou o painel é pequeno demais para
/// dois), a zona vira o centro e o painel inteiro substitui.
pub fn drop_zone(rect: egui::Rect, pos: egui::Pos2, can_split: bool) -> DropZone {
    let tx = (pos.x - rect.left()) / rect.width().max(1.0);
    let ty = (pos.y - rect.top()) / rect.height().max(1.0);
    let zone = if tx < 0.3 {
        DropZone::Left
    } else if tx > 0.7 {
        DropZone::Right
    } else if ty < 0.3 {
        DropZone::Top
    } else if ty > 0.7 {
        DropZone::Bottom
    } else {
        DropZone::Center
    };
    match zone.dir() {
        Some(dir) if can_split && dir.fits(rect) => zone,
        _ => DropZone::Center,
    }
}

/// Dá para dividir este painel em alguma direção?
pub fn can_split_rect(rect: egui::Rect, can_split: bool) -> bool {
    can_split && (Dir::Row.fits(rect) || Dir::Column.fits(rect))
}

/// Área que a conversa vai ocupar se soltar nesta zona (para o realce durante o arrasto).
pub fn zone_rect(rect: egui::Rect, zone: DropZone) -> egui::Rect {
    let half_w = rect.width() / 2.0;
    let half_h = rect.height() / 2.0;
    match zone {
        DropZone::Left => egui::Rect::from_min_size(rect.min, egui::vec2(half_w, rect.height())),
        DropZone::Right => {
            egui::Rect::from_min_max(egui::pos2(rect.left() + half_w, rect.top()), rect.max)
        }
        DropZone::Top => egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), half_h)),
        DropZone::Bottom => {
            egui::Rect::from_min_max(egui::pos2(rect.left(), rect.top() + half_h), rect.max)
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
    /// Dois lados. `ratio` é a fatia do primeiro (esquerdo ou de cima).
    Split {
        #[serde(default)]
        dir: Dir,
        ratio: f32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// Áreas de uma divisão: o primeiro lado, a alça do divisor e o segundo lado.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitRects {
    pub a: egui::Rect,
    pub handle: egui::Rect,
    pub b: egui::Rect,
    /// Fatia do primeiro lado depois de respeitar os mínimos.
    pub ratio: f32,
}

/// Divide `rect` em dois lados com a alça no meio. Cada lado fica com ao menos `min_a` e `min_b`
/// de tamanho; se não couber, os dois encolhem na mesma proporção.
pub fn split_rects(rect: egui::Rect, dir: Dir, ratio: f32, min_a: f32, min_b: f32) -> SplitRects {
    let total = (dir.extent(rect) - DIVIDER).max(0.0);
    let (min_a, min_b) = if min_a + min_b > total && min_a + min_b > 0.0 {
        let k = total / (min_a + min_b);
        (min_a * k, min_b * k)
    } else {
        (min_a, min_b)
    };
    let first = (total * ratio).clamp(min_a, (total - min_b).max(min_a));
    let (a, handle, b) = match dir {
        Dir::Row => {
            let a = egui::Rect::from_min_size(rect.min, egui::vec2(first, rect.height()));
            let handle = egui::Rect::from_min_size(
                egui::pos2(a.right(), rect.top()),
                egui::vec2(DIVIDER, rect.height()),
            );
            let b = egui::Rect::from_min_max(egui::pos2(handle.right(), rect.top()), rect.max);
            (a, handle, b)
        }
        Dir::Column => {
            let a = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), first));
            let handle = egui::Rect::from_min_size(
                egui::pos2(rect.left(), a.bottom()),
                egui::vec2(rect.width(), DIVIDER),
            );
            let b = egui::Rect::from_min_max(egui::pos2(rect.left(), handle.bottom()), rect.max);
            (a, handle, b)
        }
    };
    let ratio = if total > 0.0 { first / total } else { 0.5 };
    SplitRects {
        a,
        handle,
        b,
        ratio,
    }
}

impl Layout {
    /// Troca a folha `target` por uma divisão com ela e `new`; `new_first` põe `new` antes
    /// (à esquerda ou em cima).
    fn split_leaf(&mut self, target: usize, new: usize, dir: Dir, new_first: bool) -> bool {
        match self {
            Layout::Leaf(i) if *i == target => {
                let (old, new) = (Layout::Leaf(target), Layout::Leaf(new));
                let (a, b) = if new_first { (new, old) } else { (old, new) };
                *self = Layout::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(a),
                    b: Box::new(b),
                };
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split { a, b, .. } => {
                a.split_leaf(target, new, dir, new_first)
                    || b.split_leaf(target, new, dir, new_first)
            }
        }
    }

    /// Tira a folha `idx`; a divisão que a continha some e o irmão ocupa o espaço. `None` se a
    /// árvore inteira era essa folha.
    fn remove(self, idx: usize) -> Option<Layout> {
        match self {
            Layout::Leaf(i) => (i != idx).then_some(Layout::Leaf(i)),
            Layout::Split { dir, ratio, a, b } => match (a.remove(idx), b.remove(idx)) {
                (Some(a), Some(b)) => Some(Layout::Split {
                    dir,
                    ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (a, b) => a.or(b),
            },
        }
    }

    /// Troca de lugar as folhas `a` e `b`.
    fn swap_leaves(&mut self, a: usize, b: usize) {
        match self {
            Layout::Leaf(i) if *i == a => *i = b,
            Layout::Leaf(i) if *i == b => *i = a,
            Layout::Leaf(_) => {}
            Layout::Split { a: x, b: y, .. } => {
                x.swap_leaves(a, b);
                y.swap_leaves(a, b);
            }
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

    /// Tamanho mínimo que esta árvore pede na direção `dir`.
    fn min_extent(&self, dir: Dir) -> f32 {
        match self {
            Layout::Leaf(_) => dir.min_pane(),
            Layout::Split { dir: d, a, b, .. } if *d == dir => {
                a.min_extent(dir) + DIVIDER + b.min_extent(dir)
            }
            Layout::Split { a, b, .. } => a.min_extent(dir).max(b.min_extent(dir)),
        }
    }

    /// Calcula a área de cada painel dentro de `rect`. `divider` recebe o id, a alça e a direção
    /// de cada divisor e devolve quanto o usuário o arrastou em pixels ao longo dela (a UI faz a
    /// interação; os testes passam um valor fixo).
    fn arrange(
        &mut self,
        rect: egui::Rect,
        id: egui::Id,
        divider: &mut dyn FnMut(egui::Id, egui::Rect, Dir) -> f32,
        out: &mut Vec<(usize, egui::Rect)>,
    ) {
        match self {
            Layout::Leaf(i) => out.push((*i, rect)),
            Layout::Split { dir, ratio, a, b } => {
                let dir = *dir;
                let total = (dir.extent(rect) - DIVIDER).max(1.0);
                let (min_a, min_b) = (a.min_extent(dir), b.min_extent(dir));
                let first = split_rects(rect, dir, *ratio, min_a, min_b);
                let delta = divider(id, first.handle, dir);
                *ratio = first.ratio + delta / total;
                let rects = split_rects(rect, dir, *ratio, min_a, min_b);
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
    /// Área de cada painel no último quadro desenhado (decide se cabe dividir mais um e para
    /// onde vai o foco com `Ctrl+Alt+setas`). Vazio antes do primeiro quadro.
    rects: Vec<(usize, egui::Rect)>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            panes: vec![Pane::default()],
            layout: Layout::Leaf(0),
            focused: 0,
            drawing_focus: None,
            rects: Vec::new(),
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

    /// Guarda a área de cada painel no quadro que acabou de ser desenhado.
    pub fn set_rects(&mut self, rects: &[(usize, egui::Rect)]) {
        self.rects = rects.to_vec();
    }

    /// Área inteira do painel `idx` no último quadro (com a faixa do cabeçalho).
    #[cfg(test)]
    pub fn pane_rect(&self, idx: usize) -> Option<egui::Rect> {
        self.rects.iter().find(|(i, _)| *i == idx).map(|(_, r)| *r)
    }

    /// Leva o foco ao painel vizinho no lado `side`. Devolve o painel que ficou em foco, se mudou.
    pub fn focus_toward(&mut self, side: Side) -> Option<usize> {
        let next = neighbor(&self.rects, self.focused, side)?;
        self.focused = next;
        Some(next)
    }

    /// Dá para dividir o painel `idx` na direção `dir`? Há espaço para mais um painel e o
    /// painel comporta dois. Antes do primeiro quadro não se sabe o tamanho: vale que sim.
    pub fn can_split_at(&self, idx: usize, dir: Dir) -> bool {
        self.can_split()
            && self
                .rects
                .iter()
                .find(|(i, _)| *i == idx)
                .is_none_or(|(_, r)| dir.fits(*r))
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
        if let Some(dir) = zone.dir()
            && self.can_split_at(target, dir)
        {
            let new = self.panes.len();
            self.panes.push(Pane {
                conversation: Some(conversation),
                ..Pane::default()
            });
            self.layout.split_leaf(target, new, dir, zone.new_first());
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
        if let Some(dir) = self.free_direction() {
            let new = self.panes.len();
            self.panes.push(Pane::default());
            self.layout.split_leaf(self.focused, new, dir, false);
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
        match self.free_direction() {
            Some(Dir::Row) => self.place(conversation, self.focused, DropZone::Right),
            Some(Dir::Column) => self.place(conversation, self.focused, DropZone::Bottom),
            None => {
                let target = self.other_pane();
                self.place(conversation, target, DropZone::Center)
            }
        }
    }

    /// Direção em que o painel em foco ainda pode ser dividido (lado a lado primeiro, depois um
    /// sobre o outro); `None` no máximo de painéis ou se a janela não comporta mais um.
    fn free_direction(&self) -> Option<Dir> {
        [Dir::Row, Dir::Column]
            .into_iter()
            .find(|&d| self.can_split_at(self.focused, d))
    }

    /// Um painel que não é o em foco (o próprio, se houver só um).
    fn other_pane(&self) -> usize {
        (0..self.panes.len())
            .find(|&i| i != self.focused)
            .unwrap_or(self.focused)
    }

    /// Move o painel `from` para a zona `zone` do painel `target`: nas bordas ele sai de onde
    /// estava e se divide com o alvo; no centro os dois trocam de lugar. Só a árvore muda: cada
    /// `Pane` (conversa, rascunho, anexos, rolagem) continua o mesmo, então um turno em andamento
    /// segue. Devolve se algo mudou (soltar sobre si mesmo, ou numa borda sem espaço para
    /// dividir, não faz nada). O painel movido fica em foco.
    pub fn move_pane(&mut self, from: usize, target: usize, zone: DropZone) -> bool {
        let n = self.panes.len();
        if from == target || from >= n || target >= n {
            return false;
        }
        match zone.dir() {
            None => self.layout.swap_leaves(from, target),
            Some(dir) => {
                let fits = self
                    .rects
                    .iter()
                    .find(|(i, _)| *i == target)
                    .is_none_or(|(_, r)| dir.fits(*r));
                if !fits {
                    return false;
                }
                let layout = std::mem::replace(&mut self.layout, Layout::Leaf(0));
                let Some(mut rest) = layout.clone().remove(from) else {
                    self.layout = layout;
                    return false;
                };
                rest.split_leaf(target, from, dir, zone.new_first());
                self.layout = rest;
            }
        }
        self.focused = from;
        self.rects.clear();
        true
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
        self.rects.clear();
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
        divider: &mut dyn FnMut(egui::Id, egui::Rect, Dir) -> f32,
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
