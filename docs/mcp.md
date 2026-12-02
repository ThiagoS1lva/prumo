# Prumo: gerenciamento completo de MCPs

Planejamento para **visualizar, adicionar, editar, remover, habilitar/desabilitar, testar, autenticar e controlar por projeto** servidores MCP para os dois providers (**Claude Code** e **Antigravity**), mantendo a leveza do `egui`, a compatibilidade com "Continuar no terminal" e todas as regras de [`CLAUDE.md`](../CLAUDE.md).

## Decisões

| Tema | Decisão |
| --- | --- |
| Fonte de verdade | **Nativo** nos providers (`claude mcp` e `agy mcp`), com leitura local rápida somente-leitura para a UI. Garante compatibilidade bidirecional com "Continuar no terminal". |
| Sincronização entre providers | Ao criar um MCP no Prumo, o usuário pode escolher **Claude**, **Antigravity** ou **Ambos**. Na lista, há botão **"Copiar para o outro provider"** para espelhar servidores já cadastrados. |
| Controle por projeto (v1) | Incluído desde a primeira entrega: cada `ProjectConfig` no `config.toml` guarda overrides de MCPs desabilitados/habilitados naquele projeto (ex.: deixar um MCP de cliente ativo só no projeto dele, sem poluir o contexto dos outros). |
| Ponto de entrada na UI | **Embaixo de "Contexto" no popover/card de Cotas** (`src/ui/usage_panel.rs`): lista compacta dos MCPs do provider/projeto atual com toggles rápidos, indicador de status e botão **"Gerenciar…"** que abre o modal completo (`src/ui/mcp_modal.rs`). |
| Credenciais e segredos | **Nunca** ler ou copiar tokens OAuth dos providers. OAuth de MCPs remotos no Claude usa exclusivamente `claude mcp login <nome>` / `claude mcp logout <nome>`. Valores sensíveis em `env`/`headers` ficam mascarados por padrão na UI. |
| Concorrência | Sem `tokio`. Leitura, health-check, mutações via CLI e login rodam em `std::thread` com `crossbeam-channel`, usando `std::process::Command` com argumentos literais e `CREATE_NO_WINDOW` (sem shell). |

## Fatos verificados (Fase 0)

### Claude Code (`claude`)
- **Configurações locais (somente leitura):**
  - `~/.claude.json`: `mcpServers` na raiz (`scope: user`); em `projects[<cwd>]`: `mcpServers` (`scope: local`), `enabledMcpjsonServers` e `disabledMcpjsonServers` (aprovação/desativação de `.mcp.json`).
  - `<cwd>/.mcp.json`: servidores compartilhados do projeto (`scope: project`).
- **CLI oficial (`claude mcp`):**
  - `add [-s local|user|project] [-t stdio|http|sse] [-e K=V] [-H "K: V"] <nome> <cmd|url> [args...]`
  - `add-json [-s ...] <nome> <json>` (aceita `-` no stdin)
  - `remove [-s ...] <nome>`, `list` (com health-check), `get <nome>`, `login <nome>`, `logout <nome>`, `reset-project-choices`.
- **Protocolo `stream-json` (verificado com 0 tokens em `claude -p --input-format stream-json --output-format stream-json --no-session-persistence`):**
  - `control_request` `{"subtype": "mcp_status"}` → retorna `{"mcpServers": [{"name", "status", "config", "transport", "urlHost", "scope", "source"}, ...]}` (status observado: `"pending"`, `"connected"`, etc.).
  - `control_request` `{"subtype": "mcp_toggle", "serverName": "...", "enabled": true|false}` → liga/desliga o servidor **ao vivo** na sessão aberta (sem reiniciar o processo).
  - `control_request` `{"subtype": "mcp_reconnect", "serverName": "..."}` → reconecta **ao vivo**.
  - `control_request` `{"subtype": "mcp_set_servers", "servers": {...}}` → adiciona/remove servidores **ao vivo** (`{"added": [], "removed": [], "errors": {}}`).
  - `--strict-mcp-config --mcp-config <arquivo|json>` → filtra exatamente quais servidores sobem ao abrir o processo (`mcp_status` devolve `{"mcpServers": []}` quando vazio).

