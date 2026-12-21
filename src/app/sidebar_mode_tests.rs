//! Testes dos três estados da sidebar: campos salvos, atalhos e botão de recolher.

use super::ui_shell::{COMPACT_SIDEBAR, MIN_CENTER, MIN_SIDE_PANE, MIN_SIDEBAR};
use super::{Config, PrumoApp, Workers};
use crate::model::{Provider, Thread};
use crate::projects::ProjectView;
use eframe::App as _;
use eframe::egui;

fn app() -> (egui::Context, PrumoApp) {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.threads_loaded = true;
    (ctx, app)
}

fn render(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    events: Vec<egui::Event>,
) {
    render_sized(ctx, app, eframe_frame, events, egui::vec2(1100.0, 700.0));
}

fn render_sized(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) {
    render_at(ctx, app, eframe_frame, events, size, None);
}

fn render_at(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    events: Vec<egui::Event>,
    size: egui::Vec2,
    time: Option<f64>,
) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        time,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.ui(ui, eframe_frame));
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

fn atalho(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    key: egui::Key,
    modifiers: egui::Modifiers,
) {
    // `i.modifiers` só muda com `ModifiersChanged`; o evento de tecla sozinho não o atualiza.
    render(
        ctx,
        app,
        eframe_frame,
        vec![
            egui::Event::ModifiersChanged(modifiers),
            tecla(key, modifiers),
        ],
    );
}

#[test]
fn atalhos_alternam_cada_campo_da_sidebar() {
    let (ctx, mut app) = app();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let com_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;

    atalho(&ctx, &mut app, &mut eframe_frame, egui::Key::B, com_shift);
    assert!(app.config.sidebar_compact, "Ctrl+Shift+B recolhe a sidebar");
    assert!(
        app.config.sidebar_visible,
        "Ctrl+Shift+B não esconde a sidebar"
    );

    atalho(
        &ctx,
        &mut app,
        &mut eframe_frame,
        egui::Key::B,
        egui::Modifiers::COMMAND,
    );
    assert!(!app.config.sidebar_visible, "Ctrl+B esconde a sidebar");
    assert!(
        app.config.sidebar_compact,
        "Ctrl+B não mexe na forma compacta"
    );
}

#[test]
fn atalho_compacto_mostra_a_sidebar_escondida() {
    let (ctx, mut app) = app();
    app.config.sidebar_visible = false;
    app.config.sidebar_compact = true;
    let mut eframe_frame = eframe::Frame::_new_kittest();

    atalho(
        &ctx,
        &mut app,
        &mut eframe_frame,
        egui::Key::B,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    );
    assert!(app.config.sidebar_visible, "o atalho mostra a sidebar");
}

