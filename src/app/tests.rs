use super::ui_shell::{QuoteSelectionPlugin, select_range};
use eframe::egui;

#[cfg(windows)]
/// Cartão de sincronização com um item de cada tipo e nomes compridos.
fn sync_view_with_everything() -> crate::ui::mcp_sync_card::SyncView {
    use crate::model::Provider;
    use crate::sources::mcp_apply::SyncReport;
    use crate::sources::mcp_sync::SyncAction;

    let name = || "servidor-com-um-nome-bem-comprido-para-a-janela-estreita".to_string();
    let all = Provider::ALL.to_vec();
    let (from, to) = (Provider::Claude, Provider::Codex);
    crate::ui::mcp_sync_card::SyncView {
        // Aprovada, com o OpenCode esperando a aprovação dele (aviso e botão a mais).
        approved: true,
        waiting: vec![Provider::Opencode],
        ignored: vec![name(), name()],
        report: SyncReport {
            pending: vec![
                SyncAction::Add {
                    name: name(),
                    from,
                    to,
                    automatic: false,
                },
                SyncAction::Blocked {
                    name: name(),
                    to,
                    reason: "motivo ".repeat(30),
                },
                SyncAction::Conflict {
                    name: name(),
                    providers: all.clone(),
                },
                SyncAction::Changed {
                    name: name(),
                    source: from,
                    targets: all.clone(),
                },
                SyncAction::Removed {
                    name: name(),
                    gone: all.clone(),
                    remaining: all,
                },
                SyncAction::Duplicate {
                    first: name(),
                    second: name(),
                },
            ],
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A página com um servidor de cada provider não pode passar da largura que recebeu: um filho
/// largo estica o `Ui` e empurra o resto para fora do modal. 676 é a largura do corpo na
/// janela padrão (1100 px) e 548 na de 900 px.
#[test]
fn pagina_cabe_na_largura_do_modal() {
    use super::{PrumoApp, Workers};
    use crate::model::Provider;
    use crate::sources::mcp::{McpScope, McpServer, McpStatus, McpTransport};
    use eframe::egui;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let config = crate::config::Config::default();
    let mut app = PrumoApp::with_workers(&ctx, config, std::env::temp_dir(), workers);
    // Com o OpenCode: quatro filtros e o botão Autenticar dele também precisam caber.
    app.opencode_executable = Some("opencode.exe".into());
    app.mcp.opencode_binary = app.opencode_executable.clone();
    app.mcp.loaded = true;
    app.mcp.sync.stale = false;
    app.mcp.sync.view = Some(sync_view_with_everything());
    // O resultado do "Conectar" com o texto mais longo também precisa caber.
    let long = crate::sources::mcp_probe::ProbeResult::NotTested("motivo ".repeat(30));
    app.mcp.servers = Provider::ALL
        .into_iter()
        .map(|provider| McpServer {
            name: format!("servidor-com-um-nome-bem-comprido-{}", provider.label()),
            provider,
            scope: McpScope::Project,
            transport: McpTransport::Stdio {
                command: "npx.cmd".into(),
                args: vec!["x".repeat(300)],
                env: Default::default(),
            },
            enabled: true,
            status: McpStatus::NeedsAuth,
            tools: vec!["a".into()],
            non_portable: Vec::new(),
        })
        .collect();
    for server in app.mcp.servers.clone() {
        app.mcp.set_test_result(&server, long.clone());
    }

    for width in [676.0_f32, 548.0] {
        let mut used = 0.0;
        for _ in 0..3 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let body = egui::Rect::from_min_size(egui::Pos2::ZERO, [width, 600.0].into());
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
                let ctx = child.ctx().clone();
                app.mcp_page(&mut child, &ctx);
                used = child.min_rect().width();
            });
            out.textures_delta.clear();
        }
        assert!(used <= width + 1.0, "largura {width}: usou {used}");
    }
}