### Antigravity (`agy`)
- **Configurações locais (somente leitura):**
  - `~/.gemini/config/mcp_config.json`: objeto `{"mcpServers": { "<nome>": { "command", "args", "env" } }}` (ou `url`/`headers` para `http`, e flag de desabilitado quando desligado via `agy mcp disable`).
  - `~/.gemini/antigravity-cli/mcp/<nome>/`: cache local dos schemas das ferramentas (`*.json` + `instructions.md`), permitindo mostrar a contagem e lista de ferramentas instantaneamente na UI sem abrir processo.
- **CLI oficial (`agy mcp`):**
  - `list` (tabela `NAME / TYPE / STATUS / COMMAND/URL`), `add [-t stdio|http] [-e K=V] [-H "K: V"] <nome> <cmd|url> [args...]` (cria ou atualiza), `remove <nome>`, `enable <nome>`, `disable <nome>`.
  - Atenção à regra do CLI: flags do `agy mcp add` **precisam vir antes** de `<nome>`, e `--` separa argumentos que começam com `-`.
- **Pendente de captura em terminal comum (fora do harness de agente):**
  - Validar em `agy acp` o schema exato do campo `mcpServers` em `session/new` e `session/load`, e confirmar se ele **soma** aos MCPs globais de `~/.gemini/config/mcp_config.json` ou se os **substitui**.

## Arquitetura

```text
src/
  sources/
    mcp.rs           Leitura RO (~/.claude.json, .mcp.json, ~/.gemini/config/mcp_config.json,
                     cache de ferramentas do agy), wrappers CLI (claude mcp / agy mcp),
                     importador de JSON ({ "mcpServers": ... } ou objeto único),
                     conversor Claude <-> Antigravity e gerador de --mcp-config temporário.
  config.rs          ProjectConfig ganha `mcp_disabled: Vec<String>` (chaves `provider:nome`,
                     ex.: `claude:supabase`, `antigravity:supabase-atleto`).
  chat/
    backend.rs       SessionConfig ganha `mcp_disabled: Vec<String>`;
                     BackendEvent ganha `McpStatus(Vec<LiveMcpStatus>)`;
                     ChatBackend ganha `toggle_mcp(&mut self, name, enabled)` e `reconnect_mcp(&mut self, name)`.
    process.rs       Options do Claude ganha `mcp_config: Option<PathBuf>` e `strict_mcp_config: bool`.
    claude.rs        Consulta `mcp_status` após `initialize`, responde a toggles ao vivo via `mcp_toggle`
                     e aplica filtro de projeto via `--strict-mcp-config --mcp-config <arquivo>` na abertura.
    acp.rs           Preenche `mcpServers` em `session/new`/`session/load` conforme captura da Fase 0;
                     formata chamadas `call_mcp_tool` / `read_resource` / `list_resources` como `servidor · ferramenta`.
  ui/
    usage_panel.rs   Seção compacta "MCP" logo abaixo de `context_row`: servidores do provider/projeto atual
                     com toggle rápido, ponto de status colorido, contagem de ferramentas e botão "Gerenciar…".
    mcp_modal.rs     Modal completo de gerenciamento: filtros (Todos/Claude/Antigravity + busca),
                     cartões compactos com mascaramento de segredos, formulário guiado + aba "Colar JSON",
                     cópia entre providers, "Verificar conexões" em background e login/logout OAuth (Claude).
```

## UI/UX

### 1. Seção MCP no popover de Cotas (`src/ui/usage_panel.rs`)
Logo abaixo da linha `Contexto`, separada por uma divisória horizontal sutil (`style::BORDER`):
- Cabeçalho: **MCP** (com contagem, ex.: `2 ativos`) à esquerda; botão fantasma **"Gerenciar…"** à direita.
- Lista compacta (com rolagem se houver muitos) dos servidores relevantes para a conversa/projeto selecionado:
  - Checkbox / toggle para ligar ou desligar **neste projeto**.
  - Nome do servidor + badge discreto de escopo/transporte (`stdio` / `http`).
  - Ponto colorido de status (verde conectado/ativo, cinza desabilitado, âmbar pendente/auth, vermelho erro com tooltip).
  - Tooltip com o comando/URL (mascarado) e a contagem de ferramentas em cache quando disponível.
- Quando nenhuma conversa está selecionada, mostra resumo global dos servidores configurados + botão **"Gerenciar…"**.

