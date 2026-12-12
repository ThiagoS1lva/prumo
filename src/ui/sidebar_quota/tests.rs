use super::*;
use chrono::Local;

fn claude() -> ProviderUsage {
    crate::sources::claude_usage::parse(
        include_str!("../../../tests/fixtures/usage/claude-usage.json"),
        Local::now(),
    )
    .unwrap()
}

fn agy() -> ProviderUsage {
    crate::sources::agy_usage::parse(include_str!("../../../tests/fixtures/usage/agy-usage.json"))
        .unwrap()
}

fn window(kind: WindowKind, used: f64, not_started: bool) -> UsageWindow {
    UsageWindow {
        label: kind_label(kind, Language::PtBr).into(),
        kind,
        used_percent: used,
        resets_at: None,
        not_started,
    }
}

#[test]
fn janela_mais_cheia_ignora_nao_iniciada_e_desempata_pela_semanal() {
    let usage = ProviderUsage {
        groups: vec![UsageGroup {
            name: None,
            windows: vec![
                window(WindowKind::Session, 40.0, false),
                window(WindowKind::Weekly, 40.0, false),
                window(WindowKind::Session, 95.0, true),
            ],
        }],
        details: None,
        spend: None,
    };
    let w = fullest_window(&usage).unwrap();
    assert_eq!(w.kind, WindowKind::Weekly);
    assert_eq!(w.used_percent, 40.0);
}

#[test]
fn grupo_do_antigravity_segue_a_familia_do_modelo() {
    let usage = agy();
    let name = |m: Option<&str>| agy_group(&usage, m).and_then(|g| g.name.clone());
    assert_eq!(name(Some("gemini-4-hydrogen")).as_deref(), Some("Gemini"));
    assert_eq!(
        name(Some("claude-sonnet-5-5")).as_deref(),
        Some("Claude/GPT")
    );
    assert_eq!(name(Some("gpt-6")).as_deref(), Some("Claude/GPT"));
    // Sem modelo: o grupo com a janela mais cheia (na fixture, Claude/GPT com 80% na semana).
    assert_eq!(name(None).as_deref(), Some("Claude/GPT"));
}

#[test]
fn linhas_com_claude_ativo() {
    let (c, a) = (claude(), agy());
    let rows = sidebar_quota_rows(
        Provider::Claude,
        None,
        &[
            (Provider::Claude, UsageView::Ready(&c)),
            (Provider::Antigravity, UsageView::Ready(&a)),
            (Provider::Codex, UsageView::Failed),
        ],
        Language::PtBr,
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter()
            .map(|r| (r.provider, r.label, r.other))
            .collect::<Vec<_>>(),
        vec![
            (Provider::Claude, "Sessão", false),
            (Provider::Claude, "Semana", false),
            (Provider::Antigravity, "Semana", true),
        ]
    );
    // A mais cheia do Antigravity na fixture: semanal do Claude/GPT (80% restante).
    assert!((rows[2].window.unwrap().used_percent - 20.0).abs() < 1.0);
}

#[test]
fn linhas_com_antigravity_ativo_e_janela_nao_iniciada() {
    let (c, a) = (claude(), agy());
    let rows = sidebar_quota_rows(
        Provider::Antigravity,
        Some("claude-sonnet-5-5"),
        &[
            (Provider::Claude, UsageView::Ready(&c)),
            (Provider::Antigravity, UsageView::Ready(&a)),
            (Provider::Codex, UsageView::Failed),
        ],
        Language::PtBr,
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].provider, Provider::Antigravity);
    assert_eq!(rows[0].label, "Sessão");
    // A sessão do Claude/GPT na fixture não começou (reset em 1970).
    assert!(rows[0].window.unwrap().not_started);
    assert_eq!(rows[1].label, "Semana");
    assert_eq!(rows[2].provider, Provider::Claude);
    assert!(rows[2].other);
}

