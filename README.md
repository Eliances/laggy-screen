# Laggy Screen: limitador visual de FPS para Windows (Rust)

Esta é uma camada (overlay) que mostra o jogo num FPS baixo escolhido por você (1 FPS, 0,5 FPS, 2 FPS etc.).
O jogo continua rodando normalmente, no FPS real, e recebe todo o teclado, mouse e controle.

- Funciona com o jogo em **tela cheia**, **janela sem bordas** ou **janela**.
- O **OBS consegue capturar** o overlay, então a live/gravação mostra o FPS reduzido. Isso pode ser desligado no menu.

## Download
Executável pronto (Windows x64): [`bin/laggy-screen.exe`](bin/laggy-screen.exe). Não precisa instalar.
O hash SHA-256 está em `bin/laggy-screen.exe.sha256`.
O executável não é assinado, então o Windows SmartScreen pode mostrar um aviso ("Mais informações" → "Executar assim mesmo").

## Como funciona

1. A **janela do jogo** é capturada com **Windows.Graphics.Capture** (a mesma API do "Captura de janela (WGC)" do OBS).
   Como a captura é da janela do jogo, e não da tela, o overlay por cima **não entra na captura**. Por isso ele não precisa se esconder do OBS.
2. A cada intervalo (1000 ms para 1 FPS), 1 frame é copiado **GPU → GPU** para o overlay. Entre as capturas, a imagem fica congelada.
3. O overlay é uma janela com estas características:
   - `WS_POPUP` com `HWND_TOPMOST`, posicionada exatamente sobre o jogo.
   - `WS_EX_LAYERED | WS_EX_TRANSPARENT`: os cliques passam direto para o jogo.
   - `WS_EX_NOACTIVATE`: nunca rouba o foco.
   - Conteúdo desenhado por um swap chain D3D11 composto pela **DirectComposition**.

### Desempenho
- O frame **nunca passa pela CPU**: captura (textura D3D11) → `CopySubresourceRegion` → swap chain → DWM.
- O pool de captura tem só 2 buffers, e o programa não os consome entre um tick e outro. Com o pool cheio, o Windows para de copiar frames do jogo. Por isso o custo entre capturas é praticamente zero.
- No tick, o pool é esvaziado e o **próximo** frame do jogo é exibido. A imagem tem no máximo ~1 quadro do jogo de atraso, não 1 segundo.
- O loop usa `GetMessageW`, que bloqueia. Com o overlay desligado, a captura é encerrada.

## Requisitos
- **Windows 10 versão 1903 ou superior.** Recomendado: **Windows 11**, onde não aparece a borda amarela de captura (veja abaixo).
- Uma placa de vídeo com Direct3D 11.

## Tela cheia: o que funciona e o que não funciona
No Windows 10/11, quase todo jogo em "tela cheia" (DirectX 9/10/11/12) roda com as **otimizações de tela cheia**: na prática, o DWM ainda compõe a imagem, e o overlay aparece por cima normalmente.

Uma janela **não** consegue aparecer por cima de uma **tela cheia exclusiva "de verdade"**. Isso acontece quando:
- as otimizações foram desativadas (`.exe` do jogo → Propriedades → Compatibilidade → "Desabilitar otimizações de tela cheia" marcado);
- ou em alguns jogos OpenGL/Vulkan antigos.

Nesses casos:
1. Desmarque "Desabilitar otimizações de tela cheia" no `.exe` do jogo; ou
2. Use o modo "Janela sem bordas" do jogo.

A única outra saída seria injetar código no jogo (como fazem os overlays do Steam e do Discord). Este programa **não faz isso de propósito**, porque injeção pode ser detectada como trapaça pelos anti-cheats e gerar banimento.

## Configurando o OBS
Com o overlay ligado (aperte F8 no jogo), use **uma** das opções:
- **Captura de tela (Display Capture)**, a mais simples: grava o que aparece no monitor, com o overlay incluso.
- **Captura de janela** → janela `[laggy-screen.exe]: Laggy Screen Overlay` → Método de captura: **"Windows 10 (1903 e superior)"**. O método BitBlt não funciona com este overlay.

