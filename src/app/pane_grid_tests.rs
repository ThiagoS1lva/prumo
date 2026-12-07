//! Grade de até quatro painéis desenhada de verdade: cabe na janela, atalhos de foco e de fechar.

use eframe::egui;

use super::panes::{DropZone, MAX_PANES, MIN_PANE_WIDTH};
use super::{Action, Config, PrumoApp, Workers};
use crate::model::Provider;

const SCREEN: egui::Vec2 = egui::vec2(1100.0, 800.0);

/// Quatro conversas (Claude, Codex, Antigravity, Claude) em grade 2x2 e o foco no painel 0.
fn app_com_quatro(ctx: &egui::Context) -> PrumoApp {
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(ctx, Config::default(), std::env::temp_dir(), workers);
    let providers = [
        Provider::Claude,
        Provider::Codex,
        Provider::Antigravity,
        Provider::Claude,
    ];
    let cwd = std::path::PathBuf::from("C:/projeto-exemplo");
    let ids: Vec<String> = providers
        .iter()
        .map(|p| app.new_chat(*p, cwd.clone()))
        .collect();
    app.workspace.set_focus(0);
    app.workspace.focused_mut().conversation = Some((providers[0], ids[0].clone()));
    app.workspace
        .place((providers[1], ids[1].clone()), 0, DropZone::Right);
    app.workspace
        .place((providers[2], ids[2].clone()), 0, DropZone::Bottom);
    app.workspace
        .place((providers[3], ids[3].clone()), 1, DropZone::Bottom);
    app.workspace.set_focus(0);
    app
}

fn frame(ctx: &egui::Context, app: &mut PrumoApp, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        app.workspace.clear_rects();
        egui::CentralPanel::default().show(ui, |ui| {
            app.central(ui, ctx);
            app.pane_shortcuts(ctx);
        });
    });
    out.textures_delta.clear();
}

fn tecla(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn area(app: &PrumoApp, idx: usize) -> egui::Rect {
    app.workspace.panes()[idx]
        .transcript_rect
        .expect("o painel não desenhou a transcrição")
}

#[test]
fn quatro_paineis_cabem_na_janela_sem_se_sobrepor() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    assert_eq!(app.workspace.pane_count(), MAX_PANES);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let tela = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN);
    let areas: Vec<egui::Rect> = (0..4).map(|i| area(&app, i)).collect();
    for (i, a) in areas.iter().enumerate() {
        assert!(tela.contains_rect(*a), "painel {i}: {a:?}");
        assert!(a.width() >= MIN_PANE_WIDTH - 0.5, "painel {i}: {a:?}");
        // A transcrição perde a faixa do alto e o compositor; ainda sobra o que ler.
        assert!(a.height() > 40.0, "painel {i}: {a:?}");
        for b in &areas[i + 1..] {
            let inter = a.intersect(*b);
            assert!(
                inter.width() <= 0.01 || inter.height() <= 0.01,
                "{a:?} sobrepõe {b:?}"
            );
        }
    }
}

#[test]
fn ctrl_alt_setas_movem_o_foco_pela_grade() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let nav = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
    // Grade: 0 e 1 em cima, 2 e 3 embaixo.
    for (key, esperado) in [
        (egui::Key::ArrowRight, 1),
        (egui::Key::ArrowDown, 3),
        (egui::Key::ArrowLeft, 2),
        (egui::Key::ArrowUp, 0),
    ] {
        frame(&ctx, &mut app, vec![tecla(key, nav)]);
        assert_eq!(app.workspace.focused_index(), esperado, "{key:?}");
    }
    // Na borda o foco fica onde está.
    frame(&ctx, &mut app, vec![tecla(egui::Key::ArrowUp, nav)]);
    assert_eq!(app.workspace.focused_index(), 0);
}

#[test]
fn seta_sem_ctrl_alt_nao_muda_o_foco() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    frame(
        &ctx,
        &mut app,
        vec![tecla(egui::Key::ArrowRight, egui::Modifiers::NONE)],
    );
    frame(
        &ctx,
        &mut app,
        vec![tecla(egui::Key::ArrowRight, egui::Modifiers::COMMAND)],
    );
    assert_eq!(app.workspace.focused_index(), 0);
}

#[test]
fn ctrl_shift_w_fecha_o_painel_em_foco_e_nao_o_ultimo() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    frame(&ctx, &mut app, vec![]);
    app.workspace.set_focus(3);
    app.actions.clear();
    let fecha = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    frame(&ctx, &mut app, vec![tecla(egui::Key::W, fecha)]);
    assert!(
        app.actions
            .iter()
            .any(|a| matches!(a, Action::ClosePane(3))),
        "{:?}",
        app.actions.len()
    );
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), 3);

    // Com um painel só o atalho não faz nada.
    while app.workspace.pane_count() > 1 {
        let last = app.workspace.pane_count() - 1;
        app.workspace.close(last);
    }
    app.actions.clear();
    frame(&ctx, &mut app, vec![tecla(egui::Key::W, fecha)]);
    assert!(app.actions.is_empty());
}

