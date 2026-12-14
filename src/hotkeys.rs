//! Teclas de atalho globais via `RegisterHotKey`.
//!
//! O Windows entrega `WM_HOTKEY` na fila da nossa janela mesmo com o jogo em
//! foco, inclusive em tela cheia. A tecla registrada é "consumida" pelo
//! sistema (o jogo não a recebe), por isso use teclas que o jogo não usa.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT};

use crate::config::{key_name, Config};

/// IDs dos atalhos (chegam no `wParam` do WM_HOTKEY).
pub const HOTKEY_TOGGLE: i32 = 1;
pub const HOTKEY_EXIT: i32 = 2;

/// Mantém os atalhos registrados e os desregistra no `Drop`.
pub struct Hotkeys {
    hwnd: HWND,
    registered: Vec<i32>,
}

impl Hotkeys {
    pub fn register(hwnd: HWND, cfg: &Config) -> Result<Self, String> {
        // Se der erro no meio, `hk` sofre Drop e desfaz o que já foi registrado.
        let mut hk = Self { hwnd, registered: Vec::with_capacity(2) };
        for (id, vk) in [(HOTKEY_TOGGLE, cfg.toggle_vk), (HOTKEY_EXIT, cfg.exit_vk)] {
            // MOD_NOREPEAT: segurar a tecla não gera vários eventos.
            if let Err(e) = unsafe { RegisterHotKey(hwnd, id, MOD_NOREPEAT, vk) } {
                return Err(format!(
                    "Nao foi possivel registrar a tecla {} ({e}). \
                     Outro programa provavelmente ja a usa; escolha outra no menu.",
                    key_name(vk)
                ));
            }
            hk.registered.push(id);
        }
        Ok(hk)
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        for &id in &self.registered {
            unsafe {
                let _ = UnregisterHotKey(self.hwnd, id);
            }
        }
    }
}
