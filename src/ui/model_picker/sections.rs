//! Montagem das seções do seletor de modelos, sem desenho: favoritos, grupos por provider
//! (o OpenCode por origem) e o resultado da busca. Separado da UI para testar filtro e busca.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickerTab {
    Favorites,
    Provider(Provider),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PickerEntry {
    pub provider: Provider,
    pub value: Option<String>,
    pub label: String,
    pub fav_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SectionKind {
    Favorites,
    Provider,
    Results,
}

/// Um grupo do seletor: título (vazio no resultado da busca), logo e as linhas.
#[derive(Debug)]
pub(super) struct Section {
    pub kind: SectionKind,
    pub logo: Option<Provider>,
    pub title: String,
    pub entries: Vec<PickerEntry>,
}

/// As seções na ordem de desenho. Com busca, uma só seção sem título com os resultados.
pub(super) fn sections(
    lang: Language,
    query: &str,
    favorites: &[String],
    b: &PickerBody<'_>,
) -> Vec<Section> {
    if !query.is_empty() {
        return vec![Section {
            kind: SectionKind::Results,
            logo: None,
            title: String::new(),
            entries: build_entries(lang, PickerTab::Favorites, query, &[], b),
        }];
    }
    let mut out = Vec::new();
    let favs = build_entries(lang, PickerTab::Favorites, "", favorites, b);
    if !favs.is_empty() {
        out.push(Section {
            kind: SectionKind::Favorites,
            logo: None,
            title: lang.t("Favoritos", "Favorites").to_owned(),
            entries: favs,
        });
    }
    for p in Provider::ALL {
        if !b.can_switch_provider && p != b.provider {
            continue;
        }
        let models = build_entries(lang, PickerTab::Provider(p), "", &[], b);
        if p != Provider::Opencode {
            out.push(Section {
                kind: SectionKind::Provider,
                logo: Some(p),
                title: p.label().to_owned(),
                entries: models,
            });
            continue;
        }
        let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
        for entry in models {
            if let Some(upstream) = upstream_of(entry.value.as_deref()) {
                groups.entry(upstream.to_owned()).or_default().push(entry);
            }
        }
        out.extend(groups.into_iter().map(|(upstream, entries)| Section {
            kind: SectionKind::Provider,
            logo: Some(p),
            title: format!("OpenCode · {upstream}"),
            entries,
        }));
    }
    out
}

/// Origem de um modelo do OpenCode (`"openai"` em `"openai/gpt-x"`).
pub(super) fn upstream_of(value: Option<&str>) -> Option<&str> {
    value?.split_once('/').map(|(p, _)| p)
}

pub(super) fn build_entries(
    lang: Language,
    tab: PickerTab,
    query: &str,
    favorites: &[String],
    b: &PickerBody<'_>,
) -> Vec<PickerEntry> {
    let (claude_models, agy_models, codex_models) = (b.claude_models, b.agy_models, b.codex_models);
    let mut all: Vec<PickerEntry> = Vec::new();
    let push_list = |list: &[SelectOption], provider: Provider, dst: &mut Vec<PickerEntry>| {
        for opt in list {
            dst.push(PickerEntry {
                provider,
                fav_key: favorite_key(provider, opt.value.as_deref()),
                value: opt.value.clone(),
                label: opt.label.clone(),
            });
        }
    };

    if !query.is_empty() {
        push_list(claude_models, Provider::Claude, &mut all);
        push_list(agy_models, Provider::Antigravity, &mut all);
        push_list(codex_models, Provider::Codex, &mut all);
        push_list(b.opencode_models, Provider::Opencode, &mut all);
        for entry in &mut all {
            if entry.provider == Provider::Opencode {
                entry.label = origin(&entry.label, entry.value.as_deref());
            }
        }
        all.retain(|e| {
            e.label.to_lowercase().contains(query)
                || e.fav_key.to_lowercase().contains(query)
                || e.provider.label().to_lowercase().contains(query)
        });
        return all;
    }

    match tab {
        PickerTab::Favorites => {
            for key in favorites {
                let Some((p, val)) = parse_favorite_key(key) else {
                    continue;
                };
                let list = match p {
                    Provider::Claude => claude_models,
                    Provider::Antigravity => agy_models,
                    Provider::Opencode if b.opencode_models.iter().any(|o| o.value == val) => {
                        b.opencode_models
                    }
                    Provider::Opencode => continue,
                    Provider::Codex => codex_models,
                };
                let label = list
                    .iter()
                    .find(|o| o.value == val)
                    .map(|o| o.label.clone())
                    .unwrap_or_else(|| default_model_label(lang, p, val.as_deref()));
                let label = if p == Provider::Opencode {
                    origin(&label, val.as_deref())
                } else {
                    label
                };
                all.push(PickerEntry {
                    provider: p,
                    value: val,
                    label,
                    fav_key: key.clone(),
                });
            }
            all
        }
        PickerTab::Provider(p) => {
            let list = match p {
                Provider::Claude => claude_models,
                Provider::Antigravity => agy_models,
                Provider::Opencode => b.opencode_models,
                Provider::Codex => codex_models,
            };
            push_list(list, p, &mut all);
            all
        }
    }
}

fn origin(label: &str, value: Option<&str>) -> String {
    match upstream_of(value) {
        Some(p) => format!("{p} · {label}"),
        _ => label.into(),
    }
}
