//! Leitor lateral dos arquivos citados no chat ou abertos via `/artifact`: Markdown estilizado ou
//! puro, e código (SQL e outros) com cores, números de linha e busca. Só leitura.

mod code;
mod find;
mod links;
mod load;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, RichText, Stroke};

use crate::app::PrumoApp;
use crate::i18n::{Language, chat as chat_i18n};
use crate::ui::transcript::preserve_chat_line_breaks;
use crate::ui::{style, widgets};

use code::{CodeView, Colors, Jump, Rows};
use find::Find;
use links::is_markdown_path;
pub use links::{FileLink, linkify_file_mentions, resolve_file_link};
use load::{LoadError, Msg};

const REFRESH_INTERVAL: Duration = Duration::from_millis(1500);
const MAX_HISTORY: usize = 12;
const COPY_FEEDBACK: Duration = Duration::from_secs(2);

/// Estado do leitor lateral.
pub struct MdViewerState {
    pub open: bool,
    pub active_path: Option<PathBuf>,
    pub content: Arc<str>,
    error: Option<LoadError>,
    /// O arquivo passou do limite: `content` tem só o começo.
    truncated: bool,
    /// Leitura em andamento; o conteúdo anterior do mesmo arquivo fica na tela até ela chegar.
    loading: Option<Receiver<Msg>>,
    rows: Rows,
    colors: Colors,
    find: Find,
    /// Linha do link que abriu o arquivo.
    target: Option<u32>,
    jump: Option<Jump>,
    copied_at: Option<Instant>,
    /// `false` = Estilizado (CommonMark), `true` = Puro (Markdown cru monoespaçado).
    pub raw_mode: bool,
    pub history: Vec<PathBuf>,
    last_modified: Option<SystemTime>,
    last_check: Instant,
}

impl Default for MdViewerState {
    fn default() -> Self {
        Self {
            open: false,
            active_path: None,
            content: "".into(),
            error: None,
            truncated: false,
            loading: None,
            rows: Rows::default(),
            colors: Colors::default(),
            find: Find::default(),
            target: None,
            jump: None,
            copied_at: None,
            raw_mode: false,
            history: Vec::new(),
            last_modified: None,
            last_check: Instant::now(),
        }
    }
}

impl MdViewerState {
    /// Abre um arquivo (somente leitura) e o adiciona ao histórico.
    pub fn open_file(&mut self, path: PathBuf) {
        self.open_link(FileLink { path, line: None });
    }

    /// Abre o arquivo na linha citada, quando há uma.
    pub fn open_link(&mut self, link: FileLink) {
        let FileLink { path, line } = link;
        self.push_history(&path);
        if !self
            .active_path
            .as_deref()
            .is_some_and(|active| paths_equal(active, &path))
        {
            self.content = "".into();
            self.error = None;
            self.truncated = false;
            self.rows = Rows::default();
            self.colors = Colors::default();
            self.find = Find::default();
            self.last_modified = None;
            self.copied_at = None;
        }
        self.target = line;
        self.jump = line.map(Jump::Line);
        self.load(&path);
        self.active_path = Some(path);
        self.open = true;
    }

    /// `true` quando o arquivo aberto é código, e não Markdown.
    fn is_code(&self) -> bool {
        self.active_path
            .as_deref()
            .is_some_and(|p| !is_markdown_path(p))
    }

    /// Abre uma lista de artefatos `.md` (ex.: `/artifact`), mantendo todos nas abas e
    /// selecionando o primeiro (ou o que casar com `filter`).
    pub fn open_artifacts(&mut self, paths: Vec<PathBuf>, filter: Option<&str>) {
        if paths.is_empty() {
            return;
        }
        let filter_lc = filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let chosen = filter_lc
            .as_deref()
            .and_then(|q| {
                paths.iter().find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.to_ascii_lowercase().contains(q))
                })
            })
            .cloned()
            .unwrap_or_else(|| paths[0].clone());

        for p in &paths {
            self.push_history(p);
        }
        self.open_file(chosen);
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// Recarrega o arquivo aberto se ele foi modificado no disco (com throttle de 1,5 s).
    pub fn refresh_if_changed(&mut self) {
        if !self.open || self.loading.is_some() || self.last_check.elapsed() < REFRESH_INTERVAL {
            return;
        }
        self.last_check = Instant::now();
        let Some(path) = self.active_path.clone() else {
            return;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            return;
        };
        let modified = meta.modified().ok();
        if modified != self.last_modified {
            self.load(&path);
        }
    }

    /// Quando o arquivo aberto mudou no disco pela última vez.
    pub fn modified_at(&self) -> Option<SystemTime> {
        self.last_modified
    }

    fn load(&mut self, path: &Path) {
        self.last_check = Instant::now();
        self.loading = Some(load::spawn(path, !is_markdown_path(path)));
    }

    /// Recebe o que a thread de leitura já entregou.
    fn poll(&mut self, ctx: &egui::Context) {
        while let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(Msg::Loaded { modified, result }) => {
                    self.last_modified = modified;
                    match result {
                        Ok(file) => {
                            self.content = file.text;
                            self.rows = file.rows;
                            self.colors = file.colors;
                            self.truncated = file.truncated;
                            self.error = None;
                        }
                        Err(error) => {
                            self.content = "".into();
                            self.rows = Rows::default();
                            self.colors = Colors::default();
                            self.truncated = false;
                            self.error = Some(error);
                        }
                    }
                    self.find.search(&self.content);
                }
                Ok(Msg::Colors(more)) => self.colors.extend(more),
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(30));
                    return;
                }
                Err(TryRecvError::Disconnected) => self.loading = None,
            }
        }
    }

    fn push_history(&mut self, path: &Path) {
        if let Some(pos) = self.history.iter().position(|p| paths_equal(p, path)) {
            let existing = self.history.remove(pos);
            self.history.insert(0, existing);
        } else {
            self.history.insert(0, path.to_path_buf());
            if self.history.len() > MAX_HISTORY {
                self.history.truncate(MAX_HISTORY);
            }
        }
    }
}

