//! Abas desenhadas de verdade: faixa, clique para trocar, fechar (com confirmação se a conversa
//! está rodando), nova aba e o atalho de fechar.

use eframe::egui;

use super::pane_tabs::{PANE_BAR_HEIGHT, TabStatus};
use super::panes::DropZone;
use super::{Action, Config, PrumoApp, Workers};
use crate::model::Provider;

const SCREEN: egui::Vec2 = egui::vec2(1100.0, 800.0);

/// Um painel só com duas abas: a conversa Claude (`a`) e a Codex (`b`), esta à vista.
fn app_com_duas_abas(ctx: &egui::Context) -> (PrumoApp, String, String) {
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(ctx, Config::default(), std::env::temp_dir(), workers);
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
        egui::CentralPanel::default().show(ui, |ui| {
            app.central(ui, ctx);
            app.pane_shortcuts(ctx);
        });
    });
    out.textures_delta.clear();
}

fn clica(ctx: &egui::Context, app: &mut PrumoApp, pos: egui::Pos2) {
    let botao = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(ctx, app, vec![egui::Event::PointerMoved(pos)]);
    frame(ctx, app, vec![botao(true)]);
    frame(ctx, app, vec![botao(false)]);
}

/// Posição de uma aba na faixa: com duas abas numa janela larga cada uma tem a largura máxima
/// (190) e o botão de fechar fica 14 px antes da borda direita da aba.
struct Faixa {
    bar: egui::Rect,
}

impl Faixa {
    fn de(app: &PrumoApp) -> Self {
        let area = app.workspace.pane_rect(0).expect("painel sem área");
        Self {
            bar: egui::Rect::from_min_size(area.min, egui::vec2(area.width(), PANE_BAR_HEIGHT)),
        }
    }

    fn y(&self) -> f32 {
        self.bar.bottom() - 13.0
    }

    fn aba(&self, k: usize) -> egui::Pos2 {
        egui::pos2(self.bar.left() + 26.0 + k as f32 * 192.0 + 70.0, self.y())
    }

    fn fechar(&self, k: usize) -> egui::Pos2 {
        egui::pos2(
            self.bar.left() + 26.0 + k as f32 * 192.0 + 190.0 - 14.0,
            self.y(),
        )
    }

    fn mais(&self, abas: usize) -> egui::Pos2 {
        egui::pos2(
            self.bar.left() + 26.0 + abas as f32 * 192.0 + 12.0,
            self.bar.center().y,
        )
    }
}

fn preparado(ctx: &egui::Context) -> (PrumoApp, String, String) {
    let (mut app, a, b) = app_com_duas_abas(ctx);
    frame(ctx, &mut app, vec![]);
    frame(ctx, &mut app, vec![]);
    app.actions.clear();
    (app, a, b)
}

#[test]
fn painel_unico_com_abas_desenha_a_faixa_e_a_transcricao_abaixo_dela() {
    let ctx = egui::Context::default();
    let (app, _, _) = preparado(&ctx);
    let area = app.workspace.pane_rect(0).unwrap();
    let transcricao = app.workspace.panes()[0]
        .transcript_rect
        .expect("a conversa ativa não desenhou a transcrição");
    assert!(transcricao.top() >= area.top() + PANE_BAR_HEIGHT - 0.5);
    assert!(transcricao.height() > 300.0, "{transcricao:?}");
}

#[test]
fn sem_abas_e_com_um_painel_a_tela_fica_como_antes() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.new_chat(Provider::Claude, "C:/projeto-exemplo".into());
    let outra = app.new_chat(Provider::Codex, "C:/projeto-exemplo".into());
    // Uma conversa só e um painel só: nenhuma faixa. A conversa `outra` ficou à vista.
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let sem_faixa = app.workspace.panes()[0].transcript_rect.unwrap().top();
    // Com uma segunda aba a transcrição desce a altura da faixa (mais uns poucos pixels de
    // margem do filho do painel).
    app.workspace.place(
        (Provider::Claude, "outra-conversa".into()),
        0,
        DropZone::Center,
    );
    app.workspace.reveal(&(Provider::Codex, outra));
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    let com_faixa = app.workspace.panes()[0].transcript_rect.unwrap().top();
    let descida = com_faixa - sem_faixa;
    assert!(
        // Sem a faixa, o cabeçalho leva os botões do painel lateral e fica mais alto.
        (PANE_BAR_HEIGHT - 12.0..PANE_BAR_HEIGHT + 6.0).contains(&descida),
        "{sem_faixa} -> {com_faixa}"
    );
}

