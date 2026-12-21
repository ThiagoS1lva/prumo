//! Agrupamento de conversas de subagentes na sidebar abaixo da conversa coordenadora.
//!
//! Threads vinculadas em `LinkIndex` ficam ocultas da lista principal (exceto durante busca ou
//! quando a conversa pai não existe mais) e aparecem num dropdown recolhível logo abaixo da
//! conversa do orquestrador, inclusive para providers mistos e sessões em worktrees.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Stroke};

use crate::app::Action;
use crate::chat::session::ChatSession;
use crate::i18n::Language;
use crate::model::{Provider, Thread};
use crate::orchestration::domain::TaskId;
use crate::orchestration::links::{ChildLink, LinkIndex};
use crate::orchestration::projection::UiCommand;
use crate::ui::style;

/// IDs das conversas que podem agrupar subagentes: existentes (histórico ou ao vivo) e
/// visíveis na lista. Pai apagado ou arquivado não esconde os filhos, que voltam à lista.
pub(super) fn existing_root_ids(
    threads: &[Thread],
    chats: &HashMap<String, ChatSession>,
    hidden: &HashSet<String>,
) -> HashSet<String> {
    use crate::orchestration::links::root_key;
    let mut roots = HashSet::new();
    let mut owners = HashMap::new();
    for (provider, id) in threads
        .iter()
        .map(|t| (t.provider, t.id.as_str()))
        .chain(chats.iter().map(|(id, c)| (c.provider, id.as_str())))
    {
        let key = root_key(provider, id);
        // Só agrupa vínculos antigos se o ID não for ambíguo, mesmo com um pai oculto.
        let owner = owners.entry(id).or_insert(Some(provider));
        if *owner != Some(provider) {
            *owner = None;
        }
        if !hidden.contains(&key) {
            roots.insert(key);
        }
    }
    for (id, owner) in owners {
        if let Some(provider) = owner
            && roots.contains(&root_key(provider, id))
        {
            roots.insert(id.to_owned());
        }
    }
    roots
}

