//! Cartão "Sincronização" da página de MCPs: revisão da primeira vez e respostas às pendências
//! (`docs/mcp-sync.md`). Toda leitura e escrita roda numa thread; a lógica está em
//! `sources::mcp_apply`.

use std::path::{Path, PathBuf};

use eframe::egui::{self, FontId, Margin, RichText, Stroke};

use super::mcp_page::command_preview;
use crate::app::PrumoApp;
use crate::i18n::{Language, mcp as i18n};
use crate::model::Provider;
use crate::sources::mcp::{self, McpScope, McpTransport};
use crate::sources::mcp_apply::{self, Decision, Signature, SyncReport, SystemProviders, Watched};
use crate::sources::mcp_sync::{ProviderMcps, SyncAction, SyncState};
use crate::ui::style;

const SUMMARY_CHARS: usize = 64;

/// O que a thread de sincronização deve fazer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOp {
    /// Só reler e replanejar.
    Refresh,
    Approve,
    /// Fazer o que dispensa o usuário.
    Now,
    AddOne(String, Provider),
    Decide(Decision),
}

/// O resultado de uma rodada.
#[derive(Debug, Clone, Default)]
pub struct SyncView {
    pub approved: bool,
    pub auto_off: bool,
    pub ignored: Vec<String>,
    pub read: Vec<ProviderMcps>,
    pub report: SyncReport,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct SyncUi {
    pub view: Option<SyncView>,
    /// A configuração mudou desde a última leitura.
    pub stale: bool,
    pub running: bool,
    /// A rodada em curso escreve: foi ela que marcou a página como ocupada.
    pub writing: bool,
    /// Nome aguardando confirmação de "Remover dos outros".
    pub confirm_remove: Option<String>,
}

/// Roda uma operação e grava o histórico. Bloqueia.
pub fn run_sync(op: &SyncOp, codex_binary: Option<PathBuf>) -> SyncView {
    let Some(mut providers) = SystemProviders::discover(codex_binary.as_deref()) else {
        return SyncView {
            error: Some("Pasta do usuário não encontrada".into()),
            ..Default::default()
        };
    };
    let _ = std::fs::create_dir_all(&providers.cwd);
    let _guard = mcp_apply::write_lock();
    let path = mcp_apply::sync_dir().join("sync.json");
    let mut state = mcp_apply::load_state(&path);
    let before = state.clone();
    let report = match op {
        SyncOp::Refresh => mcp_apply::refresh(&mut providers, &mut state),
        SyncOp::Approve => mcp_apply::approve(&mut providers, &mut state),
        SyncOp::Now => mcp_apply::run_automatic(&mut providers, &mut state),
        SyncOp::AddOne(name, to) => mcp_apply::add_one(&mut providers, &mut state, name, *to),
        SyncOp::Decide(decision) => mcp_apply::decide(&mut providers, &mut state, decision),
    };
    let error = save_if_changed(&path, &state, &before);
    view_of(&mut providers, &state, report, error)
}

/// Uma passada do observador. `None`: nada mudou. `Some(None)`: mudou, mas nada foi aprovado.
/// Bloqueia.
pub fn run_watched(
    codex_binary: Option<&Path>,
    last: &mut Option<Signature>,
) -> Option<Option<SyncView>> {
    let mut providers = SystemProviders::discover(codex_binary)?;
    let _ = std::fs::create_dir_all(&providers.cwd);
    let _guard = mcp_apply::write_lock();
    let path = mcp_apply::sync_dir().join("sync.json");
    let mut state = mcp_apply::load_state(&path);
    let before = state.clone();
    match mcp_apply::watched(&mut providers, &mut state, last) {
        Watched::Unchanged => None,
        Watched::Changed => Some(None),
        Watched::Synced(report) => {
            let error = save_if_changed(&path, &state, &before);
            Some(Some(view_of(&mut providers, &state, report, error)))
        }
    }
}

fn save_if_changed(path: &Path, state: &SyncState, before: &SyncState) -> Option<String> {
    (state != before)
        .then(|| mcp_apply::save_state(path, state).err())
        .flatten()
        .map(|e| format!("Não foi possível gravar o histórico: {e}"))
}

fn view_of(
    providers: &mut impl mcp_apply::Providers,
    state: &SyncState,
    report: SyncReport,
    error: Option<String>,
) -> SyncView {
    SyncView {
        approved: state.approved,
        auto_off: state.auto_off,
        ignored: state.ignored.iter().cloned().collect(),
        read: providers.read(state),
        report,
        error,
    }
}

/// Uma linha do cartão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Copy {
        name: String,
        from: Provider,
        /// Destino e se dispensa o usuário.
        targets: Vec<(Provider, bool)>,
        secrets: bool,
    },
    Conflict {
        name: String,
        providers: Vec<Provider>,
    },
    Changed {
        name: String,
        source: Provider,
        targets: Vec<Provider>,
    },
    Removed {
        name: String,
        gone: Vec<Provider>,
        remaining: Vec<Provider>,
    },
    Duplicate {
        first: String,
        second: String,
    },
    Blocked {
        name: String,
        reasons: Vec<(Provider, String)>,
    },
}

