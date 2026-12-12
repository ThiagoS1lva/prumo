use super::*;
use rusqlite::params;
use serde_json::json;

struct Temp(std::path::PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temp_db(schema: &str) -> (Temp, Connection) {
    let file = Temp(std::env::temp_dir().join(format!("prumo-oc-uso-{}.db", uuid::Uuid::new_v4())));
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch(schema).unwrap();
    (file, db)
}

const NOW_MS: i64 = 1_800_000_000_000;

fn at(hours_ago: i64) -> i64 {
    NOW_MS - hours_ago * 3_600_000
}

#[test]
fn limites_oficiais_validos_viram_janelas() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/opencode/limites-simulado.json"
    ))
    .unwrap();
    let usage = parse_limits(&fixture).unwrap();
    let w = &usage.groups[0].windows;
    assert_eq!(
        w.iter().map(|w| w.kind).collect::<Vec<_>>(),
        [WindowKind::Session, WindowKind::Weekly, WindowKind::Monthly]
    );
    assert_eq!(w[0].used_percent, 42.5);
    assert!(w[0].resets_at.is_some());
    // `limited` acende o vermelho mesmo com 70%.
    assert_eq!(w[1].used_percent, 100.0);
    assert_eq!(w[1].resets_at.unwrap().timestamp_millis(), 1797436800000);
    assert!(w[2].resets_at.is_none());
    assert_eq!(
        usage.details.as_deref(),
        Some("Workspace: workspace-exemplo")
    );
    assert!(usage.spend.is_none());
    for invalid in [
        json!({}),
        json!({"go": {}}),
        json!({"go": {"rolling": {"percent": "42"}}}),
        json!({"go": {"rolling": {"percent": 1, "resetsAt": true}}}),
        json!({"error": "Not Found"}),
    ] {
        assert!(parse_limits(&invalid).is_none(), "{invalid}");
    }
}

#[test]
fn gasto_por_mensagem_sem_duplicar_esquemas() {
    let (file, db) = temp_db(
        "CREATE TABLE session_v2(id TEXT PRIMARY KEY,parent_id TEXT,directory TEXT);
         CREATE TABLE session_message(id TEXT,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,data TEXT);
         CREATE TABLE session(id TEXT PRIMARY KEY,directory TEXT);
         CREATE TABLE message(id TEXT,session_id TEXT,time_created INTEGER,data TEXT);
         INSERT INTO session_v2 VALUES('pai',NULL,'D:/projetos/app'),('filho','pai','D:/projetos/app');
         INSERT INTO session VALUES('antiga','D:/projetos/velho');",
    );
    let v2 = |id: &str, session: &str, hours: i64, data: Value| {
        db.execute(
            "INSERT INTO session_message VALUES(?1,?2,'assistant',0,?3,?4)",
            params![id, session, at(hours), data.to_string()],
        )
        .unwrap();
    };
    let tokens = json!({"input":100,"output":20,"reasoning":5,"cache":{"read":1000,"write":10}});
    v2(
        "a1",
        "pai",
        1,
        json!({"cost":0.5,"tokens":tokens,"model":{"providerID":"local","id":"m"}}),
    );
    v2("a2", "filho", 30, json!({"cost":1.25,"tokens":tokens}));
    db.execute(
        "INSERT INTO session_message VALUES('u1','pai','user',1,?1,'{}')",
        [at(1)],
    )
    .unwrap();
    // `a1` também está no formato antigo: não pode somar duas vezes.
    let legacy = |id: &str, session: &str, hours: i64, data: Value| {
        db.execute(
            "INSERT INTO message VALUES(?1,?2,?3,?4)",
            params![id, session, at(hours), data.to_string()],
        )
        .unwrap();
    };
    legacy("a1", "pai", 1, json!({"role":"assistant","cost":0.5}));
    legacy(
        "l1",
        "antiga",
        24 * 20,
        json!({"role":"assistant","cost":2.0,"providerID":"velho","modelID":"x"}),
    );
    legacy(
        "l2",
        "antiga",
        24 * 40,
        json!({"role":"assistant","cost":9.0}),
    );
    legacy("l3", "antiga", 2, json!({"role":"user","cost":5.0}));
    drop(db);

    let events = read_events(&file.0).unwrap();
    assert_eq!(events.len(), 4, "{events:?}");
    let a1 = events.iter().find(|e| e.usd == Some(0.5)).unwrap();
    assert_eq!(&*a1.model, "local/m");
    assert_eq!(&*a1.project, "D:/projetos/app");
    assert_eq!(a1.tokens.output, 25);
    assert_eq!(a1.tokens.cache_read, 1000);
    // O subagente soma na conversa de origem.
    let child = events.iter().find(|e| e.usd == Some(1.25)).unwrap();
    assert_eq!(&*child.session, "pai");
    let old = events.iter().find(|e| e.usd == Some(2.0)).unwrap();
    assert_eq!(
        (&*old.model, &*old.project),
        ("velho/x", "D:/projetos/velho")
    );

    let now = DateTime::from_timestamp_millis(NOW_MS).unwrap();
    let s = spend(&events, now);
    assert_eq!((s.session, s.weekly, s.monthly), (0.5, 1.75, 3.75));
}

#[test]
fn banco_so_antigo_e_custos_zerados() {
    let (file, db) = temp_db(
        "CREATE TABLE message(id TEXT,session_id TEXT,data TEXT);
         INSERT INTO message VALUES('m','s','{\"role\":\"assistant\",\"cost\":0,\"time\":{\"created\":1799999000000}}');",
    );
    drop(db);
    let events = read_events(&file.0).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(&*events[0].session, "s");
    let s = spend(&events, DateTime::from_timestamp_millis(NOW_MS).unwrap());
    assert_eq!(s, Spend::default());
    assert!(s.monthly.is_sign_positive());

    let (empty, db) = temp_db("CREATE TABLE outra(x);");
    drop(db);
    assert!(read_events(&empty.0).unwrap().is_empty());
}

#[test]
#[ignore = "lê o opencode.db local e a rota oficial; imprime só totais"]
fn dados_reais_opencode_gasto() {
    let path = crate::sources::opencode_sessions::db_path().unwrap();
    let start = std::time::Instant::now();
    let events = read_events(&path).unwrap();
    let s = spend(&events, Utc::now());
    println!(
        "{} mensagens em {:?}; 5 h {:.2} · 7 d {:.2} · 30 d {:.2} USD",
        events.len(),
        start.elapsed(),
        s.session,
        s.weekly,
        s.monthly
    );
    assert!(s.session <= s.weekly && s.weekly <= s.monthly);
    let bin = crate::sources::opencode_bin::find(None).unwrap();
    let usage = fetch(&bin, &std::env::current_dir().unwrap()).unwrap();
    println!(
        "oficial: {}, estimado: {}",
        !usage.groups.is_empty(),
        usage.spend.is_some()
    );
}
