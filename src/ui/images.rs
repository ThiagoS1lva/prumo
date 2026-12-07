//! Imagens do chat na tela: cache de texturas (miniaturas e visualizador), decodificadas numa
//! thread própria. A UI só sobe a textura pronta; enquanto isso desenha um espaço reservado do
//! mesmo tamanho, para a altura dos itens não mudar e a rolagem não pular.

use std::collections::HashMap;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Rect, RichText, Sense, Stroke, TextureHandle,
    TextureOptions, Vec2, pos2,
};

use crate::chat::attachment::{Attachment, THUMB_SIDE, VIEW_SIDE};
use crate::i18n::{self, Language};
use crate::ui::style;

/// Altura das miniaturas nas mensagens.
pub const BUBBLE_THUMB: f32 = 96.0;
/// Lado das miniaturas no compositor.
pub const CHIP_THUMB: f32 = 64.0;

enum Slot {
    Pending,
    Ready(TextureHandle),
    Failed,
}

struct Job {
    attachment: Attachment,
    full: bool,
}

struct Done {
    key: u64,
    full: bool,
    image: Result<ColorImage, String>,
}

pub struct ImageCache {
    thumbs: HashMap<u64, Slot>,
    /// Imagem aberta no visualizador.
    viewer: Option<(Attachment, Slot)>,
    jobs: Option<Sender<Job>>,
    done_tx: Sender<Done>,
    done_rx: Receiver<Done>,
}

impl Default for ImageCache {
    fn default() -> Self {
        let (done_tx, done_rx) = unbounded();
        Self {
            thumbs: HashMap::new(),
            viewer: None,
            jobs: None,
            done_tx,
            done_rx,
        }
    }
}

impl ImageCache {
    /// Sobe as texturas decodificadas desde o último quadro. Chamado uma vez por quadro.
    pub fn poll(&mut self, ctx: &egui::Context) {
        for done in self.done_rx.try_iter() {
            let slot = match done.image {
                Ok(image) => Slot::Ready(ctx.load_texture(
                    format!("imagem-{}-{}", done.key, done.full),
                    image,
                    TextureOptions::LINEAR,
                )),
                Err(_) => Slot::Failed,
            };
            if done.full {
                if let Some((att, current)) = &mut self.viewer
                    && att.key == done.key
                {
                    *current = slot;
                }
            } else {
                self.thumbs.insert(done.key, slot);
            }
        }
    }

    /// Miniatura já preparada pelo compositor (evita decodificar de novo).
    pub fn insert_thumb(&mut self, ctx: &egui::Context, key: u64, image: ColorImage) {
        let tex = ctx.load_texture(format!("imagem-{key}-false"), image, TextureOptions::LINEAR);
        self.thumbs.insert(key, Slot::Ready(tex));
    }

    /// Textura da miniatura, pedindo a decodificação na primeira vez.
    pub fn thumb(&mut self, ctx: &egui::Context, att: &Attachment) -> Option<TextureHandle> {
        match self.thumbs.get(&att.key) {
            Some(Slot::Ready(tex)) => Some(tex.clone()),
            Some(_) => None,
            None => {
                self.thumbs.insert(att.key, Slot::Pending);
                self.request(ctx, att.clone(), false);
                None
            }
        }
    }

    pub fn open_viewer(&mut self, ctx: &egui::Context, att: &Attachment) {
        self.viewer = Some((att.clone(), Slot::Pending));
        self.request(ctx, att.clone(), true);
    }

    fn request(&mut self, ctx: &egui::Context, attachment: Attachment, full: bool) {
        let jobs = self.jobs.get_or_insert_with(|| {
            let (tx, rx) = unbounded::<Job>();
            let done = self.done_tx.clone();
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("imagens".into())
                .spawn(move || {
                    for job in rx {
                        let side = if job.full { VIEW_SIDE } else { THUMB_SIDE };
                        let image = job.attachment.decode(side);
                        let _ = done.send(Done {
                            key: job.attachment.key,
                            full: job.full,
                            image,
                        });
                        ctx.request_repaint();
                    }
                });
            tx
        });
        let _ = jobs.send(Job { attachment, full });
    }

