//! Textos do Modo Orquestração em PT-BR e EN.

use super::Language;

pub fn title(lang: Language) -> &'static str {
    lang.t("Orquestração", "Orchestration")
}

pub fn tab_tree(lang: Language) -> &'static str {
    lang.t("Árvore", "Tree")
}

pub fn tab_board(lang: Language) -> &'static str {
    lang.t("Quadro", "Board")
}

pub fn tab_approvals(lang: Language) -> &'static str {
    lang.t("Aprovações", "Approvals")
}

pub fn tab_teams(lang: Language) -> &'static str {
    lang.t("Equipes", "Teams")
}

pub fn tab_memory(lang: Language) -> &'static str {
    lang.t("Memória", "Memory")
}

pub fn tab_delivery(lang: Language) -> &'static str {
    lang.t("Entrega", "Delivery")
}

pub fn working_summary(lang: Language, running: usize, waiting: usize) -> String {
    match lang {
        Language::PtBr => format!("{running} em execução · {waiting} aguardando"),
        Language::En => format!("{running} running · {waiting} waiting"),
    }
}

pub fn next_blocker_label(lang: Language) -> &'static str {
    lang.t("Bloqueio:", "Blocker:")
}

pub fn pause(lang: Language) -> &'static str {
    lang.t("Pausar", "Pause")
}

pub fn resume(lang: Language) -> &'static str {
    lang.t("Retomar", "Resume")
}

pub fn cancel(lang: Language) -> &'static str {
    lang.t("Cancelar", "Cancel")
}

pub fn task_attempt(lang: Language, task: &str, attempt: &str) -> String {
    match lang {
        Language::PtBr => format!("Tarefa {task} · tentativa {attempt}"),
        Language::En => format!("Task {task} · attempt {attempt}"),
    }
}

pub fn answer_in_chat(lang: Language) -> &'static str {
    lang.t("Responder na conversa da tarefa", "Answer in the task chat")
}

pub fn approve(lang: Language) -> &'static str {
    lang.t("Aprovar", "Approve")
}

pub fn deny(lang: Language) -> &'static str {
    lang.t("Recusar", "Deny")
}

pub fn open_panel(lang: Language) -> &'static str {
    lang.t("Detalhes", "Details")
}

pub fn open_chat(lang: Language) -> &'static str {
    lang.t("Abrir conversa", "Open chat")
}

pub fn send_recovery_summary(lang: Language) -> &'static str {
    lang.t("Enviar resumo aprovado", "Send approved summary")
}

pub fn no_tasks(lang: Language) -> &'static str {
    lang.t(
        "Nenhuma tarefa delegada nesta execução.",
        "No delegated tasks in this run.",
    )
}

pub fn board_empty(lang: Language) -> &'static str {
    lang.t(
        "Nenhuma tarefa ainda. Quando o coordenador delegar, as tarefas aparecem aqui por estado.",
        "No tasks yet. When the coordinator delegates, tasks show up here by state.",
    )
}

pub fn no_approvals(lang: Language) -> &'static str {
    lang.t("Nenhuma aprovação pendente.", "No pending approvals.")
}

pub fn status_active(lang: Language) -> &'static str {
    lang.t("Ativa", "Active")
}

pub fn status_idle(lang: Language) -> &'static str {
    lang.t("Sem execução", "No run")
}

pub fn status_paused(lang: Language) -> &'static str {
    lang.t("Pausada", "Paused")
}

pub fn status_intervention(lang: Language) -> &'static str {
    lang.t("Requer atenção", "Needs attention")
}

pub fn status_completed(lang: Language) -> &'static str {
    lang.t("Concluída", "Completed")
}

pub fn status_canceled(lang: Language) -> &'static str {
    lang.t("Cancelada", "Canceled")
}

pub fn col_blocked(lang: Language) -> &'static str {
    lang.t("Bloqueadas", "Blocked")
}

pub fn col_running(lang: Language) -> &'static str {
    lang.t("Em execução", "Running")
}

pub fn col_waiting(lang: Language) -> &'static str {
    lang.t("Aguardando", "Waiting")
}

pub fn col_done(lang: Language) -> &'static str {
    lang.t("Concluídas", "Done")
}

pub fn col_failed(lang: Language) -> &'static str {
    lang.t("Falharam", "Failed")
}

pub fn col_canceled(lang: Language) -> &'static str {
    lang.t("Canceladas", "Canceled")
}

pub fn prereq_badge(lang: Language) -> &'static str {
    lang.t("pré-requisito", "prerequisite")
}

pub fn dependent_badge(lang: Language) -> &'static str {
    lang.t("dependente", "dependent")
}