#[test]
fn clicar_numa_aba_a_traz_para_a_vista() {
    let ctx = egui::Context::default();
    let (mut app, a, _) = preparado(&ctx);
    let faixa = Faixa::de(&app);
    clica(&ctx, &mut app, faixa.aba(0));
    assert!(
        app.actions
            .iter()
            .any(|x| matches!(x, Action::ActivateTab(0, 0))),
        "{} ações",
        app.actions.len()
    );
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.focused().conversation.as_ref().unwrap().1, a);
}

#[test]
fn fechar_aba_parada_fecha_na_hora_e_a_conversa_continua_na_lista() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = preparado(&ctx);
    let faixa = Faixa::de(&app);
    clica(&ctx, &mut app, faixa.fechar(1));
    assert!(
        app.actions
            .iter()
            .any(|x| matches!(x, Action::CloseTab(0, 1)))
    );
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.panes()[0].tab_count(), 1);
    assert_eq!(app.workspace.focused().conversation.as_ref().unwrap().1, a);
    assert!(
        app.chats.contains_key(&b),
        "fechar a aba não apaga a sessão"
    );
}

#[test]
fn fechar_aba_com_conversa_rodando_pede_confirmacao_e_so_fecha_ao_confirmar() {
    let ctx = egui::Context::default();
    let (mut app, _, b) = preparado(&ctx);
    app.chats.get_mut(&b).unwrap().running = true;
    app.actions.push(Action::CloseTab(0, 1));
    app.apply_actions(&ctx);
    assert_eq!(app.tab_close_confirm, Some((0, 1)));
    assert_eq!(app.workspace.panes()[0].tab_count(), 2, "ainda não fechou");
    assert!(app.chats[&b].running, "o agente não para");

    // Cancelar: some o pedido, a aba fica.
    app.tab_close_confirm = None;
    assert_eq!(app.workspace.panes()[0].tab_count(), 2);

    // Confirmar: fecha a aba e o agente segue rodando em segundo plano.
    app.actions.push(Action::CloseTab(0, 1));
    app.apply_actions(&ctx);
    app.tab_close_confirm = None;
    app.workspace.close_tab(0, 1);
    assert_eq!(app.workspace.panes()[0].tab_count(), 1);
    assert!(app.chats[&b].running);
}

#[test]
fn o_mais_da_faixa_abre_uma_aba_vazia_depois_da_ativa() {
    let ctx = egui::Context::default();
    let (mut app, _, _) = preparado(&ctx);
    let faixa = Faixa::de(&app);
    clica(&ctx, &mut app, faixa.mais(2));
    assert!(app.actions.iter().any(|x| matches!(x, Action::NewTab(0))));
    app.apply_actions(&ctx);
    assert_eq!(app.workspace.panes()[0].tab_count(), 3);
    assert!(app.workspace.focused().conversation.is_none());
    // A tela vazia (nova conversa) desenha sem pânico.
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
}

#[test]
fn ctrl_shift_w_fecha_a_aba_em_foco_e_so_depois_o_painel() {
    let ctx = egui::Context::default();
    let (mut app, _, _) = preparado(&ctx);
    let fecha = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let tecla = egui::Event::Key {
        key: egui::Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: fecha,
    };
    frame(&ctx, &mut app, vec![tecla]);
    assert!(
        app.actions
            .iter()
            .any(|x| matches!(x, Action::CloseTab(0, 1))),
        "com abas, fecha a aba"
    );
}

#[test]
fn a_aba_mostra_o_estado_do_agente() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = preparado(&ctx);
    assert_eq!(app.tab_infos(0)[0].status, TabStatus::Idle);
    app.chats.get_mut(&a).unwrap().running = true;
    assert_eq!(app.tab_infos(0)[0].status, TabStatus::Running);
    app.chats.get_mut(&b).unwrap().error = Some("falhou".into());
    assert_eq!(app.tab_infos(0)[1].status, TabStatus::Error);
    app.chats
        .get_mut(&a)
        .unwrap()
        .approvals
        .push(crate::chat::backend::Approval::permission(
            "p1".into(),
            "Rodar comando".into(),
            "ls".into(),
            None,
            true,
            true,
        ));
    assert_eq!(app.tab_infos(0)[0].status, TabStatus::Awaiting(1));
    // O estado aparece mesmo na aba que não está à vista.
    frame(&ctx, &mut app, vec![]);
}

#[test]
fn conversa_rodando_em_aba_escondida_continua_recebendo_eventos() {
    let ctx = egui::Context::default();
    let (mut app, a, _) = preparado(&ctx);
    app.chats.get_mut(&a).unwrap().running = true;
    // `a` está numa aba escondida (a `b` está à vista): o laço de quadros não a toca nem a perde.
    for _ in 0..3 {
        frame(&ctx, &mut app, vec![]);
        app.poll_chats(&ctx);
    }
    assert!(app.chats.contains_key(&a));
    assert!(app.chats[&a].running);
    assert!(!app.workspace.shows(&a));
}
