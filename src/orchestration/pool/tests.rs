use super::super::workspace::{inspect_base, run_git};
use super::*;
fn fixture() -> (PathBuf, BaseSnapshot) {
    let root = std::env::temp_dir().join(format!("prumo-pool-{}", uuid::Uuid::new_v4()));
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, &["init", "-q"]).unwrap();
    fs::write(repo.join("base"), "original").unwrap();
    run_git(&repo, &["add", "."]).unwrap();
    run_git(
        &repo,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=t@test.local",
            "commit",
            "-qm",
            "base",
        ],
    )
    .unwrap();
    (root, inspect_base(&repo).unwrap())
}

#[test]
fn dois_executores_reutilizam_a_mesma_worktree_sem_misturar_arquivos() {
    let (root, base) = fixture();
    let dir = root.join("pool");
    let first = checkout(&base, &dir, None, SessionKey(3)).unwrap();
    let git_id = fs::read(first.join(".git")).unwrap();
    fs::write(first.join("novo"), [0, 255, 1]).unwrap();
    fs::remove_file(first.join("base")).unwrap();
    let artifact = dir.join("3.bin");
    let scope = vec!["novo".into(), "base".into()];
    save(&base, &first, TaskId(2), SessionKey(3), &scope, &artifact).unwrap();
    let idle = recycle(&base, &dir, &first, &artifact).unwrap();
    let second = checkout(&base, &dir, Some(idle), SessionKey(6)).unwrap();
    assert_eq!(git_id, fs::read(second.join(".git")).unwrap());
    assert!(!second.join("novo").exists());
    assert_eq!(fs::read(second.join("base")).unwrap(), b"original");
    assert_eq!(run_git(&second, &["status", "--porcelain"]).unwrap(), "");
    let cs = load(&artifact, &base, TaskId(2), SessionKey(3), &scope).unwrap();
    assert_eq!(cs.changes["novo"], FileChange::Write(vec![0, 255, 1]));
    assert_eq!(cs.changes["base"], FileChange::Delete);
    assert_eq!(fs::read(base.repo_root.join("base")).unwrap(), b"original");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn vinte_tarefas_tres_worktrees_e_reabertura() {
    let (root, base) = fixture();
    let mut pool = Pool::new(Options {
        cleanup: false,
        ..Default::default()
    });
    let ctx = eframe::egui::Context::default();
    let dir = pool.dir();
    let snapshot = serde_json::to_string(&pool).unwrap();
    let mut ids = std::collections::BTreeSet::new();
    let mut preparation = std::time::Duration::ZERO;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let reader = pool.reserve(false, &ctx).unwrap();
    assert!(pool.reserve(false, &ctx).is_none());
    drop(reader);
    for batch in (1..=20).collect::<Vec<_>>().chunks(3) {
        let mut paths = vec![];
        for &num in batch {
            let session = SessionKey(num);
            let mut permit = pool.reserve(true, &ctx).unwrap();
            let start = std::time::Instant::now();
            let path = permit.prepare(&base, &dir, session).unwrap();
            preparation += start.elapsed();
            assert_eq!(run_git(&path, &["status", "--porcelain"]).unwrap(), "");
            ids.insert(fs::read(path.join(".git")).unwrap());
            fs::write(path.join(format!("file{num}")), [num as u8]).unwrap();
            permit.attach();
            pool.active.insert(session, permit);
            paths.push((session, path));
        }
        if batch.len() == 3 {
            assert!(pool.reserve(true, &ctx).is_none());
        }
        for (s, path) in paths {
            pool.finish(
                base.clone(),
                path,
                TaskId(s.0),
                s,
                vec![format!("file{}", s.0)],
                false,
            );
        }
        while pool.status().2 > 0 {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(pool.status().3, None);
    }
    assert_eq!(ids.len(), 3);
    let bytes: u64 = (1..=20)
        .map(|n| fs::metadata(pool.artifact(SessionKey(n))).unwrap().len())
        .sum();
    println!(
        "20 tarefas, {} worktrees, {bytes} bytes de artefatos, preparo total {preparation:?}",
        ids.len()
    );
    assert_eq!(
        run_git(&base.repo_root, &["worktree", "list", "--porcelain"])
            .unwrap()
            .matches("worktree ")
            .count(),
        4
    );
    drop(pool);
    let restored = Pool::restore(&snapshot).unwrap();
    restored.recover_idle(&base);
    assert_eq!(restored.status().0, 3);
    let mut changes = vec![];
    for num in 1..=20 {
        let s = SessionKey(num);
        let name = format!("file{num}");
        let cs = load_for_delivery(
            &restored.artifact(s),
            &base,
            TaskId(num),
            s,
            std::slice::from_ref(&name),
        )
        .unwrap();
        assert_eq!(cs.changes[&name], FileChange::Write(vec![num as u8]));
        changes.push(cs);
    }
    let cand = workspace::assemble_candidate(
        &base.repo_root,
        &base.base_rev,
        &root.join("cand"),
        &changes,
    )
    .unwrap();
    assert_eq!(cand.touched_files.len(), 20);
    cand.verify().unwrap();
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn copia_corrompida_ou_alteracao_tardia_impede_reciclagem() {
    let (root, base) = fixture();
    let dir = root.join("pool");
    let path = checkout(&base, &dir, None, SessionKey(3)).unwrap();
    let file = dir.join("3.bin");
    fs::write(path.join("base"), "novo").unwrap();
    let scope = vec!["base".to_string()];
    assert!(load_for_delivery(&file, &base, TaskId(2), SessionKey(3), &scope).is_ok());
    save(&base, &path, TaskId(2), SessionKey(3), &scope, &file).unwrap();
    assert!(load(&file, &base, TaskId(2), SessionKey(4), &scope).is_err());
    fs::write(path.join("base"), "posterior").unwrap();
    assert!(recycle(&base, &dir, &path, &file).is_err());
    fs::write(&file, "truncado").unwrap();
    assert!(load_for_delivery(&file, &base, TaskId(2), SessionKey(3), &scope).is_err());
    assert!(recycle(&base, &dir, &path, &file).is_err());
    assert_eq!(fs::read(path.join("base")).unwrap(), b"posterior");
    assert!(check_owner(&base, &dir, &base.repo_root).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn candidata_so_sai_se_ainda_for_a_mesma() {
    let (root, base) = fixture();
    let dir = root.join("candidates");
    let cs = TaskChangeset {
        task: TaskId(1),
        session: SessionKey(2),
        worktree: root.clone(),
        changes: BTreeMap::from([("novo".into(), FileChange::Write(vec![42]))]),
    };
    let old =
        workspace::assemble_candidate(&base.repo_root, &base.base_rev, &dir.join("old"), &[cs])
            .unwrap();
    assert!(retire_candidate(&base, &root, &old).is_err());
    fs::write(old.worktree.join("novo"), "mudou").unwrap();
    assert!(retire_candidate(&base, &dir, &old).is_err());
    fs::write(old.worktree.join("novo"), [42]).unwrap();
    retire_candidate(&base, &dir, &old).unwrap();
    assert!(!old.worktree.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reciclada_preserva_ignorados_e_limpeza_automatica_libera_a_vaga() {
    let (root, base) = fixture();
    let ctx = eframe::egui::Context::default();
    let mut pool = Pool::default();
    let dir = pool.dir();
    let session = SessionKey(3);
    let mut lease = pool.reserve(true, &ctx).unwrap();
    let path = lease.prepare(&base, &dir, session).unwrap();
    lease.attach();
    pool.active.insert(session, lease);
    fs::create_dir(path.join("cache")).unwrap();
    fs::write(path.join(".gitignore"), "cache/\n").unwrap();
    fs::write(path.join("cache/saída"), "a preservar").unwrap();
    pool.finish(
        base.clone(),
        path,
        TaskId(2),
        session,
        vec![".gitignore".into()],
        true,
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while pool.status().2 > 0 {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(pool.status().3, None);
    assert_eq!(
        fs::read(dir.join("ignored-s3/cache/saída")).unwrap(),
        b"a preservar"
    );
    let artifact = pool.artifact(session);
    drop(pool);
    while run_git(&base.repo_root, &["worktree", "list", "--porcelain"])
        .unwrap()
        .matches("worktree ")
        .count()
        != 1
    {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(artifact.exists());
    fs::remove_dir_all(dir).unwrap();
    fs::remove_dir_all(root).unwrap();
}
