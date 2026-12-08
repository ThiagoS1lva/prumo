use super::format::strip_ansi;
use super::*;

const CWD: &str = r"D:\proj";

fn parse_str(s: &str) -> Vec<Item> {
    parse(s.as_bytes(), Path::new(CWD))
}

#[test]
fn mensagens_ferramentas_e_resultados() {
    let jsonl = concat!(
        r#"{"type":"queue-operation","content":"oi"}"#,
        "\n",
        r#"{"uuid":"u1","parentUuid":null,"isSidechain":false,"type":"user","message":{"role":"user","content":"conserta o login"}}"#,
        "\n",
        r#"{"uuid":"a","parentUuid":"u1","type":"attachment"}"#,
        "\n",
        r#"{"uuid":"a1","parentUuid":"a","isSidechain":false,"type":"assistant","message":{"content":[{"type":"thinking","thinking":"vou ler"}]}}"#,
        "\n",
        r#"{"uuid":"a2","parentUuid":"a1","isSidechain":false,"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"D:\\proj\\src\\app.rs","old_string":"a\nb\n","new_string":"a\nc\n"}}]}}"#,
        "\n",
        r#"{"uuid":"u2","parentUuid":"a2","isSidechain":false,"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
        "\n",
        r#"{"uuid":"a3","parentUuid":"u2","isSidechain":false,"type":"assistant","message":{"content":[{"type":"text","text":"Pronto, **corrigido**."}]}}"#,
        "\n",
    );
    let items = parse_str(jsonl);
    assert_eq!(items.len(), 4, "{items:#?}");
    assert_eq!(
        items[0],
        Item::User {
            text: "conserta o login".into(),
            images: Vec::new()
        }
    );
    assert!(matches!(&items[1], Item::Thinking { text } if text == "vou ler"));
    let Item::Tool(tool) = &items[2] else {
        panic!("{:?}", items[2]);
    };
    assert_eq!(tool.summary, "Editou `src/app.rs`");
    assert_eq!(tool.result.as_ref().unwrap().text, "ok");
    let kinds: Vec<_> = tool.diff.as_ref().unwrap().iter().map(|d| d.kind).collect();
    assert_eq!(
        kinds,
        [DiffKind::Same, DiffKind::Removed, DiffKind::Added],
        "{:?}",
        tool.diff
    );
    assert!(matches!(&items[3], Item::Assistant { text } if text == "Pronto, **corrigido**."));
}

#[test]
fn diff_com_numeros_de_linha_pelo_structured_patch() {
    let jsonl = concat!(
        r#"{"uuid":"a1","parentUuid":null,"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"C:/p/a.rs","old_string":"b","new_string":"B"}}]}}"#,
        "\n",
        r#"{"uuid":"u1","parentUuid":"a1","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]},"toolUseResult":{"filePath":"C:/p/a.rs","structuredPatch":[{"oldStart":10,"oldLines":3,"newStart":10,"newLines":3,"lines":[" a","-b","+B"," c"]}]}}"#,
        "\n",
    );
    let items = parse(jsonl.as_bytes(), Path::new("C:/p"));
    let Some(Item::Tool(t)) = items.first() else {
        panic!("sem ferramenta");
    };
    let lines: Vec<_> = t
        .diff
        .as_ref()
        .unwrap()
        .iter()
        .map(|l| (l.kind, l.text.as_str(), l.line))
        .collect();
    assert_eq!(
        lines,
        vec![
            (DiffKind::Same, "a", Some(10)),
            (DiffKind::Removed, "b", Some(11)),
            (DiffKind::Added, "B", Some(11)),
            (DiffKind::Same, "c", Some(12)),
        ]
    );
}

#[test]
fn duracao_da_ferramenta_pelos_horarios() {
    let jsonl = concat!(
        r#"{"uuid":"u1","parentUuid":null,"type":"user","timestamp":"2026-12-02T10:00:00.000Z","message":{"content":"roda"}}"#,
        "\n",
        r#"{"uuid":"a1","parentUuid":"u1","type":"assistant","timestamp":"2026-12-02T10:00:01.500Z","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]}}"#,
        "\n",
        r#"{"uuid":"u2","parentUuid":"a1","type":"user","timestamp":"2026-12-02T10:00:13.700Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
        "\n",
        r#"{"uuid":"a2","parentUuid":"u2","type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"ls"}}]}}"#,
        "\n",
    );
    let items = parse(jsonl.as_bytes(), Path::new("C:/p"));
    let tools: Vec<_> = items
        .iter()
        .filter_map(|i| match i {
            Item::Tool(t) => Some(t.duration),
            _ => None,
        })
        .collect();
    assert_eq!(
        tools,
        vec![Some(std::time::Duration::from_millis(12_200)), None]
    );
}

