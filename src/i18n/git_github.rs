//! Strings de Git, GitHub e terminal embutido (`src/ui/github_panel.rs`, `src/ui/changes_panel/`, `src/ui/terminal_panel.rs`).

use super::Language;

pub fn push_button(lang: Language, commits: u32) -> String {
    match (lang, commits) {
        (Language::PtBr, 1) => "Enviar 1 commit".into(),
        (Language::PtBr, n) => format!("Enviar {n} commits"),
        (Language::En, 1) => "Push 1 commit".into(),
        (Language::En, n) => format!("Push {n} commits"),
    }
}

pub fn commits_to_push(lang: Language, commits: u32) -> String {
    match (lang, commits) {
        (Language::PtBr, 1) => "1 commit para enviar".into(),
        (Language::PtBr, n) => format!("{n} commits para enviar"),
        (Language::En, 1) => "1 commit to push".into(),
        (Language::En, n) => format!("{n} commits to push"),
    }
}

pub fn updated_ago(lang: Language, ago: &str) -> String {
    match lang {
        Language::PtBr => {
            if ago == "agora" {
                "agora".to_string()
            } else {
                format!("há {ago}")
            }
        }
        Language::En => {
            if ago == "now" {
                "now".to_string()
            } else {
                format!("{ago} ago")
            }
        }
    }
}

pub fn no_pr_for_branch(lang: Language, branch: &str) -> String {
    match lang {
        Language::PtBr => format!("Sem PR para `{branch}`"),
        Language::En => format!("No PR for `{branch}`"),
    }
}

pub fn prefill_open_pr(lang: Language, branch: &str) -> String {
    match lang {
        Language::PtBr => format!(
            "Abra um Pull Request para a branch `{branch}` no GitHub. Revise os commits da branch e escreva um título e descrição claros."
        ),
        Language::En => format!(
            "Open a Pull Request for branch `{branch}` on GitHub. Review the branch commits and write a clear title and description."
        ),
    }
}

pub fn issue_chat_prompt(lang: Language, number: u64, title: &str) -> String {
    match lang {
        Language::PtBr => format!(
            "Vamos trabalhar na issue #{number}: \"{title}\". Analise o problema e proponha um plano antes de editar."
        ),
        Language::En => format!(
            "Let's work on issue #{number}: \"{title}\". Analyze the problem and propose a plan before editing."
        ),
    }
}

pub fn run_tip_short(lang: Language, workflow: &str, branch: &str, status: &str) -> String {
    match lang {
        Language::PtBr => format!("{workflow} ({branch}) · {status} — abrir no GitHub"),
        Language::En => format!("{workflow} ({branch}) · {status} — open on GitHub"),
    }
}

pub fn run_tip_full(
    lang: Language,
    workflow: &str,
    branch: &str,
    status: &str,
    subtitle: &str,
    short_sha: &str,
    event: &str,
) -> String {
    match lang {
        Language::PtBr => {
            format!(
                "{workflow} ({branch}) · {status}\n{subtitle} · {short_sha} ({event})\nAbrir no GitHub"
            )
        }
        Language::En => {
            format!(
                "{workflow} ({branch}) · {status}\n{subtitle} · {short_sha} ({event})\nOpen on GitHub"
            )
        }
    }
}

#[allow(dead_code)]
pub fn files_label(lang: Language, n: u32) -> String {
    match lang {
        Language::PtBr => {
            if n == 1 {
                "1 arquivo".into()
            } else {
                format!("{n} arquivos")
            }
        }
        Language::En => {
            if n == 1 {
                "1 file".into()
            } else {
                format!("{n} files")
            }
        }
    }
}

pub fn cite_lines(lang: Language, n: usize) -> String {
    match lang {
        Language::PtBr => {
            if n == 1 {
                "Citar 1 linha".into()
            } else {
                format!("Citar {n} linhas")
            }
        }
        Language::En => {
            if n == 1 {
                "Quote 1 line".into()
            } else {
                format!("Quote {n} lines")
            }
        }
    }
}

pub fn commits_since(lang: Language, base: &str) -> String {
    match lang {
        Language::PtBr => format!("Commits desde {base} (base...HEAD)"),
        Language::En => format!("Commits since {base} (base...HEAD)"),
    }
}

pub fn from_old_path(lang: Language, old: &str) -> String {
    match lang {
        Language::PtBr => format!(" (de {old})"),
        Language::En => format!(" (from {old})"),
    }
}

pub fn diff_error(lang: Language, err: &str) -> String {
    match lang {
        Language::PtBr => format!("Erro: {err}"),
        Language::En => format!("Error: {err}"),
    }
}

pub fn big_diff(lang: Language, n: usize) -> String {
    match lang {
        Language::PtBr => format!("Diff grande ({n} linhas) · Mostrar mesmo assim"),
        Language::En => format!("Large diff ({n} lines) · Show anyway"),
    }
}

pub fn stop_terminal_body(lang: Language, project_name: &str) -> String {
    match lang {
        Language::PtBr => {
            format!("Os comandos em execução no terminal de {project_name} serão interrompidos.")
        }
        Language::En => {
            format!("Running commands in the terminal for {project_name} will be interrupted.")
        }
    }
}
