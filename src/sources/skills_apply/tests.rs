use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::Provider;
use crate::sources::skills::crud::create_skill;
use crate::sources::skills::discover::ProviderSkillRoots;
use crate::sources::skills::folder_fingerprint;
use crate::sources::skills_sync::{SkillSyncHistory, plan_skill_sync, record_synced_state};

use super::{apply_copy, apply_update, load_history, save_history, snapshot_provider};

struct TempRoots {
    base: PathBuf,
    roots: ProviderSkillRoots,
}

impl TempRoots {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("prumo-{prefix}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let roots = ProviderSkillRoots {
            claude_dir: Some(base.join("claude")),
            codex_home: Some(base.join("codex")),
            home_dir: Some(base.join("home")),
            prumo_skills_dir: base.join("prumo-skills"),
        };
        Self { base, roots }
    }
}

impl Drop for TempRoots {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn copia_e_atualiza_skill_entre_providers_com_backup_e_idempotencia() {
    let tmp = TempRoots::new("skills-apply");
    let claude_dirs = tmp.roots.global_skill_dirs(Provider::Claude).unwrap();
    let codex_dirs = tmp.roots.global_skill_dirs(Provider::Codex).unwrap();

    let v1 = "---\nname: skill-sync\ndescription: \"V1\"\n---\n";
    let src_path = create_skill(
        &claude_dirs,
        "skill-sync",
        v1,
        &[("scripts/run.txt", b"ok\n")],
    )
    .unwrap();

    // Copia para Codex e valida hash + recusa de sobrescrita
    let dst_path = apply_copy(&tmp.roots, "skill-sync", Provider::Claude, Provider::Codex).unwrap();
    assert_eq!(
        folder_fingerprint(&src_path).unwrap(),
        folder_fingerprint(&dst_path).unwrap()
    );
    assert!(apply_copy(&tmp.roots, "skill-sync", Provider::Claude, Provider::Codex).is_err());

    // Registra histórico e confirma idempotência
    let snaps = vec![
        snapshot_provider(&tmp.roots, Provider::Claude),
        snapshot_provider(&tmp.roots, Provider::Codex),
    ];
    let mut history = SkillSyncHistory {
        approved: true,
        ..Default::default()
    };
    record_synced_state(&mut history, &snaps);
    assert!(plan_skill_sync(&snaps, &history).is_empty());

    // Persiste e recarrega sync.json
    let hist_path = tmp.roots.prumo_skills_dir.join("sync.json");
    save_history(&hist_path, &history).unwrap();
    let reloaded = load_history(&hist_path).unwrap();
    assert_eq!(reloaded, history);

    // Atualiza no Claude e propaga para Codex gerando backup
    fs::write(
        src_path.join("SKILL.md"),
        "---\nname: skill-sync\ndescription: \"V2\"\n---\n",
    )
    .unwrap();
    apply_update(&tmp.roots, "skill-sync", Provider::Claude, Provider::Codex).unwrap();
    assert_eq!(
        folder_fingerprint(&src_path).unwrap(),
        folder_fingerprint(&dst_path).unwrap()
    );
    assert_eq!(fs::read_dir(&codex_dirs.backup_root).unwrap().count(), 1);
}
