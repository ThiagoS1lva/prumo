//! Painéis de conversa: o estado de tela de cada conversa aberta (qual é, a transcrição lida do
//! disco, a área onde o "Citar" vale e as alturas medidas). Por enquanto há um painel só; a
//! divisão da tela em vários painéis entra nas próximas etapas (`docs/v0.17.md`).

use eframe::egui;

use crate::model::Provider;
use crate::transcript::Transcript;
use crate::ui::transcript::TranscriptLayout;

use super::PrumoApp;

/// Uma área de conversa: tudo o que a tela guarda por conversa aberta.
#[derive(Default)]
pub struct Pane {
    /// Conversa mostrada neste painel.
    pub conversation: Option<(Provider, String)>,
    /// Transcrição lida do arquivo (conversas sem `ChatSession`).
    pub transcript: Option<Transcript>,
    /// Área da transcrição no quadro atual (filtra seleções fora da conversa).
    pub transcript_rect: Option<egui::Rect>,
    /// Alturas medidas dos itens da transcrição (pula os fora da tela) e Markdown já formatado.
    pub layout: TranscriptLayout,
}

/// Os painéis abertos e qual está em foco. Sempre tem ao menos um painel.
pub struct Workspace {
    panes: Vec<Pane>,
    focused: usize,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            panes: vec![Pane::default()],
            focused: 0,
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

    /// Esquece a área de todas as transcrições; cada painel a preenche de novo ao desenhar.
    pub fn clear_rects(&mut self) {
        for pane in &mut self.panes {
            pane.transcript_rect = None;
        }
    }
}

impl PrumoApp {
    /// Conversa do painel em foco: a que a sidebar marca e a que os atalhos e painéis laterais
    /// seguem.
    pub fn selected(&self) -> Option<&(Provider, String)> {
        self.workspace.focused().conversation.as_ref()
    }

    pub fn set_selected(&mut self, conversation: Option<(Provider, String)>) {
        self.workspace.focused_mut().conversation = conversation;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_comeca_com_um_painel_em_foco_sem_conversa() {
        let ws = Workspace::default();
        assert_eq!(ws.panes.len(), 1);
        assert!(ws.focused().conversation.is_none());
        assert!(ws.focused().transcript.is_none());
        assert!(ws.focused().transcript_rect.is_none());
    }

    #[test]
    fn clear_rects_zera_a_area_de_todos_os_paineis() {
        let mut ws = Workspace::default();
        ws.focused_mut().transcript_rect = Some(egui::Rect::from_min_size(
            egui::pos2(1.0, 2.0),
            egui::vec2(3.0, 4.0),
        ));
        ws.clear_rects();
        assert!(ws.focused().transcript_rect.is_none());
    }
}
