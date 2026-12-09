//! Modal "Processos": lista o próprio `prumo.exe` e todos os processos filhos/netos ativos
//! dentro do Job Object do Windows, com memória, CPU e ação para encerrar processos filhos.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, Ui,
    UiBuilder, Vec2, pos2,
};

use crate::app::PrumoApp;
use crate::i18n::Language;
use crate::process_job::{self, ProcessInfo, ProcessSampler, ProcessSnapshot};
use crate::ui::style;
use crate::ui::widgets::SolarIcon;

/// Intervalo de atualização enquanto o modal estiver aberto.
const MODAL_REFRESH: Duration = Duration::from_millis(1500);

/// Estado do modal e cache da última fotografia de processos.
#[derive(Default)]
pub struct ProcessesModal {
    pub open: bool,
    sampler: ProcessSampler,
    snapshot: ProcessSnapshot,
    last_sample: Option<Instant>,
}

impl ProcessesModal {
    /// Atualiza a fotografia se o intervalo mínimo já passou.
    pub fn refresh_if_due(&mut self, interval: Duration) {
        let due = self.last_sample.is_none_or(|at| at.elapsed() >= interval);
        if due {
            self.force_refresh();
        }
    }

    /// Coleta imediatamente os processos ativos.
    pub fn force_refresh(&mut self) {
        self.snapshot = self.sampler.sample();
        self.last_sample = Some(Instant::now());
    }

    pub fn snapshot(&self) -> &ProcessSnapshot {
        &self.snapshot
    }
}

/// Formata bytes de memória de forma compacta (`< 1 MB`, `380 MB`, `1.4 GB`).
pub fn format_memory(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * MB;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else if bytes == 0 {
        "0 MB".to_string()
    } else {
        "< 1 MB".to_string()
    }
}

impl PrumoApp {
    pub(crate) fn processes_modal(&mut self, ctx: &egui::Context) {
        self.processes_modal.refresh_if_due(MODAL_REFRESH);
        ctx.request_repaint_after(MODAL_REFRESH);

        let avail = ctx.content_rect().size();
        let size = Vec2::new(
            (avail.x - 48.0).clamp(360.0, 660.0),
            (avail.y - 48.0).clamp(320.0, 520.0),
        );
        let lang = self.config.language;
        let snapshot = self.processes_modal.snapshot().clone();
        let mut close = false;
        let mut kill_pid: Option<u32> = None;
        let mut kill_all = false;

        let response =
            egui::Modal::new(egui::Id::unique("processos_prumo"))
                .backdrop_color(Color32::from_black_alpha(150))
                .frame(
                    egui::Frame::new()
                        .fill(style::BG_PANEL)
                        .stroke(Stroke::new(1.0, style::BORDER_STRONG))
                        .corner_radius(CornerRadius::same(14)),
                )
                .show(ctx, |ui| {
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    let close_rect = egui::Rect::from_min_size(
                        pos2(rect.right() - 40.0, rect.top() + 12.0),
                        Vec2::splat(28.0),
                    );
                    ui.scope_builder(UiBuilder::new().max_rect(close_rect), |ui| {
                        if style::icon_button(
                            ui,
                            SolarIcon::Close,
                            lang.t("Fechar (Esc)", "Close (Esc)"),
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });

                    let content = egui::Rect::from_min_max(
                        pos2(rect.left() + 24.0, rect.top() + 20.0),
                        pos2(rect.right() - 24.0, rect.bottom() - 16.0),
                    );
                    ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
                        ui.set_clip_rect(rect);
                        header(ui, lang);
                        ui.add_space(12.0);
                        summary_strip(ui, &snapshot, &mut kill_all, lang);
                        ui.add_space(12.0);
                        table_header(ui, lang);
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("processos_prumo_lista")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if snapshot.processes.is_empty() {
                                    ui.add_space(16.0);
                                    ui.label(
                                        RichText::new(lang.t(
                                            "Nenhum processo encontrado.",
                                            "No processes found.",
                                        ))
                                        .size(12.5)
                                        .color(style::TEXT_MUTED),
                                    );
                                } else {
                                    for proc_info in &snapshot.processes {
                                        process_row(ui, proc_info, &mut kill_pid, lang);
                                    }
                                }
                            });
                    });
                });

        if close || response.should_close() {
            self.processes_modal.open = false;
        }
        if kill_all {
            let _ = process_job::terminate_all_children();
            self.processes_modal.force_refresh();
        } else if let Some(pid) = kill_pid {
            let _ = process_job::terminate_child(pid);
            self.processes_modal.force_refresh();
        }
    }
}

fn header(ui: &mut Ui, lang: Language) {
    ui.label(
        RichText::new(lang.t("Processos do Prumo", "Prumo processes"))
            .size(17.0)
            .strong()
            .color(style::TEXT_PRIMARY),
    );
    ui.add_space(2.0);
    ui.label(
        RichText::new(lang.t(
            "Agentes, sondagens, servidores MCP e terminal embutido ficam no mesmo Job Object e encerram junto com o Prumo.",
            "Agents, probes, MCP servers, and embedded terminal share a Job Object and exit automatically with Prumo.",
        ))
        .size(12.0)
        .color(style::TEXT_MUTED),
    );
}

