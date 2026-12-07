//! Faixa de status: quando aparece, o que cada chip mostra e o clique que leva à conversa.

use eframe::egui;

use super::pane_status::{STRIP_GAP, STRIP_HEIGHT};
use super::pane_tabs::TabStatus;
use super::panes::DropZone;
use super::{Action, Config, PrumoApp, Workers};
use crate::chat::backend::Approval;
use crate::model::Provider;

const SCREEN: egui::Vec2 = egui::vec2(1100.0, 800.0);

fn novo_app(ctx: &egui::Context) -> PrumoApp {
    let (workers, _updates) = Workers::with_test_updates();
    PrumoApp::with_workers(ctx, Config::default(), std::env::temp_dir(), workers)
}

/// Um painel só com duas abas: `a` (Claude, escondida) e `b` (Codex, à vista).
fn com_duas_abas(ctx: &egui::Context) -> (PrumoApp, String, String) {
    let mut app = novo_app(ctx);
    let cwd = std::path::PathBuf::from("C:/projeto-exemplo");
    let a = app.new_chat(Provider::Claude, cwd.clone());
    let b = app.new_chat(Provider::Codex, cwd);
    app.workspace.set_focus(0);
    app.workspace.focused_mut().conversation = Some((Provider::Claude, a.clone()));
    app.workspace
        .place((Provider::Codex, b.clone()), 0, DropZone::Center);
    (app, a, b)
}

fn frame(ctx: &egui::Context, app: &mut PrumoApp, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        app.workspace.clear_rects();
        egui::CentralPanel::default().show(ui, |ui| app.central(ui, ctx));
    });
    out.textures_delta.clear();
}

fn permissao() -> Approval {
    Approval::permission(
        "p1".into(),
        "Rodar comando".into(),
        "ls".into(),
        None,
        true,
        true,
    )
}

#[test]
fn faixa_so_aparece_com_duas_conversas_abertas_e_painel_ou_aba_a_mais() {
    let ctx = egui::Context::default();
    let mut app = novo_app(&ctx);
    assert!(!app.shows_status_strip(), "nada aberto");
    app.workspace.focused_mut().conversation = Some((Provider::Claude, "a".into()));
    assert!(!app.shows_status_strip(), "uma conversa só");
    app.workspace
        .place((Provider::Codex, "b".into()), 0, DropZone::Center);
    assert!(app.shows_status_strip(), "duas abas");
    app.workspace.close_tab(0, 1);
    app.workspace.new_tab(0);
    assert!(!app.shows_status_strip(), "uma conversa e uma aba vazia");
    app.workspace
        .place((Provider::Codex, "b".into()), 0, DropZone::Right);
    assert!(app.shows_status_strip(), "dois painéis com conversa");
}

#[test]
fn os_paineis_perdem_a_altura_da_faixa_e_sem_ela_ocupam_tudo() {
    let ctx = egui::Context::default();
    let (mut app, _, _) = com_duas_abas(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let com_faixa = app.workspace.pane_rect(0).unwrap();
    // Fecha a aba escondida: sobra uma conversa e a faixa some.
    app.workspace.close_tab(0, 0);
    app.workspace.new_tab(0);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let sem_faixa = app.workspace.pane_rect(0).unwrap();
    let diferenca = sem_faixa.bottom() - com_faixa.bottom();
    assert!(
        (diferenca - (STRIP_HEIGHT + STRIP_GAP)).abs() < 0.5,
        "{diferenca}"
    );
}

#[test]
fn o_estado_de_cada_conversa_segue_a_ordem_de_atencao() {
    let ctx = egui::Context::default();
    let (mut app, a, _) = com_duas_abas(&ctx);
    assert_eq!(app.tab_status(&a), TabStatus::Idle);
    app.chats.get_mut(&a).unwrap().unseen = true;
    assert_eq!(app.tab_status(&a), TabStatus::Done);
    app.chats.get_mut(&a).unwrap().running = true;
    assert_eq!(
        app.tab_status(&a),
        TabStatus::Running,
        "rodando vence concluído"
    );
    app.chats.get_mut(&a).unwrap().error = Some("falhou".into());
    assert_eq!(app.tab_status(&a), TabStatus::Error);
    app.chats.get_mut(&a).unwrap().approvals.push(permissao());
    assert_eq!(
        app.tab_status(&a),
        TabStatus::Awaiting(1),
        "pedir vence tudo"
    );
}

#[test]
fn conversa_concluida_em_aba_escondida_segue_marcada_ate_ser_vista() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = com_duas_abas(&ctx);
    // `a` está numa aba escondida: terminar um turno ali a deixa como "concluído".
    app.chats.get_mut(&a).unwrap().unseen = true;
    app.chats.get_mut(&b).unwrap().unseen = true;
    app.poll_chats(&ctx);
    // Sem foco de janela nenhuma conversa é "vista" nos testes; o que importa é que a escondida
    // fica marcada e a que está à vista é a única que pode ser limpa.
    assert!(app.chats[&a].unseen);
    app.workspace.activate_tab(0, 0);
    assert!(app.workspace.shows(&a));
}

#[test]
fn clicar_no_chip_de_uma_aba_escondida_a_traz_para_a_vista() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = com_duas_abas(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let paineis = app.workspace.pane_rect(0).unwrap();
    // O primeiro chip é a conversa `a`; fica logo depois do rótulo "AGENTES".
    let chip = egui::pos2(
        paineis.left() + 150.0,
        paineis.bottom() + STRIP_GAP + STRIP_HEIGHT / 2.0,
    );
    app.actions.clear();
    let botao = |pressed| egui::Event::PointerButton {
        pos: chip,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(chip)]);
    frame(&ctx, &mut app, vec![botao(true)]);
    frame(&ctx, &mut app, vec![botao(false)]);
    assert!(
        app.actions
            .iter()
            .any(|x| matches!(x, Action::RevealConversation(Provider::Claude, id) if *id == a)),
        "{} ações",
        app.actions.len()
    );
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.focused().conversation.as_ref().unwrap().1, a);
    assert!(app.chats.contains_key(&b));
}

#[test]
fn faixa_com_varios_estados_desenha_sem_pânico() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = com_duas_abas(&ctx);
    app.chats.get_mut(&a).unwrap().approvals.push(permissao());
    app.chats.get_mut(&b).unwrap().running = true;
    app.workspace
        .place((Provider::Antigravity, "x".into()), 0, DropZone::Right);
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
    }
}
