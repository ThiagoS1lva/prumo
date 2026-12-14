//! Cada painel é uma tarefa independente: eventos, pedidos, rascunhos e atalhos de um agente não
//! podem chegar ao do outro. As três combinações de providers do plano (`docs/v0.17.md`, etapa 4)
//! passam pelos mesmos testes.

use eframe::egui;

use super::{Action, Config, PrumoApp, Workers};
use crate::chat::backend::{Answer, Approval};
use crate::model::Provider;

const SCREEN: egui::Vec2 = egui::vec2(1100.0, 700.0);

const COMBINACOES: [(Provider, Provider); 3] = [
    (Provider::Claude, Provider::Codex),
    (Provider::Claude, Provider::Antigravity),
    (Provider::Codex, Provider::Antigravity),
];

/// Dois chats (`esquerda` e `direita`) abertos lado a lado; o foco fica no da direita.
fn app_com(
    ctx: &egui::Context,
    esquerda: Provider,
    direita: Provider,
    pasta_direita: &str,
) -> (PrumoApp, String, String) {
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(ctx, Config::default(), std::env::temp_dir(), workers);
    let a = app.new_chat(esquerda, "C:/projeto-exemplo".into());
    let b = app.new_chat(direita, pasta_direita.into());
    app.workspace.set_focus(0);
    app.workspace.focused_mut().conversation = Some((esquerda, a.clone()));
    app.workspace.open_beside((direita, b.clone()));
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

#[test]
fn compositor_limita_altura_e_encolhe_ao_limpar_rascunho() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = app_com(&ctx, Provider::Claude, Provider::Codex, "C:/projeto-b");
    let mut height = |id: &str, draft: String| {
        app.chats.get_mut(id).unwrap().draft = draft;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            ..Default::default()
        };
        let mut height = 0.0;
        let mut out = ctx.run_ui(input, |ui| {
            height = ui.scope(|ui| app.composer(ui, id)).response.rect.height();
        });
        out.textures_delta.clear();
        height
    };
    let compact = height(&a, String::new());
    let expanded = height(&a, "linha\n".repeat(20));
    assert!(expanded > compact && expanded < SCREEN.y);
    assert_eq!(height(&a, "texto longo ".repeat(3000)), expanded);
    assert!(height(&b, String::new()) < expanded);
    assert_eq!(height(&a, String::new()), compact);
}