impl PrumoApp {
    /// Painel lateral direito com o leitor de arquivos.
    pub(crate) fn md_viewer_panel(&mut self, ui: &mut egui::Ui) {
        self.md_viewer.poll(ui.ctx());
        self.md_viewer.refresh_if_changed();
        let lang = self.config.language;

        let active_path = self.md_viewer.active_path.clone();
        let file_name = active_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Markdown")
            .to_string();
        let full_path = active_path
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();

        // Cabeçalho: nome do arquivo (ou as abas), Puro/Estilizado, copiar e fechar.
        style::side_header(ui, |ui| {
            {
                if style::icon_button_small(
                    ui,
                    widgets::SolarIcon::Close,
                    lang.t("Fechar leitor", "Close viewer"),
                )
                .clicked()
                {
                    self.md_viewer.close();
                }

                self.md_viewer.copy_button(ui, lang);

                // Toggle Estilizado / Puro, só no Markdown.
                if !self.md_viewer.is_code() {
                    egui::Frame::new()
                        .fill(style::BG_BASE)
                        .stroke(Stroke::new(1.0, style::BORDER))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(2))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            mode_chip(ui, lang.t("Puro", "Raw"), self.md_viewer.raw_mode, || {
                                self.md_viewer.raw_mode = true;
                            });
                            mode_chip(
                                ui,
                                lang.t("Estilizado", "Rendered"),
                                !self.md_viewer.raw_mode,
                                || {
                                    self.md_viewer.raw_mode = false;
                                },
                            );
                        });
                }

                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if self.changes.tabs {
                        self.files_tabs(ui);
                        return;
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(&file_name)
                                .strong()
                                .size(13.5)
                                .color(style::TEXT_PRIMARY),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&full_path);
                });
            }
        });

        // Trilha: voltar ao arquivo anterior, caminho relativo ao projeto e "atualizado há N".
        let previous = self.md_viewer.history.get(1).cloned();
        let project = self.current_project();
        let mut go_back = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let back_tip = previous.as_deref().and_then(|p| p.file_name()).map_or_else(
                || {
                    lang.t("Nenhum arquivo anterior", "No previous file")
                        .to_string()
                },
                |n| chat_i18n::back_to_file(lang, &n.to_string_lossy()),
            );
            let back = ui.add_enabled_ui(previous.is_some(), |ui| {
                style::icon_button_small(ui, widgets::SolarIcon::ArrowLeft, &back_tip)
            });
            go_back = back.inner.clicked();
            if let Some(at) = self.md_viewer.modified_at() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let at: chrono::DateTime<chrono::Utc> = at.into();
                    let ago = crate::time_fmt::compact_since_for(lang, at, chrono::Utc::now());
                    let text = chat_i18n::updated_ago(lang, &ago);
                    ui.label(RichText::new(text).size(11.0).color(style::TEXT_MUTED));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(trail_path(
                                    active_path.as_deref(),
                                    project.as_deref(),
                                ))
                                .monospace()
                                .size(11.5)
                                .color(style::TEXT_SECONDARY),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&full_path);
                    });
                });
            }
        });
        if go_back && let Some(p) = previous {
            self.md_viewer.open_file(p);
        }
        ui.add_space(8.0);

        if let Some(err) = &self.md_viewer.error {
            let text = match err {
                LoadError::Io(reason) => chat_i18n::cannot_read_file(lang, &full_path, reason),
                LoadError::Binary => lang
                    .t(
                        "Arquivo binário: não dá para mostrar como texto.",
                        "Binary file: it can't be shown as text.",
                    )
                    .to_string(),
            };
            ui.colored_label(style::RED, text);
            return;
        }
        if self.md_viewer.truncated {
            ui.label(
                RichText::new(chat_i18n::file_truncated(
                    lang,
                    load::MAX_BYTES / (1024 * 1024),
                ))
                .size(11.5)
                .color(style::AMBER),
            );
            ui.add_space(4.0);
        }
        if self.md_viewer.is_code() {
            self.md_viewer.code_ui(ui, lang);
            return;
        }

        let scroll_id = active_path
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        egui::ScrollArea::vertical()
            .id_salt(("md_viewer_body", scroll_id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                if self.md_viewer.raw_mode {
                    egui::Frame::new()
                        .fill(style::BG_CODE)
                        .stroke(Stroke::new(1.0, style::BORDER))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&*self.md_viewer.content)
                                        .font(FontId::monospace(12.5))
                                        .color(style::TEXT_PRIMARY),
                                )
                                .wrap(),
                            );
                        });
                } else {
                    let formatted = preserve_chat_line_breaks(&self.md_viewer.content);
                    ui.scope(|ui| {
                        ui.visuals_mut().widgets.noninteractive.fg_stroke.color =
                            Color32::from_gray(232);
                        style::markdown_viewer().show(ui, &mut self.markdown, &formatted);
                    });
                }
                ui.add_space(16.0);
            });
    }
}

