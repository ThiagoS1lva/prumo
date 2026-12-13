use super::*;

#[test]
fn opencode_favoritos_busca_e_variantes() {
    let lang = Language::PtBr;
    let key = favorite_key(Provider::Opencode, Some("origem/org/modelo"));
    assert_eq!(key, "opencode:origem/org/modelo");
    assert_eq!(
        parse_favorite_key(&key),
        Some((Provider::Opencode, Some("origem/org/modelo".into())))
    );
    assert!(parse_favorite_key("opencode:sem-origem").is_none());
    let options = [SelectOption {
        value: Some("origem/org/modelo".into()),
        label: "Rápido".into(),
    }];
    let mut body = PickerBody {
        id: "teste",
        state_id: egui::Id::NULL,
        provider: Provider::Opencode,
        model: &None,
        effort: &None,
        can_switch_provider: true,
        claude_models: &[],
        agy_models: &[],
        codex_models: &[],
        opencode_models: &options,
        oc_status: None,
        efforts: &[],
    };
    for query in ["origem", "rápido", "org/modelo", "opencode"] {
        let rows = build_entries(lang, PickerTab::Favorites, query, &[], &body);
        assert_eq!(rows[0].fav_key, key);
    }
    let favs = [key];
    let favorites = build_entries(lang, PickerTab::Favorites, "", &favs, &body);
    assert_eq!(favorites[0].label, "origem · Rápido");
    body.opencode_models = &[];
    assert!(build_entries(lang, PickerTab::Favorites, "", &favs, &body).is_empty());
    let mut model = Model {
        label: "Rápido".into(),
        variants: vec![],
    };
    assert!(oc_efforts(lang, Some(&model), &options, false).is_empty());
    model.variants = vec!["baixo".into(), "alto".into()];
    let variants = oc_efforts(lang, Some(&model), &[], false);
    assert_eq!(variants.len(), 3);
    assert_eq!(variants[0].value.as_deref(), Some("default"));
    assert_eq!(oc_efforts(lang, Some(&model), &variants, true), variants);
}

fn opt(value: Option<&str>, label: &str) -> SelectOption {
    SelectOption {
        value: value.map(Into::into),
        label: label.into(),
    }
}

/// Catálogo fictício com os quatro providers e duas origens no OpenCode.
struct Lists {
    claude: Vec<SelectOption>,
    agy: Vec<SelectOption>,
    codex: Vec<SelectOption>,
    oc: Vec<SelectOption>,
}

fn lists() -> Lists {
    Lists {
        claude: vec![
            opt(None, "Padrão"),
            opt(Some("opus"), "Opus"),
            opt(Some("haiku"), "Haiku"),
        ],
        agy: vec![opt(None, "Padrão"), opt(Some("neon"), "Gemini Neon")],
        codex: vec![opt(None, "Padrão do Codex"), opt(Some("luna"), "GPT Luna")],
        oc: vec![
            opt(Some("zeta/rapido"), "Rápido"),
            opt(Some("alfa/grande"), "Grande"),
            opt(Some("alfa/medio"), "Médio"),
        ],
    }
}

fn body<'a>(l: &'a Lists, provider: Provider, can_switch: bool) -> PickerBody<'a> {
    PickerBody {
        id: "teste",
        state_id: egui::Id::NULL,
        provider,
        model: &None,
        effort: &None,
        can_switch_provider: can_switch,
        claude_models: &l.claude,
        agy_models: &l.agy,
        codex_models: &l.codex,
        opencode_models: &l.oc,
        oc_status: None,
        efforts: &[],
    }
}

fn titles(sections: &[sections::Section]) -> Vec<&str> {
    sections.iter().map(|s| s.title.as_str()).collect()
}

