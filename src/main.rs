//! Laggy Screen: limitador VISUAL de taxa de quadros para Windows.
//!
//! O jogo continua rodando normalmente e recebe teclado, mouse e controle.
//! Só o que você VÊ (e o que o OBS grava) é atualizado no FPS escolhido.
//!
//! Funcionamento:
//! 1. A janela do jogo é capturada com Windows.Graphics.Capture, o que funciona
//!    em tela cheia, borderless e janela.
//! 2. A cada intervalo, 1 frame é copiado (GPU → GPU) para um overlay
//!    click-through e topmost posicionado exatamente sobre o jogo.
//! 3. Como a captura é da JANELA do jogo, o overlay não captura a si mesmo e
//!    pode ficar visível para o OBS.
//!
//! Módulos:
//! - `config`  : menu interativo (CLI) e configuração.
//! - `target`  : descoberta/validação da janela do jogo.
//! - `gpu`     : dispositivo D3D11 compartilhado.
//! - `capture` : sessão WGC da janela do jogo.
//! - `overlay` : janela topmost/click-through com swap chain DirectComposition.
//! - `hotkeys` : atalhos globais (liga/desliga e sair).
//! - `main`    : loop de mensagens que liga tudo.

#[cfg(not(windows))]
compile_error!("Este programa funciona apenas no Windows.");

mod capture;
mod config;
mod gpu;
mod hotkeys;
mod overlay;
mod target;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_CLOSE_EVENT};
use windows::Win32::System::Threading::{GetCurrentThreadId, Sleep};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, PostQuitMessage, PostThreadMessageW, SetTimer, TranslateMessage,
    MSG, WM_HOTKEY, WM_QUIT, WM_TIMER,
};

use capture::{Frame, WindowCapture, WM_APP_FRAME};
use config::{key_name, Config, Target};
use gpu::Gpu;
use hotkeys::{Hotkeys, HOTKEY_EXIT, HOTKEY_TOGGLE};
use overlay::{Overlay, WM_APP_DISPLAY_CHANGED};

/// Timer principal: dispara a cada intervalo configurado (ex.: 1000 ms).
const TICK_TIMER: usize = 1;
/// Timer de reserva: se o jogo não desenhar nada novo logo após o tick, mostra
/// o último frame disponível (ex.: tela de pause parada).
const FALLBACK_TIMER: usize = 2;
const FALLBACK_MS: u32 = 60;

/// Usados pelo handler de Ctrl+C (roda em outra thread criada pelo Windows).
static MAIN_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static OVERLAY_RUNNING: AtomicBool = AtomicBool::new(false);

/// Ctrl+C / fechar o console: pede ao loop principal que encerre limpo.
unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    if !OVERLAY_RUNNING.load(Ordering::SeqCst) {
        return false.into(); // ainda no menu: comportamento padrão (encerra)
    }
    let _ = PostThreadMessageW(MAIN_THREAD_ID.load(Ordering::SeqCst), WM_QUIT, WPARAM(0), LPARAM(0));
    if ctrl_type == CTRL_CLOSE_EVENT {
        // Ao fechar o console o processo morre quando o handler retorna;
        // damos um instante para a limpeza terminar.
        Sleep(500);
    }
    true.into()
}

/// Sessão ativa: a janela do jogo e a captura dela.
struct Active {
    game: HWND,
    capture: WindowCapture,
    /// Esperando um frame "fresco" depois do tick?
    want_fresh: bool,
    /// Último frame drenado no tick, usado se nenhum fresco chegar a tempo.
    fallback: Option<Frame>,
}

/// Estado do programa. A ordem dos campos define a ordem do Drop: captura,
/// depois atalhos, depois overlay, e por último a GPU.
struct App {
    active: Option<Active>,
    _hotkeys: Hotkeys,
    overlay: Overlay,
    gpu: Gpu,
    cfg: Config,
}

