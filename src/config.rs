//! Configuração e menu interativo (CLI) exibido antes de ativar o overlay.
//!
//! Este módulo não usa Win32 diretamente: a listagem de janelas é injetada
//! como função, o que mantém a lógica testável.

use std::io::{self, BufRead, Write};

/// Limites do intervalo entre capturas.
/// 10 ms é o mínimo real de `SetTimer` (USER_TIMER_MINIMUM); 1 h é o máximo razoável.
pub const MIN_INTERVAL_MS: u32 = 10;
pub const MAX_INTERVAL_MS: u32 = 3_600_000;

/// Código virtual (VK) de F1. F1..F24 são consecutivos (0x70..0x87).
const VK_F1: u32 = 0x70;

/// Qual janela será capturada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A janela que estiver em primeiro plano (o jogo) no momento em que a
    /// tecla de liga/desliga for pressionada. Ideal para jogos em tela cheia.
    Foreground,
    /// Uma janela específica escolhida na lista (handle + título).
    Window { hwnd: isize, title: String },
}

/// Configuração final escolhida pelo usuário.
#[derive(Clone, Debug)]
pub struct Config {
    /// Intervalo entre capturas, em milissegundos.
    pub interval_ms: u32,
    /// Tecla virtual que liga/desliga o overlay.
    pub toggle_vk: u32,
    /// Tecla virtual que encerra o programa.
    pub exit_vk: u32,
    /// Janela do jogo a ser capturada.
    pub target: Target,
    /// Se `true`, o overlay aparece no OBS/gravações (padrão).
    /// Se `false`, usa `WDA_EXCLUDEFROMCAPTURE` e o OBS vê o jogo no FPS real.
    pub visible_in_capture: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            interval_ms: 1000,    // 1 FPS
            toggle_vk: VK_F1 + 7, // F8
            exit_vk: VK_F1 + 9,   // F10
            target: Target::Foreground,
            visible_in_capture: true,
        }
    }
}

impl Config {
    /// FPS efetivo correspondente ao intervalo atual.
    pub fn fps(&self) -> f64 {
        1000.0 / self.interval_ms as f64
    }
}

/// Converte FPS em intervalo (ms), arredondando e respeitando os limites.
pub fn fps_to_interval_ms(fps: f64) -> Option<u32> {
    if !fps.is_finite() || fps <= 0.0 {
        return None;
    }
    let ms = (1000.0 / fps).round();
    Some(ms.clamp(MIN_INTERVAL_MS as f64, MAX_INTERVAL_MS as f64) as u32)
}

/// Nome legível de uma tecla virtual (só F1..F24 são suportadas).
pub fn key_name(vk: u32) -> String {
    if (VK_F1..VK_F1 + 24).contains(&vk) {
        format!("F{}", vk - VK_F1 + 1)
    } else {
        format!("VK 0x{vk:02X}")
    }
}

/// Converte "F8", "f10", "8"... no código VK correspondente.
fn parse_key(s: &str) -> Option<u32> {
    let s = s.trim().to_ascii_uppercase();
    let num = s.strip_prefix('F').unwrap_or(&s);
    match num.parse::<u32>() {
        Ok(n @ 1..=24) => Some(VK_F1 + n - 1),
        _ => None,
    }
}

/// Aceita tanto "0.5" quanto "0,5".
fn parse_number(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse::<f64>().ok()
}

