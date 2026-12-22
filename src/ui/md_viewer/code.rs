//! Visualização de código do leitor lateral: divisão em linhas, cores por sintaxe e desenho só
//! das linhas na tela.

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, FontId, Rect, TextFormat, UiBuilder, pos2, text::LayoutJob, vec2,
};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::ui::style;

const ROW_H: f32 = 18.0;
const FONT: f32 = 12.5;
/// Linha maior que isto (JSON minificado) continua na linha visual de baixo: o egui monta a linha
/// inteira de uma vez, e uma de 2 MB travaria a tela.
const MAX_ROW: usize = 1000;
/// Linhas maiores ficam sem cores: o realce é por expressão regular e cada uma custaria segundos.
const MAX_COLORED_LINE: usize = 5000;
/// Teto de linhas: com muito mais que isto a posição em `f32` perde a precisão de um pixel.
const MAX_ROWS: usize = 400_000;

/// Linha visual: trecho do texto e o número da linha do arquivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    start: u32,
    end: u32,
    line: u32,
    /// `false` na continuação de uma linha comprida, que não repete o número.
    first: bool,
}

#[derive(Debug, Default)]
pub struct Rows {
    rows: Vec<Row>,
    /// Largura da maior linha, em colunas.
    columns: usize,
}

impl Rows {
    /// Linha visual que contém o byte `at`.
    fn at(&self, at: u32) -> usize {
        self.rows
            .partition_point(|r| r.start <= at)
            .saturating_sub(1)
    }

    /// Primeira linha visual da linha `line` do arquivo (a última, se o arquivo é menor).
    fn of_line(&self, line: u32) -> usize {
        self.rows
            .partition_point(|r| r.line < line)
            .min(self.rows.len().saturating_sub(1))
    }
}

/// Divide o texto em linhas visuais. O segundo valor é até onde o texto coube em `MAX_ROWS`.
pub fn split_rows(text: &str) -> (Rows, usize) {
    let mut out = Rows::default();
    let mut offset = 0;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        if out.rows.len() >= MAX_ROWS {
            return (out, offset);
        }
        let line = raw.trim_end_matches(['\r', '\n']);
        let mut start = 0;
        loop {
            let mut end = line.len().min(start + MAX_ROW);
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            let columns = line[start..end]
                .chars()
                .map(|c| if c == '\t' { 4 } else { 1 })
                .sum();
            out.columns = out.columns.max(columns);
            out.rows.push(Row {
                start: (offset + start) as u32,
                end: (offset + end) as u32,
                line: index as u32 + 1,
                first: start == 0,
            });
            start = end;
            if start >= line.len() {
                break;
            }
        }
        offset += raw.len();
    }
    (out, offset)
}

/// Cor a partir de cada posição do texto, em ordem.
#[derive(Debug, Default)]
pub struct Colors(Vec<(u32, Color32)>);

impl Colors {
    pub fn extend(&mut self, more: Colors) {
        self.0.extend(more.0);
    }
}

/// Realce por sintaxe em pedaços, para um arquivo grande não esperar o fim.
pub struct Highlighter<'a> {
    lines: HighlightLines<'static>,
    text: &'a str,
    at: usize,
}

impl<'a> Highlighter<'a> {
    /// `None` quando não há sintaxe para a extensão: o arquivo aparece sem cores.
    pub fn new(path: &Path, text: &'a str) -> Option<Self> {
        Some(Self {
            lines: HighlightLines::new(syntax_for(path)?, theme()?),
            text,
            at: 0,
        })
    }

    pub fn done(&self) -> bool {
        self.at >= self.text.len()
    }

    /// Colore até o fim do texto ou até `deadline`.
    pub fn advance(&mut self, deadline: Instant) -> Colors {
        let mut out: Vec<(u32, Color32)> = Vec::new();
        for line in self.text[self.at..].split_inclusive('\n') {
            let mut at = self.at;
            let parts = if line.len() <= MAX_COLORED_LINE {
                self.lines.highlight_line(line, syntaxes()).ok()
            } else {
                None
            };
            match parts {
                Some(parts) => {
                    for (style, part) in parts {
                        let c = style.foreground;
                        push_color(&mut out, at, Color32::from_rgb(c.r, c.g, c.b));
                        at += part.len();
                    }
                }
                None => push_color(&mut out, at, style::TEXT_PRIMARY),
            }
            self.at += line.len();
            if Instant::now() >= deadline {
                break;
            }
        }
        // O que ainda não foi colorido não herda a cor do último trecho.
        push_color(&mut out, self.at, style::TEXT_PRIMARY);
        Colors(out)
    }
}

