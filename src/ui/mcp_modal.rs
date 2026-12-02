//! Gerenciador completo de servidores MCP (modal) e estado assíncrono compartilhado com a seção
//! compacta no painel de cotas (`usage_panel.rs`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, RichText, Sense, Stroke, Vec2};

use crate::app::PrumoApp;
use crate::model::Provider;
use crate::sources::SourceError;
use crate::sources::mcp::{self, McpScope, McpServer, McpStatus, McpTransport};
use crate::ui::{style, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTab {
    Form,
    PasteJson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTarget {
    Claude,
    Antigravity,
    Both,
}

/// O que o formulário do editor manda salvar: servidores, destino, escopo e o original (ao editar).
type EditorSubmit = (
    Vec<(String, McpTransport)>,
    EditorTarget,
    McpScope,
    Option<(Provider, McpScope, String)>,
);

impl EditorTarget {
    fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
            Self::Both => "Ambos",
        }
    }

    fn includes_claude(self) -> bool {
        matches!(self, Self::Claude | Self::Both)
    }

    fn includes_agy(self) -> bool {
        matches!(self, Self::Antigravity | Self::Both)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Stdio,
    Http,
    Sse,
}

impl TransportKind {
    fn label(self) -> &'static str {
        match self {
            Self::Stdio => "stdio (comando local)",
            Self::Http => "http (remoto)",
            Self::Sse => "sse (remoto, só Claude)",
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
}

impl McpEditorState {
    pub fn new_empty(default_provider: Option<Provider>) -> Self {
        let target = match default_provider {
            Some(Provider::Claude) => EditorTarget::Claude,
            Some(Provider::Antigravity) => EditorTarget::Antigravity,
            None => EditorTarget::Both,
        };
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
        let target = match s.provider {
            Provider::Claude => EditorTarget::Claude,
            Provider::Antigravity => EditorTarget::Antigravity,
        };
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
        }
    }

    fn build_transport(&self) -> Result<McpTransport, String> {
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
                    return Err("Informe o comando do servidor (ex.: npx.cmd).".into());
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
                    return Err("Informe a URL do servidor HTTP.".into());
                }
                Ok(McpTransport::Http {
                    url: url.to_string(),
                    headers: map,
                })
            }
            TransportKind::Sse => {
                let url = self.url.trim();
                if url.is_empty() {
                    return Err("Informe a URL do servidor SSE.".into());
                }
                Ok(McpTransport::Sse {
                    url: url.to_string(),
                    headers: map,
                })
            }
        }
    }
}

/// Resultado de uma operação MCP executada em background (`std::thread`).
pub enum McpTaskResult {
    Discovered {
        cwd: Option<PathBuf>,
        servers: Vec<McpServer>,
    },
    HealthChecked(Result<Vec<(String, McpStatus)>, SourceError>),
    Mutated {
        ok_message: String,
        result: Result<(), SourceError>,
        refresh_cwd: Option<PathBuf>,
    },
}

pub struct McpUiState {
    pub open: bool,
    pub servers: Vec<McpServer>,
    pub loaded: bool,
    pub loaded_for_cwd: Option<PathBuf>,
    pub loading: bool,
    pub filter_provider: Option<Provider>,
    pub search: String,
    pub busy: Option<String>,
    pub feedback: Option<(String, bool)>,
    pub revealed_secrets: HashSet<String>,
    pub confirm_remove: Option<(Provider, McpScope, String)>,
    pub editor: Option<McpEditorState>,
    /// Status obtidos pelo último "Verificar conexões" (`claude mcp list`), indexados por nome.
    pub health_overrides: HashMap<String, McpStatus>,
    tx: Sender<McpTaskResult>,
    rx: Receiver<McpTaskResult>,
}

