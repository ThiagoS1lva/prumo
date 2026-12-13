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
    Recents,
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

/// Filtro do seletor (segmentado abaixo da busca). Guardado em `Config::model_picker_filter`
/// pela chave: `""`, `"favorites"`, o slug do provider ou `"opencode/<origem>"`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum PickerFilter {
    #[default]
    All,
    Favorites,
    Provider(Provider),
    /// Uma origem do OpenCode (`"openai"` em `"openai/gpt-x"`).
    Origin(String),
}

impl PickerFilter {
    pub fn key(&self) -> String {
        match self {
            Self::All => String::new(),
            Self::Favorites => "favorites".into(),
            Self::Provider(p) => p.slug().into(),
            Self::Origin(o) => format!("{}/{o}", Provider::Opencode.slug()),
        }
    }

    pub fn from_key(key: &str) -> Self {
        if key == "favorites" {
            return Self::Favorites;
        }
        if let Some((p, o)) = key.split_once('/')
            && p == Provider::Opencode.slug()
            && !o.is_empty()
        {
            return Self::Origin(o.into());
        }
        Provider::from_slug(key).map_or(Self::All, Self::Provider)
    }

    /// Provider do filtro (a origem conta como OpenCode).
    pub fn provider(&self) -> Option<Provider> {
        match self {
            Self::Provider(p) => Some(*p),
            Self::Origin(_) => Some(Provider::Opencode),
            _ => None,
        }
    }

    fn shows(&self, provider: Provider) -> bool {
        self.provider().is_none_or(|p| p == provider) && *self != Self::Favorites
    }

    fn accepts(&self, e: &PickerEntry, favorites: &[String]) -> bool {
        match self {
            Self::All => true,
            Self::Favorites => favorites.contains(&e.fav_key),
            Self::Provider(p) => e.provider == *p,
            Self::Origin(o) => {
                e.provider == Provider::Opencode && upstream_of(e.value.as_deref()) == Some(o)
            }
        }
    }
}

/// Providers que aparecem no seletor: todos numa conversa nova (o OpenCode só com modelos
/// ou com o catálogo carregando), senão só o da conversa.
pub(super) fn available_providers(b: &PickerBody<'_>) -> Vec<Provider> {
    Provider::ALL
        .into_iter()
        .filter(|&p| b.can_switch_provider || p == b.provider)
        .filter(|&p| {
            p != Provider::Opencode || !b.opencode_models.is_empty() || b.oc_status.is_some()
        })
        .collect()
}

/// Origens do OpenCode em ordem alfabética, sem repetir.
pub(super) fn origins(b: &PickerBody<'_>) -> Vec<String> {
    let set: std::collections::BTreeSet<_> = b
        .opencode_models
        .iter()
        .filter_map(|m| upstream_of(m.value.as_deref()))
        .collect();
    set.into_iter().map(Into::into).collect()
}

/// O filtro guardado, trocado por "Todos" quando não se aplica a esta lista (sem a faixa do
/// filtro, com o provider fora da conversa ou com uma origem que o catálogo não tem mais).
pub(super) fn effective_filter(saved: &PickerFilter, b: &PickerBody<'_>) -> PickerFilter {
    let providers = available_providers(b);
    if providers.len() < 2 {
        return PickerFilter::All;
    }
    match saved {
        PickerFilter::Origin(o) if !b.opencode_models.is_empty() && !origins(b).contains(o) => {
            PickerFilter::Provider(Provider::Opencode)
        }
        f if f.provider().is_some_and(|p| !providers.contains(&p)) => PickerFilter::All,
        f => f.clone(),
    }
}

/// Favoritos e recentes guardados na config (chaves de `favorite_key`).
#[derive(Clone, Copy, Default)]
pub(super) struct Saved<'a> {
    pub favorites: &'a [String],
    pub recents: &'a [String],
}

/// Quantos recentes aparecem (os que não estão nos Favoritos).
const RECENTS: usize = 3;