fn push_color(out: &mut Vec<(u32, Color32)>, at: usize, color: Color32) {
    if out.last().is_none_or(|(_, last)| *last != color) {
        out.push((at as u32, color));
    }
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme() -> Option<&'static Theme> {
    static THEME: OnceLock<Option<Theme>> = OnceLock::new();
    THEME
        .get_or_init(|| {
            ThemeSet::load_from_reader(&mut std::io::Cursor::new(style::SYNTAX_THEME_BYTES)).ok()
        })
        .as_ref()
}

fn syntax_for(path: &Path) -> Option<&'static SyntaxReference> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    // O pacote do syntect não traz estas; a sintaxe mais próxima acerta quase tudo.
    let ext = match ext.as_str() {
        "ts" | "tsx" | "jsx" | "mjs" | "cjs" => "js",
        "jsonc" | "jsonl" | "ndjson" => "json",
        "toml" | "ini" | "cfg" | "conf" => "properties",
        "scss" => "css",
        "vue" | "svelte" => "html",
        "kt" | "dart" => "java",
        "cmd" => "bat",
        other => other,
    };
    syntaxes()
        .find_syntax_by_extension(ext)
        .filter(|s| s.name != "Plain Text")
}

/// Para onde rolar no próximo quadro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Jump {
    Line(u32),
    /// Posição em bytes (um resultado da busca).
    Byte(u32),
}

pub struct CodeView<'a> {
    pub text: &'a str,
    pub rows: &'a Rows,
    pub colors: &'a Colors,
    /// Linha citada no link (`arquivo.sql:42`), marcada no fundo.
    pub target: Option<u32>,
    pub matches: &'a [Range<u32>],
    pub current: Option<usize>,
}

