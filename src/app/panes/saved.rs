//! Layout dos painéis no `config.toml`: quais conversas estão abertas, como se dividem e qual
//! tem o foco. A conversa em si não é salva, só o provider e o id; ao reabrir, a que sumiu
//! (apagada, arquivada) é descartada e a divisão se recolhe.

use serde::{Deserialize, Serialize};

use crate::model::Provider;

use super::{Conversation, Layout, MAX_PANES, Pane, Workspace};

/// Uma conversa aberta num painel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPane {
    pub provider: Provider,
    pub id: String,
}

/// Tabela `[paineis]` do `config.toml`. Só vale com dois ou mais painéis: com um só, o app abre
/// sem conversa selecionada, como sempre abriu.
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

impl Workspace {
    /// O que vai para o `config.toml`: só os painéis com conversa (um painel vazio não tem o que
    /// reabrir) e só com dois ou mais.
    pub fn to_saved(&self) -> SavedPanes {
        let filled: Vec<usize> = (0..self.panes.len())
            .filter(|&i| self.panes[i].conversation.is_some())
            .collect();
        if filled.len() < 2 {
            return SavedPanes::default();
        }
        let mut layout = self.layout.clone();
        for idx in (0..self.panes.len()).rev() {
            if self.panes[idx].conversation.is_none() {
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
            panes: filled
                .iter()
                .filter_map(|&i| self.panes[i].conversation.clone())
                .map(|(provider, id)| SavedPane { provider, id })
                .collect(),
        }
    }

    /// Refaz os painéis do `config.toml`. `exists` diz se a conversa ainda existe (não foi
    /// apagada nem arquivada); as que não existem somem e a divisão se recolhe. `None` quando
    /// não há o que restaurar (menos de dois painéis salvos ou divisão inconsistente): o app abre
    /// com um painel só.
    pub fn from_saved(saved: &SavedPanes, exists: impl Fn(&Conversation) -> bool) -> Option<Self> {
        let n = saved.panes.len();
        if !(2..=MAX_PANES).contains(&n) {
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
                .map(|p| Pane {
                    conversation: Some((p.provider, p.id.clone())),
                    ..Pane::default()
                })
                .collect(),
            layout,
            focused: saved.focus.min(n - 1),
            drawing_focus: None,
            rects: Vec::new(),
        };
        for idx in (0..n).rev() {
            let alive = ws.panes[idx].conversation.as_ref().is_some_and(&exists);
            if alive {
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
