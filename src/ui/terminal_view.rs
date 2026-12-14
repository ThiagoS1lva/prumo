//! Pintura da grade VT e tradução de eventos para a pseudoconsole.
use crate::terminal::embedded::Snapshot;
use crate::ui::style;
use eframe::egui::{self, Align2, Color32, Event, FontId, Key, Modifiers, Rect, Stroke, Ui, vec2};

/// Texto da área de transferência (colar pelo botão direito).
pub(super) fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.get_text())
        .ok()
        .filter(|text| !text.is_empty())
}

/// Teclas do terminal em bytes. selection é o texto marcado com o mouse: com ele, Ctrl+C
/// copia (vai em copied) em vez de mandar o ^C que interrompe o programa.
pub(super) fn input(
    ui: &Ui,
    view: &Snapshot,
    selection: Option<&str>,
    copied: &mut Option<String>,
) -> (Vec<u8>, bool) {
    let mut bytes = Vec::new();
    let mut leave = false;
    ui.input_mut(|input| {
        input.events.retain(|event| match event {
            Event::Key {
                key: Key::Tab,
                pressed: true,
                modifiers,
                ..
            } if modifiers.ctrl => {
                leave = true;
                false
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                encode_key(&mut bytes, *key, *modifiers, view.application_cursor);
                false
            }
            Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) => {
                bytes.extend_from_slice(text.as_bytes());
                false
            }
            Event::Copy => {
                match selection {
                    Some(text) => *copied = Some(text.to_string()),
                    None => bytes.push(3),
                }
                false
            }
            Event::Cut => {
                bytes.push(24);
                false
            }
            Event::Paste(text) => {
                paste(&mut bytes, text, view.bracketed_paste);
                false
            }
            _ => true,
        });
    });
    (bytes, leave)
}

pub(super) fn paste(bytes: &mut Vec<u8>, text: &str, bracketed: bool) {
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\r' | '\n' => bytes.push(b'\r'),
            '\t' => bytes.push(b'\t'),
            c if !c.is_control() => {
                bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            _ => {}
        }
    }
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
}

