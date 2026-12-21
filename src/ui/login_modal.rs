//! O teclado é consumido antes dos atalhos e dos modais de fundo.
use super::{style, terminal_view};
use crate::{app::cli_login::Login, i18n::login as tr, terminal::embedded::Session};
use eframe::egui::{self, FontId, Ui, vec2};

pub enum Action {
    Cancel,
    Continue,
    Wait,
}

pub fn capture(ui: &Ui, session: Option<&Session>) {
    if let Some(session) = session {
        let view = session.snapshot(0);
        let (bytes, _) = terminal_view::input(ui, &view, None, &mut None);
        if !bytes.is_empty() {
            session.send(bytes);
        }
    } else {
        ui.input_mut(|i| {
            i.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Ime(_)
                )
            })
        });
    }
}

fn link(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        let url = line
            .get(line.find("https://")?..)?
            .split_whitespace()
            .next()?
            .trim_end_matches(['>', ',', '"']);
        (url.len() > 8 && !url.contains("code=") && !url.contains("token=")).then_some(url)
    })
}

pub fn show(ctx: &egui::Context, login: &Login) -> Action {
    let lang = login.lang();
    let mut action = Action::Wait;
    let size = ctx.content_rect().size();
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
    egui::Modal::new(egui::Id::unique("cli-login"))
        .frame(style::panel_frame().corner_radius(14).inner_margin(18))
        .show(ctx, |ui| {
            ui.set_width((size.x - 80.).clamp(180., 764.));
            ui.spacing_mut().item_spacing.y = 10.;
            ui.label(egui::RichText::new(login.title()).size(15.).strong());
            if login.warning() {
                ui.colored_label(style::AMBER, tr::warning(lang));
            } else if let Some(session) = login.session() {
                egui::Frame::new()
                    .fill(style::BG_CODE)
                    .corner_radius(6)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        let font = FontId::monospace(12.);
                        let pitch =
                            ui.fonts_mut(|f| vec2(f.glyph_width(&font, 'M'), f.row_height(&font)));
                        let height = (18. * pitch.y).min((size.y - 200.).max(48.));
                        egui::ScrollArea::both()
                            .max_height(height)
                            .min_scrolled_height(height)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    pitch * vec2(200., 18.),
                                    egui::Sense::hover(),
                                );
                                terminal_view::paint(
                                    ui,
                                    rect,
                                    pitch,
                                    &font,
                                    &session.snapshot(0),
                                    true,
                                );
                            });
                    });
            } else if login.failure().is_none() && !login.checking() {
                ui.spinner();
            }
            if let Some(error) = login.failure() {
                ui.colored_label(style::RED, &error.message);
            } else if login.checking() {
                ui.label(login.checking_text());
            }
            ui.horizontal_wrapped(|ui| {
                if login.running() {
                    let seconds = login.remaining().as_secs_f32().ceil() as u64;
                    ui.label(
                        egui::RichText::new(format!("{:02}:{:02}", seconds / 60, seconds % 60))
                            .monospace()
                            .color(style::PRUMO),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if login.failure().is_some() {
                        if style::primary_button(ui, tr::close(lang), true).clicked() {
                            action = Action::Cancel;
                        }
                    } else if style::ghost_button(ui, tr::cancel(lang)).clicked() {
                        action = Action::Cancel;
                    }
                    if login.warning()
                        && style::primary_button(ui, tr::proceed(lang), true).clicked()
                    {
                        action = Action::Continue;
                    }
                    if login.running()
                        && let Some(session) = login.session()
                        && let Some(url) = link(&session.contents())
                        && style::secondary_button(ui, tr::reopen(lang)).clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(url));
                    }
                });
            });
        });
    action
}

#[cfg(test)]
mod tests {
    #[test]
    fn link_respeita_quebra_logica_e_ignora_retorno() {
        let mut parser = vt100::Parser::default();
        let url = format!("https://example.com/{}", "a".repeat(250));
        parser.process(url.as_bytes());
        assert_eq!(super::link(&parser.screen().contents()), Some(url.as_str()));
        assert_eq!(super::link("https://example.com/?code=exemplo"), None);
    }
}
