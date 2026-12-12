use super::*;
use crate::i18n::Language;
use crate::sources::{
    claude_transcript::{DiffKind, Item},
    opencode_transcript,
};
use rusqlite::params;
use serde_json::json;
use std::fs;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn setup() -> (Temp, Connection) {
    let file = Temp(std::env::temp_dir().join(format!("prumo-oc-{}.db", uuid::Uuid::new_v4())));
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch(r#"CREATE TABLE session_v2(id TEXT PRIMARY KEY,parent_id TEXT,directory TEXT,title TEXT,time_created INTEGER,time_updated INTEGER,time_archived INTEGER,model TEXT,cost REAL);
    CREATE TABLE session_message(session_id TEXT,type TEXT,seq INTEGER,data TEXT);
    CREATE TABLE session(id TEXT PRIMARY KEY,directory TEXT,title TEXT,time_updated INTEGER);
    CREATE TABLE message(id TEXT,session_id TEXT,time_created INTEGER,data TEXT);
    CREATE TABLE part(id TEXT,message_id TEXT,data TEXT);
    INSERT INTO session VALUES ('old','D:/projetos/app','Antiga',5000);
    INSERT INTO message VALUES('m2','old',2000,'{"role":"assistant"}'),('m1','old',1000,'{"role":"user"}');
    INSERT INTO part VALUES('b','m2','{"type":"text","text":"oi"}'),('a','m1','{"type":"text","text":"olá"}');"#).unwrap();
    (file, db)
}

fn add(db: &Connection, id: &str, kind: &str, seq: i64, data: Value) {
    db.execute(
        "INSERT INTO session_message VALUES (?1,?2,?3,?4)",
        params![id, kind, seq, data.to_string()],
    )
    .unwrap();
}

#[test]
fn mescla_sem_duplicar_ou_ressuscitar_ocultas() {
    let (file, db) = setup();
    for id in ["atual", "filha", "arquivada", "vazia", "sistema"] {
        db.execute("INSERT INTO session_v2 VALUES (?1,NULL,'/D:/projetos/app/','New session - hoje',1000,5001,NULL,?2,0.42)",
            params![id,json!({"providerID":"local","id":"teste"}).to_string()]).unwrap();
        db.execute(
            "INSERT INTO session VALUES (?1,'D:/projetos/app','Duplicada',9000)",
            [id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO message VALUES (?1,?1,2000,?2)",
            params![id, json!({"role":"user"}).to_string()],
        )
        .unwrap();
        if id != "vazia" {
            add(
                &db,
                id,
                if id == "sistema" { "system" } else { "user" },
                1,
                json!({"text":"  Título da conversa  "}),
            );
        }
    }
    db.execute_batch("UPDATE session_v2 SET parent_id='atual' WHERE id='filha';UPDATE session_v2 SET time_archived=8000 WHERE id='arquivada';").unwrap();
    let list = read_db(&file.0).unwrap();
    assert_eq!(list.len(), 2);
    let t = &list[0];
    assert_eq!(t.id, "atual");
    assert_eq!(t.title, "Título da conversa");
    assert_eq!(t.model.as_deref(), Some("local/teste"));
    assert_eq!(t.cost_usd, Some(0.42));
    assert_eq!(t.cwd, Path::new(r"D:\projetos\app"));
    assert_eq!(t.last_activity.timestamp_millis(), 5001);
    assert_eq!(list[1].id, "old");
    db.execute(
        "UPDATE session_v2 SET time_updated=5002 WHERE id='atual'",
        [],
    )
    .unwrap();
    assert_ne!(read_db(&file.0).unwrap()[0].last_activity, t.last_activity);
    let ro = open(&file.0).unwrap();
    assert!(ro.is_readonly(rusqlite::MAIN_DB).unwrap());
    assert!(ro.execute("DELETE FROM session_v2", []).is_err());
}

#[test]
fn transcricao_atual_preserva_ordem_erros_e_diff() {
    let (file, db) = setup();
    db.execute("INSERT INTO session_v2(id) VALUES('old')", [])
        .unwrap();
    add(
        &db,
        "old",
        "assistant",
        3,
        json!({"content":[
            {"type":"reasoning","text":"pensando"},
            {"type":"tool","id":"t","name":"edit","time":{"created":5,"completed":12},"state":{"status":"completed","input":{"filePath":"x"},"metadata":{"diff":"-antes\n+depois"},"content":[{"type":"text","text":"feito"}]}},
            {"type":"tool","name":"bash","state":{"status":"error","error":"erro de teste"}},
            {"type":"text","text":"resposta"}
        ]}),
    );
    add(&db, "old", "user", 1, json!({"text":"pergunta"}));
    add(&db, "old", "compaction", 4, json!({"summary":"resumo"}));
    db.execute(
        "INSERT INTO session_message VALUES('old','assistant',2,'{')",
        [],
    )
    .unwrap();
    let items = opencode_transcript::load(&file.0, "old", Language::PtBr).unwrap();
    let [
        Item::User { text, .. },
        Item::Notice { .. },
        Item::Thinking { .. },
        Item::Tool(edit),
        Item::Tool(failed),
        Item::Assistant { text: answer },
        Item::Notice { detail, .. },
    ] = items.as_slice()
    else {
        panic!("{items:?}")
    };
    assert_eq!(text, "pergunta");
    assert_eq!(answer, "resposta");
    assert_eq!(detail.as_deref(), Some("resumo"));
    assert_eq!(edit.duration, Some(Duration::from_millis(7)));
    assert_eq!(edit.diff.as_ref().unwrap()[1].kind, DiffKind::Added);
    assert_eq!(edit.result.as_ref().unwrap().text, "feito");
    assert!(failed.result.as_ref().unwrap().is_error);
}

#[test]
fn legado_sem_tabelas_novas_e_sem_colunas_opcionais() {
    let (file, db) = setup();
    db.execute_batch("DROP TABLE session_v2;DROP TABLE session_message;")
        .unwrap();
    assert_eq!(read_db(&file.0).unwrap().len(), 1);
    let items = opencode_transcript::load(&file.0, "old", Language::En).unwrap();
    assert!(
        matches!(items.as_slice(),[Item::User{text,..},Item::Assistant{text:answer}] if text=="olá" && answer=="oi")
    );
    assert!(opencode_transcript::load(&file.0, "inexistente", Language::En).is_err());
}

#[test]
fn nao_cria_banco_ausente() {
    let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    assert!(read_db(&path).is_err());
    assert!(!path.exists());
}

#[test]
#[ignore = "lê apenas sessões e mensagens no SQLite local"]
fn dados_reais_opencode_historico() {
    let path = db_path().unwrap();
    let sessions = read_db(&path).unwrap();
    let mut ids = HashSet::new();
    let db = open(&path).unwrap();
    let mut formatos = HashSet::new();
    for t in &sessions {
        assert!(ids.insert(&t.id));
        let current = Format::Current.owns(&db, &t.id).unwrap();
        if formatos.insert(current) {
            let items = opencode_transcript::load(&path, &t.id, Language::PtBr).unwrap();
            assert!(!items.is_empty());
        }
    }
    println!(
        "{} sessões distintas, {} formatos verificados",
        ids.len(),
        formatos.len()
    );
}

#[test]
fn esquema_desconhecido_usa_indice_acp_sem_filhas_ou_repeticoes() {
    let (file, db) = setup();
    db.execute_batch("DROP TABLE session_message; INSERT INTO session_v2(id,parent_id) VALUES ('s',NULL),('filha','s'),('outra',NULL)").unwrap();
    assert!(incompatible(&read_db(&file.0).unwrap_err()));
    let row = json!({"sessionId":"s","cwd":"D:/projeto","title":"Teste","updatedAt":"2026-12-05T00:00:00.123Z"});
    let mut child = row.clone();
    child["sessionId"] = json!("filha");
    let mut marked = row.clone();
    marked["sessionId"] = json!("outra");
    marked["_meta"] = json!({"opencode/child-session":true});
    let rows = from_acp(&file.0, vec![marked, child, row.clone(), row]).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "s");
    assert_eq!(rows[0].last_activity.timestamp_subsec_millis(), 123);
}

/// Replica só a estrutura de visibilidade do índice. IDs sequenciais, caminhos,
/// horários e textos fictícios evitam gravar qualquer dado pessoal na cópia.
#[test]
#[ignore = "projeta o índice local em um banco temporário anonimizado"]
fn dados_reais_opencode_copia_anonima() {
    let path = db_path().unwrap();
    let original = open(&path).unwrap();
    let (file, mut copy) = setup();
    let tx = copy.transaction().unwrap();
    tx.execute_batch("DELETE FROM session;DELETE FROM message;DELETE FROM part;")
        .unwrap();
    let mut keys = std::collections::HashMap::new();
    for (table, messages, filter) in [
        (
            "session_v2",
            "session_message",
            "type IN ('user','assistant')",
        ),
        (
            "session",
            "message",
            "json_extract(data,'$.role') IN ('user','assistant')",
        ),
    ] {
        let sql = format!(
            "SELECT id,parent_id IS NOT NULL,time_archived IS NOT NULL, EXISTS(SELECT 1 FROM {messages} WHERE session_id=s.id AND {filter}) FROM {table} s"
        );
        let mut stmt = original.prepare(&sql).unwrap();
        let mut rows = stmt.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let next = keys.len();
            let id = keys
                .entry(r.get::<_, String>(0).unwrap())
                .or_insert_with(|| format!("s{next}"));
            let child = r.get::<_, bool>(1).unwrap();
            let archived = r.get::<_, bool>(2).unwrap();
            let visible = r.get::<_, bool>(3).unwrap();
            if table == "session_v2" {
                tx.execute("INSERT INTO session_v2(id,directory,title,parent_id,time_updated,time_archived) VALUES (?1,'D:/teste','Teste',?2,1000,?3)",
                    params![*id,child.then_some("pai"),archived.then_some(1)]).unwrap();
                if visible {
                    add(&tx, id, "user", 1, json!({"text":"exemplo"}));
                }
            } else if !child && !archived {
                tx.execute(
                    "INSERT INTO session VALUES (?1,'D:/teste','Teste',1000)",
                    [&*id],
                )
                .unwrap();
                if visible {
                    tx.execute(
                        "INSERT INTO message VALUES (?1,?1,1000,?2)",
                        params![*id, json!({"role":"user"}).to_string()],
                    )
                    .unwrap();
                }
            }
        }
    }
    tx.commit().unwrap();
    let count = read_db(&file.0).unwrap().len();
    assert_eq!(count, read_db(&path).unwrap().len());
}