Não use **"Captura de jogo" (Game Capture)** no jogo: ela captura o jogo direto e mostra o FPS real.

Se você quiser que o OBS grave o FPS real enquanto **você** vê o FPS reduzido, use a opção **6** do menu ("overlay OCULTO no OBS").

## Borda amarela
No **Windows 10**, o Windows desenha uma borda amarela em volta de toda janela capturada por esta API. Não há como desligá-la no Windows 10.
No **Windows 11** o programa pede para remover a borda, e ela não aparece.

## Como compilar no Windows
1. Instale o Rust: https://rustup.rs (aceite as opções padrão, que incluem o toolchain MSVC).
   - O rustup pode pedir o **Visual Studio Build Tools** com a carga de trabalho "Desenvolvimento para desktop com C++". Instale-o.
2. Dentro desta pasta, rode:

```bash
cargo build --release
```

3. O executável fica em `target\release\laggy-screen.exe`.

Para rodar os testes da lógica do menu:

```bash
cargo test
```

### Compilação cruzada a partir do Linux (opcional)

```bash
rustup target add x86_64-pc-windows-gnu
```

```bash
sudo apt install gcc-mingw-w64-x86-64
```

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

## Como usar
1. Abra o `laggy-screen.exe`. O menu aparece no console:

```
  Configuracao atual:
    FPS do overlay ......... 1.000 FPS
    Intervalo de captura ... 1000 ms
    Janela do jogo ......... automatica (janela em foco ao apertar F8)
    Overlay no OBS ......... VISIVEL (o OBS grava o FPS reduzido)
  Teclas de atalho (globais, funcionam com o jogo em foco/tela cheia):
    [ F8]  Liga/desliga o overlay (volta a visao normal)
    [F10]  Encerra o programa com seguranca
  Opcoes:
    1) Definir FPS (ex.: 1, 2, 0.5, 0,25)
    2) Definir intervalo em milissegundos (ex.: 1000)
    3) Escolher a janela do jogo (ou automatica)
    4) Alterar tecla de liga/desliga  (F1..F24)
    5) Alterar tecla de encerrar      (F1..F24)
    6) Alternar visibilidade do overlay no OBS
    7) INICIAR com estas configuracoes
    0) Sair sem iniciar
```

2. Escolha o FPS. O intervalo é calculado sozinho (1 FPS = 1000 ms, 0,5 FPS = 2000 ms). Depois escolha **7**.
3. Abra o jogo, mesmo em tela cheia, e aperte **F8 dentro dele**. A janela em foco vira o alvo da captura, e o overlay liga no FPS escolhido.
   - Na opção **3** você também pode escolher a janela do jogo numa lista. Nesse caso o overlay liga sozinho ao iniciar.
4. Atalhos:
   - **F8** liga e desliga o overlay. Ao desligar, você volta para a visão normal. Ao ligar, a captura recomeça na janela em foco.
   - **F10** encerra e libera captura, atalhos, janela e GPU.
   - **Ctrl+C** no console também encerra com segurança.

## Observações
- `RegisterHotKey` "consome" a tecla, então o jogo **não** recebe F8 e F10. Se o jogo usa essas teclas, troque-as no menu.
- O cursor do Windows continua aparecendo por cima do overlay e se move em tempo real. O cursor desenhado pelo próprio jogo fica congelado junto com a imagem.
- Se a janela do jogo mudar de tamanho ou posição, o overlay acompanha.
- Se o jogo for fechado, o overlay desliga sozinho.

## Estrutura do código

| Arquivo | Responsabilidade |
|---|---|
| `src/main.rs` | Ponto de entrada, loop de mensagens, liga/desliga, agendamento das capturas |
| `src/config.rs` | Menu interativo (CLI), conversão FPS → ms, parsing de teclas, testes |
| `src/target.rs` | Descoberta, validação e posição da janela do jogo |
| `src/gpu.rs` | Dispositivo Direct3D 11 compartilhado (captura + apresentação) |
| `src/capture.rs` | Sessão Windows.Graphics.Capture da janela do jogo |
| `src/overlay.rs` | Janela topmost/click-through com swap chain DirectComposition |
| `src/hotkeys.rs` | Registro e remoção dos atalhos globais (RAII) |
