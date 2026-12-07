//! Estado do painel lateral "Alterações", cache de diffs e montagem de citações/commit.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32};

use crate::i18n::Language;
use crate::sources::SourceError;
use crate::sources::git::{
    ChangeKind, ChangedFile, DiffLineKind, DiffSource, FileDiff, GitChanges,
};
use crate::ui::style;

/// Diff maior que isso só aparece com "Mostrar mesmo assim".
pub(super) const MAX_DIFF_LINES: usize = 2000;
/// Pedido de commit lista no máximo estes arquivos.
const MAX_FILES_IN_REQUEST: usize = 40;

/// Arquivo dentro de uma seção: a comparação e o caminho novo.
pub type FileKey = (DiffSource, String);

pub(super) enum DiffEntry {
    Loading,
    Ready {
        diff: Arc<FileDiff>,
        /// Maior linha em caracteres, para a rolagem horizontal.
        max_chars: usize,
    },
    Failed(String),
}

/// Linhas marcadas no diff para citar (índices em `FileDiff::lines`, inclusivos).
pub(super) struct LineSelection {
    pub(super) key: FileKey,
    pub(super) anchor: usize,
    pub(super) start: usize,
    pub(super) end: usize,
}

pub struct ChangesState {
    pub open: bool,
    /// Projeto mostrado (pasta em `config.projects`).
    pub project: Option<PathBuf>,
    /// Com o leitor `.md` também aberto: qual aba está na frente.
    pub show_markdown: bool,
    /// Alterações e `.md` abertos juntos: o cabeçalho mostra as duas abas no lugar do título.
    pub tabs: bool,
    pub data: Option<GitChanges>,
    pub not_a_repo: bool,
    pub error: Option<SourceError>,
    pub at: Option<DateTime<Utc>>,
    /// Seções recolhidas: 0 = Alterações, 1 = Commitado na branch.
    pub(super) collapsed: [bool; 2],
    pub(super) expanded: HashSet<FileKey>,
    pub(super) diffs: HashMap<FileKey, (u64, DiffEntry)>,
    pub(super) show_big: HashSet<FileKey>,
    pub(super) selection: Option<LineSelection>,
    /// Sobe a cada lista nova: diffs de gerações antigas são recarregados se estiverem abertos.
    generation: u64,
    tx: Sender<(FileKey, u64, Result<FileDiff, SourceError>)>,
    rx: Receiver<(FileKey, u64, Result<FileDiff, SourceError>)>,
}

impl Default for ChangesState {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            open: false,
            project: None,
            show_markdown: false,
            tabs: false,
            data: None,
            not_a_repo: false,
            error: None,
            at: None,
            collapsed: [false; 2],
            expanded: HashSet::new(),
            diffs: HashMap::new(),
            show_big: HashSet::new(),
            selection: None,
            generation: 0,
            tx,
            rx,
        }
    }
}

impl ChangesState {
    /// Abre o painel no projeto (trocar de projeto limpa o que estava aberto).
    pub fn open_for(&mut self, project: PathBuf) {
        if self.project.as_ref() != Some(&project) {
            self.data = None;
            self.not_a_repo = false;
            self.error = None;
            self.at = None;
            self.expanded.clear();
            self.diffs.clear();
            self.show_big.clear();
            self.selection = None;
            self.project = Some(project);
        }
        self.open = true;
        self.show_markdown = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.selection = None;
    }

    /// A pasta aberta não está num repositório Git (estado, não erro).
    pub fn set_not_a_repo(&mut self, at: DateTime<Utc>) {
        self.at = Some(at);
        self.not_a_repo = true;
        self.data = None;
        self.error = None;
        self.expanded.clear();
        self.diffs.clear();
        self.show_big.clear();
        self.selection = None;
    }