#[test]
fn linhas_com_codex_ativo() {
    let (c, a) = (claude(), agy());
    let codex = crate::sources::codex_usage::parse(include_str!(
        "../../../tests/fixtures/usage/codex-ratelimits.json"
    ))
    .unwrap();
    let rows = sidebar_quota_rows(
        Provider::Codex,
        None,
        &[
            (Provider::Claude, UsageView::Ready(&c)),
            (Provider::Antigravity, UsageView::Ready(&a)),
            (Provider::Codex, UsageView::Ready(&codex)),
        ],
        Language::PtBr,
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].provider, Provider::Codex);
    assert_eq!(rows[0].label, "Sessão");
    assert_eq!(rows[1].label, "Semana");
    assert!(rows[2].other);
}

#[test]
fn dados_ausentes_viram_linha_de_espera() {
    let c = claude();
    let rows = sidebar_quota_rows(
        Provider::Antigravity,
        None,
        &[
            (Provider::Claude, UsageView::Ready(&c)),
            (Provider::Antigravity, UsageView::Loading),
            (Provider::Codex, UsageView::Failed),
        ],
        Language::PtBr,
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].placeholder, Some("Lendo…"));
    assert!(!rows[0].other);
    assert!(rows[1].other);

    let rows = sidebar_quota_rows(
        Provider::Claude,
        None,
        &[
            (Provider::Claude, UsageView::Failed),
            (Provider::Antigravity, UsageView::Loading),
            (Provider::Codex, UsageView::Failed),
        ],
        Language::PtBr,
    );
    assert_eq!(rows[0].placeholder, Some("Indisponível"));
    assert_eq!(rows[1].placeholder, Some("Lendo…"));
}

fn opencode_spend(session: f64, weekly: f64) -> ProviderUsage {
    ProviderUsage {
        spend: Some(Spend {
            session,
            weekly,
            monthly: weekly * 3.0,
        }),
        ..ProviderUsage::default()
    }
}

#[test]
fn opencode_estimado_mostra_dolares_sem_barra_e_nao_disputa_a_terceira_linha() {
    let (c, oc) = (claude(), opencode_spend(0.5, 4.25));
    let views = [
        (Provider::Claude, UsageView::Ready(&c)),
        (Provider::Antigravity, UsageView::Failed),
        (Provider::Codex, UsageView::Failed),
        (Provider::Opencode, UsageView::Ready(&oc)),
    ];
    let rows = sidebar_quota_rows(Provider::Opencode, None, &views, Language::PtBr);
    assert_eq!(rows.len(), 3);
    assert_eq!((rows[0].label, rows[0].spend), ("Sessão", Some(0.5)));
    assert_eq!((rows[1].label, rows[1].spend), ("Semana", Some(4.25)));
    assert!(rows[0].window.is_none() && rows[1].window.is_none());
    assert_eq!(rows[2].provider, Provider::Claude);
    assert!(rows[2].other);

    // Com outro agente ativo, o gasto estimado nunca vira "a janela mais cheia".
    let rows = sidebar_quota_rows(Provider::Codex, None, &views, Language::PtBr);
    assert_eq!(rows.last().unwrap().provider, Provider::Claude);

    let zero = opencode_spend(0.0, 0.0);
    let rows = sidebar_quota_rows(
        Provider::Opencode,
        None,
        &[(Provider::Opencode, UsageView::Ready(&zero))],
        Language::En,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].placeholder, Some("No quota data"));
}

#[test]
fn opencode_oficial_usa_sessao_e_semana_e_esconde_o_mes() {
    let mut official = crate::sources::opencode_usage::parse_limits(
        &serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/limites-simulado.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let rows = sidebar_quota_rows(
        Provider::Opencode,
        None,
        &[(Provider::Opencode, UsageView::Ready(&official))],
        Language::PtBr,
    );
    assert_eq!(
        rows.iter().map(|r| r.label).collect::<Vec<_>>(),
        ["Sessão", "Semana"]
    );
    // Só o mês cheio: não aparece na sidebar.
    official.groups[0]
        .windows
        .retain(|w| w.kind == WindowKind::Monthly);
    official.groups[0].windows[0].used_percent = 99.0;
    assert!(fullest_window(&official).is_none());
}