fn transport_of<'a>(
    read: &'a [ProviderMcps],
    provider: Provider,
    name: &str,
) -> Option<&'a McpTransport> {
    read.iter()
        .find(|p| p.provider == provider)?
        .servers
        .iter()
        .find(|s| s.name == name && s.scope == McpScope::User)
        .map(|s| &s.transport)
}

/// Leva chave ou senha que será gravada no destino.
fn has_secrets(transport: &McpTransport) -> bool {
    let pairs = match transport {
        McpTransport::Stdio { env, .. } => env,
        McpTransport::Http { headers, .. } | McpTransport::Sse { headers, .. } => headers,
    };
    let summary = transport.summary();
    pairs.keys().any(|k| mcp::is_sensitive_key(k)) || mcp::mask_command(&summary) != summary
}

/// Em que duas configurações diferem, sem mostrar valores.
fn difference(a: &McpTransport, b: &McpTransport, lang: Language) -> String {
    use McpTransport::{Http, Sse, Stdio};
    let mut out = Vec::new();
    match (a, b) {
        (
            Stdio { command, args, env },
            Stdio {
                command: c2,
                args: a2,
                env: e2,
            },
        ) => {
            if command != c2 {
                out.push(lang.t("comando", "command"));
            }
            if args != a2 {
                out.push(lang.t("argumentos", "arguments"));
            }
            if env != e2 {
                out.push(lang.t("variáveis (env)", "variables (env)"));
            }
        }
        (
            Http { url, headers },
            Http {
                url: u2,
                headers: h2,
            },
        )
        | (
            Sse { url, headers },
            Sse {
                url: u2,
                headers: h2,
            },
        ) => {
            if url != u2 {
                out.push("URL");
            }
            if headers != h2 {
                out.push("headers");
            }
        }
        _ => out.push(lang.t("transporte", "transport")),
    }
    out.join(", ")
}

