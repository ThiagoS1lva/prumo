//! Virtualização da transcrição, cache de alturas e segmentação em grupos de ações.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use eframe::egui;
use egui_commonmark::CommonMarkCache;

use crate::config::ToolNoise;
use crate::i18n::Language;
use crate::sources::claude_transcript::Item;
use crate::ui::images::ImageCache;
use crate::ui::md_viewer;

use super::items::{actions_ui, item_ui};
use super::markdown::preserve_chat_line_breaks;
use super::reply_copy::{CopyFeedback, CopyReply};

/// Folga acima e abaixo da área visível em que os itens ainda são desenhados de verdade.
const OVERSCAN: f32 = 600.0;

/// Altura medida de cada item da transcrição, para pular os que estão fora da tela.
///
/// Sem isso, cada quadro (cada evento da roda do mouse, cada token chegando) refazia o parse do
/// Markdown, o realce de sintaxe dos blocos de código e as consultas ao disco das menções `.md`
/// das 150 mensagens mostradas, e a rolagem engasgava em conversas longas.
#[derive(Default)]
pub struct TranscriptLayout {
    key: Option<(String, bool, ToolNoise, u32)>,
    /// Por índice em `visible`: impressão digital do item, altura incluindo o espaço antes e se
    /// a altura já se repetiu (o 1º quadro de tabelas e grades do egui só dimensiona).
    heights: Vec<Option<(u64, f32, bool)>>,
    /// Markdown já com links das menções `.md` e quebras de linha, por hash do texto original.
    formatted: HashMap<u64, Arc<str>>,
    /// Largura em que os itens são desenhados enquanto um divisor é arrastado.
    frozen_width: Option<f32>,
    copy_feedback: CopyFeedback,
}

impl TranscriptLayout {
    /// Esquece as medidas ao trocar de conversa, de largura ou de filtro de raciocínio.
    ///
    /// Com `resizing` (arrasto de divisor, a largura muda a cada quadro) as alturas antigas
    /// continuam valendo para pular o que está fora da tela: apagá-las a cada quadro obrigava a
    /// desenhar a transcrição inteira. Ao soltar o divisor, a largura final refaz as medidas.
    pub(super) fn prepare(
        &mut self,
        id: &str,
        show_thinking: bool,
        tool_noise: ToolNoise,
        width: f32,
        resizing: bool,
    ) {
        let width = width.round() as u32;
        self.frozen_width = None;
        if let Some((k, t, n, w)) = &self.key
            && k == id
            && *t == show_thinking
            && *n == tool_noise
            && (*w == width || resizing)
        {
            // Arrastando: o texto segue na largura medida (cortado ou com sobra à direita) em vez
            // de reorganizar tudo a cada quadro; ao soltar, a largura final vale.
            if *w != width {
                self.frozen_width = Some(*w as f32);
            }
            return;
        }
        if self.key.as_ref().is_none_or(|(k, _, _, _)| k != id) {
            self.formatted.clear();
            self.copy_feedback = CopyFeedback::default();
        }
        self.key = Some((id.to_string(), show_thinking, tool_noise, width));
        self.heights.clear();
    }

    /// Altura confiável do item: mesma impressão digital e medida estável.
    fn height(&self, index: usize, fingerprint: u64) -> Option<f32> {
        match self.heights.get(index) {
            Some(Some((fp, h, true))) if *fp == fingerprint => Some(*h),
            _ => None,
        }
    }

    fn set_height(&mut self, index: usize, fingerprint: u64, height: f32) {
        if self.heights.len() <= index {
            self.heights.resize(index + 1, None);
        }
        let entry = &mut self.heights[index];
        let stable = entry.is_some_and(|(fp, h, _)| fp == fingerprint && (h - height).abs() < 0.5);
        *entry = Some((fingerprint, height, stable));
    }

    /// Markdown pronto para o `CommonMarkViewer`, calculado uma vez por texto.
    pub(super) fn formatted(&mut self, text: &str, cwd: Option<&Path>, id: &str) -> Arc<str> {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        self.formatted
            .entry(hasher.finish())
            .or_insert_with(|| {
                let linked = md_viewer::linkify_file_mentions(text, cwd, Some(id));
                preserve_chat_line_breaks(&linked).into()
            })
            .clone()
    }
}

