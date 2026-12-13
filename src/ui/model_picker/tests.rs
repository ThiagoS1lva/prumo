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
    let s = sections::sections(Language::PtBr, "", &favs, &body(&l, Provider::Claude, true));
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
        &favs,
        &body(&l, Provider::Claude, false),
    );
    assert_eq!(titles(&s), ["Favoritos", "Claude"]);
    let s = sections::sections(Language::En, "", &[], &body(&l, Provider::Opencode, false));
    assert_eq!(titles(&s), ["OpenCode · alfa", "OpenCode · zeta"]);
}

#[test]
fn busca_junta_os_resultados_numa_secao_sem_titulo() {
    let l = lists();
    let s = sections::sections(
        Language::PtBr,
        "alfa",
        &[],
        &body(&l, Provider::Claude, true),
    );
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, SectionKind::Results);
    assert!(s[0].title.is_empty());
    let labels: Vec<_> = s[0].entries.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["alfa · Grande", "alfa · Médio"]);
}