impl MdViewerState {
    fn copy_button(&mut self, ui: &mut egui::Ui, lang: Language) {
        let copied = self
            .copied_at
            .is_some_and(|at| at.elapsed() < COPY_FEEDBACK);
        let label = if copied {
            lang.t("Copiado", "Copied")
        } else {
            lang.t("Copiar", "Copy")
        };
        // Arquivo cortado: o aviso evita colar meio script achando que é o inteiro.
        let tip = if self.truncated {
            lang.t("Copiar só o trecho mostrado", "Copy only the part shown")
        } else {
            lang.t("Copiar o arquivo inteiro", "Copy the whole file")
        };
        let button = ui
            .add_enabled_ui(!self.content.is_empty(), |ui| {
                style::ghost_button_small(ui, label).on_hover_text(tip)
            })
            .inner;
        if button.clicked() {
            ui.ctx().copy_text(self.content.to_string());
            self.copied_at = Some(Instant::now());
        }
        if copied || button.clicked() {
            ui.ctx().request_repaint_after(COPY_FEEDBACK);
        }
    }

    /// Busca e código do arquivo aberto.
    fn code_ui(&mut self, ui: &mut egui::Ui, lang: Language) {
        if self.content.is_empty() {
            let text = if self.loading.is_some() {
                lang.t("Carregando…", "Loading…")
            } else {
                lang.t("Arquivo vazio.", "Empty file.")
            };
            ui.label(RichText::new(text).size(12.5).color(style::TEXT_MUTED));
            return;
        }
        if let Some(jump) = self.find.show(ui, &self.content, lang) {
            self.jump = Some(jump);
        }
        ui.add_space(6.0);
        let id = egui::Id::unique(("codigo_do_leitor", &self.active_path));
        let view = CodeView {
            text: &self.content,
            rows: &self.rows,
            colors: &self.colors,
            target: self.target,
            matches: &self.find.matches,
            current: self.find.current(),
        };
        let jump = self.jump.take();
        egui::Frame::new()
            .fill(style::BG_CODE)
            .stroke(Stroke::new(1.0, style::BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(4))
            .show(ui, |ui| view.show(ui, id, jump));
    }
}

fn mode_chip(ui: &mut egui::Ui, label: &str, active: bool, on_click: impl FnOnce()) {
    if style::segment(ui, label, active).clicked() {
        on_click();
    }
}

/// Lista os artefatos `.md` de uma conversa do Antigravity (ordenados do mais recente ao mais antigo).
pub fn conversation_artifacts(conversation_id: &str) -> Vec<PathBuf> {
    conversation_artifacts_for(conversation_id, None)
}

/// Lista os artefatos `.md` de uma conversa do Antigravity na conta informada (`None` = padrão).
pub fn conversation_artifacts_for(conversation_id: &str, account_id: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(id) = account_id {
        dirs.push(crate::sources::agy_accounts::account_brain_dir(id).join(conversation_id));
    } else if let Some(home) = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()) {
        dirs.push(
            home.join(".gemini")
                .join("antigravity-cli")
                .join("brain")
                .join(conversation_id),
        );
        dirs.push(
            home.join(".gemini")
                .join("antigravity")
                .join("brain")
                .join(conversation_id),
        );
    }
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    for base in dirs {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_file() && is_markdown_path(&path) {
                let mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                found.push((mtime, path));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut out = Vec::new();
    for (_, p) in found {
        if !out
            .iter()
            .any(|existing: &PathBuf| paths_equal(existing, &p))
        {
            out.push(p);
        }
    }
    out
}

/// Caminho mostrado na trilha: relativo ao projeto quando o arquivo está dentro dele, com `/`.
pub fn trail_path(path: Option<&Path>, project: Option<&Path>) -> String {
    let Some(path) = path else {
        return String::new();
    };
    let shown = project
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    shown.display().to_string().replace('\\', "/")
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

#[cfg(test)]
mod tests;