/// Lê uma linha do stdin. `None` em EOF/erro (ex.: console fechado).
fn prompt(msg: &str) -> Option<String> {
    print!("{msg}");
    io::stdout().flush().ok();
    let mut line = String::new();
    match io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

fn target_label(t: &Target, toggle_vk: u32) -> String {
    match t {
        Target::Foreground => format!("automatica (janela em foco ao apertar {})", key_name(toggle_vk)),
        Target::Window { title, .. } => format!("\"{title}\""),
    }
}

fn print_menu(cfg: &Config) {
    let toggle = key_name(cfg.toggle_vk);
    println!();
    println!("==============================================================");
    println!("        LAGGY SCREEN - limitador visual de quadros (FPS)");
    println!("==============================================================");
    println!("  Configuracao atual:");
    println!("    FPS do overlay ......... {:.3} FPS", cfg.fps());
    println!("    Intervalo de captura ... {} ms", cfg.interval_ms);
    println!("    Janela do jogo ......... {}", target_label(&cfg.target, cfg.toggle_vk));
    println!(
        "    Overlay no OBS ......... {}",
        if cfg.visible_in_capture { "VISIVEL (o OBS grava o FPS reduzido)" } else { "OCULTO (o OBS grava o FPS real)" }
    );
    println!();
    println!("  Teclas de atalho (globais, funcionam com o jogo em foco/tela cheia):");
    println!("    [{toggle:>3}]  Liga/desliga o overlay (volta a visao normal)");
    println!("    [{:>3}]  Encerra o programa com seguranca", key_name(cfg.exit_vk));
    println!("    [Ctrl+C neste console] tambem encerra com seguranca");
    println!();
    println!("  Opcoes:");
    println!("    1) Definir FPS (ex.: 1, 2, 0.5, 0,25)");
    println!("    2) Definir intervalo em milissegundos (ex.: 1000)");
    println!("    3) Escolher a janela do jogo (ou automatica)");
    println!("    4) Alterar tecla de liga/desliga  (F1..F24)");
    println!("    5) Alterar tecla de encerrar      (F1..F24)");
    println!("    6) Alternar visibilidade do overlay no OBS");
    println!("    7) INICIAR com estas configuracoes");
    println!("    0) Sair sem iniciar");
    println!("--------------------------------------------------------------");
    if cfg.target == Target::Foreground {
        println!("  Como usar: inicie (7), abra o jogo e aperte {toggle} DENTRO do jogo.");
    } else {
        println!("  Como usar: inicie (7); o overlay liga sozinho. {toggle} liga/desliga.");
    }
}

/// Lista as janelas e deixa o usuário escolher uma (ou voltar ao modo automático).
fn choose_target(list_windows: &dyn Fn() -> Vec<(isize, String)>) -> Option<Option<Target>> {
    let windows = list_windows();
    println!();
    println!("  0) Automatica: janela em primeiro plano ao apertar a tecla (recomendado p/ tela cheia)");
    for (i, (_, title)) in windows.iter().enumerate() {
        println!("  {}) {}", i + 1, title);
    }
    let input = prompt("  Numero da janela (Enter = cancelar): ")?;
    if input.is_empty() {
        return Some(None);
    }
    match input.parse::<usize>() {
        Ok(0) => Some(Some(Target::Foreground)),
        Ok(n) if n <= windows.len() => {
            let (hwnd, title) = windows[n - 1].clone();
            Some(Some(Target::Window { hwnd, title }))
        }
        _ => {
            println!("  !! Numero invalido.");
            Some(None)
        }
    }
}

/// Mostra o menu até o usuário iniciar (`Some(config)`) ou sair (`None`).
/// `list_windows` devolve as janelas candidatas (handle, título).
pub fn run_menu(list_windows: &dyn Fn() -> Vec<(isize, String)>) -> Option<Config> {
    let mut cfg = Config::default();

    loop {
        print_menu(&cfg);
        let choice = prompt("  Escolha uma opcao: ")?;

        match choice.as_str() {
            "1" => {
                let input = prompt("  FPS desejado: ")?;
                match parse_number(&input).and_then(fps_to_interval_ms) {
                    Some(ms) => {
                        cfg.interval_ms = ms;
                        println!("  -> {:.3} FPS = captura a cada {} ms", cfg.fps(), ms);
                    }
                    None => println!("  !! Valor invalido. Informe um numero maior que zero."),
                }
            }
            "2" => {
                let input = prompt("  Intervalo em ms: ")?;
                match parse_number(&input) {
                    Some(ms) if ms >= MIN_INTERVAL_MS as f64 && ms <= MAX_INTERVAL_MS as f64 => {
                        cfg.interval_ms = ms.round() as u32;
                        println!("  -> {} ms = {:.3} FPS", cfg.interval_ms, cfg.fps());
                    }
                    _ => println!(
                        "  !! Intervalo invalido. Use entre {MIN_INTERVAL_MS} e {MAX_INTERVAL_MS} ms."
                    ),
                }
            }
            "3" => {
                if let Some(t) = choose_target(list_windows)? {
                    cfg.target = t;
                    println!("  -> Janela: {}", target_label(&cfg.target, cfg.toggle_vk));
                }
            }
            "4" | "5" => {
                let input = prompt("  Nova tecla (F1..F24): ")?;
                match parse_key(&input) {
                    None => println!("  !! Tecla invalida."),
                    Some(vk) => {
                        let (target, other) = if choice == "4" {
                            (&mut cfg.toggle_vk, cfg.exit_vk)
                        } else {
                            (&mut cfg.exit_vk, cfg.toggle_vk)
                        };
                        if vk == other {
                            println!("  !! Essa tecla ja esta em uso pelo outro atalho.");
                        } else {
                            *target = vk;
                            println!("  -> Tecla definida: {}", key_name(vk));
                        }
                    }
                }
            }
            "6" => cfg.visible_in_capture = !cfg.visible_in_capture,
            "7" => return Some(cfg),
            "0" => return None,
            _ => println!("  !! Opcao invalida."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_conversion() {
        assert_eq!(fps_to_interval_ms(1.0), Some(1000));
        assert_eq!(fps_to_interval_ms(2.0), Some(500));
        assert_eq!(fps_to_interval_ms(0.5), Some(2000));
        assert_eq!(fps_to_interval_ms(1000.0), Some(MIN_INTERVAL_MS));
        assert_eq!(fps_to_interval_ms(0.0), None);
        assert_eq!(fps_to_interval_ms(-1.0), None);
    }

    #[test]
    fn parsing() {
        assert_eq!(parse_number("0,5"), Some(0.5));
        assert_eq!(parse_key("f8"), Some(0x77));
        assert_eq!(parse_key("F10"), Some(0x79));
        assert_eq!(parse_key("F25"), None);
        assert_eq!(key_name(0x77), "F8");
    }
}
