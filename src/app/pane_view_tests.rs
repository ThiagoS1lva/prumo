//! Painéis lado a lado desenhados de verdade: áreas, foco por clique, fechar e abrir ao lado.

use eframe::egui;

use super::panes::{MAX_PANES, MIN_PANE_WIDTH};
use super::{Action, Config, PrumoApp, Workers};
use crate::model::Provider;

const SCREEN: egui::Vec2 = egui::vec2(1100.0, 700.0);

/// App com duas conversas (Claude e Codex) abertas, uma em cada painel; o foco fica no segundo.
fn app_com_dois_paineis(ctx: &egui::Context) -> (PrumoApp, String, String) {
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(ctx, Config::default(), std::env::temp_dir(), workers);
    let cwd = std::path::PathBuf::from("C:/projeto-exemplo");
    let a = app.new_chat(Provider::Claude, cwd.clone());
    let b = app.new_chat(Provider::Codex, cwd);
    app.workspace.set_focus(0);
    app.workspace.focused_mut().conversation = Some((Provider::Claude, a.clone()));
    app.workspace.open_beside((Provider::Codex, b.clone()));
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

fn click(pos: egui::Pos2) -> [egui::Event; 2] {
    [true, false].map(|pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    })
}

fn rect_of(app: &PrumoApp, idx: usize) -> egui::Rect {
    app.workspace.panes()[idx]
        .transcript_rect
        .expect("o painel não desenhou a transcrição")
}

#[test]
fn dois_paineis_ocupam_areas_separadas_dentro_da_janela() {
    let ctx = egui::Context::default();
    let (mut app, _, _) = app_com_dois_paineis(&ctx);
    assert_eq!(app.workspace.pane_count(), 2);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let (esq, dir) = (rect_of(&app, 0), rect_of(&app, 1));
    let tela = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN);
    assert!(
        tela.contains_rect(esq) && tela.contains_rect(dir),
        "tela={tela:?} esq={esq:?} dir={dir:?}"
    );
    assert!(esq.right() <= dir.left(), "{esq:?} sobrepõe {dir:?}");
    assert!(esq.width() >= MIN_PANE_WIDTH && dir.width() >= MIN_PANE_WIDTH);
    // A faixa do botão de fechar é fina: a transcrição ainda tem quase a altura toda.
    assert!(esq.height() > 300.0 && dir.height() > 300.0, "{esq:?}");
}

#[test]
fn clicar_num_painel_da_o_foco_a_ele() {
    let ctx = egui::Context::default();
    let (mut app, _, _) = app_com_dois_paineis(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    assert_eq!(app.workspace.focused_index(), 1);

    let esq = rect_of(&app, 0);
    let dentro = esq.center();
    let [down, up] = click(dentro);
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(dentro)]);
    frame(&ctx, &mut app, vec![down]);
    frame(&ctx, &mut app, vec![up]);
    assert_eq!(app.workspace.focused_index(), 0);

    let dir = rect_of(&app, 1);
    let [down, up] = click(dir.center());
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(dir.center())],
    );
    frame(&ctx, &mut app, vec![down]);
    frame(&ctx, &mut app, vec![up]);
    assert_eq!(app.workspace.focused_index(), 1);
}

#[test]
fn fechar_painel_volta_a_um_so_e_desenha_a_area_inteira() {
    let ctx = egui::Context::default();
    let (mut app, _, b) = app_com_dois_paineis(&ctx);
    frame(&ctx, &mut app, vec![]);
    app.actions.push(Action::ClosePane(0));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), 1);
    assert_eq!(app.selected().map(|(_, id)| id.as_str()), Some(b.as_str()));
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    assert!(rect_of(&app, 0).width() > 1000.0);
}

