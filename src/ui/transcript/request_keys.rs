//! Atalhos do cartão de perguntas: `1`–`9` marcam a opção da pergunta ativa e `Enter` responde.
//!
//! Rodam no começo do quadro, antes do compositor, e só valem com o rascunho vazio e o foco no
//! compositor (ou em nenhum campo): assim não roubam o que se digita em "Outra resposta", no
//! motivo ou numa mensagem. As teclas usadas saem da fila de eventos, para o `1` não virar texto.

use eframe::egui;

use crate::chat::request::{self, RequestKind};
use crate::chat::session::{Answer, ChatSession};

/// Chave na memória temporária do egui com o `Id` do campo do compositor da conversa (cada
/// painel tem o seu).
fn composer_key(chat_id: &str) -> egui::Id {
    egui::Id::unique(("compositor_visivel", chat_id))
}

/// Registra o campo do compositor (chamado por ele a cada quadro).
pub(crate) fn remember_composer(ctx: &egui::Context, chat_id: &str, edit_id: egui::Id) {
    ctx.data_mut(|d| d.insert_temp(composer_key(chat_id), edit_id));
}

/// Pede o foco do teclado para o campo do compositor da conversa (se ele já foi desenhado).
pub(crate) fn focus_composer(ctx: &egui::Context, chat_id: &str) {
    if let Some(id) = ctx.data(|d| d.get_temp::<egui::Id>(composer_key(chat_id))) {
        ctx.memory_mut(|m| m.request_focus(id));
    }
}

/// Aplica os atalhos ao pedido mais antigo da conversa. Devolve a resposta a enviar, se houver.
pub(crate) fn request_shortcuts(ctx: &egui::Context, chat: &mut ChatSession) -> Option<Answer> {
    let Some(RequestKind::Questions(questions)) = chat.approvals.first_mut().map(|a| &mut a.kind)
    else {
        return None;
    };
    if !chat.draft.trim().is_empty() {
        return None;
    }
    let composer = ctx.data(|d| d.get_temp::<egui::Id>(composer_key(&chat.id)));
    let focus = ctx.memory(|m| m.focused());
    if focus.is_some() && focus != composer {
        return None;
    }
    let active = request::active_question(questions);
    let digit = ctx.input_mut(|i| {
        let digit = i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => digit_of(*key),
            _ => None,
        })?;
        i.events.retain(|e| match e {
            egui::Event::Key { key, .. } => digit_of(*key) != Some(digit),
            egui::Event::Text(t) => t != &digit.to_string(),
            _ => true,
        });
        Some(digit)
    });
    if let Some(n) = digit
        && let Some(q) = questions.get_mut(active)
    {
        q.toggle(n - 1);
        return None;
    }
    let ready = request::all_answered(questions);
    if ready && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        return Some(Answer::Submit);
    }
    None
}

fn digit_of(key: egui::Key) -> Option<usize> {
    use egui::Key::*;
    Some(match key {
        Num1 => 1,
        Num2 => 2,
        Num3 => 3,
        Num4 => 4,
        Num5 => 5,
        Num6 => 6,
        Num7 => 7,
        Num8 => 8,
        Num9 => 9,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::chat::request::Question;

    fn chat() -> ChatSession {
        let mut chat = ChatSession::new_claude(
            "c1".into(),
            PathBuf::from("."),
            true,
            Vec::new(),
            None,
            None,
            "default".into(),
        );
        chat.approvals
            .push(super::super::request_card::tests::questions_approval());
        chat
    }

    fn key(key: egui::Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    fn digit(n: char) -> Vec<egui::Event> {
        let k = egui::Key::from_name(&n.to_string()).unwrap();
        let mut events = key(k);
        events.push(egui::Event::Text(n.to_string()));
        events
    }

    /// Roda um quadro com os eventos; devolve a resposta e os eventos que sobraram.
    fn frame(
        ctx: &egui::Context,
        chat: &mut ChatSession,
        events: Vec<egui::Event>,
        focus: Option<egui::Id>,
    ) -> (Option<Answer>, Vec<egui::Event>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut answer = None;
        let mut left = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            if let Some(id) = focus {
                ui.memory_mut(|m| m.request_focus(id));
            }
            answer = request_shortcuts(ui.ctx(), chat);
            left = ui.input(|i| i.events.clone());
        });
        out.textures_delta.clear();
        (answer, left)
    }

    fn answers(chat: &ChatSession) -> Vec<Vec<String>> {
        match &chat.approvals[0].kind {
            RequestKind::Questions(qs) => qs.iter().map(Question::answers).collect(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn numeros_marcam_a_pergunta_ativa_e_enter_responde() {
        let ctx = egui::Context::default();
        let mut chat = chat();
        let composer = egui::Id::unique("teste_compositor");
        remember_composer(&ctx, &chat.id, composer);

        let (answer, left) = frame(&ctx, &mut chat, key(egui::Key::Enter), Some(composer));
        assert!(answer.is_none(), "sem respostas, Enter não envia");
        assert!(!left.is_empty(), "o Enter fica para o compositor");

        let (_, left) = frame(&ctx, &mut chat, digit('2'), Some(composer));
        assert!(left.is_empty(), "o 2 não pode virar texto no compositor");
        assert_eq!(answers(&chat), [vec!["Verde"], vec![]]);

        // A pergunta ativa passa a ser a segunda.
        frame(&ctx, &mut chat, digit('1'), None);
        frame(&ctx, &mut chat, digit('3'), None);
        assert_eq!(answers(&chat), [vec!["Verde"], vec!["Maçã", "Uva"]]);

        let (answer, _) = frame(&ctx, &mut chat, key(egui::Key::Enter), Some(composer));
        assert!(matches!(answer, Some(Answer::Submit)));
    }

    #[test]
    fn nao_age_com_rascunho_ou_foco_em_outro_campo() {
        let ctx = egui::Context::default();
        let mut chat = chat();
        let composer = egui::Id::unique("teste_compositor");
        remember_composer(&ctx, &chat.id, composer);

        let other = egui::Id::unique("outra_resposta");
        let (_, left) = frame(&ctx, &mut chat, digit('1'), Some(other));
        assert!(!left.is_empty());
        chat.draft = "texto".into();
        frame(&ctx, &mut chat, digit('1'), Some(composer));
        assert_eq!(answers(&chat), [Vec::<String>::new(), vec![]]);
    }
}
