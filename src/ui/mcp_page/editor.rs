//! Modal de criação e edição de servidores MCP.

use std::collections::BTreeMap;
use std::path::Path;

use eframe::egui::{self, RichText};

use crate::app::PrumoApp;
use crate::i18n::Language;
use crate::model::Provider;
use crate::sources::mcp::{self, McpScope, McpServer, McpTransport};
use crate::ui::style;

use super::{opencode, split_args};

const COMPUTER_USE_NAME: &str = "windows-mcp";
const COMPUTER_USE_COMMAND: &str = "uvx";
const COMPUTER_USE_ARGS: &str = "windows-mcp";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTab {
    Form,
    PasteJson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTarget {
    One(Provider),
    All,
}

/// O que o formulário do editor manda salvar: servidores, destinos, escopo e o original (ao editar).
type EditorSubmit = (
    Vec<(String, McpTransport)>,
    Vec<Provider>,
    McpScope,
    Option<(Provider, McpScope, String)>,
);

impl EditorTarget {
    fn label(self, lang: Language) -> &'static str {
        match self {
            Self::One(provider) => provider.label(),
            Self::All => lang.t("Todos", "All"),
        }
    }

    /// `all` são os providers que a página mostra.
    fn providers(self, all: &[Provider]) -> Vec<Provider> {
        match self {
            Self::One(provider) => vec![provider],
            Self::All => all.to_vec(),
        }
    }

    fn includes(self, provider: Provider) -> bool {
        match self {
            Self::One(one) => one == provider,
            Self::All => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Stdio,
    Http,
    Sse,
}

impl TransportKind {
    fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Stdio => lang.t("stdio (comando local)", "stdio (local command)"),
            Self::Http => lang.t("http (remoto)", "http (remote)"),
            Self::Sse => lang.t("sse (remoto, só Claude)", "sse (remote, Claude only)"),
        }
    }
}

pub struct McpEditorState {
    /// Quando está editando um servidor existente, guarda `(provider, scope, nome_original)`.
    pub editing: Option<(Provider, McpScope, String)>,
    pub tab: EditorTab,
    pub name: String,
    pub target: EditorTarget,
    pub scope: McpScope,
    pub transport_kind: TransportKind,
    pub command: String,
    pub args_text: String,
    pub url: String,
    pub pairs: Vec<(String, String)>,
    pub json_input: String,
    pub error: Option<String>,
    /// Aviso de segurança (âmbar) mostrado no topo, como o do preset de computer use.
    pub warning: bool,
}

impl McpEditorState {
    pub fn new_empty(default_provider: Option<Provider>) -> Self {
        let target = default_provider.map_or(EditorTarget::All, EditorTarget::One);
        Self {
            editing: None,
            tab: EditorTab::Form,
            name: String::new(),
            target,
            scope: McpScope::User,
            transport_kind: TransportKind::Stdio,
            command: String::new(),
            args_text: String::new(),
            url: String::new(),
            pairs: Vec::new(),
            json_input: String::new(),
            error: None,
            warning: false,
        }
    }

    /// Formulário já preenchido com o servidor MCP que controla o desktop do Windows.
    pub fn computer_use() -> Self {
        Self {
            name: COMPUTER_USE_NAME.into(),
            command: COMPUTER_USE_COMMAND.into(),
            args_text: COMPUTER_USE_ARGS.into(),
            warning: true,
            ..Self::new_empty(None)
        }
    }