#[test]
fn abrir_ao_lado_pela_acao_divide_e_conversa_aberta_so_recebe_o_foco() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    let cwd = std::path::PathBuf::from("C:/projeto-exemplo");
    let a = app.new_chat(Provider::Claude, cwd.clone());
    let b = app.new_chat(Provider::Codex, cwd);
    app.workspace.focused_mut().conversation = Some((Provider::Claude, a.clone()));
    assert_eq!(app.workspace.pane_count(), 1);

    app.actions
        .push(Action::OpenInPane(Provider::Codex, b.clone()));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), 2);
    assert_eq!(app.selected().map(|(_, id)| id.as_str()), Some(b.as_str()));

    // Pedir a que já está aberta só muda o foco.
    app.actions.push(Action::OpenInPane(Provider::Claude, a));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), 2);
    assert_eq!(app.workspace.focused_index(), 0);

    // Selecionar na sidebar uma conversa já aberta em outro painel também só leva o foco.
    app.actions.push(Action::Select(Provider::Codex, b));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), 2);
    assert_eq!(app.workspace.focused_index(), 1);
}

#[test]
fn o_divisor_nao_deixa_a_area_encolher_abaixo_do_minimo_por_painel() {
    let ctx = egui::Context::default();
    let (mut app, _, _) = app_com_dois_paineis(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let esq = rect_of(&app, 0);
    // Arrasta a alça (no vão entre os painéis) bem para a direita.
    let alca = egui::pos2(esq.right() + 4.0, esq.center().y);
    let [down, up] = click(alca);
    frame(&ctx, &mut app, vec![egui::Event::PointerMoved(alca)]);
    frame(&ctx, &mut app, vec![down]);
    for passo in 1..=20 {
        let p = alca + egui::vec2(60.0 * passo as f32, 0.0);
        frame(&ctx, &mut app, vec![egui::Event::PointerMoved(p)]);
    }
    frame(&ctx, &mut app, vec![up]);
    let (esq, dir) = (rect_of(&app, 0), rect_of(&app, 1));
    assert!(esq.width() > 600.0, "o divisor não andou: {esq:?}");
    assert!(dir.width() >= MIN_PANE_WIDTH - 0.5, "{dir:?}");
}

/// O limite de painéis é a constante do modelo; o teste fixa o número esperado nesta etapa.
#[test]
fn limite_de_paineis_desta_etapa_e_quatro() {
    assert_eq!(MAX_PANES, 4);
}

#[test]
fn citar_usa_a_conversa_do_painel_onde_o_texto_foi_selecionado() {
    use super::ui_shell::SettledSelection;
    let ctx = egui::Context::default();
    let (mut app, a, b) = app_com_dois_paineis(&ctx);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    // O foco está no painel da direita (b), mas o texto foi selecionado no da esquerda (a).
    assert_eq!(app.workspace.focused_index(), 1);
    let esq = rect_of(&app, 0);
    *app.settled_selection.lock().unwrap() = Some(SettledSelection {
        text: "  trecho  ".into(),
        pos: esq.center(),
        origin: None,
    });
    app.check_quote_selection(&ctx);
    assert_eq!(app.quote_selection, Some((a, "trecho".to_string())));

    // E fora de qualquer painel nada é guardado.
    app.quote_selection = None;
    *app.settled_selection.lock().unwrap() = Some(SettledSelection {
        text: "trecho".into(),
        pos: egui::pos2(esq.right() + 4.0, esq.center().y),
        origin: None,
    });
    app.check_quote_selection(&ctx);
    assert!(app.quote_selection.is_none());
    let _ = b;
}

fn arrastando(ctx: &egui::Context, app: &mut PrumoApp, id: &str, title: &str) {
    egui::DragAndDrop::set_payload(
        ctx,
        super::panes::ThreadDrag {
            provider: Provider::Antigravity,
            id: id.into(),
            title: title.into(),
        },
    );
    let _ = app;
}

fn solta(ctx: &egui::Context, app: &mut PrumoApp, pos: egui::Pos2) {
    frame(ctx, app, vec![egui::Event::PointerMoved(pos)]);
    let [_, up] = click(pos);
    frame(ctx, app, vec![up]);
}

#[test]
fn soltar_a_conversa_da_sidebar_nas_bordas_do_chat_divide_e_no_meio_substitui() {
    use super::panes::DropZone;
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    let cwd = std::path::PathBuf::from("C:/projeto-exemplo");
    let a = app.new_chat(Provider::Claude, cwd);
    assert_eq!(app.selected().map(|(_, id)| id.clone()), Some(a));
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let area = rect_of(&app, 0);

    for (x, esperado) in [
        (area.left() + 20.0, DropZone::Left),
        (area.center().x, DropZone::Center),
        (area.right() - 20.0, DropZone::Right),
    ] {
        app.actions.clear();
        arrastando(&ctx, &mut app, "novo", "Conversa nova");
        solta(&ctx, &mut app, egui::pos2(x, area.center().y));
        let pedido = app.actions.iter().find_map(|a| match a {
            Action::PlaceInPane(Provider::Antigravity, id, 0, zona) if id == "novo" => Some(*zona),
            _ => None,
        });
        assert_eq!(pedido, Some(esperado), "x={x}");
        assert!(
            !egui::DragAndDrop::has_any_payload(&ctx),
            "o payload sobrou"
        );
    }
}

#[test]
fn esc_cancela_o_arrasto_e_soltar_fora_do_chat_nao_faz_nada() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    let cwd = std::path::PathBuf::from("C:/projeto-exemplo");
    app.new_chat(Provider::Claude, cwd);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let area = rect_of(&app, 0);

    arrastando(&ctx, &mut app, "novo", "Conversa nova");
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::PointerMoved(area.center())],
    );
    frame(
        &ctx,
        &mut app,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!egui::DragAndDrop::has_any_payload(&ctx));
    solta(&ctx, &mut app, area.center());
    assert!(
        app.actions
            .iter()
            .all(|a| !matches!(a, Action::PlaceInPane(..)))
    );

    // Soltar fora de qualquer painel (por exemplo, sobre a sidebar) também não abre nada.
    arrastando(&ctx, &mut app, "novo", "Conversa nova");
    solta(&ctx, &mut app, egui::pos2(2.0, 2.0));
    assert!(
        app.actions
            .iter()
            .all(|a| !matches!(a, Action::PlaceInPane(..)))
    );
}