/// Junta as cópias e os bloqueios por servidor; as perguntas vêm primeiro.
pub fn items(view: &SyncView) -> Vec<Item> {
    let mut questions = Vec::new();
    let mut copies: Vec<Item> = Vec::new();
    let mut blocked: Vec<Item> = Vec::new();
    for action in &view.report.pending {
        match action.clone() {
            SyncAction::Add {
                name,
                from,
                to,
                automatic,
            } => {
                let existing = copies.iter_mut().find_map(|item| match item {
                    Item::Copy {
                        name: n,
                        from: f,
                        targets,
                        ..
                    } if *n == name && *f == from => Some(targets),
                    _ => None,
                });
                match existing {
                    Some(targets) => targets.push((to, automatic)),
                    None => copies.push(Item::Copy {
                        secrets: transport_of(&view.read, from, &name).is_some_and(has_secrets),
                        name,
                        from,
                        targets: vec![(to, automatic)],
                    }),
                }
            }
            SyncAction::Blocked { name, to, reason } => {
                match blocked.iter_mut().find_map(|item| match item {
                    Item::Blocked { name: n, reasons } if *n == name => Some(reasons),
                    _ => None,
                }) {
                    Some(reasons) => reasons.push((to, reason)),
                    None => blocked.push(Item::Blocked {
                        name,
                        reasons: vec![(to, reason)],
                    }),
                }
            }
            SyncAction::Conflict { name, providers } => {
                questions.push(Item::Conflict { name, providers });
            }
            SyncAction::Changed {
                name,
                source,
                targets,
            } => questions.push(Item::Changed {
                name,
                source,
                targets,
            }),
            SyncAction::Removed {
                name,
                gone,
                remaining,
            } => questions.push(Item::Removed {
                name,
                gone,
                remaining,
            }),
            SyncAction::Duplicate { first, second } => {
                questions.push(Item::Duplicate { first, second });
            }
        }
    }
    questions.into_iter().chain(copies).chain(blocked).collect()
}

/// Resultado da última rodada em uma frase, e se houve falha.
pub fn feedback(view: &SyncView) -> Option<(String, bool)> {
    feedback_for(view, Language::PtBr)
}

/// Resultado da última rodada em uma frase, no idioma pedido.
pub fn feedback_for(view: &SyncView, lang: Language) -> Option<(String, bool)> {
    let report = &view.report;
    let mut lines: Vec<String> = view.error.iter().cloned().collect();
    let failed = !report.failed.is_empty() || view.error.is_some();
    for (name, provider, message) in &report.failed {
        lines.push(format!("{} (`{name}`): {message}", provider.label()));
    }
    if !report.done.is_empty() {
        lines.insert(0, i18n::sync_changes(lang, report.done.len()));
    }
    for (name, _) in &report.login_pending {
        lines.push(i18n::sync_login_pending(lang, name));
    }
    (!lines.is_empty()).then(|| (lines.join("\n"), failed))
}

fn labels(providers: &[Provider]) -> String {
    let names: Vec<&str> = providers.iter().map(|p| p.label()).collect();
    names.join(", ")
}

fn title(ui: &mut egui::Ui, name: &str, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(name)
                .font(FontId::new(12.5, egui::FontFamily::Monospace))
                .color(style::TEXT_PRIMARY),
        );
        ui.label(RichText::new(text).size(12.0).color(style::TEXT_SECONDARY));
    });
}

fn note(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text.into()).size(11.5).color(color)).wrap());
}

/// "Provider: comando", com os segredos mascarados.
fn version_line(ui: &mut egui::Ui, view: &SyncView, provider: Provider, name: &str) {
    if let Some(transport) = transport_of(&view.read, provider, name) {
        let summary = mcp::mask_command(&transport.summary());
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "{}: {}",
                    provider.label(),
                    command_preview(&summary, SUMMARY_CHARS)
                ))
                .monospace()
                .size(11.0)
                .color(style::TEXT_MUTED),
            )
            .wrap(),
        )
        .on_hover_text(summary);
    }
}

fn small(ui: &mut egui::Ui, label: &str) -> bool {
    style::secondary_button(ui, RichText::new(label).size(11.5)).clicked()
}

