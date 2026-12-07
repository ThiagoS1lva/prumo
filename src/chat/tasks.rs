//! Árvore de subagentes e ferramentas em background da sessão de chat, independente do provider.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKind {
    Subagent { agent_type: Option<String> },
    Shell,
    Hook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Running,
    Retrying,
    Done,
    Failed,
    Stopped,
}

impl TaskStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Retrying)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundTask {
    pub id: String,
    pub parent_id: Option<String>,
    pub kind: TaskKind,
    pub status: TaskStatus,
    pub description: String,
    pub last_tool: Option<String>,
    pub summary: Option<String>,
    pub started_at: Instant,
    pub duration_ms: Option<u64>,
    pub tokens: Option<u64>,
    pub output_file: Option<PathBuf>,
    pub can_stop: bool,
}

impl BackgroundTask {
    pub fn new(id: String, kind: TaskKind, description: String) -> Self {
        Self {
            id,
            parent_id: None,
            kind,
            status: TaskStatus::Running,
            description,
            last_tool: None,
            summary: None,
            started_at: Instant::now(),
            duration_ms: None,
            tokens: None,
            output_file: None,
            can_stop: false,
        }
    }
}

/// Estado das tarefas em background de uma conversa.
#[derive(Debug, Clone, Default)]
pub struct TaskTracker {
    tasks: Vec<BackgroundTask>,
}

impl TaskTracker {
    pub fn upsert(&mut self, incoming: BackgroundTask) {
        if let Some(existing) = self.tasks.iter_mut().find(|t| t.id == incoming.id) {
            existing.status = incoming.status;
            if incoming.parent_id.is_some() {
                existing.parent_id = incoming.parent_id;
            }
            if !incoming.description.is_empty() {
                existing.description = incoming.description;
            }
            if incoming.last_tool.is_some() {
                existing.last_tool = incoming.last_tool;
            }
            if incoming.summary.is_some() {
                existing.summary = incoming.summary;
            }
            if incoming.duration_ms.is_some() {
                existing.duration_ms = incoming.duration_ms;
            }
            if incoming.tokens.is_some() {
                existing.tokens = incoming.tokens;
            }
            if incoming.output_file.is_some() {
                existing.output_file = incoming.output_file;
            }
            existing.can_stop = incoming.can_stop;
        } else {
            self.tasks.push(incoming);
        }
    }

    /// Aplica um snapshot autoritativo (ex.: `background_tasks_changed` do Claude): atualiza/insere
    /// os presentes e marca como concluídos os que estavam ativos e sumiram do snapshot.
    pub fn apply_snapshot(&mut self, snapshot: Vec<BackgroundTask>) {
        let live_ids: HashSet<String> = snapshot.iter().map(|t| t.id.clone()).collect();
        for existing in &mut self.tasks {
            if existing.status.is_active() && !live_ids.contains(&existing.id) {
                existing.status = TaskStatus::Done;
            }
        }
        for task in snapshot {
            self.upsert(task);
        }
    }

    /// Fechamento garantido quando o processo termina ou a conversa é encerrada.
    pub fn mark_all_stopped(&mut self) {
        for task in &mut self.tasks {
            if task.status.is_active() {
                task.status = TaskStatus::Stopped;
            }
        }
    }

    pub fn has_active(&self) -> bool {
        self.tasks.iter().any(|t| t.status.is_active())
    }

    #[allow(dead_code)]
    pub fn active_count(&self) -> usize {
        self.tasks.iter().filter(|t| t.status.is_active()).count()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    #[allow(dead_code)]
    pub fn tasks(&self) -> &[BackgroundTask] {
        &self.tasks
    }

    /// Devolve as tarefas na ordem de árvore `(profundidade, &BackgroundTask)`, tolerando órfãos
    /// e protegendo contra ciclos.
    #[allow(dead_code)]
    pub fn tree_order(&self) -> Vec<(usize, &BackgroundTask)> {
        let ids: HashSet<&str> = self.tasks.iter().map(|t| t.id.as_str()).collect();
        let mut out = Vec::with_capacity(self.tasks.len());
        let mut visited = HashSet::with_capacity(self.tasks.len());
        for task in &self.tasks {
            let is_root = task
                .parent_id
                .as_deref()
                .is_none_or(|pid| !ids.contains(pid) || pid == task.id);
            if is_root {
                self.push_subtree(task, 0, &mut visited, &mut out);
            }
        }
        for task in &self.tasks {
            if !visited.contains(task.id.as_str()) {
                self.push_subtree(task, 0, &mut visited, &mut out);
            }
        }
        out
    }

    fn push_subtree<'a>(
        &'a self,
        node: &'a BackgroundTask,
        depth: usize,
        visited: &mut HashSet<&'a str>,
        out: &mut Vec<(usize, &'a BackgroundTask)>,
    ) {
        if !visited.insert(node.id.as_str()) {
            return;
        }
        out.push((depth, node));
        for child in &self.tasks {
            if child.parent_id.as_deref() == Some(node.id.as_str()) {
                self.push_subtree(child, depth + 1, visited, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monta_arvore_pai_filho_e_protege_contra_orfaos() {
        let mut tracker = TaskTracker::default();
        let parent = BackgroundTask::new(
            "t1".into(),
            TaskKind::Subagent {
                agent_type: Some("research".into()),
            },
            "Pesquisar".into(),
        );
        let mut child = BackgroundTask::new("t2".into(), TaskKind::Shell, "cargo test".into());
        child.parent_id = Some("t1".into());
        let mut orphan = BackgroundTask::new("t3".into(), TaskKind::Hook, "lint".into());
        orphan.parent_id = Some("inexistente".into());

        tracker.upsert(parent);
        tracker.upsert(child);
        tracker.upsert(orphan);

        let order = tracker.tree_order();
        assert_eq!(order.len(), 3);
        assert_eq!((order[0].0, order[0].1.id.as_str()), (0, "t1"));
        assert_eq!((order[1].0, order[1].1.id.as_str()), (1, "t2"));
        assert_eq!((order[2].0, order[2].1.id.as_str()), (0, "t3"));
    }

    #[test]
    fn snapshot_conclui_ausentes_e_shutdown_para_ativos() {
        let mut tracker = TaskTracker::default();
        tracker.upsert(BackgroundTask::new(
            "t1".into(),
            TaskKind::Shell,
            "a".into(),
        ));
        tracker.upsert(BackgroundTask::new(
            "t2".into(),
            TaskKind::Shell,
            "b".into(),
        ));
        assert!(tracker.has_active());
        assert_eq!(tracker.active_count(), 2);

        tracker.apply_snapshot(vec![BackgroundTask::new(
            "t2".into(),
            TaskKind::Shell,
            "b".into(),
        )]);
        assert_eq!(tracker.tasks()[0].status, TaskStatus::Done);
        assert_eq!(tracker.tasks()[1].status, TaskStatus::Running);

        tracker.mark_all_stopped();
        assert!(!tracker.has_active());
        assert_eq!(tracker.tasks()[1].status, TaskStatus::Stopped);
    }
}