#[test]
fn secoes_em_conversa_nova_agrupam_por_provider_e_origem() {
    let l = lists();
    let favs = [
        "claude:haiku".to_string(),
        "opencode:zeta/rapido".to_string(),
    ];
    let s = sections::sections(
        Language::PtBr,
        "",
        Saved {
            favorites: &favs,
            recents: &[],
        },
        &PickerFilter::All,
        &body(&l, Provider::Claude, true),
    );
    assert_eq!(
        titles(&s),
        [
            "Favoritos",
            "Claude",
            "Antigravity",
            "Codex",
            "OpenCode · alfa",
            "OpenCode · zeta"
        ]
    );
    assert_eq!(s[0].kind, SectionKind::Favorites);
    assert_eq!(s[0].entries[1].label, "zeta · Rápido");
    assert_eq!(s[4].entries.len(), 2);
}

#[test]
fn secoes_em_conversa_iniciada_mostram_so_o_provider_atual() {
    let l = lists();
    let favs = ["codex:luna".to_string()];
    let s = sections::sections(
        Language::PtBr,
        "",
        Saved {
            favorites: &favs,
            recents: &[],
        },
        &PickerFilter::All,
        &body(&l, Provider::Claude, false),
    );
    assert_eq!(titles(&s), ["Favoritos", "Claude"]);
    let s = sections::sections(
        Language::En,
        "",
        Saved::default(),
        &PickerFilter::All,
        &body(&l, Provider::Opencode, false),
    );
    assert_eq!(titles(&s), ["OpenCode · alfa", "OpenCode · zeta"]);
}

#[test]
fn busca_junta_os_resultados_numa_secao_sem_titulo() {
    let l = lists();
    let s = sections::sections(
        Language::PtBr,
        "alfa",
        Saved::default(),
        &PickerFilter::All,
        &body(&l, Provider::Claude, true),
    );
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, SectionKind::Results);
    assert!(s[0].title.is_empty());
    let labels: Vec<_> = s[0].entries.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["alfa · Grande", "alfa · Médio"]);
}

fn with(
    l: &Lists,
    provider: Provider,
    can_switch: bool,
    query: &str,
    f: &PickerFilter,
) -> Vec<String> {
    let favs = [
        "claude:haiku".to_string(),
        "opencode:zeta/rapido".to_string(),
    ];
    let s = sections::sections(
        Language::PtBr,
        query,
        Saved {
            favorites: &favs,
            recents: &[],
        },
        f,
        &body(l, provider, can_switch),
    );
    s.iter()
        .flat_map(|s| s.entries.iter().map(|e| e.fav_key.clone()))
        .collect()
}

#[test]
fn filtro_mostra_so_o_grupo_escolhido_com_e_sem_busca() {
    let l = lists();
    let f = PickerFilter::Provider(Provider::Antigravity);
    assert_eq!(
        with(&l, Provider::Claude, true, "", &f),
        ["antigravity:", "antigravity:neon"]
    );
    assert_eq!(
        with(&l, Provider::Claude, true, "neon", &f),
        ["antigravity:neon"]
    );
    assert!(with(&l, Provider::Claude, true, "opus", &f).is_empty());
    let favs = with(&l, Provider::Claude, true, "", &PickerFilter::Favorites);
    assert_eq!(favs, ["claude:haiku", "opencode:zeta/rapido"]);
    assert_eq!(
        with(&l, Provider::Claude, true, "r", &PickerFilter::Favorites),
        ["opencode:zeta/rapido"]
    );
    let origin = PickerFilter::Origin("alfa".into());
    assert_eq!(
        with(&l, Provider::Claude, true, "", &origin),
        ["opencode:alfa/grande", "opencode:alfa/medio"]
    );
    assert_eq!(
        with(&l, Provider::Claude, true, "o", &origin),
        ["opencode:alfa/medio", "opencode:alfa/grande"]
    );
    let s = sections::sections(
        Language::PtBr,
        "",
        Saved::default(),
        &origin,
        &body(&l, Provider::Claude, true),
    );
    assert_eq!(titles(&s), ["OpenCode · alfa"]);
}