impl Default for McpUiState {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            open: false,
            servers: Vec::new(),
            loaded: false,
            loaded_for_cwd: None,
            loading: false,
            filter_provider: None,
            search: String::new(),
            busy: None,
            feedback: None,
            revealed_secrets: HashSet::new(),
            confirm_remove: None,
            editor: None,
            health_overrides: HashMap::new(),
            tx,
            rx,
        }
    }
}

impl McpUiState {
    /// Garante que a lista local está carregada para `cwd` (dispara em thread só se mudou).
    pub fn ensure_loaded(&mut self, cwd: Option<PathBuf>, ctx: &egui::Context) {
        if self.loading {
            return;
        }
        if !self.loaded || self.loaded_for_cwd != cwd {
            self.request_refresh(cwd, ctx);
        }
    }

    pub fn request_refresh(&mut self, cwd: Option<PathBuf>, ctx: &egui::Context) {
        self.loading = true;
        self.loaded_for_cwd = cwd.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("mcp-discover".into())
            .spawn(move || {
                let servers = mcp::discover_all_local(cwd.as_deref());
                let _ = tx.send(McpTaskResult::Discovered { cwd, servers });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                McpTaskResult::Discovered { cwd, servers } => {
                    self.loading = false;
                    self.loaded = true;
                    self.loaded_for_cwd = cwd;
                    self.servers = servers;
                }
                McpTaskResult::HealthChecked(res) => {
                    self.busy = None;
                    match res {
                        Ok(list) => {
                            let count = list.len();
                            self.health_overrides.clear();
                            for (name, status) in list {
                                self.health_overrides.insert(name, status);
                            }
                            self.feedback = Some((
                                format!("Conexões verificadas ({count} servidor(es) no Claude)."),
                                false,
                            ));
                        }
                        Err(e) => {
                            self.feedback = Some((e.message, true));
                        }
                    }
                }
                McpTaskResult::Mutated {
                    ok_message,
                    result,
                    refresh_cwd,
                } => {
                    self.busy = None;
                    match result {
                        Ok(()) => {
                            self.feedback = Some((ok_message, false));
                            self.editor = None;
                            self.confirm_remove = None;
                            self.request_refresh(refresh_cwd, ctx);
                        }
                        Err(e) => {
                            let detail = match e.raw {
                                Some(raw) if !raw.trim().is_empty() => {
                                    format!("{}: {}", e.message, raw.trim())
                                }
                                _ => e.message,
                            };
                            self.feedback = Some((detail, true));
                        }
                    }
                }
            }
        }
    }

    pub fn effective_status<'a>(&'a self, server: &'a McpServer) -> &'a McpStatus {
        if server.provider == Provider::Claude
            && let Some(st) = self.health_overrides.get(&server.name)
        {
            return st;
        }
        &server.status
    }

    /// Aplica status ao vivo vindo do `mcp_status` de uma sessão ativa do Claude.
    pub fn apply_live_claude_status(&mut self, list: Vec<mcp::LiveMcpStatus>) {
        for item in list {
            self.health_overrides.insert(item.name, item.status);
        }
    }

