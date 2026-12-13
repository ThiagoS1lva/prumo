//! Teclado do seletor de modelos (com o foco na busca): ↑↓ movem o destaque, Enter escolhe e
//! Alt+←/→ trocam o filtro. E os grupos recolhíveis, cujo estado vale enquanto o app estiver
//! aberto. As teclas são consumidas antes do campo de busca, que senão as usaria.

use std::collections::BTreeSet;

use super::sections::{PickerEntry, PickerFilter, Section, SectionKind};
use super::*;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Keys {
    /// -1 para ↑, +1 para ↓.
    pub vertical: i32,
    /// -1 para Alt+←, +1 para Alt+→.
    pub filter: i32,
    pub enter: bool,
}

pub(super) fn read_keys(ui: &Ui) -> Keys {
    ui.input_mut(|i| {
        let none = egui::Modifiers::NONE;
        let mut k = Keys::default();
        if i.consume_key(none, Key::ArrowDown) {
            k.vertical = 1;
        } else if i.consume_key(none, Key::ArrowUp) {
            k.vertical = -1;
        }
        if i.consume_key(egui::Modifiers::ALT, Key::ArrowRight) {
            k.filter = 1;
        } else if i.consume_key(egui::Modifiers::ALT, Key::ArrowLeft) {
            k.filter = -1;
        }
        k.enter = i.consume_key(none, Key::Enter);
        k
    })
}

/// O filtro vizinho na faixa, dando a volta nas pontas. Uma origem conta como o OpenCode.
pub(super) fn step_filter(
    options: &[PickerFilter],
    current: &PickerFilter,
    step: i32,
) -> Option<PickerFilter> {
    if options.is_empty() || step == 0 {
        return None;
    }
    let here = match current {
        PickerFilter::Origin(_) => &PickerFilter::Provider(Provider::Opencode),
        f => f,
    };
    let i = options.iter().position(|f| f == here).unwrap_or(0) as i32;
    let n = options.len() as i32;
    Some(options[(i + step).rem_euclid(n) as usize].clone())
}

/// Grupo que se recolhe pelo título: os de provider, fora da busca.
pub(super) fn collapsible(section: &Section) -> bool {
    section.kind == SectionKind::Provider
}

/// Linhas que o teclado percorre, como (seção, linha): as visíveis e que podem ser escolhidas.
pub(super) fn rows(
    sections: &[Section],
    collapsed: &BTreeSet<String>,
    allowed: impl Fn(&PickerEntry) -> bool,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (si, s) in sections.iter().enumerate() {
        if collapsible(s) && collapsed.contains(&s.title) {
            continue;
        }
        for (ei, e) in s.entries.iter().enumerate() {
            if allowed(e) {
                out.push((si, ei));
            }
        }
    }
    out
}

/// Move o destaque sem passar das pontas; sem destaque, ↓ vai para a primeira e ↑ para a última.
pub(super) fn move_highlight(current: Option<usize>, step: i32, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    match (current, step) {
        (_, 0) => current.map(|i| i.min(last)),
        (None, s) if s > 0 => Some(0),
        (None, _) => Some(last),
        (Some(i), s) if s > 0 => Some((i + 1).min(last)),
        (Some(i), _) => Some(i.saturating_sub(1).min(last)),
    }
}

/// Grupos recolhidos (pelo título), comuns a todos os painéis enquanto o app estiver aberto.
pub(super) fn collapsed_id() -> egui::Id {
    egui::Id::NULL.with("model_picker_collapsed")
}

pub(super) fn collapsed(ctx: &egui::Context) -> BTreeSet<String> {
    ctx.data(|d| d.get_temp(collapsed_id()).unwrap_or_default())
}

pub(super) fn toggle_collapsed(ctx: &egui::Context, title: &str) {
    ctx.data_mut(|d| {
        let set: &mut BTreeSet<String> = d.get_temp_mut_or_default(collapsed_id());
        if !set.remove(title) {
            set.insert(title.to_owned());
        }
    });
}
