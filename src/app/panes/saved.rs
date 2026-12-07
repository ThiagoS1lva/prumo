//! Layout dos painéis no `config.toml`: quais conversas estão abertas, como se dividem e qual
//! tem o foco. A conversa em si não é salva, só o provider e o id; ao reabrir, a que sumiu
//! (apagada, arquivada) é descartada e a divisão se recolhe.

use serde::{Deserialize, Serialize};

use crate::model::Provider;

use super::{Conversation, Layout, MAX_PANES, Pane, Workspace};

/// Uma conversa numa aba.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    pub provider: Provider,
    pub id: String,
}

/// Um painel: a conversa à vista e, com mais de uma aba, a lista delas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPane {
    /// Conversa da aba ativa.
    pub provider: Provider,
    pub id: String,
    /// Todas as abas, na ordem (só com mais de uma; a ativa também está aqui).
    #[serde(default, rename = "aba", skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<SavedTab>,
    /// Posição da aba ativa em `tabs`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub active: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl SavedPane {
    #[cfg(test)]
    pub fn new(provider: Provider, id: impl Into<String>) -> Self {
        Self {
            provider,
            id: id.into(),
            tabs: Vec::new(),
            active: 0,
        }
    }

    /// As conversas do painel, na ordem das abas, e qual está ativa.
    fn conversations(&self) -> (Vec<Conversation>, usize) {
        if self.tabs.is_empty() {
            return (vec![(self.provider, self.id.clone())], 0);
        }
        let list = self
            .tabs
            .iter()
            .map(|t| (t.provider, t.id.clone()))
            .collect();
        (list, self.active.min(self.tabs.len() - 1))
    }
}

/// Tabela `[paineis]` do `config.toml`. Só vale com dois ou mais painéis, ou com um painel de
/// várias abas: com uma conversa só, o app abre sem conversa selecionada, como sempre abriu.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SavedPanes {
    /// Índice (em `panes`) do painel que estava em foco.
    #[serde(default)]
    pub focus: usize,
    /// Como os painéis se dividem; as folhas são índices de `panes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Layout>,
    #[serde(default, rename = "painel", skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<SavedPane>,
}

impl Layout {
    fn leaves(&self, out: &mut Vec<usize>) {
        match self {
            Layout::Leaf(i) => out.push(*i),
            Layout::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    /// Proporção que não é número (config editada à mão) volta ao meio.
    fn sanitize(&mut self) {
        if let Layout::Split { ratio, a, b, .. } = self {
            if !ratio.is_finite() {
                *ratio = 0.5;
            }
            a.sanitize();
            b.sanitize();
        }
    }
}

impl Pane {
    /// Conversas das abas (as abas vazias não entram) e a posição da ativa entre elas.
    fn saved_conversations(&self) -> (Vec<Conversation>, usize) {
        let list: Vec<Conversation> = (0..self.tab_count())
            .filter_map(|k| self.tab_conversation(k).cloned())
            .collect();
        let active = self
            .conversation
            .as_ref()
            .and_then(|c| list.iter().position(|x| x == c))
            .unwrap_or(0);
        (list, active)
    }
}

impl Workspace {
    /// O que vai para o `config.toml`: só os painéis com conversa (um painel vazio não tem o que
    /// reabrir) e só com dois ou mais painéis ou com abas.
    pub fn to_saved(&self) -> SavedPanes {
        let saved: Vec<(usize, Vec<Conversation>, usize)> = (0..self.panes.len())
            .filter_map(|i| {
                let (list, active) = self.panes[i].saved_conversations();
                (!list.is_empty()).then_some((i, list, active))
            })
            .collect();
        if saved.len() < 2 && !saved.iter().any(|(_, list, _)| list.len() > 1) {
            return SavedPanes::default();
        }
        let filled: Vec<usize> = saved.iter().map(|(i, _, _)| *i).collect();
        let mut layout = self.layout.clone();
        for idx in (0..self.panes.len()).rev() {
            if !filled.contains(&idx) {
                let Some(rest) = layout.remove(idx) else {
                    return SavedPanes::default();
                };
                layout = rest;
                layout.shift_after(idx);
            }
        }
        let focus = filled.iter().position(|&i| i == self.focused).unwrap_or(0);
        SavedPanes {
            focus,
            layout: Some(layout),
            panes: saved
                .into_iter()
                .map(|(_, list, active)| {
                    let (provider, id) = list[active].clone();
                    let tabs = if list.len() > 1 {
                        list.into_iter()
                            .map(|(provider, id)| SavedTab { provider, id })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    SavedPane {
                        provider,
                        id,
                        tabs,
                        active,
                    }
                })
                .collect(),
        }
    }

    /// Refaz os painéis do `config.toml`. `exists` diz se a conversa ainda existe (não foi
    /// apagada nem arquivada); as que não existem somem e a divisão se recolhe. `None` quando
    /// não há o que restaurar (menos de dois painéis salvos, sem abas, ou divisão inconsistente):
    /// o app abre com um painel só.
    pub fn from_saved(saved: &SavedPanes, exists: impl Fn(&Conversation) -> bool) -> Option<Self> {
        let n = saved.panes.len();
        if n == 0 || n > MAX_PANES || (n == 1 && saved.panes[0].tabs.len() < 2) {
            return None;
        }
        let mut layout = saved.layout.clone()?;
        let mut leaves = Vec::new();
        layout.leaves(&mut leaves);
        leaves.sort_unstable();
        if leaves != (0..n).collect::<Vec<_>>() {
            return None;
        }
        layout.sanitize();
        let mut ws = Workspace {
            panes: saved
                .panes
                .iter()
                .map(|p| {
                    // Só ficam as abas cuja conversa ainda existe; se a ativa sumiu, vale a
                    // próxima viva (ou a última).
                    let (list, active) = p.conversations();
                    let alive: Vec<bool> = list.iter().map(&exists).collect();
                    let shown = (active..list.len())
                        .chain((0..active).rev())
                        .find(|&k| alive[k]);
                    let Some(shown) = shown else {
                        return Pane::default();
                    };
                    let position = alive[..shown].iter().filter(|a| **a).count();
                    let kept = list
                        .into_iter()
                        .zip(alive)
                        .filter_map(|(c, a)| a.then_some(c))
                        .collect();
                    Pane::with_tabs(kept, position)
                })
                .collect(),
            layout,
            focused: saved.focus.min(n - 1),
            drawing_focus: None,
            rects: Vec::new(),
        };
        for idx in (0..n).rev() {
            if ws.panes[idx].conversation.is_some() {
                continue;
            }
            if ws.panes.len() > 1 {
                ws.close(idx);
            } else {
                ws.panes[0].conversation = None;
            }
        }
        Some(ws)
    }
}
