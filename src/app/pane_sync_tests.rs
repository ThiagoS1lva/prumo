//! Painéis no `config.toml`: reabrir ao carregar as conversas e gravar quando o layout muda.

use eframe::egui;

use super::panes::{Dir, DropZone, Layout, SavedPane, SavedPanes};
use super::{Action, Config, PrumoApp, Workers};
use crate::model::{Provider, Thread};

fn conversa(provider: Provider, id: &str) -> Thread {
    Thread {
        provider,
        id: id.into(),
        title: format!("Conversa {id}"),
        cwd: "C:/projeto-exemplo".into(),
        created_at: None,
        last_activity: chrono::Utc::now(),
        model: None,
        cost_usd: None,
    }
}

fn salvos() -> SavedPanes {
    SavedPanes {
        focus: 1,
        layout: Some(Layout::Split {
            dir: Dir::Row,
            ratio: 0.4,
            a: Box::new(Layout::Leaf(0)),
            b: Box::new(Layout::Leaf(1)),
        }),
        panes: vec![
            SavedPane {
                provider: Provider::Claude,
                id: "a".into(),
            },
            SavedPane {
                provider: Provider::Codex,
                id: "b".into(),
            },
        ],
    }
}

fn app_com(config: Config, ctx: &egui::Context) -> PrumoApp {
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(ctx, config, std::env::temp_dir(), workers);
    app.threads = vec![
        conversa(Provider::Claude, "a"),
        conversa(Provider::Codex, "b"),
    ];
    app
}

#[test]
fn ao_carregar_as_conversas_os_paineis_salvos_voltam() {
    let ctx = egui::Context::default();
    let mut app = app_com(
        Config {
            panes: salvos(),
            ..Config::default()
        },
        &ctx,
    );
    assert_eq!(
        app.workspace.pane_count(),
        1,
        "antes de carregar: um painel vazio"
    );
    app.restore_panes();
    assert_eq!(app.workspace.pane_count(), 2);
    assert_eq!(app.workspace.focused_index(), 1);
    assert_eq!(
        app.selected().map(|(p, id)| (*p, id.as_str())),
        Some((Provider::Codex, "b"))
    );
}

#[test]
fn conversa_arquivada_ou_apagada_nao_volta_ao_painel() {
    let ctx = egui::Context::default();
    let mut app = app_com(
        Config {
            panes: salvos(),
            archived: vec!["claude:a".into()],
            ..Config::default()
        },
        &ctx,
    );
    app.restore_panes();
    assert_eq!(app.workspace.pane_count(), 1);
    assert_eq!(app.selected().map(|(_, id)| id.as_str()), Some("b"));

    let mut app = app_com(
        Config {
            panes: salvos(),
            deleted: vec!["codex:b".into()],
            ..Config::default()
        },
        &ctx,
    );
    app.restore_panes();
    assert_eq!(app.workspace.pane_count(), 1);
    assert_eq!(app.selected().map(|(_, id)| id.as_str()), Some("a"));

    // Conversa que não está na lista (outra máquina, pasta removida) também some.
    let mut app = app_com(
        Config {
            panes: salvos(),
            ..Config::default()
        },
        &ctx,
    );
    app.threads.retain(|t| t.id != "a");
    app.restore_panes();
    assert_eq!(app.workspace.pane_count(), 1);
}

#[test]
fn so_restaura_uma_vez() {
    let ctx = egui::Context::default();
    let mut app = app_com(
        Config {
            panes: salvos(),
            ..Config::default()
        },
        &ctx,
    );
    app.restore_panes();
    app.workspace.close(0);
    app.restore_panes();
    assert_eq!(
        app.workspace.pane_count(),
        1,
        "a segunda leitura não reabre o que o usuário fechou"
    );
}

#[test]
fn layout_so_e_gravado_depois_de_restaurar_e_com_o_mouse_solto() {
    let ctx = egui::Context::default();
    let mut app = app_com(Config::default(), &ctx);
    let frame = |app: &mut PrumoApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let _ = ui;
            app.sync_panes_config(&ctx);
        });
        out.textures_delta.clear();
    };

    // Antes de restaurar, mexer nos painéis não apaga o que está salvo no config.
    app.config.panes = salvos();
    frame(&mut app, vec![]);
    assert_eq!(app.config.panes, salvos(), "sincronizou antes de restaurar");

    app.restore_panes();
    frame(&mut app, vec![]);
    assert!(!app.panes_dirty);
    assert_eq!(app.config.panes.panes.len(), 2);

    // Fechar um painel muda o layout salvo (menos de 2 painéis: nada a lembrar).
    app.workspace.close(0);
    frame(&mut app, vec![]);
    assert_eq!(app.config.panes, SavedPanes::default());
    assert!(!app.panes_dirty, "gravou com o mouse solto");

    // Com o botão do mouse apertado (arrastando o divisor) espera soltar para gravar.
    app.workspace
        .place((Provider::Claude, "a".into()), 0, DropZone::Right);
    let down = egui::Event::PointerButton {
        pos: egui::pos2(5.0, 5.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut app,
        vec![egui::Event::PointerMoved(egui::pos2(5.0, 5.0)), down],
    );
    assert!(app.panes_dirty, "devia esperar o mouse soltar");
    assert_eq!(app.config.panes.panes.len(), 2);
    let up = egui::Event::PointerButton {
        pos: egui::pos2(5.0, 5.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut app, vec![up]);
    assert!(!app.panes_dirty, "não gravou depois de soltar");
}

#[test]
fn arquivar_a_conversa_aberta_tira_ela_do_painel() {
    let ctx = egui::Context::default();
    let mut app = app_com(
        Config {
            panes: salvos(),
            ..Config::default()
        },
        &ctx,
    );
    app.restore_panes();
    app.actions.push(Action::ToggleArchive("claude:a".into()));
    app.apply_actions(&ctx);
    assert!(app.workspace.panes().iter().all(|p| {
        p.conversation
            .as_ref()
            .is_none_or(|(_, id)| id.as_str() != "a")
    }));
}
