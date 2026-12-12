//! Perguntas e planos do Claude que ficaram pendentes quando o processo morreu.
//!
//! Com um `AskUserQuestion` ou `ExitPlanMode` esperando, o `claude` só tem a mensagem do usuário
//! no JSONL: a linha do `tool_use` sai depois da resposta (CLAUDE.md, armadilhas). Se o app fecha
//! ou o processo cai nessa hora, o pedido some. Por isso o cartão é guardado em
//! `<config>/pendentes/<sessão>.json` quando chega e apagado quando é respondido ou o turno
//! termina. Ao reabrir a conversa o cartão volta marcado como `restored`, e a resposta vai como
//! uma mensagem normal (`--resume`), já que o pedido de controle original não existe mais.
//!
//! Só perguntas e planos: um pedido de permissão de comando não faz sentido respondido depois.
//! O arquivo guarda só o texto do cartão, sem o diff nem o comando.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::backend::{Answer, Approval};
use super::request::{Question, QuestionOption, RequestKind};

/// Atividade da conversa depois do cartão gravado: a conversa seguiu sem o pedido.
const GRACE: i64 = 10;

#[derive(Serialize, Deserialize)]
struct Stored {
    saved_at: DateTime<Utc>,
    summary: String,
    questions: Vec<StoredQuestion>,
    plan: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct StoredQuestion {
    id: String,
    header: String,
    text: String,
    options: Vec<(String, String)>,
    multi: bool,
    allow_other: bool,
    secret: bool,
}

fn dir() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("pendentes"))
}

/// O id vira nome de arquivo: só caracteres de id simples.
fn file(dir: &Path, session_id: &str) -> Option<PathBuf> {
    let ok = !session_id.is_empty()
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| dir.join(format!("{session_id}.json")))
}

/// Guarda o cartão se for pergunta ou plano; qualquer outro pedido é ignorado.
pub fn save(session_id: &str, approval: &Approval) {
    if let Some(dir) = dir() {
        save_in(&dir, session_id, approval, Utc::now());
    }
}

pub fn clear(session_id: &str) {
    if let Some(path) = dir().and_then(|d| file(&d, session_id)) {
        let _ = std::fs::remove_file(path);
    }
}

/// Cartão guardado, se a conversa não andou depois dele (`last_activity` é a última mensagem).
pub fn load(session_id: &str, last_activity: DateTime<Utc>) -> Option<Approval> {
    load_from(&dir()?, session_id, last_activity)
}

fn save_in(dir: &Path, session_id: &str, approval: &Approval, now: DateTime<Utc>) {
    let (questions, plan) = match &approval.kind {
        RequestKind::Questions(qs) => (
            qs.iter()
                .map(|q| StoredQuestion {
                    id: q.id.clone(),
                    header: q.header.clone(),
                    text: q.text.clone(),
                    options: q
                        .options
                        .iter()
                        .map(|o| (o.label.clone(), o.description.clone()))
                        .collect(),
                    multi: q.multi,
                    allow_other: q.allow_other,
                    secret: q.secret,
                })
                .collect(),
            None,
        ),
        RequestKind::Plan(text) => (Vec::new(), Some(text.clone())),
        _ => return,
    };
    let Some(path) = file(dir, session_id) else {
        return;
    };
    let stored = Stored {
        saved_at: now,
        summary: approval.summary.clone(),
        questions,
        plan,
    };
    if std::fs::create_dir_all(dir).is_ok()
        && let Ok(json) = serde_json::to_string(&stored)
    {
        let _ = std::fs::write(path, json);
    }
}

fn load_from(dir: &Path, session_id: &str, last_activity: DateTime<Utc>) -> Option<Approval> {
    let path = file(dir, session_id)?;
    let stored: Stored = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    if last_activity > stored.saved_at + Duration::seconds(GRACE) {
        let _ = std::fs::remove_file(path);
        return None;
    }
    let kind = match stored.plan {
        Some(plan) => RequestKind::Plan(plan),
        None => RequestKind::Questions(
            stored
                .questions
                .into_iter()
                .map(|q| {
                    let options = q
                        .options
                        .into_iter()
                        .map(|(label, description)| QuestionOption { label, description })
                        .collect();
                    let mut question = Question::new(q.id, q.header, q.text, options);
                    question.multi = q.multi;
                    question.allow_other = q.allow_other;
                    question.secret = q.secret;
                    question
                })
                .collect(),
        ),
    };
    let mut approval = Approval::request(
        format!("restaurado-{session_id}"),
        kind,
        format!("Pendente da sessão anterior: {}", stored.summary),
    );
    approval.restored = true;
    Some(approval)
}