fn item_ui(
    ui: &mut egui::Ui,
    view: &SyncView,
    item: &Item,
    confirm_remove: &mut Option<String>,
    lang: Language,
) -> Option<SyncOp> {
    let mut op = None;
    let decide = |d: Decision| Some(SyncOp::Decide(d));
    match item {
        Item::Copy {
            name,
            from,
            targets,
            secrets,
        } => {
            let to: Vec<Provider> = targets.iter().map(|(p, _)| *p).collect();
            title(
                ui,
                name,
                &i18n::sync_copy_title(lang, from.label(), &labels(&to)),
            );
            version_line(ui, view, *from, name);
            if *secrets {
                note(
                    ui,
                    lang.t(
                        "Leva chaves, que serão gravadas em texto no destino.",
                        "Contains keys that will be written in plain text at the destination.",
                    ),
                    style::AMBER,
                );
            }
            let http = matches!(
                transport_of(&view.read, *from, name),
                Some(McpTransport::Http { .. })
            );
            ui.horizontal_wrapped(|ui| {
                for &(target, automatic) in targets {
                    // Antes da aprovação, só o que abre o navegador tem botão próprio.
                    let browser = target == Provider::Codex && http;
                    if (browser || (view.approved && !automatic))
                        && small(ui, &i18n::sync_copy_browser_btn(lang, target.label()))
                    {
                        op = Some(SyncOp::AddOne(name.clone(), target));
                    }
                }
                if style::ghost_button_small(ui, lang.t("Não sincronizar", "Don't sync")).clicked()
                {
                    op = decide(Decision::Ignore { name: name.clone() });
                }
            });
        }
        Item::Conflict { name, providers } => {
            title(
                ui,
                name,
                lang.t(
                    "está diferente entre os providers",
                    "differs between providers",
                ),
            );
            for &p in providers {
                version_line(ui, view, p, name);
            }
            if let [first, rest @ ..] = providers.as_slice()
                && let Some(a) = transport_of(&view.read, *first, name)
                && let Some(b) = rest
                    .iter()
                    .filter_map(|p| transport_of(&view.read, *p, name))
                    .find(|b| *b != a)
            {
                note(
                    ui,
                    i18n::sync_diff_in(lang, &difference(a, b, lang)),
                    style::AMBER,
                );
            }
            ui.horizontal_wrapped(|ui| {
                for &p in providers {
                    if small(ui, &i18n::sync_use_version(lang, p.label())) {
                        op = decide(Decision::UseVersion {
                            name: name.clone(),
                            source: p,
                        });
                    }
                }
                if style::ghost_button_small(ui, lang.t("Manter diferentes", "Keep different"))
                    .clicked()
                {
                    op = decide(Decision::KeepDifferent { name: name.clone() });
                }
                if style::ghost_button_small(ui, lang.t("Não sincronizar", "Don't sync")).clicked()
                {
                    op = decide(Decision::Ignore { name: name.clone() });
                }
            });
        }
        Item::Changed {
            name,
            source,
            targets,
        } => {
            title(ui, name, &i18n::sync_changed_in(lang, source.label()));
            version_line(ui, view, *source, name);
            ui.horizontal_wrapped(|ui| {
                if small(ui, &i18n::sync_apply_in(lang, &labels(targets))) {
                    op = decide(Decision::UseVersion {
                        name: name.clone(),
                        source: *source,
                    });
                }
                if style::ghost_button_small(ui, lang.t("Manter diferentes", "Keep different"))
                    .clicked()
                {
                    op = decide(Decision::KeepDifferent { name: name.clone() });
                }
            });
        }
        Item::Removed {
            name,
            gone,
            remaining,
        } => {
            title(ui, name, &i18n::sync_removed_from(lang, &labels(gone)));
            note(
                ui,
                i18n::sync_remains_in(lang, &labels(remaining)),
                style::TEXT_MUTED,
            );
            ui.horizontal_wrapped(|ui| {
                if confirm_remove.as_ref() == Some(name) {
                    if style::danger_button(ui, lang.t("Remover", "Remove")).clicked() {
                        op = decide(Decision::RemoveEverywhere { name: name.clone() });
                        *confirm_remove = None;
                    }
                    if style::ghost_button_small(ui, lang.t("Cancelar", "Cancel")).clicked() {
                        *confirm_remove = None;
                    }
                    return;
                }
                if small(ui, lang.t("Remover dos outros", "Remove from others")) {
                    *confirm_remove = Some(name.clone());
                }
                if small(ui, lang.t("Restaurar", "Restore")) {
                    op = decide(Decision::Restore { name: name.clone() });
                }
                if style::ghost_button_small(ui, lang.t("Manter nos outros", "Keep in others"))
                    .clicked()
                {
                    op = decide(Decision::KeepRemoval { name: name.clone() });
                }
            });
        }
        Item::Duplicate { first, second } => {
            title(
                ui,
                &format!("{first} · {second}"),
                lang.t("parecem o mesmo servidor", "look like the same server"),
            );
            for name in [first, second] {
                for p in Provider::ALL {
                    if transport_of(&view.read, p, name).is_some() {
                        note(ui, format!("`{name}`"), style::TEXT_SECONDARY);
                        version_line(ui, view, p, name);
                        break;
                    }
                }
            }
            ui.horizontal_wrapped(|ui| {
                if small(ui, lang.t("São diferentes", "They are different")) {
                    op = decide(Decision::NotDuplicate {
                        first: first.clone(),
                        second: second.clone(),
                    });
                }
                for name in [first, second] {
                    let label = i18n::sync_dont_sync_item(lang, &command_preview(name, 24));
                    if style::ghost_button_small(ui, &label).clicked() {
                        op = decide(Decision::Ignore { name: name.clone() });
                    }
                }
            });
        }
        Item::Blocked { name, reasons } => {
            title(ui, name, lang.t("não dá para copiar", "cannot be copied"));
            for (p, reason) in reasons {
                note(ui, format!("{}: {reason}", p.label()), style::TEXT_MUTED);
            }
        }
    }
    op
}

