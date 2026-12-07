//! Abas dentro de um painel: cada painel guarda uma lista de conversas e mostra a ativa. As
//! outras seguem rodando em segundo plano (a `ChatSession` vive em `PrumoApp::chats`).
//!
//! O estado da aba ativa fica nos campos do próprio `Pane` (`conversation`, `idle`, `transcript`,
//! `layout`), como se o painel tivesse uma conversa só: todo o código que já lê o painel segue
//! valendo. As demais abas ficam em `Pane::tabs`, na ordem da barra; o lugar da ativa nessa lista
//! é um `Tab` vazio (só marca a posição). Painel com uma aba só tem `tabs` vazio.

use crate::chat::attachment::PendingAttachment;
use crate::transcript::Transcript;
use crate::ui::transcript::TranscriptLayout;

use super::{Conversation, IdleComposer, Pane, Workspace};

/// O estado de uma conversa aberta numa aba que não está à vista.
#[derive(Default)]
pub struct Tab {
    pub conversation: Option<Conversation>,
    pub idle: IdleComposer,
    pub transcript: Option<Transcript>,
    pub layout: TranscriptLayout,
}

impl Pane {
    /// Um painel com as conversas `conversations` em abas, a `active` à vista.
    pub fn with_tabs(conversations: Vec<Conversation>, active: usize) -> Pane {
        let active = active.min(conversations.len().saturating_sub(1));
        let mut pane = Pane {
            conversation: conversations.get(active).cloned(),
            ..Pane::default()
        };
        if conversations.len() > 1 {
            pane.tabs = conversations
                .into_iter()
                .enumerate()
                .map(|(i, c)| Tab {
                    conversation: (i != active).then_some(c),
                    ..Tab::default()
                })
                .collect();
            pane.active = active;
        }
        pane
    }

    fn take_state(&mut self) -> Tab {
        Tab {
            conversation: self.conversation.take(),
            idle: std::mem::take(&mut self.idle),
            transcript: self.transcript.take(),
            layout: std::mem::take(&mut self.layout),
        }
    }

    fn put_state(&mut self, tab: Tab) {
        self.conversation = tab.conversation;
        self.idle = tab.idle;
        self.transcript = tab.transcript;
        self.layout = tab.layout;
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len().max(1)
    }

    /// Posição da aba ativa na barra.
    pub fn active_tab(&self) -> usize {
        if self.tabs.is_empty() { 0 } else { self.active }
    }

    /// Conversa da aba `k` (a ativa lê dos campos do painel).
    pub fn tab_conversation(&self, k: usize) -> Option<&Conversation> {
        if k == self.active_tab() {
            self.conversation.as_ref()
        } else {
            self.tabs.get(k)?.conversation.as_ref()
        }
    }

    /// Alguma aba deste painel tem a conversa?
    pub fn holds(&self, conversation: &Conversation) -> bool {
        (0..self.tab_count()).any(|k| self.tab_conversation(k) == Some(conversation))
    }

    fn tab_of_id(&self, id: &str) -> Option<usize> {
        (0..self.tab_count()).find(|&k| self.tab_conversation(k).is_some_and(|(_, c)| c == id))
    }

    /// Mostra a aba `k`. Devolve se mudou.
    pub fn activate(&mut self, k: usize) -> bool {
        if self.tabs.is_empty() || k >= self.tabs.len() || k == self.active {
            return false;
        }
        let new = std::mem::take(&mut self.tabs[k]);
        let old = self.take_state();
        self.tabs[self.active] = old;
        self.put_state(new);
        self.active = k;
        true
    }

    /// Abre uma aba nova logo depois da ativa e a mostra. `None` abre uma aba vazia (a tela de
    /// nova conversa).
    pub fn push_tab(&mut self, conversation: Option<Conversation>) {
        if self.tabs.is_empty() {
            self.tabs.push(Tab::default());
            self.active = 0;
        }
        let old = self.take_state();
        self.tabs[self.active] = old;
        self.active += 1;
        self.tabs.insert(self.active, Tab::default());
        self.put_state(Tab {
            conversation,
            ..Tab::default()
        });
    }

    /// Fecha a aba `k` (a última que sobra não fecha). Fechar a ativa mostra a vizinha.
    pub fn close_tab(&mut self, k: usize) -> bool {
        if self.tabs.len() < 2 || k >= self.tabs.len() {
            return false;
        }
        self.tabs.remove(k);
        if k == self.active {
            let next = k.min(self.tabs.len() - 1);
            let state = std::mem::take(&mut self.tabs[next]);
            self.put_state(state);
            self.active = next;
        } else if k < self.active {
            self.active -= 1;
        }
        if self.tabs.len() == 1 {
            self.tabs.clear();
            self.active = 0;
        }
        true
    }

