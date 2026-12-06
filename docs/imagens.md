# Prumo: anexar imagens no chat

Implementado na **v0.3.8** para os dois chats, o do Claude e o do Antigravity (print colado, arquivo arrastado ou escolhido), sem mudar a regra de credenciais: tudo passa pelos binários oficiais (`claude` com `stream-json` e `agy acp`).

## Base técnica usada

- **Ctrl+V de imagem:** o `egui-winit` 0.38 emite `egui::Event::PasteImage(Arc<ColorImage>)` quando a área de transferência tem imagem e nenhum texto (Ferramenta de Captura, Paint, Print Screen). Ver `egui-winit-0.38.0/src/lib.rs`, `is_paste_command`.
- **Arrastar e soltar:** `RawInput::dropped_files` e `hovered_files` (eframe com `drag_and_drop` ligado por padrão no Windows).
- **Seletor de arquivo:** `rfd`, rodado em thread para não travar o desenho da janela.
- **Decodificação:** crate `image` 0.25 (PNG, JPEG, GIF, WebP), já presente na árvore de dependências via `egui-winit`.
- **Claude (`stream-json`):** a mensagem `user` aceita `content` como lista de blocos (`{"type":"image","source":{"type":"base64","media_type":"image/png","data":...}}`), o mesmo formato da API, gravado pelo Claude Code no JSONL.
- **Antigravity (ACP):** o `initialize` do `agy acp` responde `promptCapabilities.image = true` (`tests/fixtures/acp/captura.ndjson`). O bloco é `{"type":"image","mimeType":"image/png","data":...}` dentro de `prompt` no `session/prompt`.

## Decisões

| Tema | Decisão |
| --- | --- |
| Entradas | Ctrl+V (`PasteImage`), arrastar e soltar sobre a janela da conversa e botão de clipe no compositor (abre o `rfd` filtrando imagens). |
| Formatos aceitos | PNG, JPEG, GIF e WebP (os quatro que a API do Claude aceita). GIF animado vira o primeiro quadro. Outros arquivos soltos são recusados com aviso, sem travar o resto. |
| Preparação | Fora da thread da UI: decodifica com `image`. PNG/JPEG que já cabem (até 1568 px e 3,5 MB, sem rotação EXIF) seguem como estão; o resto é reduzido para no máximo 1568 px no lado maior (o tamanho que o Claude usa sem reamostrar) e recodificado em PNG; se o PNG passar de 3,5 MB (≈ 4,7 MB em base64, abaixo do limite de 5 MB), vira JPEG com qualidade 85, caindo de qualidade e de tamanho até caber. |
| Limite por mensagem | Até 10 imagens. A 11ª é recusada com aviso no compositor. |
| Ordem dos blocos | Imagens antes do texto, como a Anthropic recomenda. Mensagem só com imagem (sem texto) é válida. |
| Compositor | Faixa de miniaturas (64 px) acima do `TextEdit`, cada uma com "x" para remover e indicador enquanto prepara. Enviar fica desligado enquanto houver imagem em preparo. As miniaturas pertencem à conversa, como o rascunho. |
| Fila | A fila de mensagens (`ChatSession::queue`) passa a guardar texto + imagens; a linha da fila mostra "+N imagens". |
| Antigravity sem suporte | Se uma versão do `agy` deixar de anunciar `promptCapabilities.image`, o clipe some e colar/soltar mostra "Este modelo não aceita imagens". |
| Histórico | Miniaturas também nas mensagens antigas, lidas do base64 do JSONL (Claude). No Antigravity, o `session/load` não devolve a imagem (captura real); o Prumo a lê, só para leitura, de `~/.gemini/<pasta>/conversations/<id>.db` (`sources::agy_images`: `steps` com `step_type = 14`, PNG/JPEG no protobuf em `step_payload`, campos `19 → 9 → 2`) e a anexa às mensagens do usuário na ordem. Só aplica se o número de mensagens bater com o de passos; senão volta só o texto. |
| Fora do escopo | Editar ou recortar a imagem. Fica em "Depois". Arquivos que não são imagem (PDF, texto, planilha, qualquer um) anexam **por caminho**: o chip mostra o nome, e a mensagem sai com "Arquivos anexados (leia pelos caminhos):" e a lista, para o agente abrir com as próprias ferramentas (`attachment::with_files`). Vale para os três providers, sem limite de tamanho; pastas são recusadas. Colar imagem copiada no Explorer (`CF_HDROP`) vale desde a v0.15: o egui descarta esse Ctrl+V sem evento, então `composer/clipboard_files.rs` detecta o atalho pelo teclado e lê a lista pelo `arboard`. |

## Arquitetura (como ficou)

