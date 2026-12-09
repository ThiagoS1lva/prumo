use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::model::Provider;

use super::{
    ProviderSkillsSnapshot, SkillRef, SkillSyncAction, SkillSyncHistory, SyncedSkillRecord,
    plan_skill_sync, record_synced_state,
};

fn snap(provider: Provider, items: &[(&str, &str)]) -> ProviderSkillsSnapshot {
    let mut skills = BTreeMap::new();
    for &(folder, fp) in items {
        skills.insert(
            folder.to_ascii_lowercase(),
            SkillRef {
                folder: folder.to_string(),
                fingerprint: fp.to_string(),
                path: PathBuf::from(folder),
            },
        );
    }
    ProviderSkillsSnapshot { provider, skills }
}

#[test]
fn nova_skill_em_um_provider_propoe_copia_para_os_outros() {
    let snaps = vec![
        snap(Provider::Claude, &[("skill-a", "fp1")]),
        snap(Provider::Antigravity, &[]),
        snap(Provider::Codex, &[]),
    ];
    let actions = plan_skill_sync(&snaps, &SkillSyncHistory::default());
    assert_eq!(
        actions,
        vec![
            SkillSyncAction::Copy {
                folder: "skill-a".into(),
                from: Provider::Claude,
                to: Provider::Antigravity,
                fingerprint: "fp1".into(),
            },
            SkillSyncAction::Copy {
                folder: "skill-a".into(),
                from: Provider::Claude,
                to: Provider::Codex,
                fingerprint: "fp1".into(),
            },
        ]
    );
}

#[test]
fn igual_em_todos_registra_e_e_idempotente() {
    let snaps = vec![
        snap(Provider::Claude, &[("skill-a", "fp1")]),
        snap(Provider::Antigravity, &[("skill-a", "fp1")]),
        snap(Provider::Codex, &[("skill-a", "fp1")]),
    ];
    let mut history = SkillSyncHistory::default();
    let first = plan_skill_sync(&snaps, &history);
    assert_eq!(first.len(), 1);
    assert!(matches!(first[0], SkillSyncAction::RecordOnly { .. }));

    record_synced_state(&mut history, &snaps);
    let second = plan_skill_sync(&snaps, &history);
    assert!(second.is_empty(), "segunda rodada deve ser idempotente");
}

#[test]
fn diferente_sem_historico_gera_conflito() {
    let snaps = vec![
        snap(Provider::Claude, &[("skill-a", "fp1")]),
        snap(Provider::Antigravity, &[("skill-a", "fp2")]),
    ];
    let actions = plan_skill_sync(&snaps, &SkillSyncHistory::default());
    assert!(matches!(
        actions.as_slice(),
        [SkillSyncAction::Conflict { folder, .. }] if folder == "skill-a"
    ));
}

#[test]
fn alterada_em_um_provider_pede_atualizacao() {
    let snaps = vec![
        snap(Provider::Claude, &[("skill-a", "fp-novo")]),
        snap(Provider::Antigravity, &[("skill-a", "fp1")]),
        snap(Provider::Codex, &[("skill-a", "fp1")]),
    ];
    let mut history = SkillSyncHistory::default();
    history.entries.insert(
        "skill-a".into(),
        SyncedSkillRecord {
            fingerprint: "fp1".into(),
            providers: vec![Provider::Claude, Provider::Antigravity, Provider::Codex],
        },
    );
    let actions = plan_skill_sync(&snaps, &history);
    assert_eq!(
        actions,
        vec![SkillSyncAction::AskUpdate {
            folder: "skill-a".into(),
            changed: Provider::Claude,
            targets: vec![Provider::Antigravity, Provider::Codex],
            new_fingerprint: "fp-novo".into(),
        }]
    );
}

#[test]
fn removida_de_um_provider_pede_confirmacao() {
    let snaps = vec![
        snap(Provider::Claude, &[]),
        snap(Provider::Antigravity, &[("skill-a", "fp1")]),
        snap(Provider::Codex, &[("skill-a", "fp1")]),
    ];
    let mut history = SkillSyncHistory::default();
    history.entries.insert(
        "skill-a".into(),
        SyncedSkillRecord {
            fingerprint: "fp1".into(),
            providers: vec![Provider::Claude, Provider::Antigravity, Provider::Codex],
        },
    );
    let actions = plan_skill_sync(&snaps, &history);
    assert_eq!(
        actions,
        vec![SkillSyncAction::AskRemoval {
            folder: "skill-a".into(),
            missing_from: vec![Provider::Claude],
            present_in: vec![Provider::Antigravity, Provider::Codex],
        }]
    );
}

#[test]
fn detecta_colisao_de_hifen_e_underscore_e_respeita_ignoradas() {
    let snaps = vec![
        snap(
            Provider::Claude,
            &[("minha-skill", "fp1"), ("ignorar", "fp9")],
        ),
        snap(Provider::Antigravity, &[("minha_skill", "fp2")]),
    ];
    let mut history = SkillSyncHistory::default();
    history.ignored.insert("ignorar".into());
    let actions = plan_skill_sync(&snaps, &history);
    assert_eq!(
        actions,
        vec![SkillSyncAction::NameCollision {
            a: "minha-skill".into(),
            b: "minha_skill".into(),
        }]
    );
}