    /// Compositor ocioso da aba `k`.
    fn idle_of_mut(&mut self, k: usize) -> &mut IdleComposer {
        if self.tabs.is_empty() || k == self.active {
            &mut self.idle
        } else {
            &mut self.tabs[k].idle
        }
    }

    fn idle_of(&self, k: usize) -> &IdleComposer {
        if self.tabs.is_empty() || k == self.active {
            &self.idle
        } else {
            &self.tabs[k].idle
        }
    }
}

impl Workspace {
    /// Painel e aba que têm a conversa `id`.
    fn locate_id(&self, id: &str) -> Option<(usize, usize)> {
        self.panes
            .iter()
            .enumerate()
            .find_map(|(i, p)| p.tab_of_id(id).map(|k| (i, k)))
    }

    /// Compositor ocioso da conversa `id` (o da aba que a tem; o do painel em foco se nenhuma).
    pub fn idle(&self, id: &str) -> &IdleComposer {
        match self.locate_id(id) {
            Some((p, k)) => self.panes[p].idle_of(k),
            None => &self.panes[self.focused].idle,
        }
    }

    pub fn idle_mut(&mut self, id: &str) -> &mut IdleComposer {
        match self.locate_id(id) {
            Some((p, k)) => self.panes[p].idle_of_mut(k),
            None => &mut self.panes[self.focused].idle,
        }
    }

    /// Listas de anexos de todas as abas (o preparo de uma imagem termina em qualquer uma).
    pub fn idle_attachment_lists_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut Vec<PendingAttachment>> {
        self.panes.iter_mut().flat_map(|p| {
            std::iter::once(&mut p.idle.attachments)
                .chain(p.tabs.iter_mut().map(|t| &mut t.idle.attachments))
        })
    }

    /// Painel que já tem a conversa, em qualquer aba: uma conversa só pode estar em um lugar.
    pub fn pane_with(&self, conversation: &Conversation) -> Option<usize> {
        self.panes.iter().position(|p| p.holds(conversation))
    }

    /// Leva a conversa à vista: ativa a aba dela e dá o foco ao painel. `None` se não está aberta.
    pub fn reveal(&mut self, conversation: &Conversation) -> Option<usize> {
        let idx = self.pane_with(conversation)?;
        let pane = &mut self.panes[idx];
        if let Some(k) =
            (0..pane.tab_count()).find(|&k| pane.tab_conversation(k) == Some(conversation))
        {
            pane.activate(k);
        }
        self.focused = idx;
        Some(idx)
    }

    /// Algum painel precisa da faixa de cabeçalho: há mais de um, ou um tem abas.
    pub fn needs_chrome(&self) -> bool {
        self.panes.len() > 1 || self.panes.iter().any(|p| p.tab_count() > 1)
    }

    pub fn activate_tab(&mut self, pane: usize, tab: usize) {
        if let Some(p) = self.panes.get_mut(pane) {
            p.activate(tab);
            self.focused = pane;
        }
    }

    pub fn new_tab(&mut self, pane: usize) {
        if let Some(p) = self.panes.get_mut(pane) {
            p.push_tab(None);
            self.focused = pane;
        }
    }

    /// Fecha a aba; na última do painel fecha o painel (o último painel não fecha).
    pub fn close_tab(&mut self, pane: usize, tab: usize) -> bool {
        let Some(p) = self.panes.get_mut(pane) else {
            return false;
        };
        if p.close_tab(tab) {
            return true;
        }
        self.close(pane)
    }

    /// A conversa `old` passou a se chamar `new` (a sessão ganhou o id definitivo).
    pub fn rename_conversation(&mut self, old: &Conversation, new: Conversation) {
        for pane in &mut self.panes {
            if pane.conversation.as_ref() == Some(old) {
                pane.conversation = Some(new.clone());
            }
            for tab in &mut pane.tabs {
                if tab.conversation.as_ref() == Some(old) {
                    tab.conversation = Some(new.clone());
                }
            }
        }
    }

    /// Conversas abertas, painel por painel e aba por aba.
    pub fn open_conversations(&self) -> Vec<Option<Conversation>> {
        self.panes
            .iter()
            .flat_map(|p| (0..p.tab_count()).map(|k| p.tab_conversation(k).cloned()))
            .collect()
    }

    /// Tira das abas as conversas apagadas; numa aba única, esvazia o painel.
    pub fn drop_conversations(&mut self, gone: impl Fn(&Conversation) -> bool) {
        for pane in &mut self.panes {
            for k in (0..pane.tab_count()).rev() {
                if !pane.tab_conversation(k).is_some_and(&gone) {
                    continue;
                }
                if !pane.close_tab(k) {
                    pane.conversation = None;
                    pane.transcript = None;
                }
            }
        }
    }
}