    pub fn spawn_save(
        &mut self,
        entries: Vec<(String, McpTransport)>,
        target: EditorTarget,
        scope: McpScope,
        replace_original: Option<(Provider, McpScope, String)>,
        cwd: PathBuf,
        ctx: &egui::Context,
    ) {
        self.busy = Some("Salvando servidor MCP...".into());
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-save".into())
            .spawn(move || {
                let run = || -> Result<String, SourceError> {
                    if let Some((orig_prov, orig_scope, orig_name)) = replace_original {
                        // Se renomeou ou mudou de escopo no Claude, remove o antigo primeiro.
                        let renamed = entries.len() == 1
                            && (entries[0].0 != orig_name
                                || (orig_prov == Provider::Claude && scope != orig_scope));
                        if renamed {
                            let _ = mcp::remove_server(orig_prov, &orig_name, orig_scope, &cwd);
                        }
                    }
                    let mut saved = 0usize;
                    for (name, transport) in &entries {
                        if target.includes_claude() {
                            mcp::add_server(Provider::Claude, name, scope, transport, &cwd)?;
                            saved += 1;
                        }
                        if target.includes_agy() {
                            mcp::add_server(
                                Provider::Antigravity,
                                name,
                                McpScope::User,
                                transport,
                                &cwd,
                            )?;
                            saved += 1;
                        }
                    }
                    Ok(if saved == 1 {
                        "Servidor MCP salvo.".into()
                    } else {
                        format!("{saved} configurações de MCP salvas.")
                    })
                };
                let (ok_message, result) = match run() {
                    Ok(msg) => (msg, Ok(())),
                    Err(e) => (String::new(), Err(e)),
                };
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message,
                    result,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_remove(
        &mut self,
        provider: Provider,
        scope: McpScope,
        name: String,
        cwd: PathBuf,
        ctx: &egui::Context,
    ) {
        self.busy = Some(format!("Removendo `{name}`..."));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-remove".into())
            .spawn(move || {
                let res = mcp::remove_server(provider, &name, scope, &cwd);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!("Servidor `{name}` removido."),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_agy_toggle(
        &mut self,
        name: String,
        enabled: bool,
        cwd: PathBuf,
        ctx: &egui::Context,
    ) {
        self.busy = Some(format!(
            "{} `{name}` no Antigravity...",
            if enabled { "Ativando" } else { "Desativando" }
        ));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-agy-toggle".into())
            .spawn(move || {
                let res = mcp::set_agy_enabled(&name, enabled, &cwd);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!(
                        "`{name}` {} globalmente no Antigravity.",
                        if enabled { "ativado" } else { "desativado" }
                    ),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_check_health(&mut self, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some("Verificando conexões no Claude...".into());
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("mcp-health".into())
            .spawn(move || {
                let res = mcp::check_claude_health(&cwd);
                let _ = tx.send(McpTaskResult::HealthChecked(res));
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_claude_login(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some(format!("Aguardando autenticação de `{name}`..."));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-login".into())
            .spawn(move || {
                let res = mcp::claude_login(&name, &cwd).map(|_| ());
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!("Autenticação concluída para `{name}`."),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn spawn_claude_logout(&mut self, name: String, cwd: PathBuf, ctx: &egui::Context) {
        self.busy = Some(format!("Desconectando `{name}`..."));
        self.feedback = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_cwd = Some(cwd.clone());
        std::thread::Builder::new()
            .name("mcp-logout".into())
            .spawn(move || {
                let res = mcp::claude_logout(&name, &cwd);
                let _ = tx.send(McpTaskResult::Mutated {
                    ok_message: format!("Credenciais de `{name}` removidas."),
                    result: res,
                    refresh_cwd,
                });
                ctx.request_repaint();
            })
            .ok();
    }
}

/// Cor semântica do pontinho de status de um servidor MCP.
pub fn status_color(status: &McpStatus) -> Color32 {
    match status {
        McpStatus::Connected | McpStatus::Enabled => style::GREEN,
        McpStatus::Pending | McpStatus::PendingApproval | McpStatus::NeedsAuth => style::AMBER,
        McpStatus::Error(_) => style::RED,
        McpStatus::Disabled | McpStatus::Unknown => style::TEXT_MUTED,
    }
}

/// Desenha um pontinho de status de 7px centralizado verticalmente.
pub fn paint_status_dot(ui: &mut egui::Ui, color: Color32, tooltip: &str) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip);
    }
}

/// Divide uma linha de argumentos respeitando aspas simples e duplas.
pub fn split_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

impl PrumoApp {
    /// Pasta de trabalho efetiva para operações de MCP (projeto da conversa ativa ou fallback).
    pub(crate) fn active_mcp_cwd(&self) -> PathBuf {
        self.selected_cwd().unwrap_or_else(crate::config::probe_dir)
    }

    pub(crate) fn selected_cwd(&self) -> Option<PathBuf> {
        let (_, id) = self.selected.as_ref()?;
        self.chats
            .get(id)
            .map(|c| c.cwd.clone())
            .or_else(|| self.selected_thread().map(|t| t.cwd.clone()))
    }

    pub(crate) fn mcp_modal(&mut self, ctx: &egui::Context) {
        let cwd = self.active_mcp_cwd();
        self.mcp.ensure_loaded(self.selected_cwd(), ctx);

        let mut close = false;
        let response = egui::Modal::new(egui::Id::unique("gerenciar_mcps")).show(ctx, |ui| {
            ui.set_width(640.0);

            // Cabeçalho
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Servidores MCP")
                        .font(FontId::new(16.0, style::bold_family()))
                        .color(style::TEXT_PRIMARY),
                );
                if self.mcp.loading || self.mcp.busy.is_some() {
                    ui.add(egui::Spinner::new().size(13.0));
                }
                if let Some(msg) = &self.mcp.busy {
                    ui.label(RichText::new(msg).size(12.0).color(style::TEXT_MUTED));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::solar_icon_button(
                        ui,
                        widgets::SolarIcon::Close,
                        14.0,
                        Vec2::splat(24.0),
                        style::TEXT_MUTED,
                        style::TEXT_PRIMARY,
                    )
                    .on_hover_text("Fechar")
                    .clicked()
                    {
                        close = true;
                    }
                    let busy = self.mcp.busy.is_some();
                    if self.mcp.editor.is_none()
                        && style::primary_button(ui, "+ Novo", !busy).clicked()
                    {
                        self.mcp.editor = Some(McpEditorState::new_empty(self.mcp.filter_provider));
                        self.mcp.feedback = None;
                    }
                    if self.mcp.editor.is_none()
                        && style::ghost_button(
                            ui,
                            RichText::new("Verificar conexões")
                                .size(12.0)
                                .color(style::TEXT_SECONDARY),
                        )
                        .on_hover_text("Roda `claude mcp list` em segundo plano para checar saúde")
                        .clicked()
                        && !busy
                    {
                        self.mcp.spawn_check_health(cwd.clone(), ctx);
                    }
                    if self.mcp.editor.is_none()
                        && style::ghost_button(
                            ui,
                            RichText::new("Atualizar")
                                .size(12.0)
                                .color(style::TEXT_SECONDARY),
                        )
                        .clicked()
                        && !busy
                    {
                        self.mcp.request_refresh(self.selected_cwd(), ctx);
                    }
                });
            });

            if let Some((msg, is_err)) = &self.mcp.feedback {
                ui.add_space(6.0);
                let color = if *is_err { style::RED } else { style::GREEN };
                let bg = if *is_err {
                    Color32::from_rgba_unmultiplied(248, 113, 113, 20)
                } else {
                    Color32::from_rgba_unmultiplied(52, 211, 153, 20)
                };
                egui::Frame::new()
                    .fill(bg)
                    .stroke(Stroke::new(1.0, color.linear_multiply(0.5)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(msg).size(12.0).color(color));
                    });
            }

            ui.add_space(10.0);

            if self.mcp.editor.is_some() {
                self.mcp_editor_ui(ui, &cwd, ctx);
            } else {
                self.mcp_list_ui(ui, &cwd, ctx);
            }
        });

        if close || response.should_close() {
            self.mcp.open = false;
            self.mcp.editor = None;
            self.mcp.confirm_remove = None;
        }
    }

    fn mcp_list_ui(&mut self, ui: &mut egui::Ui, cwd: &Path, ctx: &egui::Context) {
        // Barra de filtro por provider + busca.
        ui.horizontal(|ui| {
            for (opt, label) in [
                (None, "Todos"),
                (Some(Provider::Claude), "Claude"),
                (Some(Provider::Antigravity), "Antigravity"),
            ] {
                let active = self.mcp.filter_provider == opt;
                let fill = if active {
                    style::BG_SURFACE_ACTIVE
                } else {
                    Color32::TRANSPARENT
                };
                let text_col = if active {
                    style::TEXT_PRIMARY
                } else {
                    style::TEXT_SECONDARY
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).size(12.0).color(text_col))
                            .fill(fill)
                            .stroke(Stroke::new(
                                1.0,
                                if active {
                                    style::BORDER_STRONG
                                } else {
                                    style::BORDER
                                },
                            ))
                            .corner_radius(CornerRadius::same(6)),
                    )
                    .clicked()
                {
                    self.mcp.filter_provider = opt;
                }
            }
            ui.add_space(8.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.mcp.search)
                    .hint_text("Buscar por nome, comando ou URL...")
                    .desired_width(ui.available_width()),
            );
        });

        ui.add_space(8.0);

        let query = self.mcp.search.trim().to_ascii_lowercase();
        let filtered: Vec<McpServer> = self
            .mcp
            .servers
            .iter()
            .filter(|s| {
                if let Some(p) = self.mcp.filter_provider
                    && s.provider != p
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                s.name.to_ascii_lowercase().contains(&query)
                    || s.transport.summary().to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let busy = self.mcp.busy.is_some();
        let mut to_edit: Option<McpServer> = None;
        let mut to_copy: Option<(McpServer, Provider)> = None;
        let mut to_toggle_agy: Option<(String, bool)> = None;
        let mut to_remove: Option<(Provider, McpScope, String)> = None;
        let mut to_login: Option<String> = None;
        let mut to_logout: Option<String> = None;

        // Altura fixa ligada à janela: evita o bug clássico de `ScrollArea` com `auto_shrink`
        // dentro de `egui::Modal` encolher ao filtrar 1 item e ficar travado ao voltar para Todos.
        let list_height = (ctx.content_rect().height() * 0.55).clamp(280.0, 440.0);
        egui::ScrollArea::vertical()
            .id_salt(("mcp_modal_lista", self.mcp.filter_provider))
            .min_scrolled_height(list_height)
            .max_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_height(list_height);
                if filtered.is_empty() {
                    style::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(if self.mcp.servers.is_empty() {
                                "Nenhum servidor MCP encontrado. Clique em \"+ Novo\" para adicionar."
                            } else {
                                "Nenhum servidor MCP corresponde ao filtro."
                            })
                            .color(style::TEXT_MUTED),
                        );
                    });
                    return;
                }
                for s in &filtered {
                    let status = self.mcp.effective_status(s).clone();
                    let status_tip = match &status {
                        McpStatus::Error(err) => format!("Erro: {err}"),
                        other => other.label().to_string(),
                    };

                    style::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());

                        // Linha 1: logo + nome + badges + ações
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            widgets::paint_logo(ui, s.provider, rect);

                            paint_status_dot(ui, status_color(&status), &status_tip);

                            ui.label(
                                RichText::new(&s.name)
                                    .font(FontId::new(13.5, style::bold_family()))
                                    .color(style::TEXT_PRIMARY),
                            );

                            badge(ui, s.transport.kind_label(), style::TEXT_SECONDARY);
                            badge(ui, s.scope.label(), style::TEXT_MUTED);
                            if !s.tools.is_empty() {
                                let tip = s.tools.join("\n");
                                badge(ui, &format!("{} tools", s.tools.len()), style::ACCENT)
                                    .on_hover_text(tip);
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let is_confirming = self.mcp.confirm_remove.as_ref()
                                        == Some(&(s.provider, s.scope, s.name.clone()));
                                    if is_confirming {
                                        if style::ghost_button(
                                            ui,
                                            RichText::new("Cancelar")
                                                .size(11.5)
                                                .color(style::TEXT_SECONDARY),
                                        )
                                        .clicked()
                                        {
                                            self.mcp.confirm_remove = None;
                                        }
                                        if style::danger_button(ui, "Confirmar").clicked() && !busy
                                        {
                                            to_remove = Some((s.provider, s.scope, s.name.clone()));
                                        }
                                    } else {
                                        if style::ghost_button(
                                            ui,
                                            RichText::new("Remover").size(11.5).color(style::RED),
                                        )
                                        .clicked()
                                            && !busy
                                        {
                                            self.mcp.confirm_remove =
                                                Some((s.provider, s.scope, s.name.clone()));
                                        }
                                        if style::ghost_button(
                                            ui,
                                            RichText::new("Editar")
                                                .size(11.5)
                                                .color(style::TEXT_SECONDARY),
                                        )
                                        .clicked()
                                            && !busy
                                        {
                                            to_edit = Some(s.clone());
                                        }
                                        let other = match s.provider {
                                            Provider::Claude => Provider::Antigravity,
                                            Provider::Antigravity => Provider::Claude,
                                        };
                                        if style::ghost_button(
                                            ui,
                                            RichText::new(format!("Copiar p/ {}", other.label()))
                                                .size(11.5)
                                                .color(style::ACCENT),
                                        )
                                        .on_hover_text(format!(
                                            "Cadastra uma cópia deste servidor no {}",
                                            other.label()
                                        ))
                                        .clicked()
                                            && !busy
                                        {
                                            to_copy = Some((s.clone(), other));
                                        }
                                        if s.provider == Provider::Antigravity {
                                            let lbl =
                                                if s.enabled { "Desativar" } else { "Ativar" };
                                            if style::ghost_button(
                                                ui,
                                                RichText::new(lbl)
                                                    .size(11.5)
                                                    .color(style::TEXT_SECONDARY),
                                            )
                                            .clicked()
                                                && !busy
                                            {
                                                to_toggle_agy = Some((s.name.clone(), !s.enabled));
                                            }
                                        }
                                        if s.provider == Provider::Claude
                                            && matches!(
                                                s.transport,
                                                McpTransport::Http { .. }
                                                    | McpTransport::Sse { .. }
                                            )
                                        {
                                            if style::ghost_button(
                                                ui,
                                                RichText::new("Sair")
                                                    .size(11.5)
                                                    .color(style::TEXT_MUTED),
                                            )
                                            .on_hover_text("Limpa credenciais OAuth deste MCP")
                                            .clicked()
                                                && !busy
                                            {
                                                to_logout = Some(s.name.clone());
                                            }
                                            if style::ghost_button(
                                                ui,
                                                RichText::new("Autenticar")
                                                    .size(11.5)
                                                    .color(style::AMBER),
                                            )
                                            .on_hover_text("Roda `claude mcp login`")
                                            .clicked()
                                                && !busy
                                            {
                                                to_login = Some(s.name.clone());
                                            }
                                        }
                                    }
                                },
                            );
                        });

                        // Linha 2: comando ou URL em monoespaçada
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(s.transport.summary())
                                .monospace()
                                .size(11.5)
                                .color(style::TEXT_SECONDARY),
                        );

