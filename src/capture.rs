//! Captura da JANELA do jogo via Windows.Graphics.Capture (WGC).
//!
//! Por que WGC em vez de capturar a tela inteira:
//! - Captura só o conteúdo da janela do jogo, mesmo que o overlay esteja por
//!   cima dela. Então o overlay NÃO precisa se esconder das capturas e o OBS
//!   consegue gravá-lo.
//! - Funciona com jogos em tela cheia (com as "otimizações de tela cheia" do
//!   Windows 10/11, o padrão para DX9/10/11/12), em janela e em borderless.
//! - Os frames chegam como texturas D3D11 na GPU: nenhuma cópia para a CPU.
//!
//! Estratégia de baixo custo: o pool tem só 2 buffers e o programa NÃO consome
//! frames entre as capturas. Com o pool cheio, o Windows para de copiar frames
//! do jogo, então o custo entre capturas é praticamente zero.
//! Em cada captura (ver `main.rs`):
//!   1. `drain_latest()` esvazia o pool (frames antigos) e libera espaço.
//!   2. O próximo frame do jogo chega "fresco" (aviso via `WM_APP_FRAME`).
//!   3. Esse frame é mostrado. Se o jogo não desenhar nada novo em ~60 ms
//!      (tela parada), o último frame drenado é usado como reserva.

use windows::core::{Interface, Result};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess,
    GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::gpu::Gpu;

/// Mensagem enviada à janela do overlay quando um frame novo chega ao pool.
pub const WM_APP_FRAME: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

const PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const POOL_BUFFERS: i32 = 2;

/// O WGC é suportado neste Windows? (Windows 10 1903+)
pub fn is_supported() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

/// No Windows 11, pede para não desenhar a borda amarela de captura em volta do
/// jogo. No Windows 10 a chamada não existe e é ignorada.
pub fn request_borderless_access() {
    if let Ok(op) = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless) {
        let _ = op.get();
    }
}

/// Frame capturado, mantido vivo enquanto a textura é usada.
pub struct Frame {
    frame: Direct3D11CaptureFrame,
}

impl Frame {
    /// Tamanho útil do conteúdo (a textura pode ser maior que isso).
    pub fn size(&self) -> SizeInt32 {
        self.frame.ContentSize().unwrap_or_default()
    }

    /// Textura D3D11 com a imagem (fica na GPU).
    pub fn texture(&self) -> Result<ID3D11Texture2D> {
        let access: IDirect3DDxgiInterfaceAccess = self.frame.Surface()?.cast()?;
        unsafe { access.GetInterface() }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // Devolve o buffer ao pool imediatamente.
        let _ = self.frame.Close();
    }
}

/// Sessão de captura de uma janela. Encerrada no `Drop`.
pub struct WindowCapture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    pool_size: SizeInt32,
}

impl WindowCapture {
    /// Começa a capturar `target`. A chegada de frames é avisada à janela
    /// `notify` com `WM_APP_FRAME` (o evento roda numa thread do sistema).
    pub fn start(gpu: &Gpu, target: HWND, notify: HWND) -> Result<Self> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(target)? };
        let size = item.Size()?;

        // "FreeThreaded": não precisa de DispatcherQueue; o evento chega numa
        // thread de trabalho e só posta uma mensagem para a thread principal.
        let pool =
            Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.winrt_device, PIXEL_FORMAT, POOL_BUFFERS, size)?;

        let notify_raw = notify.0 as isize; // HWND não é Send; o valor numérico é.
        pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            unsafe {
                let _ = PostMessageW(HWND(notify_raw as _), WM_APP_FRAME, WPARAM(0), LPARAM(0));
            }
            Ok(())
        }))?;

        let session = pool.CreateCaptureSession(&item)?;
        // O jogo normalmente desenha o próprio cursor; o do sistema continua
        // visível por cima do overlay de qualquer forma.
        let _ = session.SetIsCursorCaptureEnabled(false);
        // Sem borda amarela (Windows 11). Falha silenciosa no Windows 10.
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;

        Ok(Self { pool, session, pool_size: size })
    }

    /// Esvazia o pool e devolve o frame mais recente que estava nele (se houver).
    /// Os mais antigos são descartados na hora. Isso libera espaço para o
    /// próximo frame do jogo entrar.
    pub fn drain_latest(&self) -> Option<Frame> {
        let mut latest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            latest = Some(Frame { frame: f }); // o anterior sofre Drop (Close)
        }
        latest
    }

    /// Ajusta o pool se a janela do jogo mudou de tamanho (resolução nova etc.).
    pub fn ensure_size(&mut self, gpu: &Gpu, size: SizeInt32) {
        if size != self.pool_size
            && size.Width > 0
            && size.Height > 0
            && self.pool.Recreate(&gpu.winrt_device, PIXEL_FORMAT, POOL_BUFFERS, size).is_ok()
        {
            self.pool_size = size;
        }
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