/// Muda quando o conteúdo do item muda de um jeito que altera a altura (texto cresce, resultado
/// da ferramenta chega). Barata de propósito: roda para todos os itens a cada quadro.
fn fingerprint(item: &Item, has_reply: bool) -> u64 {
    let mut h = DefaultHasher::new();
    std::mem::discriminant(item).hash(&mut h);
    match item {
        Item::User { text, images } => (text.len(), images.len()).hash(&mut h),
        Item::Assistant { text } => (text.len(), has_reply).hash(&mut h),
        Item::Thinking { text } => text.len().hash(&mut h),
        Item::Tool(tool) => (
            tool.summary.len(),
            tool.input.len(),
            tool.diff.as_ref().map(Vec::len),
            tool.result
                .as_ref()
                .map(|r| (r.text.len(), r.is_error, r.images.len())),
        )
            .hash(&mut h),
        Item::Notice { text, detail } => {
            (text.len(), detail.as_ref().map(String::len)).hash(&mut h)
        }
        Item::TurnBoundary => {}
    }
    h.finish()
}

/// Ferramentas e raciocínio: o que o agente faz entre um texto e outro.
fn is_action(item: &Item) -> bool {
    matches!(item, Item::Tool(_) | Item::Thinking { .. })
}

/// Trecho da transcrição desenhado como uma linha: um item sozinho ou uma sequência de ações
/// seguidas (índices em `visible`), que vira um grupo recolhido.
#[derive(Debug, PartialEq)]
enum Segment {
    Single(usize),
    Actions(std::ops::Range<usize>),
}

impl Segment {
    fn start(&self) -> usize {
        match self {
            Self::Single(i) => *i,
            Self::Actions(r) => r.start,
        }
    }
}

/// Junta as ações seguidas a partir de `skip`. Uma ação sozinha fica como está: embrulhá-la
/// não economiza espaço.
fn segments(visible: &[&Item], skip: usize) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut i = skip;
    while i < visible.len() {
        let start = i;
        i += 1;
        if is_action(visible[start]) {
            while i < visible.len() && is_action(visible[i]) {
                i += 1;
            }
        }
        out.push(if i - start > 1 {
            Segment::Actions(start..i)
        } else {
            Segment::Single(start)
        });
    }
    out
}

/// Impressão digital do segmento. A de um grupo combina a dos itens (o grupo aberto cresce
/// junto) e se ele está ao vivo (muda o cabeçalho). Abrir ou fechar o grupo não entra: isso só
/// acontece com ele na tela, e a altura nova é medida de novo antes de valer para pular.
fn segment_fingerprint(visible: &[&Item], segment: &Segment, live: bool, has_reply: bool) -> u64 {
    match segment {
        Segment::Single(i) => fingerprint(visible[*i], has_reply),
        Segment::Actions(range) => {
            let mut h = DefaultHasher::new();
            ("grupo", range.len(), live).hash(&mut h);
            for item in &visible[range.clone()] {
                fingerprint(item, false).hash(&mut h);
            }
            h.finish()
        }
    }
}

