use super::*;
use crate::app::Workers;
use crate::config::Config;
use crate::model::Provider;

#[test]
fn consulta_periodica_nao_bloqueia_dialogo_nem_cancela_atualizacao_manual() {
    let ctx = egui::Context::default();
    let base = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let project = base.join("projeto");
    let mut config = Config::default();
    config.add_project(&project);
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, config, base, workers);
    let (tx, requests) = unbounded();
    let (replies, rx) = unbounded();
    app.worktrees.tx = tx;
    app.worktrees.rx = rx;
    app.worktrees.modal = Some(dialog::Dialog::new(project.clone(), None));

    app.poll_worktrees(&ctx);
    assert!(matches!(
        requests.try_recv().unwrap().command,
        Command::Poll { inspect: true }
    ));
    assert!(!app.worktrees.pending.contains(&project));
    assert!(app.worktrees.request(project.clone(), Command::List));
    let reply = |background| Reply {
        project: project.clone(),
        background,
        inventory: Ok(Inventory {
            common: project.join(".git"),
            trees: vec![],
        }),
        blocked: Default::default(),
        outcome: None,
        created: None,
        cleanup: None,
    };
    replies.send(reply(true)).unwrap();
    app.poll_worktrees(&ctx);
    assert!(app.worktrees.pending.contains(&project));
    assert!(app.worktrees.inventory(&project).is_none());
    replies.send(reply(false)).unwrap();
    app.poll_worktrees(&ctx);
    assert!(!app.worktrees.pending.contains(&project));
    assert!(app.worktrees.inventory(&project).is_some());
}