#[test]
fn filtro_guardado_cai_em_todos_quando_nao_se_aplica() {
    let l = lists();
    let codex = PickerFilter::Provider(Provider::Codex);
    for f in [
        PickerFilter::All,
        PickerFilter::Favorites,
        codex.clone(),
        PickerFilter::Origin("x".into()),
    ] {
        assert_eq!(PickerFilter::from_key(&f.key()), f);
    }
    assert_eq!(PickerFilter::from_key("desconhecido"), PickerFilter::All);
    assert_eq!(PickerFilter::from_key("opencode/"), PickerFilter::All);
    let started = body(&l, Provider::Claude, false);
    assert!(filter::filter_options(&started).is_empty());
    assert_eq!(
        sections::effective_filter(&codex, &started),
        PickerFilter::All
    );
    let new = body(&l, Provider::Claude, true);
    assert_eq!(filter::filter_options(&new).len(), 6);
    assert_eq!(sections::effective_filter(&codex, &new), codex);
    let gone = PickerFilter::Origin("sumiu".into());
    assert_eq!(
        sections::effective_filter(&gone, &new),
        PickerFilter::Provider(Provider::Opencode)
    );
    let mut no_oc = body(&l, Provider::Claude, true);
    no_oc.opencode_models = &[];
    assert_eq!(filter::filter_options(&no_oc).len(), 5);
    let oc = PickerFilter::Provider(Provider::Opencode);
    assert_eq!(sections::effective_filter(&oc, &no_oc), PickerFilter::All);
}

#[test]
fn contagem_por_filtro_nao_repete_favoritos_em_todos() {
    let l = lists();
    let b = body(&l, Provider::Claude, true);
    let favs = ["claude:haiku".to_string()];
    let n = |q: &str, f: &PickerFilter| {
        sections::count(
            Language::PtBr,
            q,
            Saved {
                favorites: &favs,
                recents: &[],
            },
            f,
            &b,
        )
    };
    assert_eq!(n("", &PickerFilter::All), 10);
    assert_eq!(n("", &PickerFilter::Favorites), 1);
    assert_eq!(n("", &PickerFilter::Provider(Provider::Opencode)), 3);
    assert_eq!(n("alfa", &PickerFilter::All), 2);
    assert_eq!(n("alfa", &PickerFilter::Provider(Provider::Claude)), 0);
}

#[test]
fn recentes_aparecem_em_todos_sem_repetir_favoritos() {
    let l = lists();
    let mut config = crate::config::Config::default();
    for key in [
        "claude:opus",
        "codex:luna",
        "claude:haiku",
        "antigravity:neon",
        "claude:opus",
    ] {
        config.remember_model(key.into());
    }
    assert_eq!(
        config.recent_models,
        [
            "claude:opus",
            "antigravity:neon",
            "claude:haiku",
            "codex:luna"
        ]
    );
    for n in 0..10 {
        config.remember_model(format!("claude:m{n}"));
    }
    assert_eq!(config.recent_models.len(), 8);
    let recents = [
        "claude:opus",
        "antigravity:neon",
        "claude:haiku",
        "codex:luna",
    ]
    .map(String::from);
    let favorites = ["claude:haiku".to_string()];
    let saved = Saved {
        favorites: &favorites,
        recents: &recents,
    };
    let b = body(&l, Provider::Claude, true);
    let s = sections::sections(Language::PtBr, "", saved, &PickerFilter::All, &b);
    assert_eq!(titles(&s)[..3], ["Favoritos", "Recentes", "Claude"]);
    let keys: Vec<_> = s[1].entries.iter().map(|e| e.fav_key.as_str()).collect();
    assert_eq!(keys, ["claude:opus", "antigravity:neon", "codex:luna"]);
    assert_eq!(s[1].kind, SectionKind::Recents);
    let n = sections::count(Language::PtBr, "", saved, &PickerFilter::All, &b);
    assert_eq!(n, 10);
    for f in [
        PickerFilter::Favorites,
        PickerFilter::Provider(Provider::Claude),
    ] {
        let s = sections::sections(Language::PtBr, "", saved, &f, &b);
        assert!(s.iter().all(|s| s.kind != SectionKind::Recents));
    }
    let s = sections::sections(Language::PtBr, "o", saved, &PickerFilter::All, &b);
    assert_eq!(s.len(), 1);
}