/// Desenha os itens a partir de `skip`. Os já medidos e longe da área visível viram só um
/// espaço da mesma altura, e a barra de rolagem continua certa. `live` diz que o agente está
/// agindo agora: o último grupo de ações mostra no cabeçalho o que está fazendo.
#[allow(clippy::too_many_arguments)]
pub(super) fn items_ui(
    ui: &mut egui::Ui,
    visible: &[&Item],
    replies: &[CopyReply<'_>],
    skip: usize,
    layout: &mut TranscriptLayout,
    virtualize: bool,
    live: bool,
    cache: &mut CommonMarkCache,
    images: &mut ImageCache,
    cwd: Option<&Path>,
    id: &str,
    lang: Language,
) {
    let width = layout.frozen_width.unwrap_or_else(|| ui.available_width());
    // Escopo próprio: pular ou desenhar itens não muda os ids automáticos do que vem depois.
    ui.push_id("itens", |ui| {
        let view = ui.clip_rect().expand2(egui::vec2(0.0, OVERSCAN));
        let first_reply = replies.partition_point(|reply| reply.visible_index < skip);
        let mut replies = replies[first_reply..].iter().peekable();
        for segment in segments(visible, skip) {
            // Alturas e ids pelo índice do primeiro item: estáveis quando o grupo cresce.
            let i = segment.start();
            let trailing_live =
                live && matches!(&segment, Segment::Actions(r) if r.end == visible.len());
            let reply = replies.next_if(|reply| reply.visible_index == i);
            let fp = segment_fingerprint(visible, &segment, trailing_live, reply.is_some());
            let top = ui.cursor().top();
            if virtualize
                && let Some(height) = layout.height(i, fp)
                && (top + height < view.top() || top > view.bottom())
            {
                ui.add_space(height);
                continue;
            }
            // Ações seguidas ficam juntas; o resto respira.
            if !(is_action(visible[i]) && i > 0 && is_action(visible[i - 1])) {
                ui.add_space(8.0);
            }
            // Cada item numa sub-UI de largura fixa: uma tabela ou linha de código larga pode
            // vazar, mas não alarga a coluna. Antes, alargava e todo o texto seguinte deixava
            // de quebrar na largura da coluna.
            let mut max_rect = ui.available_rect_before_wrap();
            max_rect.set_width(width);
            // Id fixo por item (`scope_id`), não `id_salt`: com `id_salt` o id do filho inclui
            // um contador que só sobe para os itens desenhados, então pular os de fora da tela
            // mudava o id dos rótulos e o egui desfazia a seleção de texto (o Citar parava).
            let item_id = ui.scope_id().with(("item", i));
            let mut child =
                ui.new_child(egui::UiBuilder::new().scope_id(item_id).max_rect(max_rect));
            match &segment {
                Segment::Single(i) => {
                    item_ui(
                        &mut child,
                        visible[*i],
                        cache,
                        images,
                        layout,
                        cwd,
                        id,
                        lang,
                    );
                }
                Segment::Actions(range) => actions_ui(
                    &mut child,
                    visible,
                    range.clone(),
                    trailing_live,
                    cache,
                    images,
                    layout,
                    cwd,
                    id,
                    lang,
                ),
            }
            if let Some(reply) = reply {
                layout.copy_feedback.button(&mut child, reply, lang);
            }
            let mut used = child.min_rect();
            used.set_width(used.width().min(width));
            ui.advance_cursor_after_rect(used);
            layout.set_height(i, fp, ui.cursor().top() - top);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::{COLUMN_WIDTH, column};
    use super::*;
    use crate::sources::claude_transcript::Tool;

    fn tool(name: &str, summary: &str, is_error: Option<bool>) -> Item {
        use crate::sources::claude_transcript::ToolResult;
        Item::Tool(Box::new(Tool {
            id: summary.into(),
            name: name.into(),
            summary: summary.into(),
            input: "entrada".into(),
            diff: None,
            duration: None,
            result: is_error.map(|is_error| ToolResult {
                text: "saída".into(),
                is_error,
                images: Vec::new(),
            }),
        }))
    }

    fn thinking() -> Item {
        Item::Thinking {
            text: "pensando".into(),
        }
    }

    fn assistant() -> Item {
        Item::Assistant {
            text: "texto".into(),
        }
    }

    #[test]
    fn largura_nova_durante_o_arrasto_mantem_as_alturas() {
        let mut layout = TranscriptLayout::default();
        layout.prepare("c", true, ToolNoise::ShowAll, 600.0, false);
        layout.set_height(0, 1, 40.0);
        layout.set_height(0, 1, 40.0);
        layout.prepare("c", true, ToolNoise::ShowAll, 580.0, true);
        assert_eq!(layout.height(0, 1), Some(40.0), "arrastando: mantém");
        layout.prepare("c", true, ToolNoise::ShowAll, 560.0, false);
        assert_eq!(layout.height(0, 1), None, "solto: refaz as medidas");
    }

    #[test]
    fn agrupa_acoes_seguidas_e_deixa_acao_sozinha_como_esta() {
        let items = [
            assistant(),
            tool("Bash", "Rodou `ls`", Some(false)),
            thinking(),
            tool("Read", "Leu `a.rs`", Some(false)),
            assistant(),
            tool("Bash", "Rodou `ls`", Some(false)),
            Item::Notice {
                text: "Interrompido".into(),
                detail: None,
            },
            thinking(),
            thinking(),
        ];
        let visible: Vec<&Item> = items.iter().collect();
        assert_eq!(
            segments(&visible, 0),
            vec![
                Segment::Single(0),
                Segment::Actions(1..4),
                Segment::Single(4),
                Segment::Single(5),
                Segment::Single(6),
                Segment::Actions(7..9),
            ]
        );
        // "Mostrar anteriores" cortando no meio de um grupo: o resto vira grupo a partir dali.
        assert_eq!(
            segments(&visible, 2),
            vec![
                Segment::Actions(2..4),
                Segment::Single(4),
                Segment::Single(5),
                Segment::Single(6),
                Segment::Actions(7..9),
            ]
        );
    }

    /// O grupo nasce fechado: seis ações ocupam a altura de uma.
    #[test]
    fn grupo_de_acoes_comeca_fechado() {
        let many: Vec<Item> = (0..6)
            .map(|n| tool("Bash", &format!("Rodou `cmd {n}`"), Some(false)))
            .collect();
        let one = [tool("Bash", "Rodou `cmd`", Some(false))];
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let mut images = ImageCache::default();
        let mut height = |items: &[Item], live: bool| {
            let visible: Vec<&Item> = items.iter().collect();
            let mut layout = TranscriptLayout::default();
            let mut h = 0.0;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let top = ui.cursor().top();
                    items_ui(
                        ui,
                        &visible,
                        &[],
                        0,
                        &mut layout,
                        false,
                        live,
                        &mut cache,
                        &mut images,
                        None,
                        "t",
                        Language::PtBr,
                    );
                    h = ui.cursor().top() - top;
                });
                // Os ícones sobem textura; sem isto o drop do `TexturesDelta` entra em pânico.
                out.textures_delta.clear();
            }
            h
        };
        let single = height(&one, false);
        assert!(single > 0.0);
        assert!((height(&many, false) - single).abs() < 1.0);
        assert!((height(&many, true) - single).abs() < 1.0);
    }

    /// Selecionar texto numa conversa longa (com itens pulados fora da tela) tem que funcionar:
    /// é a seleção que abre o "Citar". Regressão: o id dos itens dependia de quantos tinham sido
    /// pulados, mudava quando a seleção desligava a virtualização, e o egui desfazia a seleção.
    #[test]
    fn selecao_de_texto_funciona_com_itens_pulados() {
        let text =
            "Resposta do modelo com uma linha comprida para selecionar arrastando. ".repeat(4);
        let items: Vec<Item> = (0..40)
            .map(|_| Item::Assistant { text: text.clone() })
            .collect();
        let visible: Vec<&Item> = items.iter().collect();
        let ctx = egui::Context::default();
        let mut cache = CommonMarkCache::default();
        let mut images = ImageCache::default();
        let mut layout = TranscriptLayout::default();
        let mut area = egui::Rect::NOTHING;
        let mut frame = |events: Vec<egui::Event>, area: &mut egui::Rect| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                // Mesma regra de `conversation_body`.
                let virtualize = !ui
                    .ctx()
                    .plugin::<egui::text_selection::LabelSelectionState>()
                    .lock()
                    .has_selection();
                *area = ui.max_rect();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        column(ui, |ui| {
                            layout.prepare(
                                "t",
                                true,
                                ToolNoise::ShowAll,
                                ui.available_width(),
                                false,
                            );
                            items_ui(
                                ui,
                                &visible,
                                &[],
                                0,
                                &mut layout,
                                virtualize,
                                false,
                                &mut cache,
                                &mut images,
                                None,
                                "t",
                                Language::PtBr,
                            );
                        });
                    });
            });
            out.textures_delta.clear();
        };
        for _ in 0..4 {
            frame(vec![], &mut area);
        }
        // Começa dentro da coluna, que fica centralizada.
        let start = egui::pos2(
            area.center().x - COLUMN_WIDTH.min(area.width()) / 2.0 + 30.0,
            area.center().y,
        );
        let btn = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            vec![egui::Event::PointerMoved(start), btn(start, true)],
            &mut area,
        );
        for dx in [60.0, 150.0, 200.0] {
            frame(
                vec![egui::Event::PointerMoved(start + egui::vec2(dx, 2.0))],
                &mut area,
            );
        }
        assert!(
            ctx.plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .has_selection(),
            "a seleção sumiu ao desligar a virtualização"
        );
    }
}

