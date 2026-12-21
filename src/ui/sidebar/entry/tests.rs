use std::collections::{HashMap, HashSet};

use chrono::Utc;
use eframe::egui;

use super::*;
use crate::app::panes::ThreadDrag;
use crate::model::Provider;

fn conversa() -> Thread {
    Thread {
        provider: Provider::Codex,
        account_id: None,
        id: "conversa-1".into(),
        title: "Conversa de exemplo".into(),
        cwd: "C:/projeto-exemplo".into(),
        created_at: None,
        last_activity: Utc::now(),
        model: None,
        cost_usd: None,
        work_dir: None,
    }
}

fn quadro(ctx: &egui::Context, events: Vec<egui::Event>, actions: &mut Vec<Action>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(300.0, 200.0),
        )),
        events,
        ..Default::default()
    };
    let thread = conversa();
    let mut out = ctx.run_ui(input, |ui| {
        thread_entry(
            ui,
            &thread,
            Entry::Normal,
            &None,
            &HashSet::new(),
            None,
            &[],
            &HashMap::new(),
            Utc::now(),
            crate::i18n::Language::PtBr,
            actions,
        );
    });
    out.textures_delta.clear();
}

fn botao(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Meio da linha da conversa (30 px de altura, no topo do painel).
const DENTRO: egui::Pos2 = egui::pos2(100.0, 15.0);

#[test]
fn arrastar_a_linha_leva_a_conversa_e_nao_seleciona() {
    let ctx = egui::Context::default();
    let mut actions = Vec::new();
    quadro(&ctx, vec![egui::Event::PointerMoved(DENTRO)], &mut actions);
    quadro(&ctx, vec![botao(DENTRO, true)], &mut actions);
    for passo in 1..=6 {
        let p = DENTRO + egui::vec2(0.0, 12.0 * passo as f32);
        quadro(&ctx, vec![egui::Event::PointerMoved(p)], &mut actions);
    }
    let levada = egui::DragAndDrop::payload::<ThreadDrag>(&ctx).expect("payload do arrasto");
    assert_eq!(
        (levada.provider, levada.id.as_str(), levada.title.as_str()),
        (Provider::Codex, "conversa-1", "Conversa de exemplo")
    );
    quadro(&ctx, vec![botao(DENTRO, false)], &mut actions);
    assert!(
        actions.iter().all(|a| !matches!(a, Action::Select(..))),
        "arrastar não deve selecionar a conversa"
    );
}

#[test]
fn clique_simples_continua_selecionando_sem_arrastar() {
    let ctx = egui::Context::default();
    let mut actions = Vec::new();
    quadro(&ctx, vec![egui::Event::PointerMoved(DENTRO)], &mut actions);
    quadro(&ctx, vec![botao(DENTRO, true)], &mut actions);
    quadro(&ctx, vec![botao(DENTRO, false)], &mut actions);
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, Action::Select(Provider::Codex, id) if id == "conversa-1"))
    );
    assert!(!egui::DragAndDrop::has_any_payload(&ctx));
}
