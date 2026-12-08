//! Seleção de texto com o mouse no terminal embutido. Arrastar marca as células (na tela
//! visível), Ctrl+C copia quando há seleção (e interrompe quando não há) e o botão direito
//! copia a seleção ou, sem seleção, cola o que está na área de transferência.

use eframe::egui::{self, Color32, Pos2, Rect, vec2};

/// Células `(linha, coluna)` do início e do fim do arrasto, na ordem em que o mouse andou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (u16, u16),
    pub head: (u16, u16),
}

const HIGHLIGHT: Color32 = Color32::from_rgba_premultiplied(38, 56, 95, 110);

impl Selection {
    pub fn new(cell: (u16, u16)) -> Self {
        Self {
            anchor: cell,
            head: cell,
        }
    }

    /// Início e fim em ordem de leitura (o fim é inclusivo).
    pub fn ordered(self) -> ((u16, u16), (u16, u16)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// Colunas marcadas em `row` (`fim` inclusivo), ou `None` se a linha está fora.
    fn span(self, row: u16, cols: u16) -> Option<(u16, u16)> {
        let ((start_row, start_col), (end_row, end_col)) = self.ordered();
        if row < start_row || row > end_row {
            return None;
        }
        let first = if row == start_row { start_col } else { 0 };
        let last = if row == end_row {
            end_col
        } else {
            cols.saturating_sub(1)
        };
        Some((first, last))
    }
}

/// Célula sob o ponteiro, limitada à grade `rows` x `cols`.
pub fn cell_at(rect: Rect, pitch: egui::Vec2, pos: Pos2, rows: u16, cols: u16) -> (u16, u16) {
    let col = ((pos.x - rect.min.x) / pitch.x).floor().max(0.0) as u16;
    let row = ((pos.y - rect.min.y) / pitch.y).floor().max(0.0) as u16;
    (
        row.min(rows.saturating_sub(1)),
        col.min(cols.saturating_sub(1)),
    )
}

pub fn paint(
    ui: &egui::Ui,
    rect: Rect,
    pitch: egui::Vec2,
    selection: Selection,
    rows: u16,
    cols: u16,
) {
    let painter = ui.painter().with_clip_rect(rect);
    for row in 0..rows {
        let Some((first, last)) = selection.span(row, cols) else {
            continue;
        };
        let min = rect.min + vec2(f32::from(first) * pitch.x, f32::from(row) * pitch.y);
        let size = vec2(f32::from(last - first + 1) * pitch.x, pitch.y);
        painter.rect_filled(Rect::from_min_size(min, size), 0, HIGHLIGHT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecao_arrastada_para_tras_fica_em_ordem_de_leitura() {
        let sel = Selection {
            anchor: (4, 10),
            head: (2, 3),
        };
        assert_eq!(sel.ordered(), ((2, 3), (4, 10)));
    }

    #[test]
    fn linhas_do_meio_vao_ate_o_fim_e_as_pontas_respeitam_a_coluna() {
        let sel = Selection {
            anchor: (1, 5),
            head: (3, 2),
        };
        assert_eq!(sel.span(0, 80), None);
        assert_eq!(sel.span(1, 80), Some((5, 79)));
        assert_eq!(sel.span(2, 80), Some((0, 79)));
        assert_eq!(sel.span(3, 80), Some((0, 2)));
        assert_eq!(sel.span(4, 80), None);
    }

    #[test]
    fn celula_sob_o_ponteiro_nunca_sai_da_grade() {
        let rect = Rect::from_min_size(Pos2::new(10.0, 10.0), vec2(80.0, 40.0));
        let pitch = vec2(8.0, 16.0);
        assert_eq!(cell_at(rect, pitch, Pos2::new(11.0, 11.0), 2, 10), (0, 0));
        assert_eq!(cell_at(rect, pitch, Pos2::new(500.0, 500.0), 2, 10), (1, 9));
        assert_eq!(cell_at(rect, pitch, Pos2::new(-5.0, -5.0), 2, 10), (0, 0));
    }
}
