//! Janela do overlay: sem bordas, sempre no topo, "click-through", com o
//! conteúdo desenhado na GPU via DirectComposition.
//!
//! Estilos:
//! - `WS_POPUP`                  → sem borda/barra de título.
//! - `WS_EX_TOPMOST`             → sempre acima (`HWND_TOPMOST`), também sobre jogos
//!   em tela cheia com otimizações de tela cheia.
//! - `WS_EX_LAYERED | WS_EX_TRANSPARENT` → cliques/teclas atravessam para o jogo.
//! - `WS_EX_NOACTIVATE`          → nunca rouba o foco do jogo.
//! - `WS_EX_NOREDIRECTIONBITMAP` → sem bitmap GDI; o conteúdo é um swap chain
//!   DXGI composto pelo DWM (cópia GPU→GPU).
//!
//! Sem `WS_EX_TOOLWINDOW` de propósito: o OBS esconde janelas "tool" da lista
//! do "Captura de janela". Por padrão a janela é VISÍVEL para capturas (OBS);
//! opcionalmente usa `WDA_EXCLUDEFROMCAPTURE` para se esconder.

use std::sync::OnceLock;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BOX};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIFactory2, IDXGISwapChain1, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gpu::Gpu;
use crate::target::Bounds;

/// Mensagem privada: a resolução/configuração de monitores mudou.
pub const WM_APP_DISPLAY_CHANGED: u32 = WM_APP + 1;

const CLASS_NAME: PCWSTR = w!("LaggyScreenOverlay");

/// Procedimento da janela. A lógica fica no loop de mensagens (`main.rs`);
/// aqui só garantimos que a janela nunca intercepte mouse/foco.
unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_DISPLAYCHANGE => {
            let _ = PostMessageW(hwnd, WM_APP_DISPLAY_CHANGED, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Registra a classe de janela uma única vez por processo.
fn register_class() -> std::result::Result<(), String> {
    static RESULT: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    RESULT
        .get_or_init(|| unsafe {
            let hinstance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                Err(format!("RegisterClassExW falhou: {}", windows::core::Error::from_win32()))
            } else {
                Ok(())
            }
        })
        .clone()
}

pub struct Overlay {
    hwnd: HWND,
    swap_chain: IDXGISwapChain1,
    // Mantidos vivos enquanto a janela existir (a composição depende deles).
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    bounds: Bounds,
    buffer_size: (u32, u32),
    visible: bool,
}

impl Overlay {
    pub fn create(gpu: &Gpu, visible_in_capture: bool) -> std::result::Result<Self, String> {
        register_class()?;
        Self::create_inner(gpu, visible_in_capture).map_err(|e| format!("Falha ao criar o overlay: {e}"))
    }

    fn create_inner(gpu: &Gpu, visible_in_capture: bool) -> Result<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("Laggy Screen Overlay"), // nome que aparece no OBS
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                GetModuleHandleW(None)?,
                None,
            )?;

            // Janelas layered só aparecem após definir a opacidade: 100% opaca.
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;

            if !visible_in_capture {
                // Opcional: esconder o overlay do OBS/gravações (Windows 10 2004+).
                if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
                    eprintln!("  [!] Nao foi possivel esconder o overlay das capturas (requer Windows 10 2004+).");
                }
            }

            // Swap chain "de composição": entregue ao DWM pela DirectComposition.
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let mut desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 16,
                Height: 16,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                // IGNORE = opaco (o alfa da captura é ignorado).
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
                ..Default::default()
            };
            let swap_chain = match factory.CreateSwapChainForComposition(&gpu.device, &desc, None) {
                Ok(sc) => sc,
                Err(_) => {
                    // Alguns drivers só aceitam PREMULTIPLIED em composição.
                    desc.AlphaMode = DXGI_ALPHA_MODE_PREMULTIPLIED;
                    factory.CreateSwapChainForComposition(&gpu.device, &desc, None)?
                }
            };

            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&gpu.dxgi_device)?;
            let dcomp_target = dcomp_device.CreateTargetForHwnd(hwnd, true)?;
            let dcomp_visual = dcomp_device.CreateVisual()?;
            dcomp_visual.SetContent(&swap_chain)?;
            dcomp_target.SetRoot(&dcomp_visual)?;
            dcomp_device.Commit()?;

            Ok(Self {
                hwnd,
                swap_chain,
                _dcomp_device: dcomp_device,
                _dcomp_target: dcomp_target,
                _dcomp_visual: dcomp_visual,
                bounds: Bounds::default(),
                buffer_size: (16, 16),
                visible: false,
            })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Posiciona o overlay exatamente sobre a janela do jogo (só se mudou).
    pub fn place(&mut self, b: Bounds) {
        if b == self.bounds || b.width <= 0 || b.height <= 0 {
            return;
        }
        self.bounds = b;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                b.x,
                b.y,
                b.width,
                b.height,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// Copia o frame capturado (GPU → GPU) para o swap chain e apresenta.
    /// É a única cópia do frame; o DWM mantém a imagem congelada até a próxima.
    pub fn present(&mut self, gpu: &Gpu, texture: &ID3D11Texture2D, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        unsafe {
            if self.buffer_size != (width, height) {
                // Nenhuma referência ao back buffer está viva aqui (exigência do DXGI).
                self.swap_chain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                self.buffer_size = (width, height);
            }
            let back: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
            let region = D3D11_BOX { left: 0, top: 0, front: 0, right: width, bottom: height, back: 1 };
            gpu.context.CopySubresourceRegion(&back, 0, 0, 0, 0, texture, 0, Some(&region));
            drop(back);
            // Sync 0: não bloqueia a thread esperando o vsync.
            self.swap_chain.Present(0, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }

    /// Mostra sem ativar (o foco continua no jogo).
    pub fn show(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.visible = true;
        self.keep_on_top();
    }

    pub fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
    }

    /// Reafirma o HWND_TOPMOST (jogos em tela cheia podem "subir" ao receber
    /// foco). Custo desprezível.
    pub fn keep_on_top(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