    /// Lista nova vinda do worker do Git.
    pub fn apply(&mut self, result: Result<GitChanges, SourceError>, at: DateTime<Utc>) {
        self.at = Some(at);
        self.not_a_repo = false;
        match result {
            Ok(data) => {
                if self.data.as_ref() == Some(&data) {
                    return;
                }
                self.generation += 1;
                let present: HashSet<FileKey> = keys_of(&data).collect();
                self.expanded.retain(|k| present.contains(k));
                self.diffs.retain(|k, _| self.expanded.contains(k));
                if self
                    .selection
                    .as_ref()
                    .is_some_and(|s| !present.contains(&s.key))
                {
                    self.selection = None;
                }
                self.data = Some(data);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Recebe os diffs calculados nas threads.
    pub fn poll(&mut self) {
        while let Ok((key, generation, result)) = self.rx.try_recv() {
            let entry = match result {
                Ok(diff) => {
                    let max_chars = diff
                        .lines
                        .iter()
                        .map(|l| l.text.chars().count())
                        .max()
                        .unwrap_or(0);
                    DiffEntry::Ready {
                        diff: Arc::new(diff),
                        max_chars,
                    }
                }
                Err(e) => DiffEntry::Failed(e.message),
            };
            self.diffs.insert(key, (generation, entry));
        }
    }

    pub(super) fn file(&self, key: &FileKey) -> Option<&ChangedFile> {
        let data = self.data.as_ref()?;
        let list = match key.0 {
            DiffSource::Worktree => &data.worktree,
            DiffSource::Branch(_) => &data.branch,
        };
        list.iter().find(|f| f.path == key.1)
    }

    /// Pede o diff dos arquivos abertos que ainda não têm (ou têm de uma lista anterior).
    pub(super) fn request_missing(&mut self, ctx: &egui::Context) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let wanted: Vec<FileKey> = self
            .expanded
            .iter()
            .filter(|k| match self.diffs.get(*k) {
                None => true,
                Some((g, DiffEntry::Ready { .. } | DiffEntry::Failed(_))) => *g < self.generation,
                Some((_, DiffEntry::Loading)) => false,
            })
            .cloned()
            .collect();
        for key in wanted {
            let Some(file) = self.file(&key).cloned() else {
                continue;
            };
            let generation = self.generation;
            // Mantém o diff anterior na tela enquanto o novo não chega.
            if !self.diffs.contains_key(&key) {
                self.diffs
                    .insert(key.clone(), (generation, DiffEntry::Loading));
            } else if let Some((g, _)) = self.diffs.get_mut(&key) {
                *g = generation;
            }
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            let data = data.clone();
            let _ = std::thread::Builder::new()
                .name("diff".into())
                .spawn(move || {
                    let result = crate::sources::git::file_diff(&data, &key.0, &file);
                    let _ = tx.send((key, generation, result));
                    ctx.request_repaint();
                });
        }
    }

    pub(super) fn toggle(&mut self, key: FileKey) {
        if !self.expanded.remove(&key) {
            self.expanded.insert(key);
        }
    }
}

fn keys_of(data: &GitChanges) -> impl Iterator<Item = FileKey> + '_ {
    let worktree = data
        .worktree
        .iter()
        .map(|f| (DiffSource::Worktree, f.path.clone()));
    let branch = data.base.iter().flat_map(move |base| {
        data.branch
            .iter()
            .map(move |f| (DiffSource::Branch(base.clone()), f.path.clone()))
    });
    worktree.chain(branch)
}

/// Uma linha da lista virtualizada.
pub(super) enum Row {
    Section(usize),
    Empty,
    File(FileKey),
    Note(FileKey, Note),
    Line(FileKey, usize),
}

pub(super) enum Note {
    Loading,
    Failed(String),
    Binary,
    Big(usize),
    NoChanges,
}

pub(super) fn kind_color(kind: ChangeKind) -> Color32 {
    match kind {
        ChangeKind::Modified | ChangeKind::TypeChanged => style::AMBER,
        ChangeKind::Added | ChangeKind::Untracked | ChangeKind::Copied => style::GREEN,
        ChangeKind::Deleted | ChangeKind::Conflict => style::RED,
        ChangeKind::Renamed => style::TEXT_SECONDARY,
    }
}

/// Texto da citação: `caminho:linhas` e as linhas com `+`/`-`.
pub(super) fn quote_text(path: &str, diff: &FileDiff, start: usize, end: usize) -> String {
    let lines = &diff.lines[start..=end.min(diff.lines.len().saturating_sub(1))];
    let numbers: Vec<u32> = lines.iter().filter_map(|l| l.new.or(l.old)).collect();
    let range = match (numbers.first(), numbers.last()) {
        (Some(a), Some(b)) if a != b => format!(":{a}-{b}"),
        (Some(a), _) => format!(":{a}"),
        _ => String::new(),
    };
    let mut out = format!("{path}{range}");
    for l in lines {
        let prefix = match l.kind {
            DiffLineKind::Added => "+",
            DiffLineKind::Removed => "-",
            DiffLineKind::Context => " ",
            DiffLineKind::Hunk | DiffLineKind::Note => "",
        };
        out.push('\n');
        out.push_str(prefix);
        out.push_str(&l.text);
    }
    out
}

/// Pedido de commit para o agente, com a lista dos arquivos.
#[allow(dead_code)]
pub fn commit_request(files: &[ChangedFile]) -> String {
    commit_request_for(Language::PtBr, files)
}

/// Pedido de commit para o agente no idioma escolhido, com a lista dos arquivos.
pub fn commit_request_for(lang: Language, files: &[ChangedFile]) -> String {
    let mut text = String::from(lang.t(
        "Faça o commit das alterações abaixo, separando em commits coerentes, com mensagens no \
         padrão do repositório. Rode antes a validação que o projeto pede.\n",
        "Commit the changes below, splitting into coherent commits with messages following the \
         repository's conventions. Run the project's required checks first.\n",
    ));
    for f in files.iter().take(MAX_FILES_IN_REQUEST) {
        text.push_str(&format!("\n- {} {}", f.kind.letter(), f.path));
    }
    if files.len() > MAX_FILES_IN_REQUEST {
        let extra = files.len() - MAX_FILES_IN_REQUEST;
        text.push_str(&match lang {
            Language::PtBr => format!("\n- … e mais {extra} arquivos"),
            Language::En => format!("\n- … and {extra} more files"),
        });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::git::DiffLine;

    fn line(kind: DiffLineKind, old: Option<u32>, new: Option<u32>, text: &str) -> DiffLine {
        DiffLine {
            kind,
            old,
            new,
            text: text.into(),
        }
    }

    #[test]
    fn citacao_leva_caminho_intervalo_e_sinais() {
        let diff = FileDiff {
            lines: vec![
                line(DiffLineKind::Hunk, None, None, "@@ -1,2 +1,2 @@"),
                line(DiffLineKind::Context, Some(1), Some(1), "a"),
                line(DiffLineKind::Removed, Some(2), None, "b"),
                line(DiffLineKind::Added, None, Some(2), "c"),
            ],
            binary: false,
        };
        assert_eq!(
            quote_text("src/x.rs", &diff, 1, 3),
            "src/x.rs:1-2\n a\n-b\n+c"
        );
        assert_eq!(quote_text("src/x.rs", &diff, 3, 3), "src/x.rs:2\n+c");
    }

    #[test]
    fn pedido_de_commit_lista_os_arquivos() {
        let f = ChangedFile {
            path: "src/a.rs".into(),
            old_path: None,
            kind: ChangeKind::Modified,
            added: Some(1),
            removed: Some(0),
            binary: false,
        };
        let text = commit_request(&[f]);
        assert!(text.ends_with("\n- M src/a.rs"));
    }

    #[test]
    fn nao_e_repositorio_limpa_dados_e_nao_vira_erro() {
        let mut st = ChangesState::default();
        let now = Utc::now();
        st.open_for(PathBuf::from("C:/tmp/sem-git"));
        st.set_not_a_repo(now);
        assert!(st.not_a_repo);
        assert!(st.error.is_none());
        assert!(st.data.is_none());

        st.apply(
            Ok(GitChanges {
                root: PathBuf::from("C:/tmp/sem-git"),
                has_head: false,
                worktree: Vec::new(),
                base: None,
                branch: Vec::new(),
            }),
            now,
        );
        assert!(!st.not_a_repo);
        assert!(st.data.is_some());
    }

    #[test]
    fn files_label_e_alternar_abertura() {
        use super::super::files_label;
        assert_eq!(files_label(0), "0 arquivos");
        assert_eq!(files_label(1), "1 arquivo");
        assert_eq!(files_label(3), "3 arquivos");

        let mut st = ChangesState::default();
        st.open_for(PathBuf::from("C:/proj"));
        assert!(st.open);
        assert_eq!(st.project.as_deref(), Some(std::path::Path::new("C:/proj")));
        st.close();
        assert!(!st.open);
    }
}
