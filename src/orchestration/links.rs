//! Índice leve de vínculos entre conversas coordenadoras e sessões de subagentes para
//! agrupamento na sidebar (com persistência em `links.json`, suporte a troca de ID ACP e
//! fallback automático para órfãos quando a conversa pai é removida).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::model::Provider;

/// Vínculo de um subagente com a conversa coordenadora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildLink {
    pub provider: Provider,
    pub id: String,
    pub role: String,
    #[serde(default)]
    pub task_label: String,
    /// Execução que criou o vínculo: o rótulo `t2` recomeça em cada execução, então só vale
    /// para casar a mesma tarefa dentro da mesma execução. Vazio em vínculos antigos.
    #[serde(default)]
    pub run: String,
}

/// Mesma chave usada pela lista de conversas, inclusive para raízes de provedores distintos
/// que receberam o mesmo ID.
pub fn root_key(provider: Provider, id: &str) -> String {
    format!("{}:{id}", provider.slug())
}

/// Mapa persistido `provedor:id -> subagentes delegados`. Chaves antigas não têm provedor.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LinkIndex {
    #[serde(default)]
    groups: BTreeMap<String, Vec<ChildLink>>,
}

impl LinkIndex {
    /// Carrega `links.json` se existir; caso contrário devolve um índice vazio.
    pub fn load_or_empty(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Salva `links.json` de forma atômica no diretório de dados da orquestração.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(anyhow::anyhow!("links.json não foi gravado: {e}"));
        }
        Ok(())
    }

    /// Registra ou atualiza um subagente sob `root_id`. Retorna `true` se houve alteração.
    pub fn record_child(&mut self, root_id: &str, child: ChildLink) -> bool {
        if root_id.is_empty()
            || child.id.is_empty()
            || root_key(child.provider, &child.id) == root_id
        {
            return false;
        }
        let list = self.groups.entry(root_id.to_string()).or_default();
        if let Some(existing) = list
            .iter_mut()
            .find(|c| c.provider == child.provider && c.id == child.id)
        {
            if existing.role != child.role || existing.task_label != child.task_label {
                existing.role = child.role;
                existing.task_label = child.task_label;
                return true;
            }
            return false;
        }
        // Se a mesma tarefa (`task_label`) mudou de ID (ex.: ACP atribuindo ID real ao filho),
        // atualiza o ID em vez de duplicar a entrada.
        if !child.task_label.is_empty()
            && let Some(existing) = list.iter_mut().find(|c| {
                c.provider == child.provider
                    && c.task_label == child.task_label
                    && c.run == child.run
            })
        {
            if existing.id != child.id || existing.role != child.role {
                existing.id = child.id;
                existing.role = child.role;
                return true;
            }
            return false;
        }
        list.push(child);
        true
    }

    /// Move os vínculos quando o ID da conversa raiz é trocado pelo provider (ex.: ACP).
    pub fn rekey_root(&mut self, old_root_id: &str, new_root_id: &str) -> bool {
        // ID vazio não é uma conversa: mover para ele apagaria os filhos.
        if old_root_id == new_root_id || new_root_id.is_empty() {
            return false;
        }
        let Some(old_children) = self.groups.remove(old_root_id) else {
            return false;
        };
        let mut changed = true;
        for child in old_children {
            changed |= self.record_child(new_root_id, child);
        }
        changed
    }

    /// Subagentes vinculados à conversa `root_id`.
    pub fn children_of(&self, root_id: &str) -> &[ChildLink] {
        self.groups.get(root_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Retorna o `root_id` pai deste `(provider, id)`, se houver.
    #[cfg(test)]
    pub fn parent_of(&self, provider: Provider, id: &str) -> Option<&str> {
        self.groups.iter().find_map(|(root, list)| {
            list.iter()
                .any(|c| c.provider == provider && c.id == id)
                .then_some(root.as_str())
        })
    }

    /// Verdadeiro apenas quando o thread é filho de uma conversa pai ainda existente na sidebar
    /// (se o pai sumir/for excluído, o filho volta a aparecer normalmente como órfão).
    pub fn is_grouped_child(
        &self,
        provider: Provider,
        id: &str,
        existing_roots: &HashSet<String>,
    ) -> bool {
        self.groups.iter().any(|(root, children)| {
            existing_roots.contains(root)
                && children
                    .iter()
                    .any(|c| c.provider == provider && c.id == id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registra_rekey_persiste_e_libera_orfao_quando_pai_some() {
        let mut idx = LinkIndex::default();
        assert!(idx.record_child(
            "root-temp",
            ChildLink {
                provider: Provider::Codex,
                id: "child-1".into(),
                role: "Implementação".into(),
                task_label: "T1".into(),
                run: "exec-1".into(),
            }
        ));
        // Troca de ID real do filho (mesma task_label) não duplica.
        assert!(idx.record_child(
            "root-temp",
            ChildLink {
                provider: Provider::Codex,
                id: "child-real".into(),
                role: "Implementação".into(),
                task_label: "T1".into(),
                run: "exec-1".into(),
            }
        ));
        assert_eq!(idx.children_of("root-temp").len(), 1);
        assert_eq!(idx.children_of("root-temp")[0].id, "child-real");

        // Troca de ID real da raiz move todos os filhos.
        assert!(idx.rekey_root("root-temp", "root-real"));
        assert!(idx.children_of("root-temp").is_empty());
        assert_eq!(
            idx.parent_of(Provider::Codex, "child-real"),
            Some("root-real")
        );

        // Com pai presente, é ocultado como filho agrupado; sem pai, volta a aparecer solto.
        let mut roots = HashSet::new();
        roots.insert("root-real".into());
        assert!(idx.is_grouped_child(Provider::Codex, "child-real", &roots));
        roots.clear();
        assert!(!idx.is_grouped_child(Provider::Codex, "child-real", &roots));

        // Persistência em disco.
        let path = std::env::temp_dir().join(format!("prumo_links_{}.json", uuid::Uuid::new_v4()));
        idx.save(&path).unwrap();
        let loaded = LinkIndex::load_or_empty(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.children_of("root-real").len(), 1);
        assert_eq!(loaded.children_of("root-real")[0].role, "Implementação");
    }

    #[test]
    fn segunda_execucao_na_mesma_conversa_nao_toma_o_vinculo_da_primeira() {
        let mut idx = LinkIndex::default();
        let link = |id: &str, run: &str| ChildLink {
            provider: Provider::Codex,
            id: id.into(),
            role: "Testes".into(),
            task_label: "t2".into(),
            run: run.into(),
        };
        assert!(idx.record_child("raiz", link("filho-a", "exec-1")));
        assert!(idx.record_child("raiz", link("filho-b", "exec-2")));
        assert_eq!(
            idx.children_of("raiz").len(),
            2,
            "o t2 da primeira continua"
        );
        assert!(!idx.rekey_root("raiz", ""), "ID vazio não apaga os filhos");
        assert_eq!(idx.children_of("raiz").len(), 2);
        // Gravação que falha devolve erro (a pasta é um arquivo).
        let blocker =
            std::env::temp_dir().join(format!("prumo_links_bloq_{}", uuid::Uuid::new_v4()));
        std::fs::write(&blocker, "x").unwrap();
        assert!(idx.save(&blocker.join("links.json")).is_err());
        let _ = std::fs::remove_file(&blocker);
    }
}