#[test]
fn terminal_preserva_sessoes_ao_alternar_projetos_e_arquivos() {
    use super::{Action, Config, Provider, PrumoApp, Workers};
    use crate::config::ProjectConfig;
    use crate::ui::side_pane::SidePane;
    use eframe::App as _;
    use std::time::{Duration, Instant};

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let (first, second) = (std::env::temp_dir(), std::env::current_dir().unwrap());
    let config = Config {
        last_provider: Provider::Codex,
        projects: [&first, &second]
            .into_iter()
            .map(|path| ProjectConfig {
                path: path.clone(),
                collapsed: false,
                mcp_disabled: vec![],
                mcp_enabled: vec![],
                skills_disabled: vec![],
                github: None,
                agy_account: None,
            })
            .collect(),
        ..Default::default()
    };
    let mut app = PrumoApp::with_workers(&ctx, config, first.clone(), workers);
    app.views = crate::projects::group(&app.config.projects, &[], true);
    let second_id = app.new_chat(Provider::Codex, second.clone());
    let first_id = app.new_chat(Provider::Codex, first.clone());
    app.terminal_panel.insert_test_script(&first,
            "$line = Read-Host 'A_PRONTO'; Start-Sleep -Milliseconds 600; Write-Host ('A_FUNDO=' + $line); Start-Sleep -Seconds 30",
            ctx.clone());
    app.terminal_panel.insert_test_script(
        &second,
        "$line = Read-Host 'B_PRONTO'; Write-Host ('B_ATIVO=' + $line); Start-Sleep -Seconds 30",
        ctx.clone(),
    );

    let mut frame = eframe::Frame::_new_kittest();
    let mut render = |app: &mut PrumoApp, width, events, markdown: Option<&str>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 640.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            if let Some(path) = markdown {
                ctx.open_url(egui::OpenUrl::same_tab(path));
            }
            app.ui(ui, &mut frame);
        });
        output.textures_delta.clear();
    };
    let wait_for = |app: &PrumoApp, project: &std::path::Path, marker: &str| {
        // O PowerShell pode levar mais de 8 s para subir num runner frio do CI.
        let deadline = Instant::now() + Duration::from_secs(30);
        while !app.terminal_panel.test_contains(project, marker) {
            assert!(Instant::now() < deadline, "Saída esperada: {marker}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let submit = |text: &str| {
        vec![
            egui::Event::Paste(text.to_owned()),
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };

    app.side_pane = Some(SidePane::Terminal);
    render(&mut app, 1100.0, vec![], None);
    wait_for(&app, &first, "A_PRONTO");
    assert!(app.terminal_panel.has_focus(&ctx));
    render(&mut app, 1100.0, submit("ação"), None);
    app.side_pane = None;
    app.actions
        .push(Action::Select(Provider::Codex, second_id.clone()));
    render(&mut app, 640.0, vec![], None);
    wait_for(&app, &first, "A_FUNDO=ação");
    assert_eq!(app.side_pane, None);
    assert!(app.chats[&first_id].draft.is_empty());
    assert_eq!(app.current_project(), Some(second.clone()));

    app.side_pane = Some(SidePane::Terminal);
    render(&mut app, 640.0, vec![], None);
    wait_for(&app, &second, "B_PRONTO");
    render(&mut app, 640.0, submit("outra sessão"), None);
    wait_for(&app, &second, "B_ATIVO=outra sessão");
    assert!(app.chats[&second_id].draft.is_empty());

    for _ in 0..2 {
        app.side_pane = Some(SidePane::Terminal);
        app.actions.push(Action::OpenChanges(second.clone()));
        render(&mut app, 1100.0, vec![], None);
        render(&mut app, 1100.0, vec![], None);
        assert_eq!(app.side_pane, Some(SidePane::Files));
    }
    for file in ["docs/DESIGN.md", "docs/PLANO.md"] {
        app.side_pane = Some(SidePane::Terminal);
        render(&mut app, 1100.0, vec![], Some(file));
        assert_eq!(app.side_pane, Some(SidePane::Files));
        assert!(app.changes.show_markdown);
        assert_eq!(
            app.md_viewer.active_path.as_deref(),
            Some(second.join(file).as_path())
        );
    }
    assert_eq!(app.terminal_panel.open_count(), 2);
    app.on_exit(None);
    assert_eq!(app.terminal_panel.open_count(), 0);
}

#[cfg(windows)]
#[test]
fn fechar_prumo_pede_confirmacao_com_terminais_em_segundo_plano() {
    use super::{Action, Config, PrumoApp, Workers};
    use eframe::App as _;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let cwd = std::env::temp_dir();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), cwd.clone(), workers);
    app.terminal_panel
        .insert_test_session(&cwd.join("projeto-1"), ctx.clone());
    app.terminal_panel
        .insert_test_session(&cwd.join("projeto-2"), ctx.clone());
    let mut frame = eframe::Frame::_new_kittest();
    let mut render = |app: &mut PrumoApp, close_requested| {
        let mut input = egui::RawInput::default();
        if close_requested {
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close);
        }
        let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
        output.textures_delta.clear();
        output
            .viewport_output
            .remove(&egui::ViewportId::ROOT)
            .unwrap()
            .commands
    };

    assert!(render(&mut app, true).contains(&egui::ViewportCommand::CancelClose));
    assert!(app.confirm_close);
    app.actions.push(Action::CancelClose);
    assert!(!render(&mut app, false).contains(&egui::ViewportCommand::Close));
    assert!(!app.confirm_close);
    assert_eq!(app.terminal_panel.open_count(), 2);

    assert!(render(&mut app, true).contains(&egui::ViewportCommand::CancelClose));
    app.actions.push(Action::ConfirmClose);
    assert!(render(&mut app, false).contains(&egui::ViewportCommand::Close));
    app.on_exit(None);
    assert_eq!(app.terminal_panel.open_count(), 0);
}