    pub fn from_server(s: &McpServer) -> Self {
        let (transport_kind, command, args_text, url, pairs) = match &s.transport {
            McpTransport::Stdio { command, args, env } => (
                TransportKind::Stdio,
                command.clone(),
                args.join(" "),
                String::new(),
                env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            ),
            McpTransport::Http { url, headers } => (
                TransportKind::Http,
                String::new(),
                String::new(),
                url.clone(),
                headers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
            McpTransport::Sse { url, headers } => (
                TransportKind::Sse,
                String::new(),
                String::new(),
                url.clone(),
                headers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
        };
        let target = EditorTarget::One(s.provider);
        Self {
            editing: Some((s.provider, s.scope, s.name.clone())),
            tab: EditorTab::Form,
            name: s.name.clone(),
            target,
            scope: s.scope,
            transport_kind,
            command,
            args_text,
            url,
            pairs,
            json_input: String::new(),
            error: None,
            warning: false,
        }
    }

    fn build_transport(&self, lang: Language) -> Result<McpTransport, String> {
        let map: BTreeMap<String, String> = self
            .pairs
            .iter()
            .filter_map(|(k, v)| {
                let k = k.trim();
                if k.is_empty() {
                    None
                } else {
                    Some((k.to_string(), v.clone()))
                }
            })
            .collect();
        match self.transport_kind {
            TransportKind::Stdio => {
                let cmd = self.command.trim();
                if cmd.is_empty() {
                    return Err(lang
                        .t(
                            "Informe o comando do servidor (ex.: npx.cmd).",
                            "Enter the server command (e.g., npx.cmd).",
                        )
                        .into());
                }
                let args = split_args(&self.args_text);
                Ok(McpTransport::Stdio {
                    command: cmd.to_string(),
                    args,
                    env: map,
                })
            }
            TransportKind::Http => {
                let url = self.url.trim();
                if url.is_empty() {
                    return Err(lang
                        .t(
                            "Informe a URL do servidor HTTP.",
                            "Enter the HTTP server URL.",
                        )
                        .into());
                }
                Ok(McpTransport::Http {
                    url: url.to_string(),
                    headers: map,
                })
            }
            TransportKind::Sse => {
                let url = self.url.trim();
                if url.is_empty() {
                    return Err(lang
                        .t(
                            "Informe a URL do servidor SSE.",
                            "Enter the SSE server URL.",
                        )
                        .into());
                }
                Ok(McpTransport::Sse {
                    url: url.to_string(),
                    headers: map,
                })
            }
        }
    }
}

impl PrumoApp {
    pub(super) fn mcp_editor_ui(&mut self, ui: &mut egui::Ui, cwd: &Path, ctx: &egui::Context) {
        let lang = self.config.language;
        let busy = self.mcp.busy.is_some();
        let mut cancel = false;
        let mut submit: Option<EditorSubmit> = None;
        let providers = self.mcp.providers();
        let project = self.mcp.loaded_for_cwd.is_some();

        if let Some(ed) = &mut self.mcp.editor {
            let title = if ed.editing.is_some() {
                lang.t("Editar servidor MCP", "Edit MCP server")
            } else {
                lang.t("Novo servidor MCP", "New MCP server")
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .size(13.5)
                        .strong()
                        .color(style::TEXT_PRIMARY),
                );
                ui.add_space(12.0);
                for (tab, label) in [
                    (EditorTab::Form, lang.t("Formulário", "Form")),
                    (EditorTab::PasteJson, lang.t("Colar JSON", "Paste JSON")),
                ] {
                    let active = ed.tab == tab;
                    if ui
                        .selectable_label(active, RichText::new(label).size(12.0))
                        .clicked()
                    {
                        ed.tab = tab;
                        ed.error = None;
                    }
                }
            });

            ui.add_space(8.0);

            if ed.warning {
                ui.label(
                    RichText::new(lang.t(
                        "Este servidor dá ao agente controle do mouse, do teclado e dos apps do PC. Só salve se confiar no pacote.",
                        "This server lets the agent control your mouse, keyboard, and apps. Only save it if you trust the package.",
                    ))
                    .size(12.0)
                    .color(style::AMBER),
                );
                ui.add_space(4.0);
            }
            if let Some(err) = &ed.error {
                ui.label(RichText::new(err).size(12.0).color(style::RED));
                ui.add_space(4.0);
            }

            // Seleção de provider e escopo (comum às duas abas).
            egui::Grid::new("mcp_editor_target")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Provider");
                    ui.horizontal(|ui| {
                        for t in providers
                            .iter()
                            .copied()
                            .map(EditorTarget::One)
                            .chain([EditorTarget::All])
                        {
                            let enabled_opt = ed.editing.is_none() || ed.target == t;
                            ui.add_enabled_ui(enabled_opt, |ui| {
                                if ui.selectable_label(ed.target == t, t.label(lang)).clicked() {
                                    ed.target = t;
                                }
                            });
                        }
                    });
                    ui.end_row();

                    if ed.target.includes(Provider::Claude) {
                        ui.label(lang.t("Escopo (Claude)", "Scope (Claude)"));
                        egui::ComboBox::from_id_salt("mcp_scope_combo")
                            .selected_text(ed.scope.label_for(lang))
                            .show_ui(ui, |ui| {
                                for sc in [McpScope::User, McpScope::Local, McpScope::Project] {
                                    if ui
                                        .selectable_label(ed.scope == sc, sc.label_for(lang))
                                        .clicked()
                                    {
                                        ed.scope = sc;
                                    }
                                }
                            });
                        ui.end_row();
                    }
                    if ed.target == EditorTarget::One(Provider::Opencode) {
                        opencode_scope_row(ui, &mut ed.scope, project, lang);
                    }
                });

