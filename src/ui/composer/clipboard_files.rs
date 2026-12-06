//! Colar arquivos copiados no Explorer (`CF_HDROP`) no compositor.
//!
//! O `egui-winit` só entende texto e imagem: com arquivos na área de transferência o Ctrl+V é
//! descartado sem nenhum evento (nem de tecla). Por isso o atalho é detectado pelo estado do
//! teclado, e a lista de caminhos vem do `arboard`.

use std::path::PathBuf;

use eframe::egui;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_V};

fn down(vk: u16) -> bool {
    // O bit mais alto indica a tecla pressionada agora.
    // SAFETY: `GetAsyncKeyState` só lê o estado do teclado, sem ponteiros.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

/// Verdadeiro uma vez a cada vez que Ctrl+V é apertado (borda de subida). O estado anterior
/// fica na memória do egui, por compositor.
pub fn paste_shortcut_pressed(ui: &egui::Ui, id: &str) -> bool {
    let now = down(VK_CONTROL) && down(VK_V);
    let key = ui.make_persistent_id(("colar_arquivos_v", id));
    let was = ui.data_mut(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    ui.data_mut(|d| d.insert_temp(key, now));
    now && !was
}

/// Arquivos na área de transferência; vazio quando há só texto, imagem ou nada.
pub fn clipboard_files() -> Vec<PathBuf> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.get().file_list())
        .unwrap_or_default()
}
