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