impl App {
    fn new(cfg: Config) -> Result<Self, String> {
        let gpu = Gpu::new().map_err(|e| format!("Falha ao criar o dispositivo Direct3D 11: {e}"))?;
        let overlay = Overlay::create(&gpu, cfg.visible_in_capture)?;
        let hotkeys = Hotkeys::register(overlay.hwnd(), &cfg)?;
        Ok(Self { active: None, _hotkeys: hotkeys, overlay, gpu, cfg })
    }

    fn hwnd(&self) -> HWND {
        self.overlay.hwnd()
    }

    /// Define qual janela capturar, conforme a configuração.
    fn resolve_target(&self) -> Result<HWND, String> {
        match &self.cfg.target {
            Target::Foreground => target::foreground_window().ok_or_else(|| {
                format!(
                    "Nenhum jogo em foco. Clique no jogo e aperte {} DENTRO dele.",
                    key_name(self.cfg.toggle_vk)
                )
            }),
            Target::Window { hwnd, title } => {
                let h = HWND(*hwnd as _);
                if target::is_alive(h) {
                    Ok(h)
                } else {
                    Err(format!("A janela \"{title}\" foi fechada. Reinicie e escolha de novo."))
                }
            }
        }
    }

    fn activate(&mut self) {
        let game = match self.resolve_target() {
            Ok(h) => h,
            Err(e) => {
                println!("  [!] {e}");
                return;
            }
        };
        if target::is_minimized(game) {
            println!("  [!] A janela do jogo esta minimizada.");
            return;
        }
        let capture = match WindowCapture::start(&self.gpu, game, self.hwnd()) {
            Ok(c) => c,
            Err(e) => {
                println!("  [!] Nao foi possivel capturar \"{}\": {e}", target::title_of(game));
                return;
            }
        };
        // O overlay só aparece quando o primeiro frame chegar (sem tela preta).
        self.active = Some(Active { game, capture, want_fresh: true, fallback: None });
        unsafe {
            SetTimer(self.hwnd(), TICK_TIMER, self.cfg.interval_ms, None);
        }
        println!(
            "  [ON ] Capturando \"{}\" a {:.3} FPS.",
            target::title_of(game),
            self.cfg.fps()
        );
    }

    fn deactivate(&mut self, reason: &str) {
        unsafe {
            let _ = KillTimer(self.hwnd(), TICK_TIMER);
            let _ = KillTimer(self.hwnd(), FALLBACK_TIMER);
        }
        // Encerrar a captura: custo zero enquanto desligado.
        self.active = None;
        self.overlay.hide();
        println!("  [OFF] {reason}");
    }

    fn toggle(&mut self) {
        if self.active.is_some() {
            self.deactivate("Overlay desativado (visao normal do jogo).");
        } else {
            self.activate();
        }
    }

    /// Tick do intervalo: libera o pool para o próximo frame do jogo entrar.
    fn on_tick(&mut self) {
        let hwnd = self.hwnd();
        let Some(active) = self.active.as_mut() else { return };

        if !target::is_alive(active.game) {
            self.deactivate("A janela do jogo foi fechada.");
            return;
        }
        // Jogo minimizado: mantém o último frame e não faz nada.
        if target::is_minimized(active.game) {
            return;
        }

        active.fallback = active.capture.drain_latest();
        active.want_fresh = true;
        unsafe {
            SetTimer(hwnd, FALLBACK_TIMER, FALLBACK_MS, None);
        }

        if let Some(b) = target::window_bounds(active.game) {
            self.overlay.place(b);
        }
        if self.overlay.is_visible() {
            self.overlay.keep_on_top();
        }
    }

    /// Chegou um frame novo no pool (evento da captura).
    fn on_frame_arrived(&mut self) {
        let Some(active) = self.active.as_mut() else { return };
        if !active.want_fresh {
            // Fora da hora: deixa o frame no pool. Com o pool cheio, o Windows
            // para de copiar frames até o próximo tick.
            return;
        }
        if let Some(frame) = active.capture.drain_latest() {
            active.fallback = None;
            self.show_frame(frame);
        }
    }