/// Quantos modelos cada filtro mostra (com a busca, quantos resultados): o que vai no
/// segmento e na dica. Em "Todos" os favoritos e recentes não contam duas vezes.
pub(super) fn count(
    lang: Language,
    query: &str,
    saved: Saved<'_>,
    filter: &PickerFilter,
    b: &PickerBody<'_>,
) -> usize {
    sections(lang, query, saved, filter, b)
        .iter()
        .filter(|s| match s.kind {
            SectionKind::Favorites => *filter == PickerFilter::Favorites,
            SectionKind::Recents => false,
            _ => true,
        })
        .map(|s| s.entries.len())
        .sum()
}

/// As seções na ordem de desenho. Com busca, uma só seção sem título com os resultados.
pub(super) fn sections(
    lang: Language,
    query: &str,
    saved: Saved<'_>,
    filter: &PickerFilter,
    b: &PickerBody<'_>,
) -> Vec<Section> {
    let favorites = saved.favorites;
    if !query.is_empty() {
        let mut entries = build_entries(lang, PickerTab::Favorites, query, &[], b);
        entries.retain(|e| filter.accepts(e, favorites));
        return vec![Section {
            kind: SectionKind::Results,
            logo: None,
            title: String::new(),
            entries,
        }];
    }
    let mut out = Vec::new();
    let favs = build_entries(lang, PickerTab::Favorites, "", favorites, b);
    if matches!(filter, PickerFilter::All | PickerFilter::Favorites) && !favs.is_empty() {
        out.push(Section {
            kind: SectionKind::Favorites,
            logo: None,
            title: lang.t("Favoritos", "Favorites").to_owned(),
            entries: favs,
        });
    }
    if *filter == PickerFilter::All {
        let mut recents = build_entries(lang, PickerTab::Favorites, "", saved.recents, b);
        recents.retain(|e| !favorites.contains(&e.fav_key));
        recents.truncate(RECENTS);
        if !recents.is_empty() {
            out.push(Section {
                kind: SectionKind::Recents,
                logo: None,
                title: lang.t("Recentes", "Recent").to_owned(),
                entries: recents,
            });
        }
    }
    for p in Provider::ALL {
        if !b.can_switch_provider && p != b.provider || !filter.shows(p) {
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
            if let Some(upstream) = upstream_of(entry.value.as_deref())
                && !matches!(filter, PickerFilter::Origin(o) if o != upstream)
            {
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
        let mut scored: Vec<_> = all
            .into_iter()
            .filter_map(|e| Some((score(query, &e)?, e)))
            .collect();
        // Estável: no empate vale a ordem dos providers e do catálogo.
        scored.sort_by_key(|(score, _)| *score);
        return scored.into_iter().map(|(_, e)| e).collect();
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

/// Relevância de um modelo na busca (menor vem antes); `None` se algum termo não casa.
/// Cada termo vale 0 se o nome começa com ele, 1 se uma palavra começa, 2 se o nome contém,
/// 3 se só o identificador ou o provider contêm e 4 se as letras aparecem em ordem.
pub(super) fn score(query: &str, e: &PickerEntry) -> Option<u32> {
    let label = e.label.to_lowercase();
    let key = e.fav_key.to_lowercase();
    let provider = e.provider.label().to_lowercase();
    query.split_whitespace().try_fold(0, |total, term| {
        let s = if label.starts_with(term) {
            0
        } else if label
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(term))
        {
            1
        } else if label.contains(term) {
            2
        } else if key.contains(term) || provider.contains(term) {
            3
        } else if in_order(term, &label) {
            4
        } else {
            return None;
        };
        Some(total + s)
    })
}

/// As letras de `term` aparecem em `text` nessa ordem, a primeira no começo de uma palavra
/// (`"o55"` acha `"opus 5.5"`, mas não `"sonnet 5.5"`).
fn in_order(term: &str, text: &str) -> bool {
    let mut letters = term.chars();
    let Some(first) = letters.next() else {
        return true;
    };
    let rest: Vec<char> = letters.collect();
    let text: Vec<char> = text.chars().collect();
    (0..text.len())
        .filter(|&i| text[i] == first && (i == 0 || !text[i - 1].is_alphanumeric()))
        .any(|i| {
            let mut tail = text[i + 1..].iter();
            rest.iter().all(|c| tail.any(|t| t == c))
        })
}

fn origin(label: &str, value: Option<&str>) -> String {
    match upstream_of(value) {
        Some(p) => format!("{p} · {label}"),
        _ => label.into(),
    }
}