            ui.add_space(8.0);

            match ed.tab {
                EditorTab::Form => {
                    egui::Grid::new("mcp_editor_form")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label(lang.t("Nome", "Name"));
                            ui.add(
                                egui::TextEdit::singleline(&mut ed.name)
                                    .hint_text(lang.t("ex.: supabase", "e.g., supabase"))
                                    .desired_width(420.0),
                            );
                            ui.end_row();

                            ui.label(lang.t("Transporte", "Transport"));
                            egui::ComboBox::from_id_salt("mcp_transport_combo")
                                .selected_text(ed.transport_kind.label(lang))
                                .show_ui(ui, |ui| {
                                    for tk in [
                                        TransportKind::Stdio,
                                        TransportKind::Http,
                                        TransportKind::Sse,
                                    ] {
                                        if ui
                                            .selectable_label(
                                                ed.transport_kind == tk,
                                                tk.label(lang),
                                            )
                                            .clicked()
                                        {
                                            ed.transport_kind = tk;
                                        }
                                    }
                                });
                            ui.end_row();

                            match ed.transport_kind {
                                TransportKind::Stdio => {
                                    ui.label(lang.t("Comando", "Command"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.command)
                                            .hint_text(lang.t("ex.: npx.cmd", "e.g., npx.cmd"))
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();

                                    ui.label(lang.t("Argumentos", "Arguments"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.args_text)
                                            .hint_text(lang.t(
                                                "ex.: -y @supabase/mcp-server-supabase",
                                                "e.g., -y @supabase/mcp-server-supabase",
                                            ))
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();
                                }
                                TransportKind::Http | TransportKind::Sse => {
                                    ui.label("URL");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.url)
                                            .hint_text(lang.t(
                                                "https://mcp.exemplo.com/mcp",
                                                "https://mcp.example.com/mcp",
                                            ))
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();
                                }
                            }
                        });

                    for warning in editor_warnings(ed, lang) {
                        ui.add_space(4.0);
                        ui.label(RichText::new(warning).size(11.5).color(style::AMBER));
                    }

                    ui.add_space(8.0);
                    let pairs_label = if ed.transport_kind == TransportKind::Stdio {
                        lang.t("Variáveis de ambiente (env)", "Environment variables (env)")
                    } else {
                        lang.t("Cabeçalhos HTTP (headers)", "HTTP headers")
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(pairs_label)
                                .size(12.0)
                                .color(style::TEXT_SECONDARY),
                        );
                        if style::ghost_button(
                            ui,
                            RichText::new(lang.t("+ Adicionar", "+ Add"))
                                .size(11.5)
                                .color(style::TEXT_SECONDARY),
                        )
                        .clicked()
                        {
                            ed.pairs.push((String::new(), String::new()));
                        }
                    });

                    let mut remove_idx: Option<usize> = None;
                    for (idx, (k, v)) in ed.pairs.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(k)
                                    .hint_text(lang.t("CHAVE", "KEY"))
                                    .desired_width(180.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(v)
                                    .hint_text(lang.t("valor", "value"))
                                    .password(mcp::is_sensitive_key(k))
                                    .desired_width(340.0),
                            );
                            if style::ghost_button(
                                ui,
                                RichText::new("x").size(12.0).color(style::TEXT_MUTED),
                            )
                            .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    }
                    if let Some(i) = remove_idx {
                        ed.pairs.remove(i);
                    }
                }
                EditorTab::PasteJson => {
                    ui.label(
                        RichText::new(lang.t(
                            "Cole um JSON no formato `{\"mcpServers\": { \"nome\": { ... } }}` ou um objeto de servidor.",
                            "Paste JSON in the format `{\"mcpServers\": { \"name\": { ... } }}` or a server object.",
                        ))
                        .size(12.0)
                        .color(style::TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut ed.json_input)
                            .code_editor()
                            .desired_rows(9)
                            .desired_width(ui.available_width())
                            .hint_text("{\n  \"mcpServers\": {\n    \"meu-mcp\": {\n      \"command\": \"npx.cmd\",\n      \"args\": [\"-y\", \"...\"]\n    }\n  }\n}"),
                    );
                }
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_label = if ed.tab == EditorTab::PasteJson {
                        lang.t("Importar e salvar", "Import and save")
                    } else {
                        lang.t("Salvar", "Save")
                    };
                    if style::primary_button(ui, save_label, !busy).clicked() {
                        match ed.tab {
                            EditorTab::Form => {
                                let name = ed.name.trim().to_string();
                                if name.is_empty() || name.chars().any(char::is_whitespace) {
                                    ed.error = Some(
                                        lang.t(
                                            "Informe um nome válido (sem espaços) para o servidor.",
                                            "Enter a valid name (no spaces) for the server.",
                                        )
                                        .into(),
                                    );
                                } else {
                                    match ed.build_transport(lang) {
                                        Ok(transport) => {
                                            submit = Some((
                                                vec![(name, transport)],
                                                ed.target.providers(providers),
                                                ed.scope,
                                                ed.editing.clone(),
                                            ));
                                        }
                                        Err(e) => ed.error = Some(e),
                                    }
                                }
                            }
                            EditorTab::PasteJson => match mcp::parse_import_json(&ed.json_input) {
                                Ok(parsed) => {
                                    let mut resolved = Vec::new();
                                    let mut missing_name = false;
                                    for (opt_name, transport) in parsed {
                                        let name = opt_name.unwrap_or_else(|| ed.name.trim().into());
                                        if name.is_empty() {
                                            missing_name = true;
                                            break;
                                        }
                                        resolved.push((name, transport));
                                    }
                                    if missing_name {
                                        ed.error = Some(
                                            lang.t(
                                                "O JSON não traz o nome do servidor — preencha na aba Formulário ou use `{\"mcpServers\": {\"nome\": {...}}}`.",
                                                "The JSON does not include the server name — fill it in on the Form tab or use `{\"mcpServers\": {\"name\": {...}}}`.",
                                            )
                                            .into(),
                                        );
                                    } else {
                                        submit = Some((
                                            resolved,
                                            ed.target.providers(providers),
                                            ed.scope,
                                            ed.editing.clone(),
                                        ));
                                    }
                                }
                                Err(e) => ed.error = Some(e.to_string()),
                            },
                        }
                    }
                    if style::ghost_button(
                        ui,
                        RichText::new(lang.t("Cancelar", "Cancel")).color(style::TEXT_SECONDARY),
                    )
                    .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        }

        // Sem projeto aberto, o "Projeto" do OpenCode gravaria na pasta de sondagem.
        if let Some((_, targets, scope, _)) = &submit
            && !project
            && *scope == McpScope::Project
            && targets.contains(&Provider::Opencode)
            && let Some(ed) = &mut self.mcp.editor
        {
            ed.error = Some(
                lang.t(
                    "Abra uma conversa do projeto para gravar no opencode.jsonc dele.",
                    "Open a conversation in the project to save to its opencode.jsonc.",
                )
                .into(),
            );
            submit = None;
        }
        if cancel {
            self.mcp.editor = None;
        } else if let Some((entries, targets, scope, orig)) = submit {
            self.mcp
                .spawn_save(entries, targets, scope, orig, cwd.to_path_buf(), ctx);
        }
    }
}