    /// Visualizador em tela cheia da imagem clicada. Esc ou clique fora fecha.
    pub fn viewer_ui(&mut self, ctx: &egui::Context, lang: Language) {
        let Some((att, slot)) = &self.viewer else {
            return;
        };
        let screen = ctx.content_rect();
        let max = screen.size() * 0.86;
        let natural = if att.width > 0 && att.height > 0 {
            Vec2::new(att.width as f32, att.height as f32)
        } else {
            Vec2::splat(max.min_elem())
        };
        let scale = (max.x / natural.x).min(max.y / natural.y).min(1.0);
        let size = natural * scale;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("visualizador_imagem"))
            .backdrop_color(Color32::from_black_alpha(200))
            .frame(egui::Frame::new().inner_margin(0))
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                match slot {
                    Slot::Ready(tex) => {
                        egui::Image::from_texture(tex)
                            .corner_radius(6)
                            .paint_at(ui, rect);
                    }
                    Slot::Pending => {
                        ui.painter().rect_filled(rect, 6, style::BG_SURFACE);
                        egui::Spinner::new()
                            .size(24.0)
                            .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(24.0)));
                    }
                    Slot::Failed => {
                        ui.painter().rect_filled(rect, 6, style::BG_SURFACE);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            lang.t("Não foi possível abrir a imagem", "Could not open image"),
                            egui::FontId::proportional(13.0),
                            style::TEXT_SECONDARY,
                        );
                    }
                }
                if resp.clicked() {
                    close = true;
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "{} × {} · {} · {}   {}",
                        att.width,
                        att.height,
                        att.mime.trim_start_matches("image/").to_uppercase(),
                        i18n::chat::human_size(lang, att.data.len()),
                        lang.t("(Esc fecha)", "(Esc to close)"),
                    ))
                    .size(11.5)
                    .color(style::TEXT_SECONDARY),
                );
            });
        if close || modal.should_close() {
            self.viewer = None;
        }
    }
}

/// Largura da miniatura na mensagem: segue a proporção da imagem, com limites para fotos muito
/// largas ou altas. Só depende das dimensões do cabeçalho, então a altura do item é estável.
pub fn bubble_size(att: &Attachment) -> Vec2 {
    let width = if att.width > 0 && att.height > 0 {
        (BUBBLE_THUMB * att.width as f32 / att.height as f32).clamp(56.0, 220.0)
    } else {
        BUBBLE_THUMB
    };
    Vec2::new(width, BUBBLE_THUMB)
}

/// Desenha a imagem preenchendo `rect` (corta as sobras, sem distorcer), ou o espaço reservado
/// enquanto a textura não chega.
pub fn paint_cover(ui: &egui::Ui, rect: Rect, tex: Option<&TextureHandle>, radius: u8) {
    let Some(tex) = tex else {
        ui.painter().rect_filled(rect, radius, style::BG_PANEL);
        return;
    };
    let [w, h] = tex.resolution();
    let (img, cell) = (w as f32 / h.max(1) as f32, rect.width() / rect.height());
    let uv = if img > cell {
        let cut = (1.0 - cell / img) / 2.0;
        Rect::from_min_max(pos2(cut, 0.0), pos2(1.0 - cut, 1.0))
    } else {
        let cut = (1.0 - img / cell) / 2.0;
        Rect::from_min_max(pos2(0.0, cut), pos2(1.0, 1.0 - cut))
    };
    egui::Image::from_texture(tex)
        .uv(uv)
        .corner_radius(radius)
        .paint_at(ui, rect);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0, style::BORDER),
        egui::StrokeKind::Inside,
    );
}

/// Faixa de miniaturas de uma mensagem. Clique abre o visualizador.
pub fn bubble_images(
    ui: &mut egui::Ui,
    images: &[Attachment],
    cache: &mut ImageCache,
    lang: Language,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for att in images {
            let (rect, resp) = ui.allocate_exact_size(bubble_size(att), Sense::click());
            if ui.is_rect_visible(rect) {
                let tex = cache.thumb(ui.ctx(), att);
                paint_cover(ui, rect, tex.as_ref(), 6);
                if resp.hovered() {
                    ui.painter()
                        .rect_filled(rect, 6, Color32::from_white_alpha(14));
                }
            }
            if resp
                .on_hover_cursor(egui::CursorIcon::ZoomIn)
                .on_hover_text(lang.t("Ver imagem", "View image"))
                .clicked()
            {
                cache.open_viewer(ui.ctx(), att);
            }
        }
    });
}
