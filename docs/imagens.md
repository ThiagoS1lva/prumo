# Prumo: anexar imagens no chat

Hoje o compositor só envia texto. Este plano leva imagens (print colado, arquivo arrastado ou escolhido) aos dois chats, o do Claude e o do Antigravity, sem mudar a regra de credenciais: tudo passa pelos binários oficiais (`claude` com `stream-json` e `agy acp`).

## O que já existe

- **Ctrl+V de imagem já chega pronto.** O `egui-winit` 0.38 emite `egui::Event::PasteImage(Arc<ColorImage>)` quando a área de transferência tem imagem e nenhum texto (Ferramenta de Captura, Paint, Print Screen). Ver `egui-winit-0.38.0/src/lib.rs`, `is_paste_command`.
- **Arrastar e soltar:** `RawInput::dropped_files` e `hovered_files` (eframe com `drag_and_drop` ligado por padrão no Windows).
- **Seletor de arquivo:** o `rfd` já é dependência.
- **Decodificação:** o crate `image` 0.25 e o `arboard` 3.7 já estão na árvore de dependências (via `egui-winit`). Declará-los no `Cargo.toml` não aumenta o binário.
- **Claude aceita imagem no `stream-json`:** a mensagem `user` aceita `content` como lista de blocos (`{"type":"image","source":{"type":"base64","media_type":"image/png","data":...}}`), o mesmo formato da API. Conversas do T3 Code mostram que o Claude Code grava esse bloco com o base64 inteiro no JSONL.
- **Antigravity aceita imagem no ACP:** o `initialize` do `agy acp` responde `promptCapabilities.image = true` (`tests/fixtures/acp/captura.ndjson`). O bloco é `{"type":"image","mimeType":"image/png","data":...}` dentro de `prompt` no `session/prompt`.
- **A transcrição já conta imagens:** `Item::User { text, images }` vem do JSONL (`claude_transcript.rs`) e a bolha mostra "1 imagem" / "N imagens" (`ui/transcript.rs`). Os dois backends ao vivo ainda gravam `images: 0`.

## Decisões

| Tema | Decisão |
| --- | --- |
| Entradas | Ctrl+V (`PasteImage`), arrastar e soltar sobre a janela da conversa e botão de clipe no compositor (abre o `rfd` filtrando imagens). |
| Formatos aceitos | PNG, JPEG, GIF e WebP (os quatro que a API do Claude aceita). GIF animado vira o primeiro quadro. Outros arquivos soltos são recusados com aviso, sem travar o resto. |
| Preparação | Fora da thread da UI: decodifica com `image`, reduz o lado maior para no máximo 1568 px (o tamanho que o Claude usa sem reamostrar), recodifica em PNG; se o PNG passar de 3,5 MB (≈ 4,7 MB em base64, abaixo do limite de 5 MB), recodifica em JPEG com qualidade 85. |
| Limite por mensagem | Até 10 imagens. A 11ª é recusada com aviso no compositor. |
| Ordem dos blocos | Imagens antes do texto, como a Anthropic recomenda. Mensagem só com imagem (sem texto) é válida. |
| Compositor | Faixa de miniaturas (64 px) acima do `TextEdit`, cada uma com "x" para remover e indicador enquanto prepara. Enviar fica desligado enquanto houver imagem em preparo. As miniaturas pertencem à conversa, como o rascunho. |
| Fila | A fila de mensagens (`ChatSession::queue`) passa a guardar texto + imagens; a linha da fila mostra "+N imagens". |
| Antigravity sem suporte | Se uma versão do `agy` deixar de anunciar `promptCapabilities.image`, o clipe some e colar/soltar mostra "Este modelo não aceita imagens". |
| Histórico | Fase 3: miniaturas também nas mensagens antigas, lidas do base64 do JSONL (Claude) e dos `user_message_chunk` do `session/load` (Antigravity). Até lá, a contagem "N imagens" continua. |
| Fora do escopo | PDF e outros arquivos, colar arquivo copiado no Explorer (`CF_HDROP`), editar ou recortar a imagem. Ficam em "Depois". |