/// Desenha o cartão e devolve o que o usuário pediu.
pub fn card(ui: &mut egui::Ui, sync: &mut SyncUi, busy: bool) -> Option<SyncOp> {
    card_for(ui, sync, busy, Language::PtBr)
}

/// Desenha o cartão no idioma pedido e devolve o que o usuário pediu.
pub fn card_for(
    ui: &mut egui::Ui,
    sync: &mut SyncUi,
    busy: bool,
    lang: Language,
) -> Option<SyncOp> {
    let view = sync.view.clone()?;
    let list = items(&view);
    let copies = list
        .iter()
        .filter(|i| matches!(i, Item::Copy { .. }))
        .count();
    let mut op = None;
    style::card_frame()
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(lang.t("Sincronização", "Sync"))
                        .size(13.0)
                        .strong()
                        .color(style::TEXT_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !view.approved {
                        if style::primary_button(
                            ui,
                            lang.t("Aprovar e copiar", "Approve and copy"),
                            !busy,
                        )
                        .clicked()
                        {
                            op = Some(SyncOp::Approve);
                        }
                    } else if list.iter().any(
                        |i| matches!(i, Item::Copy { targets, .. } if targets.iter().any(|t| t.1)),
                    ) && style::primary_button(
                        ui,
                        lang.t("Sincronizar agora", "Sync now"),
                        !busy,
                    )
                    .clicked()
                    {
                        op = Some(SyncOp::Now);
                    }
                });
            });
            if !view.approved {
                note(
                    ui,
                    lang.t(
                        "Nada é copiado até você aprovar. Depois, os MCPs novos são copiados sozinhos \
                         (dá para desligar). Cada provider passará a subir os servidores que receber, e o Codex apaga os \
                         comentários dos MCPs no config.toml.",
                        "Nothing is copied until you approve. After that, new MCPs are copied automatically \
                         (can be turned off). Each provider will start the servers it receives, and Codex removes \
                         MCP comments in config.toml.",
                    ),
                    style::TEXT_SECONDARY,
                );
                if copies == 0 {
                    note(
                        ui,
                        lang.t(
                            "Não há cópias prontas: resolva as pendências abaixo.",
                            "No copies ready: resolve the pending items below.",
                        ),
                        style::TEXT_MUTED,
                    );
                }
            } else {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(lang.t(
                            "Copiar os MCPs novos sozinho",
                            "Copy new MCPs automatically",
                        ))
                        .size(12.0)
                        .color(style::TEXT_SECONDARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut on = !view.auto_off;
                        ui.add_enabled_ui(!busy, |ui| {
                            if style::toggle(ui, &mut on).changed() {
                                op = Some(SyncOp::Decide(Decision::SetAutomatic(on)));
                            }
                        });
                    });
                });
                let pending = list.iter().any(
                    |i| matches!(i, Item::Copy { targets, .. } if targets.iter().any(|t| t.1)),
                );
                if view.auto_off && pending {
                    note(
                        ui,
                        lang.t(
                            "Ligar copia o que está pendente.",
                            "Turning it on copies what is pending.",
                        ),
                        style::TEXT_MUTED,
                    );
                }
                if list.is_empty() {
                    note(
                        ui,
                        lang.t("Tudo sincronizado.", "Everything is in sync."),
                        style::TEXT_MUTED,
                    );
                }
            }
            for item in &list {
                ui.add_space(6.0);
                let top = ui.available_rect_before_wrap();
                ui.painter()
                    .hline(top.x_range(), top.top(), Stroke::new(1.0, style::BORDER));
                ui.add_space(6.0);
                ui.add_enabled_ui(!busy, |ui| {
                    let id = format!("{item:?}");
                    ui.push_id(id, |ui| {
                        if let Some(chosen) =
                            item_ui(ui, &view, item, &mut sync.confirm_remove, lang)
                        {
                            op = Some(chosen);
                        }
                    });
                });
            }
            if !view.ignored.is_empty() {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(lang.t("Fora da sincronização:", "Excluded from sync:"))
                            .size(11.5)
                            .color(style::TEXT_MUTED),
                    );
                    for name in &view.ignored {
                        if style::ghost_button_small(ui, &i18n::sync_unignore_item(lang, name))
                            .clicked()
                            && !busy
                        {
                            op = Some(SyncOp::Decide(Decision::Unignore { name: name.clone() }));
                        }
                    }
                });
            }
        });
    op
}