/// Mensagem que leva a resposta a um cartão restaurado.
pub fn reply_text(approval: &Approval, answer: Answer) -> String {
    match (&approval.kind, answer) {
        (RequestKind::Questions(_), Answer::Deny | Answer::Cancel) => {
            "Prefiro não responder às perguntas agora.".into()
        }
        (RequestKind::Questions(qs), _) => {
            let lines: Vec<String> = qs
                .iter()
                .map(|q| {
                    let answers = q.answers();
                    let shown = if answers.is_empty() {
                        "(sem resposta)".to_string()
                    } else {
                        answers.join(", ")
                    };
                    format!("- {}: {shown}", q.text)
                })
                .collect();
            format!("Respostas às suas perguntas:\n{}", lines.join("\n"))
        }
        (RequestKind::Plan(_), Answer::AllowAlways) => {
            "Aprovo o plano e aceito as edições. Pode seguir.".into()
        }
        (RequestKind::Plan(_), Answer::Deny | Answer::Cancel) => {
            let reason = approval.reason.trim();
            if reason.is_empty() {
                "Não aprovo o plano ainda.".into()
            } else {
                format!("Não aprovo o plano ainda. {reason}")
            }
        }
        (RequestKind::Plan(_), _) => "Aprovo o plano. Pode seguir.".into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("prumo_pend_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn perguntas() -> Approval {
        let mut q = Question::new(
            "Qual cor?".into(),
            "Cor".into(),
            "Qual cor?".into(),
            vec![
                QuestionOption {
                    label: "Azul".into(),
                    description: String::new(),
                },
                QuestionOption {
                    label: "Verde".into(),
                    description: "claro".into(),
                },
            ],
        );
        q.allow_other = true;
        Approval::request(
            "k".into(),
            RequestKind::Questions(vec![q]),
            "Uma pergunta para você".into(),
        )
    }

    #[test]
    fn pergunta_guardada_volta_restaurada_e_responde_como_mensagem() {
        let dir = tmp("pergunta");
        let t0 = Utc::now();
        save_in(&dir, "sessao-1", &perguntas(), t0);
        let mut back = load_from(&dir, "sessao-1", t0 - Duration::seconds(2)).unwrap();
        assert!(back.restored);
        assert!(back.summary.starts_with("Pendente da sessão anterior"));
        let RequestKind::Questions(qs) = &mut back.kind else {
            panic!("esperava perguntas");
        };
        assert_eq!(qs[0].options[1].description, "claro");
        assert!(qs[0].allow_other);
        qs[0].toggle(1);
        assert_eq!(
            reply_text(&back, Answer::Submit),
            "Respostas às suas perguntas:\n- Qual cor?: Verde"
        );
        assert_eq!(
            reply_text(&back, Answer::Deny),
            "Prefiro não responder às perguntas agora."
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conversa_que_andou_descarta_o_cartao() {
        let dir = tmp("andou");
        let t0 = Utc::now();
        save_in(&dir, "s2", &perguntas(), t0);
        assert!(load_from(&dir, "s2", t0 + Duration::seconds(60)).is_none());
        assert!(
            !file(&dir, "s2").unwrap().exists(),
            "o arquivo velho é apagado"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plano_e_guardado_e_so_perguntas_e_planos() {
        let dir = tmp("plano");
        let t0 = Utc::now();
        let plano = Approval::request(
            "p".into(),
            RequestKind::Plan("1. Fazer".into()),
            "Plano".into(),
        );
        save_in(&dir, "s3", &plano, t0);
        let mut back = load_from(&dir, "s3", t0).unwrap();
        assert!(matches!(&back.kind, RequestKind::Plan(p) if p == "1. Fazer"));
        assert_eq!(
            reply_text(&back, Answer::Allow),
            "Aprovo o plano. Pode seguir."
        );
        back.reason = "falta o teste".into();
        assert_eq!(
            reply_text(&back, Answer::Deny),
            "Não aprovo o plano ainda. falta o teste"
        );
        let permissao =
            Approval::permission("c".into(), "Rodar".into(), "ls".into(), None, true, false);
        save_in(&dir, "s4", &permissao, t0);
        assert!(load_from(&dir, "s4", t0).is_none());
        assert!(file(&dir, "../fora").is_none() && file(&dir, "").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
