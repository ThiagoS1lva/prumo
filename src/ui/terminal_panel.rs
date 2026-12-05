//! Interface do PowerShell integrado. A grade e o cursor refletem o estado VT da sessão.

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, Event, FontId, Key, Modifiers, Rect, Stroke, Ui, vec2};
use portable_pty::PtySize;

use crate::terminal::embedded::{Session, Snapshot, Status};
use crate::ui::style;

#[derive(Default)]
pub(crate) struct TerminalPanel {
    sessions: HashMap<String, Session>,
    visible_project: Option<String>,
}

fn screen_id() -> egui::Id {
    egui::Id::unique("embedded-terminal-screen")
}

impl TerminalPanel {
    pub fn has_focus(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|memory| memory.has_focus(screen_id()))
    }

    pub fn hide(&mut self, ctx: &egui::Context) {
        if self.visible_project.take().is_some() {
            ctx.memory_mut(|memory| memory.surrender_focus(screen_id()));
        }
    }

    pub fn shutdown(&mut self) {
        for session in self.sessions.values_mut() {
            session.stop();
        }
        for session in self.sessions.values_mut() {
            session.wait();
        }
    }

    pub fn show(&mut self, ui: &mut Ui, project: Option<PathBuf>, interactive: bool) {
        let Some(project) = project else {
            self.hide(ui.ctx());
            ui.weak("Selecione um projeto para abrir o terminal");
            return;
        };
        if !interactive {
            self.hide(ui.ctx());
        }
        let key = crate::projects::norm(&project);
        let newly_visible = interactive && self.visible_project.as_ref() != Some(&key);
        if newly_visible {
            self.visible_project = Some(key.clone());
        }
        let active = self.sessions.entry(key);
        ui.horizontal(|ui| {
            ui.label("PowerShell");
            ui.add(
                egui::Label::new(
                    egui::RichText::new(crate::projects::project_name(&project)).weak(),
                )
                .truncate(),
            )
            .on_hover_text(project.display().to_string());
        });
        let font = FontId::monospace(12.0);
        let pitch =
            ui.fonts_mut(|fonts| vec2(fonts.glyph_width(&font, 'M'), fonts.row_height(&font)));
        egui::Frame::new()
            .fill(style::BG_CODE)
            .corner_radius(6)
            .inner_margin(egui::Margin::same(7))
            .show(ui, |ui| {
                let area = ui.available_size();
                let size = PtySize {
                    rows: ((area.y / pitch.y).floor() as u16).clamp(2, 240),
                    cols: ((area.x / pitch.x).floor() as u16).clamp(2, 400),
                    ..Default::default()
                };
                let session =
                    active.or_insert_with(|| Session::start(&project, size, ui.ctx().clone()));
                session.resize(size);

                let (rect, _) = ui.allocate_exact_size(area, egui::Sense::hover());
                let response = ui.interact(rect, screen_id(), egui::Sense::click());
                if interactive && (response.clicked() || newly_visible) {
                    response.request_focus();
                }
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Terminal, true, "PowerShell")
                });
                let mut has_focus = interactive && response.has_focus();
                let scroll = if response.hovered() && interactive {
                    let delta = ui.input_mut(|input| {
                        let delta = input.smooth_scroll_delta.y;
                        input.smooth_scroll_delta.y = 0.0;
                        delta
                    });
                    ui.data_mut(|data| {
                        let remainder =
                            data.get_temp_mut_or_default::<f32>(response.id.with("scroll"));
                        *remainder += delta / pitch.y;
                        let lines = *remainder as i32;
                        *remainder -= lines as f32;
                        lines
                    })
                } else {
                    0
                };
                let view = session.snapshot(scroll);
                if has_focus && matches!(view.status, Status::Starting | Status::Running) {
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            response.id,
                            egui::EventFilter {
                                tab: true,
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                escape: true,
                            },
                        )
                    });
                    let (bytes, leave) = input(ui, &view);
                    if leave {
                        has_focus = false;
                        response.surrender_focus();
                    }
                    if !bytes.is_empty() {
                        session.send(bytes);
                        ui.ctx().request_repaint();
                    }
                }
                paint(ui, rect, pitch, &font, &view, has_focus);
                match view.status {
                    Status::Starting => {
                        status_area(ui, rect, |ui| {
                            ui.weak("Abrindo PowerShell…");
                        });
                    }
                    Status::Exited | Status::Failed(_) => {
                        status_area(ui, rect, |ui| {
                            let message = match &view.status {
                                Status::Failed(error) => error.as_str(),
                                _ => "Sessão encerrada",
                            };
                            ui.label(message);
                            if style::secondary_button(ui, "Iniciar terminal").clicked() {
                                *session = Session::start(&project, size, ui.ctx().clone());
                                response.request_focus();
                            }
                        });
                    }
                    Status::Running => {}
                }
            });
    }
}

fn status_area(ui: &mut Ui, rect: Rect, contents: impl FnOnce(&mut Ui)) {
    let mut area = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    egui::Frame::new()
        .fill(style::BG_CODE)
        .show(&mut area, contents);
}

fn input(ui: &Ui, view: &Snapshot) -> (Vec<u8>, bool) {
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
                bytes.push(3);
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

fn paste(bytes: &mut Vec<u8>, text: &str, bracketed: bool) {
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

fn paint(ui: &Ui, rect: Rect, pitch: egui::Vec2, font: &FontId, view: &Snapshot, focused: bool) {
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