                        // Linha 3 (opcional): env / headers com mascaramento de segredos
                        let pairs: &BTreeMap<String, String> = match &s.transport {
                            McpTransport::Stdio { env, .. } => env,
                            McpTransport::Http { headers, .. }
                            | McpTransport::Sse { headers, .. } => headers,
                        };
                        if !pairs.is_empty() {
                            ui.add_space(4.0);
                            let reveal_key =
                                format!("{:?}:{}:{}", s.provider, s.scope.claude_flag(), s.name);
                            let revealed = self.mcp.revealed_secrets.contains(&reveal_key);
                            ui.horizontal_wrapped(|ui| {
                                for (k, v) in pairs {
                                    let shown = if !revealed && mcp::is_sensitive_key(k) {
                                        mcp::mask_secret(v)
                                    } else {
                                        v.clone()
                                    };
                                    ui.label(
                                        RichText::new(format!("{k}={shown}"))
                                            .monospace()
                                            .size(11.0)
                                            .color(style::TEXT_MUTED),
                                    );
                                }
                                if pairs.keys().any(|k| mcp::is_sensitive_key(k))
                                    && style::ghost_button(
                                        ui,
                                        RichText::new(if revealed { "Ocultar" } else { "Mostrar" })
                                            .size(11.0)
                                            .color(style::TEXT_MUTED),
                                    )
                                    .clicked()
                                {
                                    if revealed {
                                        self.mcp.revealed_secrets.remove(&reveal_key);
                                    } else {
                                        self.mcp.revealed_secrets.insert(reveal_key);
                                    }
                                }
                            });
                        }
                    });
                    ui.add_space(6.0);
                }
            });

        if let Some(s) = to_edit {
            self.mcp.editor = Some(McpEditorState::from_server(&s));
            self.mcp.feedback = None;
        } else if let Some((s, other)) = to_copy {
            let target = match other {
                Provider::Claude => EditorTarget::Claude,
                Provider::Antigravity => EditorTarget::Antigravity,
            };
            self.mcp.spawn_save(
                vec![(s.name, s.transport)],
                target,
                McpScope::User,
                None,
                cwd.to_path_buf(),
                ctx,
            );
        } else if let Some((name, enabled)) = to_toggle_agy {
            self.mcp
                .spawn_agy_toggle(name, enabled, cwd.to_path_buf(), ctx);
        } else if let Some((prov, scope, name)) = to_remove {
            self.mcp
                .spawn_remove(prov, scope, name, cwd.to_path_buf(), ctx);
        } else if let Some(name) = to_login {
            self.mcp.spawn_claude_login(name, cwd.to_path_buf(), ctx);
        } else if let Some(name) = to_logout {
            self.mcp.spawn_claude_logout(name, cwd.to_path_buf(), ctx);
        }
    }

    fn mcp_editor_ui(&mut self, ui: &mut egui::Ui, cwd: &Path, ctx: &egui::Context) {
        let busy = self.mcp.busy.is_some();
        let mut cancel = false;
        let mut submit: Option<EditorSubmit> = None;

        if let Some(ed) = &mut self.mcp.editor {
            let title = if ed.editing.is_some() {
                "Editar servidor MCP"
            } else {
                "Novo servidor MCP"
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
                    (EditorTab::Form, "Formulário"),
                    (EditorTab::PasteJson, "Colar JSON"),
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
                        for t in [
                            EditorTarget::Claude,
                            EditorTarget::Antigravity,
                            EditorTarget::Both,
                        ] {
                            let enabled_opt = ed.editing.is_none() || ed.target == t;
                            ui.add_enabled_ui(enabled_opt, |ui| {
                                if ui.selectable_label(ed.target == t, t.label()).clicked() {
                                    ed.target = t;
                                }
                            });
                        }
                    });
                    ui.end_row();

                    if ed.target.includes_claude() {
                        ui.label("Escopo (Claude)");
                        egui::ComboBox::from_id_salt("mcp_scope_combo")
                            .selected_text(ed.scope.label())
                            .show_ui(ui, |ui| {
                                for sc in [McpScope::User, McpScope::Local, McpScope::Project] {
                                    if ui.selectable_label(ed.scope == sc, sc.label()).clicked() {
                                        ed.scope = sc;
                                    }
                                }
                            });
                        ui.end_row();
                    }
                });

            ui.add_space(8.0);

            match ed.tab {
                EditorTab::Form => {
                    egui::Grid::new("mcp_editor_form")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Nome");
                            ui.add(
                                egui::TextEdit::singleline(&mut ed.name)
                                    .hint_text("ex.: supabase")
                                    .desired_width(420.0),
                            );
                            ui.end_row();

                            ui.label("Transporte");
                            egui::ComboBox::from_id_salt("mcp_transport_combo")
                                .selected_text(ed.transport_kind.label())
                                .show_ui(ui, |ui| {
                                    for tk in [
                                        TransportKind::Stdio,
                                        TransportKind::Http,
                                        TransportKind::Sse,
                                    ] {
                                        if ui
                                            .selectable_label(ed.transport_kind == tk, tk.label())
                                            .clicked()
                                        {
                                            ed.transport_kind = tk;
                                        }
                                    }
                                });
                            ui.end_row();

                            match ed.transport_kind {
                                TransportKind::Stdio => {
                                    ui.label("Comando");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.command)
                                            .hint_text("ex.: npx.cmd")
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();

                                    ui.label("Argumentos");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.args_text)
                                            .hint_text("ex.: -y @supabase/mcp-server-supabase")
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();
                                }
                                TransportKind::Http | TransportKind::Sse => {
                                    ui.label("URL");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.url)
                                            .hint_text("https://mcp.exemplo.com/mcp")
                                            .desired_width(420.0),
                                    );
                                    ui.end_row();
                                }
                            }
                        });

                    if ed.transport_kind == TransportKind::Sse && ed.target.includes_agy() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Aviso: o Antigravity aceita apenas `stdio` e `http` (não `sse`).",
                            )
                            .size(11.5)
                            .color(style::AMBER),
                        );
                    }

                    ui.add_space(8.0);
                    let pairs_label = if ed.transport_kind == TransportKind::Stdio {
                        "Variáveis de ambiente (env)"
                    } else {
                        "Cabeçalhos HTTP (headers)"
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(pairs_label)
                                .size(12.0)
                                .color(style::TEXT_SECONDARY),
                        );
                        if style::ghost_button(
                            ui,
                            RichText::new("+ Adicionar").size(11.5).color(style::ACCENT),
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
                                    .hint_text("CHAVE")
                                    .desired_width(180.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(v)
                                    .hint_text("valor")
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
                        RichText::new(
                            "Cole um JSON no formato `{\"mcpServers\": { \"nome\": { ... } }}` ou um objeto de servidor.",
                        )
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
                        "Importar e salvar"
                    } else {
                        "Salvar"
                    };
                    if style::primary_button(ui, save_label, !busy).clicked() {
                        match ed.tab {
                            EditorTab::Form => {
                                let name = ed.name.trim().to_string();
                                if name.is_empty() || name.chars().any(char::is_whitespace) {
                                    ed.error = Some(
                                        "Informe um nome válido (sem espaços) para o servidor."
                                            .into(),
                                    );
                                } else {
                                    match ed.build_transport() {
                                        Ok(transport) => {
                                            submit = Some((
                                                vec![(name, transport)],
                                                ed.target,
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
                                            "O JSON não traz o nome do servidor — preencha na aba Formulário ou use `{\"mcpServers\": {\"nome\": {...}}}`."
                                                .into(),
                                        );
                                    } else {
                                        submit = Some((
                                            resolved,
                                            ed.target,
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
                        RichText::new("Cancelar").color(style::TEXT_SECONDARY),
                    )
                    .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        }

        if cancel {
            self.mcp.editor = None;
        } else if let Some((entries, target, scope, orig)) = submit {
            self.mcp
                .spawn_save(entries, target, scope, orig, cwd.to_path_buf(), ctx);
        }
    }
}

fn badge(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    egui::Frame::new()
        .fill(style::BG_SIDEBAR)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.5).color(color));
        })
        .response
}

#[cfg(test)]
mod tests {
    use super::split_args;

    #[test]
    fn divide_argumentos_com_aspas() {
        assert_eq!(
            split_args(r#"-y @pkg/mcp --path "C:\Meus Projetos\app""#),
            vec!["-y", "@pkg/mcp", "--path", r"C:\Meus Projetos\app"]
        );
    }
}