    /// Nenhum frame novo chegou a tempo: usa o último disponível.
    fn on_fallback(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd(), FALLBACK_TIMER);
        }
        let Some(active) = self.active.as_mut() else { return };
        if active.want_fresh {
            if let Some(frame) = active.fallback.take() {
                self.show_frame(frame);
            }
        }
    }

    /// Copia o frame para o overlay e o exibe congelado até o próximo tick.
    fn show_frame(&mut self, frame: Frame) {
        let Some(active) = self.active.as_mut() else { return };
        active.want_fresh = false;
        unsafe {
            let _ = KillTimer(self.overlay.hwnd(), FALLBACK_TIMER);
        }

        let size = frame.size();
        active.capture.ensure_size(&self.gpu, size);
        if let Some(b) = target::window_bounds(active.game) {
            self.overlay.place(b);
        }

        let result = frame
            .texture()
            .and_then(|tex| self.overlay.present(&self.gpu, &tex, size.Width as u32, size.Height as u32));
        drop(frame); // devolve o buffer ao pool

        match result {
            Ok(()) if !self.overlay.is_visible() => self.overlay.show(),
            Ok(()) => {}
            Err(e) => eprintln!("  [!] Falha ao apresentar frame: {e}"),
        }
    }

    /// Loop de mensagens. Timers, atalhos e avisos de frame são mensagens
    /// "postadas", então são tratadas aqui mesmo, sem passar pelo wnd_proc.
    fn run(&mut self) {
        if self.cfg.target != Target::Foreground {
            self.activate();
        }
        let mut msg = MSG::default();
        // GetMessageW bloqueia: entre capturas o processo fica dormindo (0% CPU).
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            match msg.message {
                WM_TIMER if msg.wParam.0 == TICK_TIMER => self.on_tick(),
                WM_TIMER if msg.wParam.0 == FALLBACK_TIMER => self.on_fallback(),
                WM_APP_FRAME => self.on_frame_arrived(),
                WM_HOTKEY => match msg.wParam.0 as i32 {
                    HOTKEY_TOGGLE => self.toggle(),
                    HOTKEY_EXIT => unsafe { PostQuitMessage(0) },
                    _ => {}
                },
                // A posição/tamanho é reajustada no próximo frame.
                WM_APP_DISPLAY_CHANGED => {}
                _ => unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        }
        if self.active.is_some() {
            self.deactivate("Encerrando...");
        }
    }
}

fn main() {
    unsafe {
        // Coordenadas em pixels reais (sem escala de DPI), alinhadas à captura.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // As APIs WinRT de captura exigem COM/WinRT inicializado.
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        MAIN_THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), true);
    }

    if !capture::is_supported() {
        eprintln!("ERRO: este Windows nao suporta Windows.Graphics.Capture (requer Windows 10 versao 1903+).");
        std::process::exit(1);
    }
    capture::request_borderless_access();

    let Some(cfg) = config::run_menu(&target::list_windows) else {
        println!("Saindo sem iniciar o overlay.");
        return;
    };

    let toggle = key_name(cfg.toggle_vk);
    let exit = key_name(cfg.exit_vk);
    let foreground = cfg.target == Target::Foreground;

    let mut app = match App::new(cfg) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("\nERRO: {e}");
            std::process::exit(1);
        }
    };

    println!();
    if foreground {
        println!("  Pronto! Abra o jogo (pode ser em TELA CHEIA) e aperte {toggle} dentro dele.");
    } else {
        println!("  Overlay em execucao.");
    }
    println!("  {toggle} = liga/desliga | {exit} = encerrar");

    OVERLAY_RUNNING.store(true, Ordering::SeqCst);
    app.run();
    OVERLAY_RUNNING.store(false, Ordering::SeqCst);

    drop(app); // libera captura, atalhos, janela e GPU
    println!("  Programa encerrado com seguranca.");
}