impl PrumoApp {
    pub(crate) fn mcp_sync_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.mcp.busy.is_some();
        if let Some(op) = card_for(ui, &mut self.mcp.sync, busy, self.config.language)
            && !busy
        {
            self.mcp.spawn_sync(op, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn stdio(command: &str, key: &str) -> McpTransport {
        McpTransport::Stdio {
            command: command.into(),
            args: Vec::new(),
            env: BTreeMap::from([(key.to_string(), "x".to_string())]),
        }
    }

    #[test]
    fn junta_as_copias_por_servidor_e_poe_as_perguntas_primeiro() {
        let add = |to| SyncAction::Add {
            name: "a".into(),
            from: Provider::Claude,
            to,
            automatic: false,
        };
        let view = SyncView {
            report: SyncReport {
                pending: vec![
                    add(Provider::Antigravity),
                    SyncAction::Blocked {
                        name: "b".into(),
                        to: Provider::Codex,
                        reason: "motivo".into(),
                    },
                    add(Provider::Codex),
                    SyncAction::Duplicate {
                        first: "c".into(),
                        second: "d".into(),
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        };
        let list = items(&view);
        assert!(matches!(list[0], Item::Duplicate { .. }));
        assert!(matches!(&list[1], Item::Copy { targets, .. } if targets.len() == 2));
        assert!(matches!(list[2], Item::Blocked { .. }));
        assert_eq!(list.len(), 3);
    }

    #[test]
    fn diz_em_que_diferem_e_se_ha_chaves_sem_mostrar_valores() {
        let a = stdio("npx", "PASTA");
        assert_eq!(
            difference(&a, &stdio("cmd", "PASTA"), Language::PtBr),
            "comando"
        );
        assert_eq!(
            difference(&a, &stdio("npx", "OUTRA"), Language::PtBr),
            "variáveis (env)"
        );
        assert!(!has_secrets(&a));
        assert!(has_secrets(&stdio("npx", "API_KEY")));
        let http = McpTransport::Http {
            url: "https://example.com/mcp?token=abcdefghij".into(),
            headers: BTreeMap::new(),
        };
        assert!(has_secrets(&http));
        assert_eq!(difference(&a, &http, Language::PtBr), "transporte");
    }
}