#[cfg(test)]
mod bench {
    use super::super::{RECENT_ITEMS, column};
    use super::*;

    /// Mede o custo por quadro de rolar uma conversa longa real (0 tokens; só lê o JSONL).
    /// `PRUMO_BENCH_JSONL` escolhe o arquivo (padrão: o maior em `~/.claude/projects`) e
    /// `PRUMO_BENCH_OLD=1` desliga a virtualização para comparar. `PRUMO_BENCH_PANES=N` (1 a 4)
    /// mostra a mesma conversa em N áreas ao mesmo tempo, cada uma com a sua rolagem e o seu cache
    /// (a grade de painéis da v0.17).
    /// `cargo test --release bench_rolagem -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_rolagem() {
        let path = std::env::var_os("PRUMO_BENCH_JSONL")
            .map(std::path::PathBuf::from)
            .or_else(maior_jsonl)
            .expect("nenhum JSONL do Claude");
        let items = crate::sources::claude_transcript::load(&path, Path::new(".")).unwrap();
        let visible: Vec<&Item> = items.iter().collect();
        let hidden = visible.len().saturating_sub(RECENT_ITEMS);
        let virtualize = std::env::var_os("PRUMO_BENCH_OLD").is_none();
        let ctx = egui::Context::default();
        let panes: usize = std::env::var("PRUMO_BENCH_PANES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1usize)
            .clamp(1, 4);
        let screen = egui::vec2(1200.0, 900.0);
        let (cols, rows) = match panes {
            1 => (1, 1),
            2 => (2, 1),
            _ => (2, 2),
        };
        let mut caches: Vec<CommonMarkCache> =
            (0..panes).map(|_| CommonMarkCache::default()).collect();
        let mut layouts: Vec<TranscriptLayout> =
            (0..panes).map(|_| TranscriptLayout::default()).collect();
        let mut images = ImageCache::default();
        let mut altura = 0.0;
        let mut frame = |dy: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                events: vec![
                    egui::Event::PointerMoved(egui::pos2(300.0, 225.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, dy),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                let cell = egui::vec2(screen.x / cols as f32, screen.y / rows as f32);
                for (n, (layout, cache)) in layouts.iter_mut().zip(caches.iter_mut()).enumerate() {
                    let origin = egui::pos2((n % cols) as f32 * cell.x, (n / cols) as f32 * cell.y);
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(egui::Rect::from_min_size(origin, cell))
                            .id_salt(("bench", n)),
                    );
                    let scroll = egui::ScrollArea::vertical()
                        .id_salt(("rolagem", n))
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(&mut child, |ui| {
                            column(ui, |ui| {
                                layout.prepare(
                                    "bench",
                                    true,
                                    ToolNoise::ShowAll,
                                    ui.available_width(),
                                    false,
                                );
                                items_ui(
                                    ui,
                                    &visible,
                                    &[],
                                    hidden,
                                    layout,
                                    virtualize,
                                    false,
                                    cache,
                                    &mut images,
                                    None,
                                    "bench",
                                    Language::PtBr,
                                );
                            });
                        });
                    altura = scroll.content_size.y;
                }
            });
            std::hint::black_box(ctx.tessellate(out.shapes, out.pixels_per_point));
        };
        for _ in 0..5 {
            frame(0.0);
        }
        let n = 60;
        let start = std::time::Instant::now();
        for _ in 0..n {
            frame(40.0);
        }
        let per = start.elapsed() / n;
        drop(frame);
        println!(
            "{}: {panes} área(s), {} itens ({} mostrados), altura {altura:.0}, {per:?} por quadro",
            path.display(),
            items.len(),
            items.len() - hidden
        );
    }

    fn maior_jsonl() -> Option<std::path::PathBuf> {
        let projects = crate::sources::claude_sessions::claude_dir()?.join("projects");
        std::fs::read_dir(projects)
            .ok()?
            .flatten()
            .filter_map(|d| std::fs::read_dir(d.path()).ok())
            .flatten()
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|e| e == "jsonl"))
            .max_by_key(|f| f.metadata().map(|m| m.len()).unwrap_or(0))
            .map(|f| f.path())
    }
}