/// Índice global de threads por `(provider, id)` para resolver subagentes mesmo em worktrees ou
/// providers diferentes do projeto pai. Conversas apagadas ficam de fora.
pub(super) fn threads_by_key<'a>(
    threads: &'a [Thread],
    deleted: &HashSet<String>,
) -> HashMap<(Provider, &'a str), &'a Thread> {
    threads
        .iter()
        .filter(|t| !deleted.contains(&t.key()))
        .map(|t| ((t.provider, t.id.as_str()), t))
        .collect()
}

/// Chave em `expanded_groups` que marca o grupo fechado à mão com um filho selecionado.
fn collapsed_key(parent_id: &str) -> String {
    format!("-{parent_id}")
}

/// O grupo abre sozinho quando um filho está selecionado, mas o usuário ainda pode fechá-lo.
fn group_is_open(expanded: &HashSet<String>, parent_id: &str, child_selected: bool) -> bool {
    expanded.contains(parent_id)
        || (child_selected && !expanded.contains(&collapsed_key(parent_id)))
}

/// Alterna o grupo a partir do estado mostrado agora.
fn toggle_group(expanded: &mut HashSet<String>, parent_id: &str, child_selected: bool) {
    if group_is_open(expanded, parent_id, child_selected) {
        expanded.remove(parent_id);
        expanded.insert(collapsed_key(parent_id));
    } else {
        expanded.remove(&collapsed_key(parent_id));
        expanded.insert(parent_id.to_string());
    }
}

/// `t3` (rótulo do núcleo) ou `T3` (vínculos antigos) vira a tarefa 3.
fn parse_task_label(label: &str) -> Option<TaskId> {
    label
        .strip_prefix(['t', 'T'])
        .and_then(|s| s.parse::<u64>().ok())
        .map(TaskId)
}

/// Vínculo sem conversa só está "ao vivo" se a execução que o criou ainda roda. Vínculo antigo
/// (sem `run`) vale enquanto houver alguma execução viva.
pub(super) fn child_is_live(child: &ChildLink, live_runs: &HashSet<String>) -> bool {
    if child.run.is_empty() {
        !live_runs.is_empty()
    } else {
        live_runs.contains(&child.run)
    }
}

/// Indica se uma conversa deve ser ocultada da lista principal porque está agrupada sob o pai.
pub(super) fn is_hidden_subagent(
    links: &LinkIndex,
    thread: &Thread,
    searching: bool,
    existing_roots: &HashSet<String>,
) -> bool {
    !searching && links.is_grouped_child(thread.provider, &thread.id, existing_roots)
}

/// Desenha o dropdown recolhível de subagentes logo abaixo de uma conversa coordenadora.
#[allow(clippy::too_many_arguments)]
pub(super) fn subagent_dropdown(
    ui: &mut egui::Ui,
    parent: (Provider, &str),
    links: &LinkIndex,
    existing_roots: &HashSet<String>,
    expanded_groups: &mut HashSet<String>,
    by_key: &HashMap<(Provider, &str), &Thread>,
    selected: &Option<(Provider, String)>,
    live_runs: &HashSet<String>,
    now: DateTime<Utc>,
    lang: Language,
    actions: &mut Vec<Action>,
    orch_commands: &mut Vec<UiCommand>,
) {
    let (parent_provider, parent_id) = parent;
    let key = crate::orchestration::links::root_key(parent_provider, parent_id);
    let scoped = links.children_of(&key);
    let legacy = if existing_roots.contains(parent_id) {
        links.children_of(parent_id)
    } else {
        &[]
    };
    if scoped.is_empty() && legacy.is_empty() {
        return;
    }
    let children: Vec<_> = scoped
        .iter()
        .chain(legacy.iter().filter(|old| {
            !scoped
                .iter()
                .any(|c| c.id == old.id && c.provider == old.provider)
        }))
        .collect();

    let child_selected = selected
        .as_ref()
        .is_some_and(|(p, id)| children.iter().any(|c| c.provider == *p && c.id == *id));
    let is_open = group_is_open(expanded_groups, &key, child_selected);

    let count = children.len();
    let label = match (lang, count) {
        (Language::PtBr, 1) => "1 subagente".to_string(),
        (Language::PtBr, n) => format!("{n} subagentes"),
        (Language::En, 1) => "1 subagent".to_string(),
        (Language::En, n) => format!("{n} subagents"),
    };
    // A fonte padrão do egui não tem ▸/▾: a seta é desenhada.
    let toggle = ui
        .horizontal(|ui| {
            ui.add_space(16.0);
            crate::ui::widgets::collapse_arrow(ui, !is_open);
            ui.add(
                egui::Label::new(RichText::new(label).size(11.0).color(if is_open {
                    style::PRUMO
                } else {
                    style::TEXT_MUTED
                }))
                .selectable(false),
            );
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if toggle.clicked() {
        toggle_group(expanded_groups, &key, child_selected);
    }

    if !is_open {
        return;
    }

    for child in children {
        draw_child_row(
            ui,
            (parent_provider, parent_id),
            child,
            by_key.get(&(child.provider, child.id.as_str())).copied(),
            selected,
            child_is_live(child, live_runs),
            now,
            lang,
            actions,
            orch_commands,
        );
    }
    ui.add_space(2.0);
}

#[allow(clippy::too_many_arguments)]
fn draw_child_row(
    ui: &mut egui::Ui,
    parent: (Provider, &str),
    child: &ChildLink,
    thread: Option<&Thread>,
    selected: &Option<(Provider, String)>,
    live: bool,
    now: DateTime<Utc>,
    lang: Language,
    actions: &mut Vec<Action>,
    orch_commands: &mut Vec<UiCommand>,
) {
    let is_selected = selected
        .as_ref()
        .is_some_and(|(p, id)| *p == child.provider && *id == child.id);
    let accent = style::accent_of(child.provider);

    let bg = if is_selected {
        style::BG_SURFACE
    } else {
        egui::Color32::TRANSPARENT
    };

    ui.horizontal(|ui| {
        ui.add_space(16.0);
        let frame_resp = egui::Frame::new()
            .fill(bg)
            .stroke(if is_selected {
                Stroke::new(1.0, style::BORDER_STRONG)
            } else {
                Stroke::NONE
            })
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                let row_w = ui.available_width().max(80.0);
                ui.set_width(row_w);
                ui.set_max_width(row_w);
                ui.horizontal(|ui| {
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 3.0, accent);

                    let prefix = if child.task_label.is_empty() {
                        child.role.clone()
                    } else {
                        format!("{} · {}", child.task_label, child.role)
                    };
                    let title = match thread {
                        Some(t) if !t.title.trim().is_empty() => {
                            let title = t.title.trim();
                            let title = if title.starts_with("[Prumo] Tarefa ") {
                                title.split_once("Objetivo: ").map_or("", |(_, s)| s)
                            } else {
                                title
                                    .strip_prefix(&format!("{} · ", child.role))
                                    .unwrap_or(title)
                            };
                            match title.lines().next() {
                                Some(line) => format!("{prefix} — {line}"),
                                None => prefix,
                            }
                        }
                        Some(_) => prefix,
                        None if live => format!("{prefix} ({})", lang.t("ao vivo", "live")),
                        None => format!("{prefix} ({})", lang.t("sem conversa", "no conversation")),
                    };
                    let time_txt = thread
                        .map(|t| crate::time_fmt::compact_since_for(lang, t.last_activity, now))
                        .unwrap_or_default();
                    let label_w = (row_w - if time_txt.is_empty() { 22.0 } else { 54.0 }).max(40.0);
                    ui.scope(|ui| {
                        ui.set_max_width(label_w);
                        ui.add(
                            egui::Label::new(RichText::new(&title).size(11.5).color(
                                if is_selected {
                                    style::TEXT_PRIMARY
                                } else {
                                    style::TEXT_SECONDARY
                                },
                            ))
                            .truncate(),
                        );
                    });
                    if !time_txt.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(time_txt).size(10.5).color(style::TEXT_MUTED));
                        });
                    }
                });
            });

        // Traço vertical sutil ligando os subagentes sob o pai.
        let rect = frame_resp.response.rect;
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() - 6.0, rect.top()),
                egui::pos2(rect.left() - 6.0, rect.bottom()),
            ],
            Stroke::new(1.0, style::BORDER),
        );

        let resp = frame_resp
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{} · {}", child.provider.label(), child.role));
        if resp.clicked() {
            if thread.is_some() {
                actions.push(Action::Select(child.provider, child.id.clone()));
            } else if let Some(task) = parse_task_label(&child.task_label).filter(|_| live) {
                // Subagente ao vivo: a conversa da tarefa aparece no painel do pai, então o pai
                // precisa estar selecionado.
                actions.push(Action::Select(parent.0, parent.1.to_string()));
                orch_commands.push(UiCommand::OpenTaskChat {
                    run_id: parent.1.to_string(),
                    task,
                });
            }
        }
        if thread.is_some() {
            resp.context_menu(|ui| {
                if ui.button(lang.t("Abrir ao lado", "Open beside")).clicked() {
                    actions.push(Action::OpenInPane(child.provider, child.id.clone()));
                    ui.close();
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_de_subagentes_renderiza_fechado_e_aberto_sem_panico() {
        let mut links = LinkIndex::default();
        links.record_child(
            "claude:root-1",
            ChildLink {
                provider: Provider::Codex,
                id: "child-1".into(),
                role: "Implementação".into(),
                task_label: "T1".into(),
                run: String::new(),
            },
        );
        let mut expanded = HashSet::new();
        let by_key = HashMap::new();
        let mut actions = Vec::new();
        let mut orch_cmds = Vec::new();

        for open in [false, true] {
            if open {
                expanded.insert("claude:root-1".into());
            }
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(260.0, 300.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                subagent_dropdown(
                    ui,
                    (Provider::Claude, "root-1"),
                    &links,
                    &HashSet::new(),
                    &mut expanded,
                    &by_key,
                    &None,
                    &HashSet::new(),
                    Utc::now(),
                    Language::PtBr,
                    &mut actions,
                    &mut orch_cmds,
                );
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn grupo_com_filho_selecionado_ainda_fecha_e_rotulo_minusculo_abre_a_tarefa() {
        let mut expanded = HashSet::new();
        assert!(
            group_is_open(&expanded, "raiz", true),
            "abre com filho selecionado"
        );
        toggle_group(&mut expanded, "raiz", true);
        assert!(
            !group_is_open(&expanded, "raiz", true),
            "o usuário fecha mesmo assim"
        );
        toggle_group(&mut expanded, "raiz", true);
        assert!(group_is_open(&expanded, "raiz", false));
        toggle_group(&mut expanded, "raiz", false);
        assert!(!group_is_open(&expanded, "raiz", false));

        assert_eq!(parse_task_label("t3"), Some(TaskId(3)));
        assert_eq!(parse_task_label("T12"), Some(TaskId(12)));
        assert_eq!(parse_task_label("x1"), None);
    }

    #[test]
    fn pai_apagado_ou_arquivado_nao_esconde_os_subagentes() {
        let thread = |id: &str| Thread {
            provider: Provider::Claude,
            account_id: None,
            id: id.into(),
            title: String::new(),
            cwd: std::env::temp_dir(),
            created_at: None,
            last_activity: Utc::now(),
            model: None,
            cost_usd: None,
            work_dir: None,
        };
        let threads = vec![thread("raiz"), thread("filho")];
        let chats = HashMap::new();
        let mut links = LinkIndex::default();
        links.record_child(
            "raiz",
            ChildLink {
                provider: Provider::Claude,
                id: "filho".into(),
                role: "Implementação".into(),
                task_label: "t1".into(),
                run: String::new(),
            },
        );
        let none = HashSet::new();
        let roots = existing_root_ids(&threads, &chats, &none);
        assert!(is_hidden_subagent(&links, &threads[1], false, &roots));
        let hidden: HashSet<String> = ["claude:raiz".to_string()].into();
        let roots = existing_root_ids(&threads, &chats, &hidden);
        assert!(!is_hidden_subagent(&links, &threads[1], false, &roots));
        let mut other = thread("raiz");
        other.provider = Provider::Codex;
        let mut both = threads.clone();
        both.push(other);
        let roots = existing_root_ids(&both, &chats, &none);
        assert!(
            !is_hidden_subagent(&links, &threads[1], false, &roots),
            "vínculo antigo ambíguo"
        );
        assert!(links.rekey_root("raiz", "claude:raiz"));
        assert!(is_hidden_subagent(&links, &threads[1], false, &roots));
        let roots = existing_root_ids(&both, &chats, &hidden);
        assert!(
            !is_hidden_subagent(&links, &threads[1], false, &roots),
            "outra raiz com o mesmo ID"
        );
        let deleted: HashSet<String> = ["claude:filho".to_string()].into();
        assert!(!threads_by_key(&threads, &deleted).contains_key(&(Provider::Claude, "filho")));
    }

    #[test]
    fn vinculo_sem_conversa_so_fica_ao_vivo_com_a_execucao_rodando() {
        let link = |run: &str| ChildLink {
            provider: Provider::Codex,
            id: "filho".into(),
            role: "Implementação".into(),
            task_label: "t1".into(),
            run: run.into(),
        };
        let none = HashSet::new();
        let live: HashSet<String> = ["exec-a".to_string()].into();
        assert!(child_is_live(&link("exec-a"), &live));
        assert!(!child_is_live(&link("exec-b"), &live), "execução encerrada");
        assert!(
            !child_is_live(&link(""), &none),
            "vínculo antigo sem execução viva"
        );
        assert!(child_is_live(&link(""), &live));
    }
}