### 2. Modal de gerenciamento completo (`src/ui/mcp_modal.rs`)
Aberto pelo botão **"Gerenciar…"** no popover de Cotas (e opcionalmente acessível nas Configurações):
- **Barra superior:** filtro segmentado `Todos` / `Claude` / `Antigravity`, campo de busca, botão **"Verificar conexões"** (roda `claude mcp list` em thread separada) e botão primário **"+ Novo"**.
- **Lista de servidores (`style::card_frame()`):**
  - Logo SVG do provider, nome em destaque, badges de transporte (`stdio` / `http` / `sse`) e escopo (`Global` / `Local` / `.mcp.json`), status e contagem de ferramentas.
  - Ações inline (botões fantasma): **Ligar/Desligar**, **Editar**, **Copiar para Claude/Antigravity**, **Autenticar / Sair** (HTTP/SSE no Claude), **Remover** (com confirmação).
- **Formulário "+ Novo" / "Editar":**
  - Duas abas: **Formulário** e **Colar JSON** (aceita `{ "mcpServers": { ... } }` ou objeto único `{ "command": ..., "args": [...], "env": {...} }`).
  - Seleção de provider: `Claude`, `Antigravity` ou `Ambos`.
  - Para Claude: escopo (`Local do projeto`, `Global do usuário`, `Projeto (.mcp.json)`).
  - Transporte (`stdio`, `http`, `sse` — avisando se `sse` for selecionado para o Antigravity).
  - Tabela editável de `Env` (stdio) ou `Headers` (http/sse) com valores sensíveis mascarados por padrão e botão de revelar.

## Fases

- [x] **Fase 0 (parte 1): validação local e Claude `stream-json`.** Confirmados schemas de `~/.claude.json` e `~/.gemini/config/mcp_config.json`, cache de ferramentas em `~/.gemini/antigravity-cli/mcp/<nome>/`, `mcp_status`, `mcp_toggle`, `mcp_reconnect`, `mcp_set_servers` e `--strict-mcp-config`.
- [ ] **Fase 0 (parte 2): captura `agy acp` em terminal comum.** Confirmar o formato aceito em `mcpServers` no `session/new` e se soma ou substitui os globais; salvar fixtures anonimizadas em `tests/fixtures/mcp/`.
- [ ] **Fase 1: camada de dados e CLIs (`src/sources/mcp.rs`).** Leitura RO, wrappers `claude mcp` / `agy mcp` em thread, parser de JSON, mascaramento de segredos, gerador de `--mcp-config` temporário e testes unitários com fixtures.
- [ ] **Fase 2: seção MCP no popover de Cotas + modal completo.** `usage_panel.rs` (abaixo de `context_row`) e `mcp_modal.rs` (CRUD, colar JSON, copiar entre providers, verificar conexões, OAuth login/logout).
- [ ] **Fase 3: controle por projeto e ao vivo nos backends.** `ProjectConfig::mcp_disabled` em `config.toml`, `ClaudeBackend` (`--strict-mcp-config` + `mcp_status` + `mcp_toggle` ao vivo), `AcpBackend` (`mcpServers` + formatação `servidor · ferramenta` na transcrição).
- [ ] **Fase 4: polimento e validação.** Cartão de aprovação MCP aprimorado, atualização de `docs/PLANO.md`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test`.

## Riscos

| Risco | Mitigação |
| --- | --- |
| `claude mcp list` faz health-check real e pode levar vários segundos | A UI abre com leitura local instantânea (RO); health-check só roda quando o usuário clica em "Verificar conexões" (em thread separada, com timeout). |
| `agy acp` apenas somar `mcpServers` aos globais em vez de substituir | Validar na Fase 0 (parte 2). Se somar, o toggle por projeto no Antigravity avisa claramente quando depende do estado global (`agy mcp enable/disable`), sem esconder o comportamento. |
| `claude mcp login` precisar de TTY/navegador interativo | Rodar em background exibindo "Aguardando login no navegador…"; se exigir TTY, abrir num terminal temporário (mesmo padrão de "Continuar no terminal"). |
| Vazamento de tokens em `env`/`headers` | Mascarar na UI por padrão, nunca logar argumentos com segredos e limpar arquivos temporários de `--mcp-config` ao encerrar a sessão. |
| Divergência de transportes (`sse` no Claude; `stdio`/`http` no `agy`) | Avisar ao copiar/criar servidor `sse` no Antigravity e sugerir `http`. |