impl CodeView<'_> {
    /// Desenha o código. Devolve as linhas visuais mostradas.
    pub fn show(&self, ui: &mut egui::Ui, id: egui::Id, jump: Option<Jump>) -> Range<usize> {
        let font = FontId::monospace(FONT);
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let last_line = self.rows.rows.last().map_or(1, |r| r.line);
        let gutter = (last_line.to_string().len().max(2) as f32) * char_w + 22.0;
        let content_w = gutter + self.rows.columns as f32 * char_w + 24.0;
        let view = ui.available_size();

        let mut area = egui::ScrollArea::both()
            .id_salt(id)
            .auto_shrink([false, false]);
        if let Some(jump) = jump {
            let (row, x) = match jump {
                Jump::Line(line) => (self.rows.of_line(line), 0.0),
                Jump::Byte(at) => {
                    let row = self.rows.at(at);
                    let columns = self.rows.rows.get(row).map_or(0, |r| {
                        self.text[r.start as usize..at as usize].chars().count()
                    });
                    (row, gutter + columns as f32 * char_w)
                }
            };
            let x = if x > view.x * 0.8 {
                x - view.x * 0.5
            } else {
                0.0
            };
            let y = (row as f32 * ROW_H - view.y * 0.35).max(0.0);
            area = area.scroll_offset(vec2(x, y));
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW_H, self.rows.rows.len(), |ui, range| {
            ui.set_min_width(content_w);
            let origin = ui.max_rect().left_top();
            let width = content_w.max(ui.max_rect().width());
            for (n, index) in range.clone().enumerate() {
                let row = self.rows.rows[index];
                let top = origin.y + n as f32 * ROW_H;
                let line = Rect::from_min_size(pos2(origin.x, top), vec2(width, ROW_H));
                if self.target == Some(row.line) {
                    ui.painter()
                        .rect_filled(line, 0.0, style::with_alpha(style::PRUMO, 0.14));
                }
                if row.first {
                    ui.painter().text(
                        pos2(origin.x + gutter - 12.0, line.center().y),
                        Align2::RIGHT_CENTER,
                        row.line,
                        FontId::monospace(11.5),
                        style::TEXT_MUTED,
                    );
                }
                if row.start == row.end {
                    continue;
                }
                // Id fixo por linha: com o automático, rolar desfaria a seleção de texto.
                let rect = line.with_min_x(origin.x + gutter);
                let mut child =
                    ui.new_child(UiBuilder::new().scope_id(id.with(index)).max_rect(rect));
                child.add(egui::Label::new(self.job(row, &font)).extend());
            }
            range
        })
        .inner
    }

    fn job(&self, row: Row, font: &FontId) -> LayoutJob {
        let mut job = LayoutJob::default();
        let spans = &self.colors.0;
        let mut span = spans.partition_point(|(at, _)| *at <= row.start);
        let mut found = self.matches.partition_point(|m| m.end <= row.start);
        let mut at = row.start;
        while at < row.end {
            while spans.get(span).is_some_and(|(start, _)| *start <= at) {
                span += 1;
            }
            while self.matches.get(found).is_some_and(|m| m.end <= at) {
                found += 1;
            }
            let color = span
                .checked_sub(1)
                .map_or(style::TEXT_PRIMARY, |i| spans[i].1);
            let mut end = row.end.min(spans.get(span).map_or(u32::MAX, |(s, _)| *s));
            let mut background = Color32::TRANSPARENT;
            if let Some(m) = self.matches.get(found) {
                if m.start <= at {
                    end = end.min(m.end);
                    let alpha = if self.current == Some(found) {
                        0.55
                    } else {
                        0.22
                    };
                    background = style::with_alpha(style::PRUMO, alpha);
                } else {
                    end = end.min(m.start);
                }
            }
            job.append(
                &self.text[at as usize..end as usize],
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    line_height: Some(ROW_H),
                    color,
                    background,
                    ..Default::default()
                },
            );
            at = end;
        }
        job
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn highlight(name: &str, text: &str) -> Option<Colors> {
        let mut h = Highlighter::new(Path::new(name), text)?;
        Some(h.advance(Instant::now() + Duration::from_secs(60)))
    }

    fn color_of(colors: &Colors, text: &str, needle: &str) -> Color32 {
        let at = text.find(needle).unwrap() as u32;
        let i = colors.0.partition_point(|(start, _)| *start <= at);
        colors.0[i - 1].1
    }

    #[test]
    fn linhas_seguem_o_arquivo_e_linha_comprida_continua() {
        let long = "ã".repeat(MAX_ROW);
        let text = format!("a\r\n\n{long}\nfim");
        let (rows, end) = split_rows(&text);
        assert_eq!(end, text.len());
        let shown: Vec<_> = rows.rows.iter().map(|r| (r.line, r.first)).collect();
        assert_eq!(
            shown,
            vec![(1, true), (2, true), (3, true), (3, false), (4, true)]
        );
        let joined: String = rows.rows[2..4]
            .iter()
            .map(|r| &text[r.start as usize..r.end as usize])
            .collect();
        assert_eq!(joined, long);
        assert_eq!((rows.of_line(4), rows.of_line(99)), (4, 4));
        assert_eq!(rows.at(text.len() as u32 - 1), 4);
        assert!(split_rows("").0.rows.is_empty());
        assert_eq!(Rows::default().of_line(3), 0);
    }

    #[test]
    fn sql_tem_cores_diferentes_para_palavra_chave_texto_e_comentario() {
        let sql = "-- nota\nSELECT id FROM t WHERE nome = 'ação';\n";
        let colors = highlight("a.SQL", sql).unwrap();
        let of = |needle| color_of(&colors, sql, needle);
        assert_ne!(of("SELECT"), of("id"));
        assert_ne!(of("ação"), of("id"));
        assert_ne!(of("nota"), of("SELECT"));
    }

    #[test]
    fn extensoes_comuns_tem_sintaxe() {
        for ext in [
            "sql", "rs", "py", "js", "ts", "tsx", "json", "toml", "yaml", "css", "scss", "xml",
            "vue", "java", "kt", "go", "c", "h", "cpp", "cs", "php", "rb", "sh", "bat", "lua",
            "diff",
        ] {
            assert!(
                syntax_for(Path::new(&format!("a.{ext}"))).is_some(),
                "sem sintaxe: {ext}"
            );
        }
        assert!(syntax_for(Path::new("a.txt")).is_none());
    }

    #[test]
    fn cores_em_pedacos_iguais_as_de_uma_vez() {
        let sql = "/* bloco\nainda */ SELECT 1;\nSELECT 'x';\n";
        let whole = highlight("a.sql", sql).unwrap();
        let mut parts = Highlighter::new(Path::new("a.sql"), sql).unwrap();
        let mut colors = Colors::default();
        while !parts.done() {
            colors.extend(parts.advance(Instant::now()));
        }
        for needle in ["bloco", "ainda", "SELECT 1", "1;", "'x'"] {
            assert_eq!(
                color_of(&colors, sql, needle),
                color_of(&whole, sql, needle),
                "{needle}"
            );
        }
    }

    /// Tempo para colorir o maior arquivo aceito. Rode com `--release` para o valor real.
    #[test]
    #[ignore = "medida"]
    fn bench_cores_de_2_mb() {
        let line = "INSERT INTO pedidos (id, nome) VALUES (42, 'exemplo'); -- nota\n";
        let text = line.repeat(super::super::load::MAX_BYTES / line.len());
        let mut h = Highlighter::new(Path::new("a.sql"), &text).unwrap();
        let start = Instant::now();
        h.advance(start + Duration::from_secs(20));
        let done = h.at as f64 / text.len() as f64;
        println!("{:.0}% em {:?}", done * 100.0, start.elapsed());
    }
}