fn tecla(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn permissao(id: &str) -> Approval {
    Approval::permission(
        id.into(),
        "Rodar comando".into(),
        "ls".into(),
        None,
        true,
        true,
    )
}

#[test]
fn aprovacao_respondida_num_painel_nao_toca_nos_pedidos_do_outro() {
    for (p1, p2) in COMBINACOES {
        let ctx = egui::Context::default();
        let (mut app, a, b) = app_com(&ctx, p1, p2, "C:/projeto-exemplo");
        app.chats
            .get_mut(&a)
            .unwrap()
            .approvals
            .push(permissao("pedido-a"));
        app.chats
            .get_mut(&b)
            .unwrap()
            .approvals
            .push(permissao("pedido-b"));

        app.actions
            .push(Action::AnswerApproval(a.clone(), 0, Answer::Allow));
        app.apply_actions(&ctx);

        assert!(app.chats[&a].approvals.is_empty(), "{p1:?}+{p2:?}");
        assert_eq!(app.chats[&b].approvals.len(), 1, "{p1:?}+{p2:?}");
        assert_eq!(app.chats[&b].approvals[0].id, "pedido-b");
    }
}

#[test]
fn interromper_um_painel_so_age_na_sessao_dele() {
    for (p1, p2) in COMBINACOES {
        let ctx = egui::Context::default();
        let (mut app, a, b) = app_com(&ctx, p1, p2, "C:/projeto-exemplo");
        app.chats.get_mut(&a).unwrap().running = true;
        app.chats.get_mut(&b).unwrap().running = true;
        app.actions.push(Action::Interrupt(a.clone()));
        app.apply_actions(&ctx);
        // O pedido de interrupção vai só à sessão `a`; a `b` segue rodando e sem mudança.
        assert!(app.chats[&b].running, "{p1:?}+{p2:?}");
        assert!(app.chats[&b].approvals.is_empty());
        assert!(app.chats[&b].error.is_none());
    }
}

#[test]
fn esc_sem_foco_interrompe_so_o_painel_em_foco() {
    for (p1, p2) in COMBINACOES {
        let ctx = egui::Context::default();
        let (mut app, a, b) = app_com(&ctx, p1, p2, "C:/projeto-exemplo");
        app.chats.get_mut(&a).unwrap().running = true;
        app.chats.get_mut(&b).unwrap().running = true;
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.workspace.focused_index(), 1);
        app.actions.clear();

        frame(&ctx, &mut app, vec![tecla(egui::Key::Escape)]);
        let alvos: Vec<&String> = app
            .actions
            .iter()
            .filter_map(|a| match a {
                Action::Interrupt(id) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(
            alvos,
            [&b],
            "{p1:?}+{p2:?}: Esc deve interromper só o painel em foco"
        );
    }
}

#[test]
fn colar_imagem_sem_campo_em_foco_vai_so_para_o_painel_em_foco() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = app_com(
        &ctx,
        Provider::Claude,
        Provider::Codex,
        "C:/projeto-exemplo",
    );
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
    app.actions.clear();
    let imagem = std::sync::Arc::new(egui::ColorImage::filled([4, 4], egui::Color32::RED));
    frame(&ctx, &mut app, vec![egui::Event::PasteImage(imagem)]);
    let alvos: Vec<&String> = app
        .actions
        .iter()
        .filter_map(|x| match x {
            Action::AttachPasted(id, _) => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(alvos, [&b], "a imagem colada só pode ir ao painel em foco");
    let _ = a;
}

#[test]
fn rascunho_e_anexos_de_conversas_sem_sessao_sao_por_painel() {
    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    app.workspace.focused_mut().conversation = Some((Provider::Claude, "hist-a".into()));
    app.workspace
        .open_beside((Provider::Codex, "hist-b".to_string()));

    app.workspace.idle_mut("hist-a").draft = "texto da esquerda".into();
    app.workspace.idle_mut("hist-b").draft = "texto da direita".into();
    app.workspace
        .idle_mut("hist-a")
        .quotes
        .push(crate::chat::session::Quote {
            text: "trecho".into(),
            comment: String::new(),
        });

    assert_eq!(app.workspace.idle("hist-a").draft, "texto da esquerda");
    assert_eq!(app.workspace.idle("hist-b").draft, "texto da direita");
    assert_eq!(app.workspace.idle("hist-a").quotes.len(), 1);
    assert!(app.workspace.idle("hist-b").quotes.is_empty());

    // Limpar o de um não limpa o outro (o `/artifact` e o envio usam esse caminho).
    let idle = app.workspace.idle_mut("hist-a");
    idle.draft.clear();
    assert_eq!(app.workspace.idle("hist-b").draft, "texto da direita");
}

/// Limite deste teste: o armazenamento é por conversa, então tirar ou limpar o retângulo de um
/// compositor não mexe no do outro (antes era um campo só, e o compositor desenhado depois
/// apagava o do primeiro a cada quadro). Que o popup de verdade sobrevive ao quadro do vizinho
/// só dá para ver no app aberto (roteiro manual da etapa 4).
#[test]
fn popups_sao_guardados_por_conversa() {
    let ctx = egui::Context::default();
    let (mut app, a, b) = app_com(
        &ctx,
        Provider::Claude,
        Provider::Codex,
        "C:/projeto-exemplo",
    );
    let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(100.0, 50.0));
    app.slash_menu.set_popup_rect(&a, rect);
    app.slash_menu
        .set_popup_rect(&b, rect.translate(egui::vec2(500.0, 0.0)));
    assert!(app.slash_menu.popup_rect(&a).is_some());
    app.slash_menu.open_skills_only(&b);
    assert_eq!(
        app.slash_menu.popup_rect(&a),
        Some(rect),
        "abrir o menu do b não pode apagar o do a"
    );
    assert_eq!(app.slash_menu.popup_rect(&b), None);
    frame(&ctx, &mut app, vec![]);
    frame(&ctx, &mut app, vec![]);
}

#[test]
fn aviso_aparece_so_quando_os_paineis_estao_na_mesma_pasta() {
    for (p1, p2) in COMBINACOES {
        let ctx = egui::Context::default();
        let (app, _, _) = app_com(&ctx, p1, p2, "c:\\Projeto-Exemplo\\");
        assert!(
            app.panes_share_folder(),
            "{p1:?}+{p2:?}: mesma pasta, grafia diferente"
        );
        let (app, _, _) = app_com(&ctx, p1, p2, "C:/outro-projeto");
        assert!(!app.panes_share_folder(), "{p1:?}+{p2:?}");
    }
}

#[test]
fn alerta_de_conversa_nao_vista_considera_todos_os_paineis_visiveis() {
    let ctx = egui::Context::default();
    let (app, a, b) = app_com(
        &ctx,
        Provider::Claude,
        Provider::Codex,
        "C:/projeto-exemplo",
    );
    // O foco está no painel `b`, mas `a` também está na tela: nenhuma das duas "passou batido".
    assert!(app.workspace.shows(&a));
    assert!(app.workspace.shows(&b));
    assert!(!app.workspace.shows("outra"));
}