#[test]
fn janela_apertada_recusa_dividir_de_novo_em_vez_de_espremer() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    // Volta a três painéis e confere o que a janela comporta: com 1100 de largura cada coluna
    // tem ~546; dividir uma coluna de novo na horizontal daria menos que o mínimo.
    app.workspace.close(3);
    app.workspace.set_focus(0);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    assert!(!app.workspace.can_split_at(0, super::panes::Dir::Row));
    let antes = app.workspace.pane_count();
    app.workspace
        .place((Provider::Codex, "novo".into()), 0, DropZone::Right);
    // Sem espaço lado a lado, a conversa vira uma aba do painel em vez de espremer os outros.
    assert_eq!(app.workspace.pane_count(), antes);
    assert_eq!(app.workspace.panes()[0].tab_count(), 2);
    assert_eq!(
        app.workspace.panes()[0].conversation,
        Some((Provider::Codex, "novo".into()))
    );
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    // A conversa "novo" não existe de verdade e não desenha transcrição; os demais painéis sim.
    let desenhados: Vec<egui::Rect> = app
        .workspace
        .panes()
        .iter()
        .filter_map(|p| p.transcript_rect)
        .collect();
    assert!(desenhados.len() >= 2);
    assert!(desenhados.iter().all(|r| r.width() >= MIN_PANE_WIDTH - 0.5));
}

fn pointer(pos: egui::Pos2, pressed: Option<bool>) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::PointerMoved(pos)];
    if let Some(pressed) = pressed {
        events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    events
}

/// Arrasta o cabeçalho do painel `de` até `ate` (passo a passo, como o mouse) e solta.
fn arrasta_cabecalho(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    de: usize,
    ate: egui::Pos2,
    soltar: bool,
) {
    let t = app.workspace.pane_rect(de).expect("painel sem área");
    let alca = egui::pos2(t.center().x, t.top() + 12.0);
    frame(ctx, app, pointer(alca, None));
    frame(ctx, app, pointer(alca, Some(true)));
    for passo in 1..=10 {
        let p = alca + (ate - alca) * (passo as f32 / 10.0);
        frame(ctx, app, pointer(p, None));
    }
    if soltar {
        frame(ctx, app, pointer(ate, Some(false)));
    }
}

#[test]
fn arrastar_o_cabecalho_ate_a_borda_de_outro_painel_pede_para_mover() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    // Fica `a` em cima de `c`, ocupando a largura toda: cabe dividir lado a lado.
    app.workspace.close(3);
    app.workspace.close(1);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let alvo = area(&app, 1);
    let ate = egui::pos2(alvo.left() + 20.0, alvo.center().y);
    app.actions.clear();
    arrasta_cabecalho(&ctx, &mut app, 0, ate, true);
    let pedido = app.actions.iter().find_map(|a| match a {
        Action::MovePane(de, para, zona) => Some((*de, *para, *zona)),
        _ => None,
    });
    assert_eq!(pedido, Some((0, 1, DropZone::Left)));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), 2);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    assert!(area(&app, 0).right() <= area(&app, 1).left());
}

#[test]
fn na_grade_cheia_o_cabecalho_so_troca_de_lugar() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let alvo = area(&app, 3);
    // A borda esquerda do painel 3 não comporta dois painéis: a zona vira a de trocar.
    let ate = egui::pos2(alvo.left() + 20.0, alvo.center().y);
    app.actions.clear();
    arrasta_cabecalho(&ctx, &mut app, 0, ate, true);
    assert!(
        app.actions
            .iter()
            .any(|a| matches!(a, Action::MovePane(0, 3, DropZone::Center)))
    );
}

#[test]
fn esc_cancela_o_arrasto_do_painel_e_soltar_sobre_si_nao_move() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let alvo = area(&app, 3);
    app.actions.clear();
    arrasta_cabecalho(&ctx, &mut app, 0, alvo.center(), false);
    frame(
        &ctx,
        &mut app,
        vec![tecla(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    frame(&ctx, &mut app, pointer(alvo.center(), Some(false)));
    assert!(
        app.actions
            .iter()
            .all(|a| !matches!(a, Action::MovePane(..)))
    );

    // Soltar sobre o próprio painel também não pede nada.
    let propria = area(&app, 0);
    arrasta_cabecalho(&ctx, &mut app, 0, propria.center(), true);
    assert!(
        app.actions
            .iter()
            .all(|a| !matches!(a, Action::MovePane(..)))
    );
}

#[test]
fn clicar_em_fechar_no_cabecalho_nao_inicia_arrasto() {
    let ctx = egui::Context::default();
    let mut app = app_com_quatro(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let t = app.workspace.pane_rect(0).expect("painel sem área");
    // O botão de fechar fica no canto direito da faixa.
    let botao = egui::pos2(t.right() - 16.0, t.top() + 12.0);
    app.actions.clear();
    frame(&ctx, &mut app, pointer(botao, None));
    frame(&ctx, &mut app, pointer(botao, Some(true)));
    frame(&ctx, &mut app, pointer(botao, Some(false)));
    assert!(
        app.actions
            .iter()
            .any(|a| matches!(a, Action::ClosePane(0))),
        "o clique no X precisa fechar o painel"
    );
}
