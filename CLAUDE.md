# Prumo

ADE minimalista em Rust (eframe/egui) para Windows: sidebar por projeto e pace de uso das cotas do Claude e do Antigravity. O plano completo, com decisões, arquitetura e fases, está em [docs/PLANO.md](docs/PLANO.md). Leia antes de mudar escopo ou arquitetura.

## Regras do repositório

- **Nunca ler, copiar ou usar tokens OAuth** (`~/.claude/.credentials.json`, Credential Manager, `acp_token.json`, etc.). Dados de cota vêm só dos binários oficiais: `claude -p /usage` e `agy -p /usage --output-format json`. Usar o token da assinatura fora do app oficial viola os termos da Anthropic e do Google e pode suspender a conta.
- Abra os dados locais dos providers **só para leitura** (`conversation_summaries.db` com `?mode=ro`; JSONL do Claude apenas lidos).
- Strings da UI em **PT-BR direto no código**, sem sistema de i18n. Identificadores em inglês; comentários, docs e mensagens de commit em português.
- O que for adiado vai para a seção "Depois" de `docs/PLANO.md`, nunca fica só na conversa.
- Validação antes de commitar: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- **Release:** suba a versão em `Cargo.toml`, faça o commit e crie a tag `vX.Y.Z` (a mesma versão). O push da tag dispara `.github/workflows/release.yml`, que empacota com o Velopack e publica na GitHub Release; os apps instalados se atualizam sozinhos. Mantenha o `vpk` do workflow na mesma versão do crate `velopack`.
- Diagnóstico com os dados reais da máquina (sessões e as duas sondagens de `/usage`, 0 tokens): `cargo test dados_reais -- --ignored --nocapture`.
- Mudanças no parsing de `/usage` vêm acompanhadas de uma fixture real em `tests/fixtures/usage/`. Antes de commitar uma fixture, troque dados pessoais (caminhos, IDs de sessão) por valores genéricos.

## Armadilhas conhecidas

- **Git Bash converte `/usage` em caminho.** `agy -p "/usage"` rodado no Git Bash vira `C:/Program Files/Git/usage`, e o `agy` executa **um turno de verdade**, gastando cota. Nos testes manuais pelo Git Bash use `MSYS_NO_PATHCONV=1`. No código use `std::process::Command` com o argumento literal, nunca passando por um shell.
- **`claude -p` grava uma sessão em `~/.claude/projects` a cada chamada** (com sondagem a cada 5 min, cerca de 288 arquivos por dia). Passe sempre `--no-session-persistence` nas sondagens. A pasta de sondagem (`%LOCALAPPDATA%\prumo\sonda`) continua ignorada na sidebar.
- **A fonte padrão do egui não tem `▸ ▾ ↻ ＋`**: esses símbolos viram quadrados. Use texto ASCII ("+", "Atualizar") ou desenhe com o `painter` (veja `widgets::collapse_arrow`).
- **API do eframe/egui 0.38 difere da maioria dos exemplos online**: `App::ui(&mut self, ui, frame)` (não `update`), `egui::Panel::left/bottom(...).show(ui, ...)` e `ctx.global_style_mut`. Na dúvida, leia a fonte em `~/.cargo/registry/src/*/egui-0.38.0`.
- **O Claude Code grava cada resposta em várias linhas do JSONL** (uma por bloco de conteúdo), repetindo o mesmo `message.usage`. Some o gasto deduplicando pelo `requestId`, senão o valor sai mais que o dobro.
- **Preços do Claude: calibre pelo `cost-state`, não só pela referência.** O `cost-state` traz tokens e `costUSD` por modelo; a leitura de cache do Sonnet 5.5 é US$ 0,10 no Claude Code (a referência dizia 0,20) e o `claude-fable-5-2` custa US$ 8/40/0,20. Os testes de `claude_cost.rs` reproduzem amostras reais; modelo novo entra com uma amostra dessas.
- **`reset_time` em `1970-01-01T00:00:00Z` no `agy /usage`** indica janela ainda não iniciada. Mostre "Não iniciada" e não calcule pace.
- **A transcrição é uma árvore, não a ordem das linhas.** Siga `parentUuid` (ou `logicalParentUuid` depois de compactar) da última mensagem até a raiz; e ligue os `tool_result` pelo `tool_use_id`, porque em chamadas paralelas cada resultado sai num galho fora do caminho (veja `claude_transcript.rs`).
- **Não edite arquivos com `Get-Content`/`Set-Content` do PowerShell 5**: ele lê UTF-8 sem BOM como ANSI e regrava os acentos corrompidos (`raciocÃ­nio`). Use as ferramentas de edição ou Python com `encoding='utf-8'`.
- **Teste do chat pela interface só com o projeto descartável na config.** A sidebar reordena por atividade, então um clique por coordenada fixa já caiu numa conversa real do usuário, enviou a mensagem de teste nela e a aprovação criou um arquivo no projeto dele. Antes de clicar ou digitar no app, troque o `config.toml` (com backup) por um que tenha **só** a pasta de teste em `[[projeto]]` e o haiku como modelo; restaure no fim.
- **O `agy` CLI grava em `~/.gemini/antigravity-cli/`**, não em `~/.gemini/antigravity/` (que só tem conversas antigas). A sidebar já lê todos os `~/.gemini/*/conversation_summaries.db`; não fixe o caminho.
- **`session/new` do `agy acp` cria a conversa mesmo sem prompt** (linha com `step_count` 0 no banco, mais `conversations/<id>.db` e `brain/<id>/`). Em handshakes de teste, prefira `session/load` de uma conversa existente; no app, abra a sessão só ao enviar a primeira mensagem.
- **`agy acp` sob `SSH_CONNECTION` ou harness de agente falha com `Authentication required`**: ele cai no armazenamento de token em arquivo em vez do login do Windows. Capturas reais com `agy acp` precisam rodar num terminal comum do usuário (veja `scripts/acp_captura.py`).
- **A transcrição é redesenhada a cada quadro** (roda do mouse, token chegando). O `CommonMarkViewer` refaz o parse e o realce de sintaxe (syntect) a cada `show`, sem cache. Em `ui/transcript.rs` não clone os itens nem consulte o disco por quadro: os itens longe da tela são pulados pela altura medida (`TranscriptLayout`) e o Markdown formatado fica em memória. Campo novo que muda a altura de um `Item` entra em `fingerprint`. Para medir: `cargo test --release bench_rolagem -- --ignored --nocapture`.
- **No egui, um filho largo alarga a coluna do pai** (o `max_rect` cresce), e todo o texto seguinte deixa de quebrar na largura certa. Para listas de blocos com largura fixa, use `ui.new_child` com `max_rect` fixo e `advance_cursor_after_rect` com a largura limitada (veja `items_ui`), não `push_id`/`scope`.