#[test]
fn botao_de_recolher_liga_a_forma_compacta() {
    let (ctx, mut app) = app();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render(&ctx, &mut app, &mut eframe_frame, vec![]);

    let pos = ctx
        .read_response(egui::Id::unique("sidebar_collapse"))
        .expect("o botão de recolher foi desenhado")
        .rect
        .center();
    // O clique só chega ao widget se o ponteiro já estava sobre ele num quadro anterior.
    render(
        &ctx,
        &mut app,
        &mut eframe_frame,
        vec![egui::Event::PointerMoved(pos)],
    );
    for pressed in [true, false] {
        render(
            &ctx,
            &mut app,
            &mut eframe_frame,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!(app.config.sidebar_compact);
}

#[test]
fn busca_expande_a_sidebar_compacta() {
    let (ctx, mut app) = app();
    app.config.sidebar_compact = true;
    let mut eframe_frame = eframe::Frame::_new_kittest();

    atalho(
        &ctx,
        &mut app,
        &mut eframe_frame,
        egui::Key::F,
        egui::Modifiers::COMMAND,
    );
    assert!(
        !app.config.sidebar_compact,
        "Ctrl+F abre a forma com a busca"
    );
    assert!(app.config.sidebar_visible);
}

fn com_projeto() -> (egui::Context, PrumoApp) {
    let (ctx, mut app) = app();
    let pasta = std::env::temp_dir();
    app.views = vec![ProjectView {
        config_index: 0,
        name: "projeto-exemplo".to_string(),
        path: pasta.clone(),
        collapsed: false,
        threads: vec![Thread {
            provider: Provider::Claude,
            account_id: None,
            id: "conversa-exemplo".to_string(),
            title: "Conversa de exemplo".to_string(),
            cwd: pasta,
            created_at: None,
            last_activity: chrono::Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        }],
        last_activity: None,
    }];
    (ctx, app)
}

/// Move o ponteiro sobre o widget, aperta e solta (o clique só chega com o ponteiro já sobre ele).
fn clicar(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    pos: egui::Pos2,
) {
    render(ctx, app, eframe_frame, vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        render(
            ctx,
            app,
            eframe_frame,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
}

fn bloco_do_projeto() -> egui::Id {
    egui::Id::unique(("compact_project", 0usize))
}

#[test]
fn coluna_compacta_desenha_blocos_e_botao_de_expandir() {
    let (ctx, mut app) = com_projeto();
    app.config.sidebar_compact = true;
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render(&ctx, &mut app, &mut eframe_frame, vec![]);

    let bloco = ctx
        .read_response(bloco_do_projeto())
        .expect("o bloco do projeto foi desenhado");
    assert!(bloco.rect.width() <= 40.0, "largura {}", bloco.rect.width());
    assert!(bloco.rect.left() < crate::ui::rail::RAIL_WIDTH + COMPACT_SIDEBAR);
    assert!(
        ctx.read_response(egui::Id::unique("sidebar_expand"))
            .is_some()
    );
    assert!(
        ctx.read_response(egui::Id::unique("sidebar_collapse"))
            .is_none()
    );
}

#[test]
fn sidebar_aberta_nao_desenha_a_coluna_compacta() {
    let (ctx, mut app) = com_projeto();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render(&ctx, &mut app, &mut eframe_frame, vec![]);

    assert!(ctx.read_response(bloco_do_projeto()).is_none());
    assert!(
        ctx.read_response(egui::Id::unique("sidebar_collapse"))
            .is_some()
    );
}

#[test]
fn clicar_no_bloco_abre_o_popover_do_projeto() {
    let (ctx, mut app) = com_projeto();
    app.config.sidebar_compact = true;
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render(&ctx, &mut app, &mut eframe_frame, vec![]);
    let pos = ctx.read_response(bloco_do_projeto()).unwrap().rect.center();

    clicar(&ctx, &mut app, &mut eframe_frame, pos);
    let popup = egui::Id::unique(("compact_project_popup", 0usize));
    assert!(egui::Popup::is_id_open(&ctx, popup));
}

#[test]
fn janela_estreita_mostra_a_compacta_e_esconde_a_aberta() {
    // Larga o bastante para a coluna compacta caber com o painel direito, mas não a aberta.
    let largura = crate::ui::rail::RAIL_WIDTH + COMPACT_SIDEBAR + MIN_CENTER + MIN_SIDE_PANE + 10.0;
    assert!(largura < crate::ui::rail::RAIL_WIDTH + MIN_SIDEBAR + MIN_CENTER + MIN_SIDE_PANE);
    let tamanho = egui::vec2(largura, 700.0);

    let (ctx, mut app) = com_projeto();
    app.config.sidebar_compact = true;
    app.side_pane = Some(crate::ui::side_pane::SidePane::Usage);
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render_sized(&ctx, &mut app, &mut eframe_frame, vec![], tamanho);
    assert!(ctx.read_response(bloco_do_projeto()).is_some());

    let (ctx, mut app) = com_projeto();
    app.side_pane = Some(crate::ui::side_pane::SidePane::Usage);
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render_sized(&ctx, &mut app, &mut eframe_frame, vec![], tamanho);
    assert!(
        ctx.read_response(egui::Id::unique("sidebar_collapse"))
            .is_none()
    );
}

fn quadro_no_tempo(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    eframe_frame: &mut eframe::Frame,
    time: f64,
) {
    render_at(
        ctx,
        app,
        eframe_frame,
        vec![],
        egui::vec2(1100.0, 700.0),
        Some(time),
    );
}

#[test]
fn troca_aberta_para_compacta_anima_a_largura() {
    let (ctx, mut app) = com_projeto();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    quadro_no_tempo(&ctx, &mut app, &mut eframe_frame, 1.0);
    assert_eq!(app.sidebar_anim, None);

    app.config.sidebar_compact = true;
    quadro_no_tempo(&ctx, &mut app, &mut eframe_frame, 1.0);
    quadro_no_tempo(&ctx, &mut app, &mut eframe_frame, 1.05);
    let largura = app.sidebar_anim.expect("a largura está animando");
    assert!(
        largura > COMPACT_SIDEBAR && largura < super::ui_shell::DEFAULT_SIDEBAR,
        "largura {largura}"
    );
    assert!(
        ctx.read_response(bloco_do_projeto()).is_none(),
        "durante a animação só o cartão vazio é desenhado"
    );

    quadro_no_tempo(&ctx, &mut app, &mut eframe_frame, 2.0);
    assert_eq!(app.sidebar_anim, None);
    assert!(ctx.read_response(bloco_do_projeto()).is_some());
}

#[test]
fn largura_salva_sobrevive_a_ida_e_volta_pela_compacta() {
    let (ctx, mut app) = com_projeto();
    app.config.sidebar_width = Some(300.0);
    let mut eframe_frame = eframe::Frame::_new_kittest();
    quadro_no_tempo(&ctx, &mut app, &mut eframe_frame, 1.0);
    assert_eq!(app.config.sidebar_width, Some(300.0));

    for (compact, inicio) in [(true, 2.0), (false, 4.0)] {
        app.config.sidebar_compact = compact;
        for passo in [0.0, 0.05, 1.0] {
            quadro_no_tempo(&ctx, &mut app, &mut eframe_frame, inicio + passo);
        }
    }
    assert_eq!(app.config.sidebar_width, Some(300.0));
    assert!(ctx.read_response(bloco_do_projeto()).is_none());
    assert!(
        ctx.read_response(egui::Id::unique("sidebar_collapse"))
            .is_some()
    );
}

/// Borda direita da sidebar aberta, pelo botão de recolher (fica a uma distância fixa dela).
fn x_do_recolher(ctx: &egui::Context) -> f32 {
    ctx.read_response(egui::Id::unique("sidebar_collapse"))
        .expect("sidebar aberta")
        .rect
        .right()
}

#[test]
fn estreitar_e_alargar_a_janela_nao_muda_a_largura_salva() {
    let (ctx, mut app) = com_projeto();
    app.config.sidebar_width = Some(300.0);
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let larga = egui::vec2(1100.0, 700.0);
    // Sobra 250 px para a sidebar: menos que os 300 salvos.
    let estreita = egui::vec2(crate::ui::rail::RAIL_WIDTH + MIN_CENTER + 250.0, 700.0);
    for _ in 0..2 {
        render_sized(&ctx, &mut app, &mut eframe_frame, vec![], larga);
    }
    let antes = x_do_recolher(&ctx);
    for _ in 0..2 {
        render_sized(&ctx, &mut app, &mut eframe_frame, vec![], estreita);
    }
    for _ in 0..2 {
        render_sized(&ctx, &mut app, &mut eframe_frame, vec![], larga);
    }
    assert_eq!(app.config.sidebar_width, Some(300.0));
    assert!(
        (x_do_recolher(&ctx) - antes).abs() < 0.5,
        "a sidebar volta à largura salva"
    );
}

#[test]
fn arrastar_a_borda_grava_a_largura_ao_soltar() {
    let (ctx, mut app) = com_projeto();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    for _ in 0..2 {
        render(&ctx, &mut app, &mut eframe_frame, vec![]);
    }
    let borda = crate::ui::rail::RAIL_WIDTH + super::ui_shell::DEFAULT_SIDEBAR;
    let (de, ate) = (
        egui::pos2(borda - 1.0, 300.0),
        egui::pos2(borda + 39.0, 300.0),
    );
    let botao = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for eventos in [
        vec![egui::Event::PointerMoved(de)],
        vec![botao(de, true)],
        vec![egui::Event::PointerMoved(ate)],
    ] {
        render(&ctx, &mut app, &mut eframe_frame, eventos);
    }
    assert_eq!(
        app.config.sidebar_width, None,
        "nada é gravado durante o arrasto"
    );
    for eventos in [vec![botao(ate, false)], vec![]] {
        render(&ctx, &mut app, &mut eframe_frame, eventos);
    }
    let gravada = app.config.sidebar_width.expect("largura gravada ao soltar");
    assert!(
        (gravada - (super::ui_shell::DEFAULT_SIDEBAR + 40.0)).abs() < 2.0,
        "largura {gravada}"
    );
}

/// Janela em que a compacta cabe ao lado do painel direito, mas a aberta não.
fn estreita_com_painel() -> (egui::Context, PrumoApp, eframe::Frame, egui::Vec2) {
    let largura = crate::ui::rail::RAIL_WIDTH + COMPACT_SIDEBAR + MIN_CENTER + MIN_SIDE_PANE + 10.0;
    let (ctx, mut app) = com_projeto();
    app.config.sidebar_compact = true;
    app.side_pane = Some(crate::ui::side_pane::SidePane::Usage);
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let tamanho = egui::vec2(largura, 700.0);
    render_sized(&ctx, &mut app, &mut eframe_frame, vec![], tamanho);
    assert!(ctx.read_response(bloco_do_projeto()).is_some());
    (ctx, app, eframe_frame, tamanho)
}

/// Depois de pedir a forma aberta numa janela estreita, o painel direito fecha e ela aparece.
fn confere_aberta_visivel(
    ctx: &egui::Context,
    app: &mut PrumoApp,
    f: &mut eframe::Frame,
    t: egui::Vec2,
) {
    assert!(!app.config.sidebar_compact);
    assert_eq!(
        app.side_pane, None,
        "o painel direito fecha para a sidebar aberta caber"
    );
    for time in [10.0, 11.0] {
        render_at(ctx, app, f, vec![], t, Some(time));
    }
    assert!(
        ctx.read_response(egui::Id::unique("sidebar_collapse"))
            .is_some(),
        "a sidebar aberta aparece"
    );
}

#[test]
fn expandir_por_atalho_em_janela_estreita_fecha_o_painel_direito() {
    for modificadores in [
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Modifiers::COMMAND,
    ] {
        let (ctx, mut app, mut f, t) = estreita_com_painel();
        let tecla_b = if modificadores.shift {
            egui::Key::B
        } else {
            egui::Key::F
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, t)),
            events: vec![
                egui::Event::ModifiersChanged(modificadores),
                tecla(tecla_b, modificadores),
            ],
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.ui(ui, &mut f));
        out.textures_delta.clear();
        confere_aberta_visivel(&ctx, &mut app, &mut f, t);
    }
}

#[test]
fn expandir_pelo_botao_em_janela_estreita_fecha_o_painel_direito() {
    let (ctx, mut app, mut f, t) = estreita_com_painel();
    let pos = ctx
        .read_response(egui::Id::unique("sidebar_expand"))
        .expect("botão de expandir")
        .rect
        .center();
    render_sized(
        &ctx,
        &mut app,
        &mut f,
        vec![egui::Event::PointerMoved(pos)],
        t,
    );
    for pressed in [true, false] {
        let evento = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        render_sized(&ctx, &mut app, &mut f, vec![evento], t);
    }
    confere_aberta_visivel(&ctx, &mut app, &mut f, t);
}

#[test]
fn sem_largura_salva_a_padrao_nao_vira_configuracao() {
    let (ctx, mut app) = com_projeto();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    for time in [1.0, 1.1, 1.2] {
        quadro_no_tempo(&ctx, &mut app, &mut eframe_frame, time);
    }
    assert_eq!(app.config.sidebar_width, None);
}

#[test]
fn cotas_rolam_em_vez_de_passar_da_altura_do_painel() {
    let (ctx, mut app) = com_projeto();
    // Contas extras do Antigravity alongam as Cotas bem além dos 160 px da área.
    app.config.agy_accounts = (0..12)
        .map(|i| crate::config::AgyAccountConfig {
            id: format!("conta-{i}"),
            label: format!("Conta {i}"),
        })
        .collect();
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 160.0));
    let mut fundo = 0.0;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let mut filho = ui.new_child(egui::UiBuilder::new().max_rect(area));
        app.usage_panel(&mut filho);
        fundo = filho.min_rect().bottom();
    });
    out.textures_delta.clear();
    assert!(
        fundo <= area.bottom() + 0.5,
        "conteúdo até {fundo}, área até {}",
        area.bottom()
    );
}