/// Global ou Projeto do OpenCode; o Projeto só com uma conversa de projeto aberta.
fn opencode_scope_row(ui: &mut egui::Ui, scope: &mut McpScope, project: bool, lang: Language) {
    let current = opencode::scope_for(*scope);
    let label = |sc| opencode::scope_label(Provider::Opencode, sc, lang);
    ui.label(lang.t("Escopo (OpenCode)", "Scope (OpenCode)"));
    egui::ComboBox::from_id_salt("mcp_scope_opencode")
        .selected_text(label(current))
        .show_ui(ui, |ui| {
            for sc in [McpScope::User, McpScope::Project] {
                let allowed = sc != McpScope::Project || project;
                if ui
                    .add_enabled(allowed, egui::Button::selectable(current == sc, label(sc)))
                    .clicked()
                {
                    *scope = sc;
                }
            }
        });
    ui.end_row();
}

/// O que o destino escolhido não vai aceitar ou vai perder.
fn editor_warnings(ed: &McpEditorState, lang: Language) -> Vec<&'static str> {
    let mut out = Vec::new();
    let codex = ed.target.includes(Provider::Codex);
    if ed.transport_kind == TransportKind::Sse {
        if ed.target.includes(Provider::Antigravity) {
            out.push(lang.t(
                "Aviso: o Antigravity aceita apenas `stdio` e `http` (não `sse`).",
                "Warning: Antigravity only supports `stdio` and `http` (not `sse`).",
            ));
        }
        if codex {
            out.push(lang.t(
                "Aviso: o Codex não aceita `sse`.",
                "Warning: Codex does not support `sse`.",
            ));
        }
    }
    if codex && ed.transport_kind == TransportKind::Http {
        out.push(lang.t(
            "Aviso: o Codex não aceita headers e pode abrir o navegador para o login.",
            "Warning: Codex does not support headers and may open the browser to sign in.",
        ));
    }
    if ed.target == EditorTarget::One(Provider::Opencode) && ed.transport_kind == TransportKind::Sse
    {
        out.push(lang.t(
            "Aviso: o OpenCode aceita apenas `stdio` e `http` (não `sse`).",
            "Warning: OpenCode only supports `stdio` and `http` (not `sse`).",
        ));
    }
    if matches!(ed.editing, Some((Provider::Opencode, _, _))) {
        out.push(lang.t(
            "Salvar regrava o bloco deste servidor no opencode.jsonc: comentários dentro dele se perdem.",
            "Saving rewrites this server's block in opencode.jsonc: comments inside it will be lost.",
        ));
    }
    if matches!(ed.editing, Some((Provider::Codex, _, _))) {
        out.push(lang.t(
            "Salvar regrava o servidor no Codex: prazos, filtros definidos à mão e comentários dos MCPs no config.toml se perdem.",
            "Saving rewrites the server in Codex: timeouts, manual filters, and MCP comments in config.toml will be lost.",
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{EditorTarget, McpEditorState, TransportKind, editor_warnings};
    use crate::i18n::Language;
    use crate::model::Provider;
    use crate::sources::mcp::{McpScope, McpServer, McpStatus, McpTransport};
    use std::collections::BTreeMap;

    #[test]
    fn editor_monta_transporte_e_preserva_pares_no_roundtrip() {
        let mut env = BTreeMap::new();
        env.insert("API_KEY".into(), "123".into());
        let server = McpServer {
            name: "srv".into(),
            provider: Provider::Claude,
            scope: McpScope::User,
            transport: McpTransport::Stdio {
                command: "npx.cmd".into(),
                args: vec!["-y".into(), "@org/pkg".into()],
                env,
            },
            enabled: true,
            status: McpStatus::Enabled,
            tools: Vec::new(),
            non_portable: Vec::new(),
        };
        let mut ed = McpEditorState::from_server(&server);
        assert_eq!(ed.target, EditorTarget::One(Provider::Claude));
        assert_eq!(
            ed.build_transport(Language::PtBr).unwrap(),
            server.transport
        );

        ed.command.clear();
        assert!(ed.build_transport(Language::PtBr).is_err());

        ed.transport_kind = TransportKind::Http;
        ed.url = "https://example.com/mcp".into();
        ed.pairs = vec![
            ("  ".into(), "ignorado".into()),
            ("Authorization".into(), "Bearer tok".into()),
        ];
        match ed.build_transport(Language::PtBr).unwrap() {
            McpTransport::Http { url, headers } => {
                assert_eq!(url, "https://example.com/mcp");
                assert_eq!(
                    headers.get("Authorization").map(String::as_str),
                    Some("Bearer tok")
                );
                assert_eq!(headers.len(), 1);
            }
            other => panic!("esperava Http, veio {other:?}"),
        }

        ed.url.clear();
        assert!(ed.build_transport(Language::PtBr).is_err());
    }

    #[test]
    fn editor_avisa_incompatibilidades_por_destino_e_transporte() {
        let mut ed = McpEditorState::new_empty(None);
        ed.target = EditorTarget::All;
        ed.transport_kind = TransportKind::Sse;
        let warnings = editor_warnings(&ed, Language::PtBr);
        assert_eq!(warnings.len(), 2);

        ed.transport_kind = TransportKind::Http;
        ed.target = EditorTarget::One(Provider::Codex);
        ed.editing = Some((Provider::Codex, McpScope::User, "srv".into()));
        let warnings = editor_warnings(&ed, Language::PtBr);
        assert_eq!(warnings.len(), 2);

        ed.target = EditorTarget::One(Provider::Claude);
        ed.editing = None;
        assert!(editor_warnings(&ed, Language::PtBr).is_empty());
    }

    #[test]
    fn editor_target_lista_e_filtra_providers() {
        assert_eq!(
            EditorTarget::All.providers(&Provider::ENABLED),
            Provider::ENABLED.to_vec()
        );
        assert_eq!(
            EditorTarget::All.providers(&Provider::ALL),
            Provider::ALL.to_vec()
        );
        assert!(EditorTarget::All.includes(Provider::Claude));
        assert!(EditorTarget::All.includes(Provider::Antigravity));
        assert!(EditorTarget::All.includes(Provider::Codex));

        let one = EditorTarget::One(Provider::Codex);
        assert_eq!(one.providers(&Provider::ALL), vec![Provider::Codex]);
        assert!(one.includes(Provider::Codex));
        assert!(!one.includes(Provider::Claude));
    }

    #[test]
    fn preset_de_computer_use_vira_stdio_uvx_para_todos_com_aviso() {
        let ed = McpEditorState::computer_use();
        assert!(ed.warning && ed.editing.is_none());
        assert_eq!(ed.target, EditorTarget::All);
        let McpTransport::Stdio { command, args, .. } = ed.build_transport(Language::PtBr).unwrap()
        else {
            panic!("esperava stdio");
        };
        assert_eq!(command, "uvx");
        assert_eq!(args, ["windows-mcp"]);
    }
}