#[test]
fn botoes_do_painel_direito_ficam_fixos_ao_alternar() {
    use super::{Config, PrumoApp, Workers};
    use crate::ui::{side_pane::SidePane, widgets::SolarIcon};
    use eframe::App as _;

    for width in [1100.0, 640.0] {
        let ctx = egui::Context::default();
        let (workers, _updates) = Workers::with_test_updates();
        let mut app =
            PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
        app.changes.open_for(std::env::temp_dir());
        app.files_open_before = (true, false);
        let mut frame = eframe::Frame::_new_kittest();
        let buttons = [
            SolarIcon::Run,
            SolarIcon::Gauge,
            SolarIcon::Github,
            SolarIcon::Changes,
        ];
        let mut render = |app: &mut PrumoApp, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 640.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
            output.textures_delta.clear();
            buttons.map(|icon| {
                ctx.read_response(egui::Id::unique(("navigation_button", icon)))
                    .expect("o botão está visível")
                    .rect
            })
        };

        let closed = render(&mut app, vec![]);
        for (index, pane) in [
            SidePane::Terminal,
            SidePane::Usage,
            SidePane::Github,
            SidePane::Files,
        ]
        .into_iter()
        .enumerate()
        {
            let pos = closed[index].center();
            for expected in [Some(pane), None] {
                render(&mut app, vec![egui::Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    render(
                        &mut app,
                        vec![egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        }],
                    );
                }
                assert_eq!(app.side_pane, expected);
                assert_eq!(render(&mut app, vec![]), closed);
            }
        }
        assert!(app.changes.open, "recolher preserva o diff aberto");
    }
}

#[test]
fn arrastar_o_titulo_da_conversa_move_a_janela() {
    use super::{Config, PathBuf, Provider, PrumoApp, Workers};

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(
        &ctx,
        Config {
            last_provider: Provider::Codex,
            ..Default::default()
        },
        std::env::temp_dir(),
        workers,
    );
    let id = app.new_chat(Provider::Codex, PathBuf::from("C:/projeto"));
    let title = "Uma conversa aberta na barra superior";
    app.chats.get_mut(&id).unwrap().title = Some(title.into());

    let mut render = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.titlebar(ui));
        out.textures_delta.clear();
        out
    };
    let first = render(vec![]);
    let start = first
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == title => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("o título da conversa foi desenhado na barra");
    render(vec![
        egui::Event::PointerMoved(start),
        egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    let drag = render(vec![egui::Event::PointerMoved(
        start + egui::vec2(24.0, 0.0),
    )]);
    assert!(
        drag.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::StartDrag))
    );
}

