//! Planejador puro da sincronização de skills globais entre Claude, Antigravity e Codex.
//!
//! Espelha `sources/mcp_sync`: recebe o estado atual dos providers + o histórico salvo
//! (`%LOCALAPPDATA%\prumo\skills\sync.json`) e devolve as ações necessárias sem fazer I/O.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::Provider;

/// Registro do último estado sincronizado de uma skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedSkillRecord {
    pub fingerprint: String,
    pub providers: Vec<Provider>,
}

/// Histórico persistido em `%LOCALAPPDATA%\prumo\skills\sync.json` (sem conteúdo nem segredos).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSyncHistory {
    pub approved: bool,
    #[serde(default)]
    pub entries: BTreeMap<String, SyncedSkillRecord>,
    #[serde(default)]
    pub ignored: BTreeSet<String>,
    #[serde(default)]
    pub keep_different: BTreeSet<String>,
}

/// Referência resumida de uma skill global ativa em um provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRef {
    pub folder: String,
    pub fingerprint: String,
    pub path: PathBuf,
}

/// Snapshot de skills globais ativas (não somente-leitura) de um provider.
#[derive(Debug, Clone)]
pub struct ProviderSkillsSnapshot {
    pub provider: Provider,
    /// Chave: nome da pasta em minúsculas.
    pub skills: BTreeMap<String, SkillRef>,
}

/// Ação proposta pelo planejador de sincronização.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillSyncAction {
    /// Copiar skill nova para um provider que ainda não a tem.
    Copy {
        folder: String,
        from: Provider,
        to: Provider,
        fingerprint: String,
    },
    /// Já igual em todos os providers; apenas registrar no histórico.
    RecordOnly {
        folder: String,
        fingerprint: String,
        providers: Vec<Provider>,
    },
    /// Mesmo nome com hashes diferentes entre providers (exige escolha do usuário).
    Conflict {
        folder: String,
        variants: Vec<(Provider, String)>,
    },
    /// Alterada em 1 provider desde o histórico; perguntar se propaga para os outros.
    AskUpdate {
        folder: String,
        changed: Provider,
        targets: Vec<Provider>,
        new_fingerprint: String,
    },
    /// Removida de um ou mais providers onde existia no histórico; perguntar o que fazer.
    AskRemoval {
        folder: String,
        missing_from: Vec<Provider>,
        present_in: Vec<Provider>,
    },
    /// Possível duplicata: nomes diferem apenas por `-` vs `_`.
    NameCollision { a: String, b: String },
}

