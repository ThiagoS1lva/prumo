//! Painel lateral direito para leitura de arquivos Markdown (`.md`) mencionados no chat
//! ou abertos via `/artifact`, com alternância entre visualização estilizada e texto puro.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, RichText, Stroke};
use regex::Regex;

use crate::app::PrumoApp;
use crate::i18n::chat as chat_i18n;
use crate::ui::transcript::preserve_chat_line_breaks;
use crate::ui::{style, widgets};

const REFRESH_INTERVAL: Duration = Duration::from_millis(1500);
const MAX_HISTORY: usize = 12;

/// Estado do leitor lateral de Markdown.
pub struct MdViewerState {
    pub open: bool,
    pub active_path: Option<PathBuf>,
    pub content: String,
    pub error: Option<String>,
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
            content: String::new(),
            error: None,
            raw_mode: false,
            history: Vec::new(),
            last_modified: None,
            last_check: Instant::now(),
        }
    }
}

impl MdViewerState {
    /// Abre um arquivo `.md` (somente leitura) e o adiciona às abas recentes.
    pub fn open_file(&mut self, path: PathBuf) {
        self.push_history(&path);
        self.active_path = Some(path.clone());
        self.open = true;
        self.load(&path);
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
        if !self.open || self.last_check.elapsed() < REFRESH_INTERVAL {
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
        match std::fs::read_to_string(path) {
            Ok(text) => {
                self.content = text;
                self.error = None;
                self.last_modified = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
            }
            Err(e) => {
                self.content.clear();
                self.error = Some(format!("Não foi possível ler {}: {e}", path.display()));
                self.last_modified = None;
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
    /// Painel lateral direito com o leitor de arquivos Markdown (Estilizado / Puro).
    pub(crate) fn md_viewer_panel(&mut self, ui: &mut egui::Ui) {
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

                if style::ghost_button_small(ui, lang.t("Copiar", "Copy"))
                    .on_hover_text(lang.t("Copiar Markdown puro", "Copy raw Markdown"))
                    .clicked()
                {
                    ui.ctx().copy_text(self.md_viewer.content.clone());
                }

                // Toggle Estilizado / Puro.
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
            ui.colored_label(style::RED, err);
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
                                    RichText::new(&self.md_viewer.content)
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

/// Resolve uma URL ou caminho clicado no chat para um arquivo `.md` existente no disco.
pub fn resolve_markdown_url(
    url: &str,
    cwd: Option<&Path>,
    conversation_id: Option<&str>,
) -> Option<PathBuf> {
    let trimmed = url.trim();
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
    {
        return None;
    }

    // Remove âncora `#L10-L20` ou query string.
    let without_frag = trimmed.split(['#', '?']).next().unwrap_or(trimmed);

    // 1. `file:///...`
    if let Some(rest) = without_frag
        .strip_prefix("file:///")
        .or_else(|| without_frag.strip_prefix("file://"))
    {
        let decoded = percent_decode(rest);
        let normalized = normalize_windows_path(&decoded);
        let path = PathBuf::from(normalized);
        if is_markdown_path(&path) && path.is_file() {
            return Some(path);
        }
        return None;
    }

    // 2. Caminho absoluto ou relativo direto.
    let decoded = percent_decode(without_frag);
    let candidate = PathBuf::from(normalize_windows_path(&decoded));
    if !is_markdown_path(&candidate) {
        return None;
    }
    if candidate.is_absolute() && candidate.is_file() {
        return Some(candidate);
    }

    // Relativo ao projeto (`cwd`).
    if let Some(dir) = cwd {
        let joined = dir.join(&candidate);
        if joined.is_file() {
            return Some(joined);
        }
    }

    // Relativo à pasta de artefatos (`brain/<conversation_id>`).
    if let Some(cid) = conversation_id {
        for art in conversation_artifacts(cid) {
            if art.file_name() == candidate.file_name() {
                return Some(art);
            }
        }
    }

    // Relativo a `~/.claude/plans/`.
    if let Some(cdir) = crate::sources::claude_sessions::claude_dir() {
        let plan = cdir.join("plans").join(&candidate);
        if plan.is_file() {
            return Some(plan);
        }
    }

    None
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

/// Transforma menções soltas ou em crases de arquivos `.md` existentes (ex.: `` `docs/PLANO.md` ``
/// ou `CLAUDE.md`) em links clicáveis `[texto](file:///...)`, preservando links já existentes e
/// blocos de código cercados.
pub fn linkify_md_mentions(md: &str, cwd: Option<&Path>, conversation_id: Option<&str>) -> String {
    if !md.contains(".md") && !md.contains(".MD") && !md.contains(".markdown") {
        return md.to_string();
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        // Casa:
        // 1. Links Markdown existentes `[...](...)` -> preservados como estão.
        // 2. Código inline com caminho `.md`: `` `caminho/arquivo.md` ``.
        // 3. Caminho solto terminando em `.md` / `.markdown`.
        Regex::new(
            r"(?i)(\[[^\]]+\]\([^)]+\))|`([^`\r\n]+?\.(?:md|markdown))`|(?:^|[\s(\[;,])([A-Za-z0-9_./\\:\-]+\.(?:md|markdown))\b",
        )
        .expect("regex de menções .md")
    });

    let mut out = String::with_capacity(md.len());
    let mut fence: Option<char> = None;

    for chunk in md.split_inclusive('\n') {
        let trimmed = chunk.trim_start();
        if let Some(ch) = fence {
            if trimmed.starts_with(ch)
                && trimmed.bytes().take_while(|&b| b == ch as u8).count() >= 3
            {
                fence = None;
            }
            out.push_str(chunk);
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some('`');
            out.push_str(chunk);
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some('~');
            out.push_str(chunk);
            continue;
        }

        let replaced = re.replace_all(chunk, |caps: &regex::Captures| {
            // Link Markdown já pronto: não mexe.
            if let Some(existing) = caps.get(1) {
                return existing.as_str().to_string();
            }
            // Caminho em crases `` `foo.md` ``.
            if let Some(code_path) = caps.get(2) {
                let raw = code_path.as_str();
                if let Some(resolved) = resolve_markdown_url(raw, cwd, conversation_id) {
                    return format!("[`{raw}`]({})", path_to_file_url(&resolved));
                }
                return caps[0].to_string();
            }
            // Caminho solto `docs/PLANO.md`.
            if let Some(bare) = caps.get(3) {
                let full = caps.get(0).unwrap();
                let prefix = &chunk[full.start()..bare.start()];
                let raw = bare.as_str();
                if let Some(resolved) = resolve_markdown_url(raw, cwd, conversation_id) {
                    // Em crases como as outras: a menção vira um chip mono na cor do link.
                    return format!("{prefix}[`{raw}`]({})", path_to_file_url(&resolved));
                }
                return caps[0].to_string();
            }
            caps[0].to_string()
        });
        out.push_str(&replaced);
    }
    out
}

fn path_to_file_url(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let encoded = s.replace(' ', "%20");
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

fn normalize_windows_path(s: &str) -> String {
    let bytes = s.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        s[1..].replace('/', "\\")
    } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        s.replace('/', "\\")
    } else {
        s.to_string()
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_url_file_com_ancora_e_caminho_relativo() {
        let dir = std::env::temp_dir().join(format!("prumo-md-test-{}", std::process::id()));
        let docs = dir.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let file = docs.join("meu plano.md");
        std::fs::write(&file, "# Olá\n").unwrap();

        let url = format!("{}#L10-L20", path_to_file_url(&file));
        assert_eq!(resolve_markdown_url(&url, None, None), Some(file.clone()));
        assert_eq!(
            resolve_markdown_url("docs/meu plano.md", Some(&dir), None),
            Some(file.clone())
        );
        // Links externos não são interceptados.
        assert_eq!(
            resolve_markdown_url("https://example.com/README.md", Some(&dir), None),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caminho_da_trilha_relativo_ao_projeto() {
        let root = Path::new("C:/proj");
        assert_eq!(
            trail_path(Some(Path::new("C:/proj/docs/PLANO.md")), Some(root)),
            "docs/PLANO.md"
        );
        assert_eq!(
            trail_path(Some(Path::new("C:/outro/LEIA.md")), Some(root)),
            "C:/outro/LEIA.md"
        );
        assert_eq!(trail_path(None, Some(root)), "");
    }

    #[test]
    fn linkifica_mencoes_de_md_sem_quebrar_links_nem_codigo_cercado() {
        let dir = std::env::temp_dir().join(format!("prumo-linkify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("README.md");
        std::fs::write(&file, "# Repo\n").unwrap();

        let input = "Veja `README.md` e também README.md.\nLink pronto: [README.md](file:///x/README.md).\n```\nREADME.md\n```";
        let out = linkify_md_mentions(input, Some(&dir), None);
        assert!(out.contains("[`README.md`](file:///"));
        assert!(out.contains("e também [`README.md`](file:///"));
        assert!(out.contains("[README.md](file:///x/README.md)"));
        assert!(out.contains("```\nREADME.md\n```"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