## Arquitetura

- **`src/chat/attachment.rs` (novo):** `Attachment { mime: &'static str, data: Arc<[u8]>, width, height }` com o base64 gerado na hora do envio, mais `prepare_color_image(ColorImage)` e `prepare_file(&Path)` (funções puras, testadas com imagens pequenas geradas no teste). A miniatura (`TextureHandle`) fica no estado do compositor, não no `Attachment`.
- **Preparo assíncrono:** cada anexo pendente roda numa `std::thread` e devolve o resultado por canal, no mesmo padrão de `transcript.rs`; a UI chama `request_repaint` ao receber.
- **`ChatBackend`:** `send_turn(text, images: &[Attachment], cfg, ctx)` e `push_user_message(text, images: usize)`. O `ChatSession::send` recebe um `Outgoing { text, images }`, e o `start_turn` repassa.
- **Claude (`protocol::user_message`):** com imagens, `content` vira lista `[image..., text]`; sem imagens continua string (mantém igual o que já funciona).
- **ACP (`acp.rs`, `session/prompt`):** `prompt` vira `[image..., text]`. Guardar `promptCapabilities` do `initialize` para a regra de "sem suporte".
- **Estado do compositor (`app.rs`):** junto do `draft`, `attachments: Vec<PendingAttachment>` por conversa, com estado `Preparando | Pronta(Attachment, TextureHandle) | Erro(String)`.

## Fases

- [ ] **Fase 0: captura de validação.** Num projeto descartável (veja a armadilha do teste pela interface no `CLAUDE.md`), mandar uma mensagem com imagem pequena pelo `claude --input-format stream-json` com o haiku e pelo `agy acp` (no terminal comum do usuário, via `scripts/acp_captura.py`). Confirmar que os dois respondem sobre a imagem e ver como o `session/load` devolve a mensagem com imagem. Salvar as capturas em `tests/fixtures/stream/` e `tests/fixtures/acp/` trocando o base64 por um PNG de 1x1 e os dados pessoais por valores genéricos.
- [ ] **Fase 1: envio.** `attachment.rs` com testes (redução de tamanho, troca para JPEG, GIF vira PNG, formato recusado). `protocol::user_message` e o `session/prompt` do ACP com imagens, testados contra as fixtures. Fila e `push_user_message` com a contagem certa de imagens.
- [ ] **Fase 2: compositor.** Ctrl+V, arrastar e soltar (com realce da área enquanto `hovered_files` não estiver vazio), botão de clipe, faixa de miniaturas com remover, avisos de erro e limite, Enviar desligado durante o preparo. Teste manual com print da Ferramenta de Captura, arquivo arrastado do Explorer e "Copiar imagem" do navegador.
- [ ] **Fase 3: imagens no histórico.** Miniaturas nas bolhas do usuário a partir do JSONL e do `session/load`, decodificadas sob demanda e em cache por mensagem; clique abre a imagem maior num modal.

## Riscos

| Risco | Mitigação |
| --- | --- |
| "Copiar imagem" do navegador também põe HTML ou texto na área de transferência, e o `egui-winit` só emite `PasteImage` quando não há texto | Testar na fase 2. Se acontecer, no Ctrl+V com o compositor focado, ler a imagem direto pelo `arboard` (`get_image`) antes de aceitar o texto colado. |
| JSONL e memória crescem com o base64 | Inerente ao Claude Code (é ele que grava). O Prumo limita a 1568 px e não guarda o base64 além do turno; no histórico decodifica só as bolhas visíveis. |
| O `stream-json` do Claude ou o ACP mudarem o formato do bloco de imagem | Fixtures reais da fase 0 e testes do formato enviado. |
| Barra de título própria atrapalhar o soltar arquivo | O soltar é tratado na área da conversa via `dropped_files`, que não depende do hit-test da barra; conferir na fase 2. |