/// Calcula as ações de sincronização de forma pura e determinística.
pub fn plan_skill_sync(
    snapshots: &[ProviderSkillsSnapshot],
    history: &SkillSyncHistory,
) -> Vec<SkillSyncAction> {
    if snapshots.len() < 2 {
        return Vec::new();
    }

    let all_providers: Vec<Provider> = snapshots.iter().map(|s| s.provider).collect();
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for snap in snapshots {
        keys.extend(snap.skills.keys().cloned());
    }
    keys.extend(history.entries.keys().cloned());

    let mut actions = Vec::new();

    // Detecta colisões de nomes que diferem apenas por `-` vs `_`.
    let mut norm_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in &keys {
        if history.ignored.contains(key) {
            continue;
        }
        let norm = key.replace('_', "-");
        norm_map.entry(norm).or_default().push(key.clone());
    }
    let mut collided: BTreeSet<String> = BTreeSet::new();
    for group in norm_map.values() {
        if group.len() > 1 {
            actions.push(SkillSyncAction::NameCollision {
                a: group[0].clone(),
                b: group[1].clone(),
            });
            for k in group {
                collided.insert(k.clone());
            }
        }
    }

    for key in keys {
        if history.ignored.contains(&key)
            || history.keep_different.contains(&key)
            || collided.contains(&key)
        {
            continue;
        }

        let present: Vec<(Provider, &SkillRef)> = snapshots
            .iter()
            .filter_map(|s| s.skills.get(&key).map(|r| (s.provider, r)))
            .collect();

        let prev = history.entries.get(&key);

        if present.is_empty() {
            // Sumiu de todos os providers: nada a copiar.
            continue;
        }

        let folder = present[0].1.folder.clone();
        let present_providers: Vec<Provider> = present.iter().map(|(p, _)| *p).collect();
        let unique_fps: BTreeSet<&str> = present
            .iter()
            .map(|(_, r)| r.fingerprint.as_str())
            .collect();

        // Caso 1: presente em todos os providers
        if present.len() == all_providers.len() {
            if unique_fps.len() == 1 {
                let fp = present[0].1.fingerprint.clone();
                let already_recorded =
                    prev.is_some_and(|r| r.fingerprint == fp && r.providers == present_providers);
                if !already_recorded {
                    actions.push(SkillSyncAction::RecordOnly {
                        folder,
                        fingerprint: fp,
                        providers: present_providers,
                    });
                }
            } else if let Some(rec) = prev {
                let changed: Vec<(Provider, &SkillRef)> = present
                    .iter()
                    .filter(|(_, r)| r.fingerprint != rec.fingerprint)
                    .copied()
                    .collect();
                if changed.len() == 1 {
                    let (src_p, src_ref) = changed[0];
                    let targets = present_providers
                        .iter()
                        .copied()
                        .filter(|p| *p != src_p)
                        .collect();
                    actions.push(SkillSyncAction::AskUpdate {
                        folder,
                        changed: src_p,
                        targets,
                        new_fingerprint: src_ref.fingerprint.clone(),
                    });
                } else {
                    actions.push(SkillSyncAction::Conflict {
                        folder,
                        variants: present
                            .iter()
                            .map(|(p, r)| (*p, r.fingerprint.clone()))
                            .collect(),
                    });
                }
            } else {
                actions.push(SkillSyncAction::Conflict {
                    folder,
                    variants: present
                        .iter()
                        .map(|(p, r)| (*p, r.fingerprint.clone()))
                        .collect(),
                });
            }
            continue;
        }

        // Caso 2: presente em apenas parte dos providers
        if let Some(rec) = prev {
            let missing_from: Vec<Provider> = rec
                .providers
                .iter()
                .copied()
                .filter(|p| !present_providers.contains(p))
                .collect();
            if !missing_from.is_empty() {
                actions.push(SkillSyncAction::AskRemoval {
                    folder,
                    missing_from,
                    present_in: present_providers,
                });
                continue;
            }
        }

        if unique_fps.len() > 1 {
            actions.push(SkillSyncAction::Conflict {
                folder,
                variants: present
                    .iter()
                    .map(|(p, r)| (*p, r.fingerprint.clone()))
                    .collect(),
            });
            continue;
        }

        let (src_provider, src_ref) = present[0];
        for &target in &all_providers {
            if !present_providers.contains(&target) {
                actions.push(SkillSyncAction::Copy {
                    folder: folder.clone(),
                    from: src_provider,
                    to: target,
                    fingerprint: src_ref.fingerprint.clone(),
                });
            }
        }
    }

    actions
}

/// Registra no histórico todas as skills que estão idênticas em todos os providers do snapshot.
pub fn record_synced_state(history: &mut SkillSyncHistory, snapshots: &[ProviderSkillsSnapshot]) {
    if snapshots.len() < 2 {
        return;
    }
    let all_providers: Vec<Provider> = snapshots.iter().map(|s| s.provider).collect();
    let Some(first) = snapshots.first() else {
        return;
    };
    for (key, first_ref) in &first.skills {
        let all_match = snapshots.iter().all(|s| {
            s.skills
                .get(key)
                .is_some_and(|r| r.fingerprint == first_ref.fingerprint)
        });
        if all_match {
            history.entries.insert(
                key.clone(),
                SyncedSkillRecord {
                    fingerprint: first_ref.fingerprint.clone(),
                    providers: all_providers.clone(),
                },
            );
        }
    }
}