fn encode_key(bytes: &mut Vec<u8>, key: Key, modifiers: Modifiers, application_cursor: bool) {
    use Key::*;
    let modifier =
        1 + u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.ctrl);
    let cursor = match key {
        ArrowUp => Some('A'),
        ArrowDown => Some('B'),
        ArrowRight => Some('C'),
        ArrowLeft => Some('D'),
        Home => Some('H'),
        End => Some('F'),
        _ => None,
    };
    let function = match key {
        Insert => Some(2),
        Delete => Some(3),
        PageUp => Some(5),
        PageDown => Some(6),
        F5 => Some(15),
        F6 => Some(17),
        F7 => Some(18),
        F8 => Some(19),
        F9 => Some(20),
        F10 => Some(21),
        F11 => Some(23),
        F12 => Some(24),
        _ => None,
    };
    if let Some(code) = cursor {
        let sequence = if modifier != 1 {
            format!("\x1b[1;{modifier}{code}")
        } else if application_cursor {
            format!("\x1bO{code}")
        } else {
            format!("\x1b[{code}")
        };
        bytes.extend_from_slice(sequence.as_bytes());
    } else if let Some(code) = function {
        let sequence = if modifier == 1 {
            format!("\x1b[{code}~")
        } else {
            format!("\x1b[{code};{modifier}~")
        };
        bytes.extend_from_slice(sequence.as_bytes());
    } else {
        match key {
            Enter => bytes.push(b'\r'),
            Backspace if modifiers.ctrl => bytes.push(8),
            Backspace => bytes.push(0x7f),
            Escape => bytes.push(0x1b),
            Tab if modifiers.shift => bytes.extend_from_slice(b"\x1b[Z"),
            Tab => bytes.push(b'\t'),
            F1 => bytes.extend_from_slice(b"\x1bOP"),
            F2 => bytes.extend_from_slice(b"\x1bOQ"),
            F3 => bytes.extend_from_slice(b"\x1bOR"),
            F4 => bytes.extend_from_slice(b"\x1bOS"),
            key if modifiers.ctrl && !modifiers.alt => {
                if let [letter @ b'A'..=b'Z'] = key.name().as_bytes() {
                    bytes.push(letter - b'A' + 1);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn paint(
    ui: &Ui,
    rect: Rect,
    pitch: egui::Vec2,
    font: &FontId,
    view: &Snapshot,
    focused: bool,
) {
    let painter = ui.painter().with_clip_rect(rect);
    for (row, col, cell) in &view.cells {
        let position = rect.min + vec2(f32::from(*col) * pitch.x, f32::from(*row) * pitch.y);
        if !rect.contains(position) || cell.is_wide_continuation() {
            continue;
        }
        let size = vec2(pitch.x * if cell.is_wide() { 2.0 } else { 1.0 }, pitch.y);
        let mut foreground = color(cell.fgcolor(), style::TEXT_PRIMARY);
        let mut background = color(cell.bgcolor(), style::BG_CODE);
        if cell.inverse() {
            std::mem::swap(&mut foreground, &mut background);
        }
        if cell.dim() {
            foreground = foreground.gamma_multiply(0.75);
        }
        if background != style::BG_CODE {
            painter.rect_filled(Rect::from_min_size(position, size), 0, background);
        }
        if cell.has_contents() {
            painter.text(
                position,
                Align2::LEFT_TOP,
                cell.contents(),
                font.clone(),
                foreground,
            );
        }
        if cell.underline() {
            let start = position + vec2(0.0, size.y - 1.0);
            painter.line_segment(
                [start, start + vec2(size.x, 0.0)],
                Stroke::new(1.0, foreground),
            );
        }
    }
    if focused && let Some((row, col)) = view.cursor {
        let position = rect.min + vec2(f32::from(col) * pitch.x, f32::from(row) * pitch.y);
        painter.rect_filled(
            Rect::from_min_size(position, vec2(1.5, pitch.y)),
            0,
            style::TEXT_PRIMARY,
        );
    }
}

fn color(color: vt100::Color, default: Color32) -> Color32 {
    const ANSI: [(u8, u8, u8); 16] = [
        (12, 12, 12),
        (197, 60, 62),
        (21, 176, 87),
        (193, 156, 0),
        (59, 120, 222),
        (171, 72, 191),
        (58, 150, 171),
        (204, 204, 204),
        (118, 118, 118),
        (231, 72, 86),
        (22, 198, 108),
        (249, 241, 165),
        (101, 157, 255),
        (212, 118, 224),
        (97, 214, 214),
        (242, 242, 242),
    ];
    let (r, g, b) = match color {
        vt100::Color::Default => return default,
        vt100::Color::Rgb(r, g, b) => (r, g, b),
        vt100::Color::Idx(n @ 0..=15) => ANSI[usize::from(n)],
        vt100::Color::Idx(n @ 16..=231) => {
            let index = n - 16;
            let scale = [0, 95, 135, 175, 215, 255];
            (
                scale[usize::from(index / 36)],
                scale[usize::from(index / 6 % 6)],
                scale[usize::from(index % 6)],
            )
        }
        vt100::Color::Idx(n) => {
            let gray = 8 + (n - 232) * 10;
            (gray, gray, gray)
        }
    };
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teclado_do_terminal_aceita_controles_e_colagem_delimitada() {
        let mut bytes = Vec::new();
        encode_key(&mut bytes, Key::C, Modifiers::CTRL, false);
        encode_key(&mut bytes, Key::B, Modifiers::CTRL, false);
        encode_key(&mut bytes, Key::ArrowUp, Modifiers::NONE, true);
        paste(&mut bytes, "ação\r\nlinha", true);
        assert_eq!(
            bytes,
            "\x03\x02\x1bOA\x1b[200~ação\rlinha\x1b[201~".as_bytes()
        );
    }
}