#[cfg(windows)]
#[test]
fn terminal_e_alteracoes_usam_o_diretorio_do_painel_em_foco() {
    use crate::sources::git;
    let ctx = egui::Context::default();
    let base =
        std::env::temp_dir().join(format!("prumo-worktree-terminal-{}", uuid::Uuid::new_v4()));
    let project = worktrees::test_repository(&base);
    let linked = base.join("tarefa com espaço");
    worktrees::create(&project, "tarefa/contexto", "HEAD", &linked).unwrap();
    let mut config = Config::default();
    assert!(config.add_project(&project));
    let (workers, _updates) = Workers::with_test_updates();
    let mut app = PrumoApp::with_workers(&ctx, config, base.clone(), workers);
    app.worktrees
        .inventories
        .insert(project.clone(), worktrees::inventory(&project));
    app.regroup();
    let root = app.new_chat(Provider::Claude, project.clone());
    app.workspace
        .open_beside((Provider::Claude, "draft".into()));
    let draft = app.new_chat(Provider::Claude, project.clone());
    // A conversa recebe o caminho alternativo para o mesmo checkout listado pelo Git.
    let linked_dir = project.join("..").join(linked.file_name().unwrap());
    app.select_worktree(&draft, &project, linked_dir.clone());
    app.changes.open_for(project.clone());
    for (index, path, file) in [(0, &project, "raiz.txt"), (1, &linked_dir, "tarefa.txt")] {
        app.workspace.set_focus(index);
        app.sync_worktree_changes();
        let cwd = app.current_working_directory().unwrap();
        assert_eq!(norm(&cwd), norm(path));
        assert_eq!(app.changes.project.as_deref().map(norm), Some(norm(path)));
        let script =
            format!("Set-Content -LiteralPath {file} -Value pronto; Write-Host WORKTREE_PRONTA");
        app.terminal_panel
            .insert_test_script(&cwd, &script, ctx.clone());
        let deadline = Instant::now() + Duration::from_secs(30);
        while !path.join(file).is_file() {
            assert!(Instant::now() < deadline, "Terminal não criou {file}");
            std::thread::sleep(Duration::from_millis(20));
        }
        let status = git::status(path).unwrap().unwrap();
        let data = git::changes(path, &status).unwrap();
        assert_eq!(data.worktree.len(), 1);
        assert_eq!(data.worktree[0].path, file);
    }
    assert_eq!(app.chats[&root].cwd, project);
    assert!(!project.join("tarefa.txt").exists() && !linked.join("raiz.txt").exists());
    app.terminal_panel.shutdown();
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn trabalho_em_duas_pastas_e_vinculo_restaurado_para_os_tres_providers() {
    let ctx = egui::Context::default();
    let base = std::env::temp_dir().join(format!("prumo-contexto-{}", uuid::Uuid::new_v4()));
    let project = base.join("principal");
    let linked = base.join("tarefa");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&linked).unwrap();
    let common = project.join(".git");
    let list = Inventory {
        common: common.clone(),
        trees: vec![
            Worktree {
                path: project.clone(),
                branch: Some("main".into()),
                main: true,
                locked: false,
                missing: false,
                git_link: None,
            },
            Worktree {
                path: linked.clone(),
                branch: Some("tarefa".into()),
                main: false,
                locked: false,
                missing: false,
                git_link: None,
            },
        ],
    };
    let mut config = Config::default();
    assert!(config.add_project(&project));
    for provider in Provider::ENABLED {
        let (workers, _updates) = Workers::with_test_updates();
        let mut app = PrumoApp::with_workers(&ctx, config.clone(), base.clone(), workers);
        app.worktrees
            .inventories
            .insert(project.clone(), Ok(list.clone()));
        app.regroup();
        let root_chat = app.new_chat(provider, project.clone());
        app.workspace.open_beside((provider, "placeholder".into()));
        let work_chat = app.new_chat(provider, project.clone());
        app.select_worktree(&work_chat, &project, linked.clone());
        assert_eq!(app.chats[&work_chat].cwd, linked);
        assert_eq!(app.chats[&root_chat].cwd, project);
        assert_eq!(app.current_project().as_ref(), Some(&project));
        assert_eq!(app.current_working_directory().as_ref(), Some(&linked));

        app.changes.open_for(project.clone());
        app.sync_worktree_changes();
        assert_eq!(app.changes.project.as_ref(), Some(&linked));
        app.workspace.set_focus(0);
        app.sync_worktree_changes();
        assert_eq!(app.current_working_directory().as_ref(), Some(&project));
        assert_eq!(app.changes.project.as_ref(), Some(&project));

        let serialized = toml::to_string(&app.config).unwrap();
        let restored: Config = toml::from_str(&serialized).unwrap();
        let key = format!("{}:{work_chat}", provider.slug());
        assert_eq!(restored.worktree_bindings[&key].path, linked);
        assert_eq!(restored.worktree_bindings[&key].project, project);
        assert_eq!(restored.worktree_bindings[&key].common, common);
        let (workers, _updates) = Workers::with_test_updates();
        let reopened_ctx = egui::Context::default();
        let mut reopened = PrumoApp::with_workers(&reopened_ctx, restored, base.clone(), workers);
        reopened.threads.push(crate::model::Thread {
            provider,
            account_id: None,
            id: work_chat.clone(),
            title: "Conversa de teste".into(),
            cwd: project.clone(),
            created_at: None,
            last_activity: chrono::Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        });
        reopened
            .worktrees
            .inventories
            .insert(project.clone(), Ok(list.clone()));
        reopened.regroup();
        reopened.set_selected(Some((provider, work_chat.clone())));
        reopened.ensure_chat(&work_chat);
        assert_eq!(reopened.chats[&work_chat].cwd, linked);
        assert_eq!(reopened.current_working_directory().as_ref(), Some(&linked));

        app.workspace.set_focus(1);
        let mut replaced = list.clone();
        replaced.common = base.join("outro.git");
        app.worktrees
            .inventories
            .insert(project.clone(), Ok(replaced));
        assert!(!app.worktree_available(&work_chat));
        assert!(app.current_working_directory().is_none());
        app.chats.get_mut(&work_chat).unwrap().draft = "rascunho".into();
        app.send_chat(&work_chat, &ctx);
        assert_eq!(app.chats[&work_chat].draft, "rascunho");
        app.worktrees
            .inventories
            .insert(project.clone(), Ok(list.clone()));
        assert!(app.worktree_available(&work_chat));
    }
    std::fs::remove_dir(&linked).unwrap();
    std::fs::remove_dir(&project).unwrap();
    std::fs::remove_dir(&base).unwrap();
}