#[test]
fn resultados_de_chamadas_paralelas_ficam_fora_do_caminho() {
    let jsonl = concat!(
        r#"{"uuid":"u1","parentUuid":null,"type":"user","message":{"content":"lê os dois"}}"#,
        "
",
        r#"{"uuid":"a1","parentUuid":"u1","type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a"}}]}}"#,
        "
",
        r#"{"uuid":"a2","parentUuid":"a1","type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"b"}}]}}"#,
        "
",
        r#"{"uuid":"r1","parentUuid":"a1","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"A"}]}}"#,
        "
",
        r#"{"uuid":"r2","parentUuid":"a2","type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":"B"}],"is_error":true}]}}"#,
        "
",
        r#"{"uuid":"a3","parentUuid":"r2","type":"assistant","message":{"content":[{"type":"text","text":"feito"}]}}"#,
        "
",
    );
    let items = parse_str(jsonl);
    let results: Vec<_> = items
        .iter()
        .filter_map(|i| match i {
            Item::Tool(t) => t.result.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        [
            ToolResult {
                text: "A".into(),
                is_error: false,
                images: Vec::new(),
            },
            ToolResult {
                text: "B".into(),
                is_error: true,
                images: Vec::new(),
            }
        ]
    );
    assert_eq!(items.len(), 4, "{items:#?}");
}

#[test]
fn segue_o_ramo_mais_recente_depois_de_voltar_uma_mensagem() {
    let jsonl = concat!(
        r#"{"uuid":"u1","parentUuid":null,"type":"user","message":{"content":"primeira"}}"#,
        "\n",
        r#"{"uuid":"a1","parentUuid":"u1","type":"assistant","message":{"content":[{"type":"text","text":"ramo velho"}]}}"#,
        "\n",
        r#"{"uuid":"u2","parentUuid":"u1","type":"user","message":{"content":"editada"}}"#,
        "\n",
        r#"{"uuid":"a2","parentUuid":"u2","type":"assistant","message":{"content":[{"type":"text","text":"ramo novo"}]}}"#,
        "\n",
    );
    let texts: Vec<String> = parse_str(jsonl)
        .into_iter()
        .map(|i| match i {
            Item::User { text, .. } | Item::Assistant { text } => text,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(texts, ["primeira", "editada", "ramo novo"]);
}

#[test]
fn compactacao_liga_pelo_pai_logico_e_vira_aviso() {
    let jsonl = concat!(
        r#"{"uuid":"u1","parentUuid":null,"type":"user","message":{"content":"antes"}}"#,
        "\n",
        r#"{"uuid":"s1","parentUuid":null,"logicalParentUuid":"u1","type":"system","subtype":"compact_boundary"}"#,
        "\n",
        r#"{"uuid":"u2","parentUuid":"s1","type":"user","isCompactSummary":true,"message":{"content":"resumo"}}"#,
        "\n",
        r#"{"uuid":"u3","parentUuid":"u2","type":"user","message":{"content":"<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args></command-args>"}}"#,
        "\n",
        r#"{"uuid":"u4","parentUuid":"u3","type":"user","message":{"content":"<local-command-stdout>\u001b[2mCompacted\u001b[22m</local-command-stdout>"}}"#,
        "\n",
        r#"{"uuid":"u5","parentUuid":"u4","type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        "\n",
    );
    let items = parse_str(jsonl);
    assert_eq!(items.len(), 6, "{items:#?}");
    assert!(matches!(&items[0], Item::User { text, .. } if text == "antes"));
    assert!(matches!(&items[1], Item::Notice { text, .. } if text == "Conversa compactada"));
    assert!(
        matches!(&items[2], Item::Notice { text, detail: Some(d) } if text == "Resumo da compactação" && d == "resumo")
    );
    assert!(matches!(&items[3], Item::User { text, .. } if text == "/compact"));
    assert!(matches!(&items[4], Item::Notice { text, .. } if text == "Compacted"));
    assert!(matches!(&items[5], Item::Notice { text, .. } if text == "Interrompido"));
}

#[test]
fn esconde_meta_contexto_do_ide_e_subagentes() {
    let jsonl = concat!(
        r#"{"uuid":"u1","parentUuid":null,"type":"user","isMeta":true,"message":{"content":"<local-command-caveat>x</local-command-caveat>"}}"#,
        "\n",
        r#"{"uuid":"u2","parentUuid":"u1","type":"user","message":{"content":[{"type":"text","text":"<ide_opened_file>a.rs</ide_opened_file>"},{"type":"text","text":"olha isso"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"}}]}}"#,
        "\n",
        r#"{"uuid":"x","parentUuid":"u2","isSidechain":true,"type":"assistant","message":{"content":[{"type":"text","text":"do subagente"}]}}"#,
        "\n",
    );
    let items = parse_str(jsonl);
    assert_eq!(items.len(), 1, "{items:?}");
    let Item::User { text, images } = &items[0] else {
        panic!("{items:?}");
    };
    assert_eq!(text, "olha isso");
    assert_eq!(images.len(), 1);
    assert_eq!((images[0].width, images[0].height), (1, 1));
}

#[test]
fn esconde_skill_injetada_como_user_sintetico_ou_base_directory() {
    let jsonl = concat!(
        r#"{"uuid":"u1","parentUuid":null,"type":"user","isSynthetic":true,"message":{"content":[{"type":"text","text":"Instruções da skill"}]}}"#,
        "\n",
        r#"{"uuid":"u2","parentUuid":"u1","type":"user","sourceToolUseID":"toolu_1","message":{"content":[{"type":"text","text":"Conteúdo vindo da tool Skill"}]}}"#,
        "\n",
        r#"{"uuid":"u3","parentUuid":"u2","type":"user","message":{"content":[{"type":"text","text":"Base directory for this skill: D:\\proj\\.agents\\skills\\foo\n\n# Foo"}]}}"#,
        "\n",
        r#"{"uuid":"u4","parentUuid":"u3","type":"user","message":{"content":"mensagem real"}}"#,
        "\n",
    );
    let items = parse_str(jsonl);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(matches!(&items[0], Item::User { text, .. } if text == "mensagem real"));
}

#[test]
fn resultado_de_ferramenta_com_print_guarda_imagem() {
    let v = |j: &str| serde_json::from_str::<Value>(j).unwrap();
    let mut live = Live::new(Vec::new(), Path::new(CWD));
    live.push(&v(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__browser__screenshot","input":{}}]}}"#));
    live.push(&v(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"print capturado"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"}}]}]}}"#));
    let Item::Tool(tool) = &live.items[0] else {
        panic!("{:?}", live.items);
    };
    let res = tool.result.as_ref().unwrap();
    assert!(res.text.contains("print capturado"));
    assert_eq!(res.images.len(), 1);
    assert_eq!((res.images[0].width, res.images[0].height), (1, 1));
}

#[test]
fn ao_vivo_liga_resultado_a_ferramenta_e_marca_interrupcao() {
    let v = |j: &str| serde_json::from_str::<Value>(j).unwrap();
    let mut live = Live::new(
        vec![Item::User {
            text: "oi".into(),
            images: Vec::new(),
        }],
        Path::new(CWD),
    );
    live.push(&v(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"D:\\proj\\a.txt","content":"x"}}]}}"#));
    live.push(&v(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#));
    live.push(&v(r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#));
    assert_eq!(live.items.len(), 3, "{:#?}", live.items);
    let Item::Tool(tool) = &live.items[1] else {
        panic!("{:?}", live.items[1]);
    };
    assert_eq!(tool.summary, "Escreveu `a.txt`");
    assert_eq!(tool.result.as_ref().unwrap().text, "ok");
    assert!(matches!(&live.items[2], Item::Notice { text, .. } if text == "Interrompido"));
}

#[test]
fn resumos_das_ferramentas() {
    let cwd = Path::new(CWD);
    let v = |j: &str| serde_json::from_str::<Value>(j).unwrap();
    assert_eq!(
        summarize("Bash", &v(r#"{"command":"cargo test\ncargo fmt"}"#), cwd),
        "Rodou `cargo test …`"
    );
    assert_eq!(
        summarize("Read", &v(r#"{"file_path":"C:\\fora\\x.rs"}"#), cwd),
        r"Leu `C:\fora\x.rs`"
    );
    assert_eq!(
        summarize("mcp__supabase__execute_sql", &v("{}"), cwd),
        "supabase · execute_sql"
    );
    assert_eq!(
        summarize("Agent", &v(r#"{"description":"Revisar o diff"}"#), cwd),
        "Subagente: Revisar o diff"
    );
}

#[test]
fn diff_for_e_strip_ansi() {
    let v = |j: &str| serde_json::from_str::<Value>(j).unwrap();
    let edit = diff_for("Edit", &v(r#"{"old_string":"a\nb","new_string":"a\nc"}"#)).unwrap();
    assert_eq!(edit.len(), 3);
    assert_eq!(edit[1].kind, DiffKind::Removed);
    assert_eq!(edit[2].kind, DiffKind::Added);

    let write = diff_for("Write", &v(r#"{"content":"x\ny"}"#)).unwrap();
    assert_eq!(write.len(), 2);
    assert!(write.iter().all(|l| l.kind == DiffKind::Added));

    assert!(diff_for("Read", &v("{}")).is_none());
    assert_eq!(strip_ansi("\x1b[31mErro\x1b[0m normal"), "Erro normal");
}

/// Lê todas as sessões desta máquina e mostra contagens e tempos:
/// `cargo test transcricoes_reais --release -- --ignored --nocapture`.
#[test]
#[ignore]
fn transcricoes_reais() {
    let dir = crate::sources::claude_sessions::claude_dir()
        .unwrap()
        .join("projects");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    files.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)));
    for path in files.iter().take(8) {
        let start = std::time::Instant::now();
        let items = load(path, Path::new("")).unwrap();
        let tools = items.iter().filter(|i| matches!(i, Item::Tool(_))).count();
        let sem_resultado = items
            .iter()
            .filter(|i| matches!(i, Item::Tool(t) if t.result.is_none()))
            .count();
        println!(
            "{:>7.1} MB  {:>5} itens  {:>4} ferramentas ({} sem resultado)  {:?}",
            std::fs::metadata(path).unwrap().len() as f64 / 1e6,
            items.len(),
            tools,
            sem_resultado,
            start.elapsed()
        );
    }
    let vazias = files
        .iter()
        .filter(|p| load(p, Path::new("")).unwrap().is_empty())
        .count();
    println!("{} sessões, {vazias} sem itens", files.len());
}

/// Ferramentas de uma captura real do stream-json passada pelo `Live` (linhas do chat ao vivo).
fn live_tools(fixture: &str) -> Vec<Tool> {
    let path = format!(
        "{}/tests/fixtures/stream/{fixture}",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut live = Live::new(Vec::new(), Path::new(CWD));
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        if matches!(v["type"].as_str(), Some("assistant" | "user")) {
            live.push(&v);
        }
    }
    live.items
        .into_iter()
        .filter_map(|i| match i {
            Item::Tool(t) => Some(*t),
            _ => None,
        })
        .collect()
}

#[test]
fn pergunta_no_historico_mostra_opcoes_e_respostas() {
    let tools = live_tools("pergunta.ndjson");
    let ask = tools.iter().find(|t| t.name == "AskUserQuestion").unwrap();
    assert_eq!(ask.summary, "Perguntou: Qual cor? (+1)");
    assert!(
        ask.input
            .starts_with("Qual cor?\n  - Azul — Escolher a cor azul")
    );
    assert!(ask.input.contains("Quais frutas? (várias)"));
    let result = ask.result.as_ref().unwrap();
    assert_eq!(
        result.text,
        "Você respondeu:\nQual cor? → Verde\nQuais frutas? → Maçã, Pera"
    );
}

#[test]
fn plano_no_historico_mostra_texto_e_decisao() {
    let tools = live_tools("plano.ndjson");
    let plan = tools.iter().find(|t| t.name == "ExitPlanMode").unwrap();
    assert_eq!(plan.summary, "Propôs um plano");
    assert!(plan.input.starts_with("1. Criar o arquivo ola.txt"));
    assert_eq!(plan.result.as_ref().unwrap().text, "Plano aprovado");

    let tools = live_tools("plano-negado.ndjson");
    let denied = tools.iter().find(|t| t.name == "ExitPlanMode").unwrap();
    let result = denied.result.as_ref().unwrap();
    assert!(result.is_error);
    assert!(result.text.contains("continuar planejando"));
}