#[test]
fn esc_na_busca_da_sidebar_limpa_o_texto() {
    let (ctx, mut app) = app();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    render(&ctx, &mut app, &mut eframe_frame, Vec::new());

    atalho(
        &ctx,
        &mut app,
        &mut eframe_frame,
        egui::Key::F,
        egui::Modifiers::COMMAND,
    );
    render(
        &ctx,
        &mut app,
        &mut eframe_frame,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            egui::Event::Text("abc".into()),
        ],
    );
    assert_eq!(app.search, "abc", "Ctrl+F não focou a busca");

    render(
        &ctx,
        &mut app,
        &mut eframe_frame,
        vec![tecla(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    render(&ctx, &mut app, &mut eframe_frame, Vec::new());
    assert!(app.search.is_empty(), "Esc deveria limpar a busca");
}

#[test]
fn icone_fecha_o_painel_direito_com_a_conversa_aberta() {
    use crate::ui::side_pane::SidePane;
    use crate::ui::widgets::SolarIcon;

    let (ctx, mut app) = com_projeto();
    let mut eframe_frame = eframe::Frame::_new_kittest();
    app.threads = app.views[0].threads.clone();
    app.set_selected(Some((Provider::Claude, "conversa-exemplo".into())));
    app.side_pane = Some(SidePane::Usage);
    render(&ctx, &mut app, &mut eframe_frame, vec![]);
    let gauge = egui::Id::unique(("navigation_button", SolarIcon::Gauge));
    let pos = ctx
        .read_response(gauge)
        .expect("botão das Cotas")
        .rect
        .center();
    // Ao fechar, a barra passa para o cabeçalho da conversa no mesmo quadro: o clique não
    // pode chegar também à cópia de lá e reabrir o painel.
    clicar(&ctx, &mut app, &mut eframe_frame, pos);
    render(&ctx, &mut app, &mut eframe_frame, vec![]);
    assert_eq!(app.side_pane, None);
    assert!(
        app.toolbar_in_header(),
        "a barra foi para o cabeçalho da conversa"
    );
}