#[test]
fn menu_codex_recarrega_apos_falha_e_completa_skill_antes_do_primeiro_turno() {
    use super::{CodexSkillCatalog, Config, PathBuf, Provider, PrumoApp, Workers};
    use crate::chat::codex_protocol::SkillInfo;
    use crate::worker::Update;

    let ctx = egui::Context::default();
    let (workers, updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(
        &ctx,
        Config {
            last_provider: Provider::Codex,
            ..Default::default()
        },
        std::env::temp_dir(),
        workers,
    );
    let cwd = PathBuf::from("C:/projeto-a");
    let id = app.new_chat(Provider::Codex, cwd.clone());
    let render = |app: &mut PrumoApp, id: &str, key: Option<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            events: key.into_iter().collect(),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.add_space(400.0);
                app.composer(ui, id);
            });
        });
        out.textures_delta.clear();
    };
    let open_skills = |app: &mut PrumoApp| {
        app.chats.get_mut(&id).unwrap().draft = "/skills".into();
        app.send_chat(&id, &ctx);
        render(app, &id, None);
    };

    open_skills(&mut app);
    assert!(app.slash_menu.popup_rect(&id).is_some());
    let Some(CodexSkillCatalog::Loading(first)) = app.codex_skills.get(&cwd) else {
        panic!("o menu não solicitou skills");
    };
    let first = *first;
    updates
        .send(Update::CodexSkills {
            cwd: cwd.clone(),
            request_id: first,
            result: Err("Tempo esgotado".into()),
        })
        .unwrap();
    app.drain_updates();
    render(&mut app, &id, None);
    assert!(matches!(
        app.codex_skills.get(&cwd),
        Some(CodexSkillCatalog::Failed(_))
    ));
    assert!(app.slash_menu.popup_rect(&id).is_some());

    open_skills(&mut app);
    let Some(CodexSkillCatalog::Loading(retry)) = app.codex_skills.get(&cwd) else {
        panic!("reabrir o menu não repetiu a consulta");
    };
    assert_ne!(*retry, first);
    let path = cwd.join(".agents/skills/validar/SKILL.md");
    updates
        .send(Update::CodexSkills {
            cwd: cwd.clone(),
            request_id: *retry,
            result: Ok(vec![SkillInfo {
                name: "validar".into(),
                description: "Validar alterações".into(),
                path: path.clone(),
                enabled: true,
            }]),
        })
        .unwrap();
    app.drain_updates();
    render(&mut app, &id, None);
    render(
        &mut app,
        &id,
        Some(egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }),
    );
    let chat = app.chats.get(&id).unwrap();
    assert!(chat.is_new);
    assert_eq!(chat.draft, "$validar ");
    assert_eq!(chat.draft_skill.as_ref().unwrap().path, path);

    app.chats.get_mut(&id).unwrap().draft = "$diferente argumento".into();
    render(&mut app, &id, None);
    assert!(app.chats.get(&id).unwrap().draft_skill.is_none());
    let other = PathBuf::from("C:/projeto-b");
    let other_id = app.new_chat(Provider::Codex, other.clone());
    render(&mut app, &other_id, None);
    assert!(matches!(
        app.codex_skills.get(&other),
        Some(CodexSkillCatalog::Loading(_))
    ));
    assert!(
        app.commands_for(&other_id, Provider::Codex, Some(&other))
            .iter()
            .all(|cmd| cmd.codex_skill().is_none())
    );
}

#[test]
fn shift_click_seleciona_intervalo_nos_dois_sentidos() {
    let keys: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| (*s).into()).collect();
    assert_eq!(select_range(&keys, Some("b"), "d"), ["b", "c", "d"]);
    assert_eq!(select_range(&keys, Some("d"), "b"), ["b", "c", "d"]);
    assert_eq!(select_range(&keys, None, "c"), ["c"]);
}

#[test]
fn plugin_captura_texto_selecionado_ao_soltar_mouse() {
    let ctx = egui::Context::default();
    let sink = std::sync::Arc::new(std::sync::Mutex::new(None));
    ctx.add_plugin(QuoteSelectionPlugin::new(sink.clone()));

    let mut label_rect = egui::Rect::NOTHING;
    let run_frame = |events: Vec<egui::Event>, rect_out: &mut egui::Rect| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 200.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let resp = ui.label("Olá! Como posso ajudar você hoje?");
                *rect_out = resp.rect;
            });
        });
        out.textures_delta.clear();
    };

    // Frame 1: layout inicial para descobrir onde o label foi desenhado.
    run_frame(vec![], &mut label_rect);
    assert!(label_rect.width() > 20.0);
    let start = egui::pos2(label_rect.left() + 10.0, label_rect.center().y);
    let end = egui::pos2(label_rect.right() - 10.0, label_rect.center().y);

    // Frame 2: pressiona o botão no início do texto.
    run_frame(
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        &mut label_rect,
    );
    // Frame 3: arrasta até quase o fim do texto.
    run_frame(vec![egui::Event::PointerMoved(end)], &mut label_rect);
    // Frame 4: solta o botão do mouse.
    run_frame(
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        &mut label_rect,
    );

    let captured = sink.lock().unwrap().take();
    assert!(
        captured.is_some(),
        "QuoteSelectionPlugin deveria capturar TextSelectionSettled ao soltar o mouse"
    );
    let settled = captured.unwrap();
    assert!(
        settled.text.contains("posso ajudar"),
        "texto capturado inesperado: {:?}",
        settled.text
    );
    assert!(label_rect.expand(20.0).contains(settled.pos));
}