- **`src/chat/attachment.rs`:** `Attachment { mime, data: Arc<[u8]>, width, height, key }`, com `key` = hash do conteúdo (chave do cache de miniaturas). `prepare_color_image`, `prepare_file` e `prepare_bytes` devolvem o anexo e a miniatura já decodificada. PNG e JPEG que já cabem nos limites seguem com os bytes originais (sem perder qualidade nem crescer); GIF, WebP, imagens grandes e JPEG com rotação EXIF são reduzidos e recodificados. Se nem o JPEG 85 couber em 3,5 MB, a qualidade cai (70, 55) e depois a imagem encolhe até caber.
- **Preparo:** uma `std::thread` por anexo, resultado por canal (`PrumoApp::poll_attachments`). A miniatura vai direto para o `ImageCache`, então a bolha da mensagem enviada já aparece com a imagem.
- **`ChatBackend`:** `send_turn(text, images, cfg, ctx)`, `push_user_message(text, images)` e `supports_images()`. A fila guarda `Outgoing { text, images }`.
- **Escrita no stdin numa thread (`process::StdinWriter`)**, para o Claude e o ACP. A linha com imagens (base64 + JSON de até ~47 MB) é montada nessa thread. Escrever da UI travava a tela quando o pipe enchia (processo ainda subindo, mensagem grande).
- **Claude (`protocol::user_message`):** com imagens, `content` vira `[image..., text]`; sem imagens continua string.
- **ACP (`acp_protocol::prompt_params`):** `prompt` vira `[image..., text]` (sem texto, só as imagens). `promptCapabilities.image` do `initialize` decide `supports_images`; antes do handshake vale `true`.
- **Histórico:** `Item::User { text, images: Vec<Attachment> }`. O base64 é decodificado na thread que lê o JSONL (`claude_transcript::image_block`) ou na thread de leitura do `agy acp` (`Update::UserImage`, formato do schema ACP; o `agy` atual não manda), nunca na UI.
- **`src/ui/images.rs`:** `ImageCache` com uma thread que decodifica miniaturas (192 px) e a imagem do visualizador (até 2048 px); a UI só sobe a textura. Na bolha, a miniatura tem altura fixa (96 px) e largura pela proporção do cabeçalho, então a altura do item não muda quando a textura chega e a rolagem não pula (teste `bolha_com_imagens_nao_muda_de_altura_quando_a_miniatura_chega`).
- **Alterada fora do Prumo (Claude):** a contagem de mensagens do JSONL passou a ser incremental (só os bytes novos) e numa thread. Antes relia o arquivo inteiro na UI a cada mudança, e uma mensagem com imagens põe megabytes nele.
- **Seletor de arquivos:** o `rfd` roda numa thread, para a janela continuar desenhando (chats rodando) com o diálogo aberto.

## Fases

- [x] **Fase 0: captura de validação, Claude.** `tests/fixtures/stream/imagem.ndjson`: PNG 32x32 vermelho com o haiku, resposta "Vermelho". O teste `mensagem_com_imagem_igual_a_captura_real` compara o que o Prumo manda com a linha capturada.
- [x] **Fase 0: captura de validação, Antigravity.** `tests/fixtures/acp/imagem.ndjson` (via `python scripts/acp_captura.py imagem`, em terminal comum): o `session/prompt` com `[image, text]` é aceito e a resposta é "Vermelho"; o `agy` não ecoa a mensagem do usuário durante o turno. O `session/load` devolve só o `user_message_chunk` de texto, **sem a imagem** (teste `imagem_na_captura_real_do_acp`).
- [x] **Fase 1: envio.** `attachment.rs` com testes, `user_message` e `prompt_params` com imagens, fila e `push_user_message`.
- [x] **Fase 2: compositor.** Ctrl+V (`PasteImage`), arrastar e soltar sobre a conversa (com realce), botão de clipe, miniaturas de 64 px com "x" e indicador de preparo, aviso de formato e de limite, Enviar desligado durante o preparo. **Falta o teste manual:** print da Ferramenta de Captura, arquivo arrastado do Explorer, "Copiar imagem" do navegador e soltar com a barra de título própria.
- [x] **Fase 3: imagens no histórico.** Miniaturas nas bolhas (JSONL do Claude; no Antigravity, lidas do banco da conversa depois do `session/load`), decodificadas sob demanda numa thread e em cache por conteúdo; clique abre o visualizador (Esc ou clique fecha).

## Riscos

| Risco | Mitigação |
| --- | --- |
| "Copiar imagem" do navegador também põe HTML ou texto na área de transferência, e o `egui-winit` só emite `PasteImage` quando não há texto | Testar à mão. Se acontecer, no Ctrl+V com o compositor focado, ler a imagem direto pelo `arboard` (`get_image`) antes de aceitar o texto colado. |
| JSONL e memória crescem com o base64 | Inerente ao Claude Code (é ele que grava). O Prumo limita a 1568 px, monta o base64 só na thread de escrita e, no histórico, decodifica só as bolhas visíveis. A checagem de "alterada fora" lê só os bytes novos do JSONL. |
| O `stream-json` do Claude ou o ACP mudarem o formato do bloco de imagem | Fixtures reais da fase 0 e testes do formato enviado. |
| Barra de título própria atrapalhar o soltar arquivo | O soltar é tratado na área da conversa via `dropped_files`, que não depende do hit-test da barra; conferir no teste manual. |