fn summary_strip(ui: &mut Ui, snap: &ProcessSnapshot, kill_all: &mut bool, lang: Language) {
    egui::Frame::new()
        .fill(style::BG_SURFACE)
        .stroke(Stroke::new(1.0, style::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                metric(
                    ui,
                    lang.t("Processos", "Processes"),
                    &format!(
                        "{} ({} {})",
                        snap.processes.len(),
                        snap.child_count,
                        if snap.child_count == 1 {
                            lang.t("filho", "child")
                        } else {
                            lang.t("filhos", "children")
                        }
                    ),
                );
                ui.add_space(20.0);
                metric(ui, "node.exe", &snap.node_count().to_string());
                ui.add_space(20.0);
                metric(
                    ui,
                    lang.t("Memória total", "Total memory"),
                    &format_memory(snap.total_memory_bytes),
                );
                ui.add_space(20.0);
                metric(
                    ui,
                    lang.t("CPU total", "Total CPU"),
                    &format!("{:.1}%", snap.total_cpu_percent),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let btn = egui::Button::new(
                        RichText::new(lang.t("Encerrar filhos", "End children"))
                            .size(11.5)
                            .color(if snap.child_count > 0 {
                                style::RED
                            } else {
                                style::TEXT_MUTED
                            }),
                    )
                    .fill(style::BG_PANEL)
                    .stroke(Stroke::new(1.0, style::BORDER))
                    .corner_radius(CornerRadius::same(6));
                    if ui.add_enabled(snap.child_count > 0, btn).clicked() {
                        *kill_all = true;
                    }
                });
            });
        });
}

fn metric(ui: &mut Ui, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).size(10.5).color(style::TEXT_MUTED));
        ui.label(
            RichText::new(value)
                .font(FontId::monospace(13.0))
                .strong()
                .color(style::TEXT_PRIMARY),
        );
    });
}

fn table_header(ui: &mut Ui, lang: Language) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 20.0), Sense::hover());
    let p = ui.painter();
    let font = FontId::proportional(11.0);
    let color = style::TEXT_MUTED;
    let cy = rect.center().y;
    p.text(
        pos2(rect.left() + 8.0, cy),
        egui::Align2::LEFT_CENTER,
        lang.t("Processo", "Process"),
        font.clone(),
        color,
    );
    p.text(
        pos2(rect.right() - 230.0, cy),
        egui::Align2::RIGHT_CENTER,
        "PID",
        font.clone(),
        color,
    );
    p.text(
        pos2(rect.right() - 150.0, cy),
        egui::Align2::RIGHT_CENTER,
        lang.t("Memória", "Memory"),
        font.clone(),
        color,
    );
    p.text(
        pos2(rect.right() - 92.0, cy),
        egui::Align2::RIGHT_CENTER,
        "CPU",
        font,
        color,
    );
    p.line_segment(
        [
            pos2(rect.left(), rect.bottom()),
            pos2(rect.right(), rect.bottom()),
        ],
        Stroke::new(1.0, style::BORDER),
    );
}

fn process_row(ui: &mut Ui, proc_info: &ProcessInfo, kill_pid: &mut Option<u32>, lang: Language) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::hover());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), style::BG_HOVER);
    }
    let p = ui.painter();
    let cy = rect.center().y;
    let mono = FontId::monospace(11.5);

    let name_color = if proc_info.is_self {
        style::PRUMO
    } else {
        style::TEXT_PRIMARY
    };
    let name_label = if proc_info.is_self {
        format!("{} ({})", proc_info.name, lang.t("principal", "main"))
    } else {
        proc_info.name.clone()
    };
    p.text(
        pos2(rect.left() + 8.0, cy),
        egui::Align2::LEFT_CENTER,
        name_label,
        FontId::proportional(12.0),
        name_color,
    );
    p.text(
        pos2(rect.right() - 230.0, cy),
        egui::Align2::RIGHT_CENTER,
        proc_info.pid.to_string(),
        mono.clone(),
        style::TEXT_MUTED,
    );
    p.text(
        pos2(rect.right() - 150.0, cy),
        egui::Align2::RIGHT_CENTER,
        format_memory(proc_info.memory_bytes),
        mono.clone(),
        style::TEXT_PRIMARY,
    );
    p.text(
        pos2(rect.right() - 92.0, cy),
        egui::Align2::RIGHT_CENTER,
        format!("{:.1}%", proc_info.cpu_percent),
        mono,
        style::TEXT_SECONDARY,
    );

    if !proc_info.is_self {
        let btn_rect = egui::Rect::from_min_max(
            pos2(rect.right() - 78.0, rect.top() + 4.0),
            pos2(rect.right() - 6.0, rect.bottom() - 4.0),
        );
        ui.scope_builder(UiBuilder::new().max_rect(btn_rect), |ui| {
            let btn = egui::Button::new(
                RichText::new(lang.t("Encerrar", "End"))
                    .size(11.0)
                    .color(style::RED),
            )
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, style::BORDER))
            .corner_radius(CornerRadius::same(5));
            if ui.add_sized(btn_rect.size(), btn).clicked() {
                *kill_pid = Some(proc_info.pid);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::format_memory;
    use crate::process_job::{ProcessInfo, ProcessSnapshot};

    fn proc(pid: u32, name: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.into(),
            memory_bytes: 0,
            cpu_percent: 0.0,
            is_self: false,
        }
    }

    #[test]
    fn conta_so_os_node_exe() {
        let snap = ProcessSnapshot {
            processes: vec![
                proc(1, "prumo.exe"),
                proc(2, "claude.exe"),
                proc(3, "node.exe"),
                proc(4, "Node.EXE"),
                proc(5, "cmd.exe"),
                proc(6, "nodemon.exe"),
            ],
            ..Default::default()
        };
        assert_eq!(snap.node_count(), 2);
        assert_eq!(ProcessSnapshot::default().node_count(), 0);
    }

    #[test]
    fn formata_memoria_em_unidades_legiveis() {
        assert_eq!(format_memory(0), "0 MB");
        assert_eq!(format_memory(512 * 1024), "< 1 MB");
        assert_eq!(format_memory(42 * 1024 * 1024), "42 MB");
        assert_eq!(format_memory(1536 * 1024 * 1024), "1.5 GB");
    }
}