#[test]
fn plugin_ignora_clique_simples_sem_arrasto() {
    let ctx = egui::Context::default();
    let sink = std::sync::Arc::new(std::sync::Mutex::new(None));
    ctx.add_plugin(QuoteSelectionPlugin::new(sink.clone()));

    let mut label_rect = egui::Rect::NOTHING;
    let run_frame = |events: Vec<egui::Event>, rect_out: &mut egui::Rect| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 200.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let resp = ui.label("Olá! Como posso ajudar você hoje?");
                *rect_out = resp.rect;
            });
        });
        out.textures_delta.clear();
    };

    run_frame(vec![], &mut label_rect);
    let p = egui::pos2(label_rect.center().x, label_rect.center().y);

    // Clique simples (pressiona e solta no mesmo ponto, sem arrastar).
    run_frame(
        vec![
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        &mut label_rect,
    );
    run_frame(
        vec![egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        &mut label_rect,
    );

    assert!(
        sink.lock().unwrap().take().is_none(),
        "clique simples sem arrasto não deve abrir o popover de citar"
    );
}

#[test]
fn apply_actions_alterna_pensamento_e_paineis() {
    use super::{Action, Config, PrumoApp, Workers};
    use crate::ui::settings::SettingsPage;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    let before_thinking = app.config.show_thinking;
    let before_notif = app.config.notifications;

    app.actions.push(Action::ToggleShowThinking);
    app.actions.push(Action::ToggleNotifications);
    app.actions
        .push(Action::OpenSettings(Some(SettingsPage::Codex)));
    app.apply_actions(&ctx);

    assert_eq!(app.config.show_thinking, !before_thinking);
    assert_eq!(app.config.notifications, !before_notif);
    assert!(app.settings_open);
    assert_eq!(app.settings_page, SettingsPage::Codex);
}

#[test]
fn modal_de_uso_desenha_vazio_e_com_dados_sem_panico() {
    use super::{Config, PrumoApp, Workers};
    use crate::model::{Provider, Tokens, UsageEvent};

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, Config::default(), std::env::temp_dir(), workers);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let frame = |app: &mut PrumoApp, hover: Option<egui::Pos2>| {
        let events = hover.map(egui::Event::PointerMoved).into_iter().collect();
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.usage_modal(ui.ctx()));
        out.textures_delta.clear();
    };

    app.usage_modal.open = true;
    frame(&mut app, None);
    assert_eq!(
        app.usage_modal.total_tokens(),
        Some(0),
        "sem eventos: vazio"
    );

    let now = chrono::Utc::now();
    let event = |provider, hours_ago: i64| UsageEvent {
        at: now - chrono::Duration::hours(hours_ago),
        provider,
        usd: (provider == Provider::Claude).then_some(0.5),
        tokens: Tokens {
            input: 10,
            output: 20,
            cache_read: 300,
            cache_write: 40,
        },
        model: "claude-opus-5-5".into(),
        session: "s".into(),
        project: "D:/projeto-exemplo".into(),
    };
    let claude: Vec<_> = (0..200).map(|h| event(Provider::Claude, h)).collect();
    let codex: Vec<_> = (0..50).map(|h| event(Provider::Codex, h * 3)).collect();
    app.set_usage_events(&claude, codex);
    frame(&mut app, None);
    assert!(app.usage_modal.total_tokens().unwrap() > 0);
    // Com o mouse em vários pontos (barras, cartões, controles) nada deve entrar em pânico.
    for (x, y) in [
        (700.0, 450.0),
        (500.0, 500.0),
        (900.0, 400.0),
        (300.0, 300.0),
    ] {
        frame(&mut app, Some(egui::pos2(x, y)));
    }
    assert!(app.actions.is_empty(), "o modal não deve fechar sozinho");
}

/// Arquivo que não é imagem entra como anexo por caminho (sem preparo); pasta é recusada e o
/// mesmo arquivo não entra duas vezes.
#[test]
fn arquivo_comum_vira_anexo_por_caminho() {
    use super::{PrumoApp, Workers};
    use eframe::egui;

    let ctx = egui::Context::default();
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(
        &ctx,
        crate::config::Config::default(),
        std::env::temp_dir(),
        workers,
    );
    let dir = std::env::temp_dir().join(format!("prumo_anexo_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = dir.join("relatorio.pdf");
    std::fs::write(&pdf, b"%PDF-1.4").unwrap();

    app.attach(
        "novo",
        vec![pdf.clone(), dir.clone(), pdf.clone()],
        Vec::new(),
        &ctx,
    );
    let list = app.attachments_of("novo");
    assert_eq!(list.len(), 1, "a pasta é recusada e o duplicado ignorado");
    assert_eq!(list[0].file.as_deref(), Some(pdf.as_path()));
    assert!(!list[0].is_preparing());
    assert!(app.attach_notice.is_some(), "a pasta gera aviso");
    let _ = std::fs::remove_dir_all(&dir);
}