#[test]
fn busca_ordena_por_relevancia_e_aceita_letras_em_ordem() {
    let mut l = lists();
    l.claude = vec![
        opt(Some("sonnet"), "Sonnet 5.5"),
        opt(Some("opus"), "Opus 5.5"),
        opt(Some("fable"), "Fable Opus Mini"),
    ];
    l.agy = vec![opt(Some("neon"), "Gemini Neon")];
    let b = body(&l, Provider::Claude, true);
    let keys = |q: &str| -> Vec<String> {
        let s = sections::sections(Language::PtBr, q, Saved::default(), &PickerFilter::All, &b);
        s[0].entries.iter().map(|e| e.fav_key.clone()).collect()
    };
    // Começo do nome, começo de palavra e, por fim, as letras em ordem.
    assert_eq!(keys("opus"), ["claude:opus", "claude:fable"]);
    assert_eq!(keys("o55"), ["claude:opus"]);
    // Várias palavras: todas precisam casar.
    assert_eq!(keys("opus mini"), ["claude:fable"]);
    assert!(keys("opus neon").is_empty());
    // O identificador conta depois do nome: "neon" está no nome, "antigravity" só no provider.
    assert_eq!(keys("antigravity"), ["antigravity:neon"]);
    assert_eq!(keys("ne"), ["antigravity:neon", "claude:sonnet"]);
}

#[test]
fn teclado_percorre_linhas_visiveis_e_filtros_em_volta() {
    let opts = [
        PickerFilter::All,
        PickerFilter::Favorites,
        PickerFilter::Provider(Provider::Claude),
        PickerFilter::Provider(Provider::Opencode),
    ];
    let step = |f: &PickerFilter, s| nav::step_filter(&opts, f, s);
    assert_eq!(step(&PickerFilter::All, -1), Some(opts[3].clone()));
    assert_eq!(step(&opts[3], 1), Some(PickerFilter::All));
    assert_eq!(
        step(&PickerFilter::Origin("alfa".into()), -1),
        Some(opts[2].clone())
    );
    assert_eq!(step(&PickerFilter::All, 0), None);
    assert_eq!(nav::step_filter(&[], &PickerFilter::All, 1), None);

    assert_eq!(nav::move_highlight(None, 1, 3), Some(0));
    assert_eq!(nav::move_highlight(None, -1, 3), Some(2));
    assert_eq!(nav::move_highlight(Some(2), 1, 3), Some(2));
    assert_eq!(nav::move_highlight(Some(0), -1, 3), Some(0));
    assert_eq!(nav::move_highlight(Some(5), 0, 3), Some(2));
    assert_eq!(nav::move_highlight(Some(1), 1, 0), None);

    let l = lists();
    let b = body(&l, Provider::Claude, false);
    let favs = ["codex:luna".to_string()];
    let saved = Saved {
        favorites: &favs,
        recents: &[],
    };
    let s = sections::sections(Language::PtBr, "", saved, &PickerFilter::All, &b);
    // Conversa iniciada: o favorito do Codex aparece, mas o teclado pula (não dá para escolher).
    let all = nav::rows(&s, &Default::default(), |e| e.provider == Provider::Claude);
    assert_eq!(all, [(1, 0), (1, 1), (1, 2)]);
    let closed = std::collections::BTreeSet::from(["Claude".to_string()]);
    assert!(nav::rows(&s, &closed, |_| true) == [(0, 0)]);
    assert!(!nav::collapsible(&s[0]));
}