#[test]
fn acao_de_soltar_aplica_no_painel_e_nao_duplica() {
    use super::panes::DropZone;
    let ctx = egui::Context::default();
    let (mut app, a, b) = app_com_dois_paineis(&ctx);
    // No máximo de painéis, soltar sobre o painel 0 substitui a conversa dele.
    for id in ["c", "d"] {
        app.workspace
            .place((Provider::Codex, id.into()), 0, DropZone::Bottom);
    }
    assert_eq!(app.workspace.pane_count(), MAX_PANES);
    app.actions.push(Action::PlaceInPane(
        Provider::Antigravity,
        "x".into(),
        0,
        DropZone::Left,
    ));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), MAX_PANES);
    assert_eq!(
        app.workspace.panes()[0].conversation,
        Some((Provider::Antigravity, "x".into()))
    );
    // Soltar uma que já está aberta só leva o foco.
    app.actions
        .push(Action::PlaceInPane(Provider::Codex, b, 0, DropZone::Center));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.focused_index(), 1);
    assert_eq!(app.workspace.pane_count(), MAX_PANES);
    let _ = a;
}

#[test]
fn nova_conversa_ao_lado_abre_painel_proprio_sem_tirar_a_atual() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    let cwd = std::path::PathBuf::from("C:/projeto-exemplo");
    let a = app.new_chat(Provider::Claude, cwd.clone());
    app.actions
        .push(Action::NewChatBeside(Provider::Codex, cwd));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.pane_count(), 2);
    assert_eq!(
        app.workspace.panes()[0]
            .conversation
            .as_ref()
            .map(|(_, id)| id.clone()),
        Some(a)
    );
    let nova = app
        .workspace
        .focused()
        .conversation
        .clone()
        .expect("conversa nova");
    assert_eq!(nova.0, Provider::Codex);
    assert!(app.chats.contains_key(&nova.1));
}
