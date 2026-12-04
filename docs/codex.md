# Prumo: integração com o Codex (v0.8.0)

Plano para trazer o **Codex** (OpenAI) como terceiro provider, ao lado do Claude e do Antigravity: **pace da cota**, **conversas na sidebar**, **transcrição**, **chat integrado com aprovações** e **conta**. Tudo passa pelo binário oficial `codex`, com a assinatura do ChatGPT do usuário, seguindo as regras de [`CLAUDE.md`](../CLAUDE.md).

## Decisões

| Tema | Decisão |
| --- | --- |
| Canal | **`codex app-server`** (JSON-RPC 2.0, um JSON por linha no stdio). É o protocolo da extensão do VS Code e do app desktop. Foram descartados o `codex exec --json` (um processo por turno, sem aprovação interativa) e o `codex-acp` (adaptador de terceiros, fora do app oficial). |
| Credenciais | **Nunca** ler `~/.codex/auth.json`, `.sandbox-secrets/` nem os bancos `~/.codex/*.sqlite`. Cota, conta e conversas vêm só das chamadas do `app-server`. Login e logout usam `codex login` / `codex logout` num console próprio (como `claude_login`). |
| Binário | O Codex vem com o app desktop (MSIX `OpenAI.Codex`) e **não fica no PATH**. Ordem de busca: `codex_binary` no `config.toml` → `codex` no PATH → `~/.codex/.sandbox-bin/codex.exe`. Sem binário, o Codex some da interface (sem erro), e as Configurações explicam como apontar o caminho. |
| Um processo por função | O worker mantém **um** `app-server` de serviço (cota + lista de conversas). Cada chat aberto tem **o seu** `app-server` (como o `agy acp`), encerrado por ociosidade (`idle_minutes`). |
| Conversas na sidebar | Vêm de `thread/list`, não da leitura dos rollouts: os arquivos antigos estão em `.jsonl.zst` e o índice vive em SQLite, e os dois formatos mudam entre versões. |
| Criação de conversa | `thread/start` **só no primeiro envio** (a mesma regra do `session/new` do `agy`), para não deixar conversas vazias no histórico do Codex. |
| Modos de permissão | Os 4 modos canônicos do Prumo viram `approvalPolicy` + `sandbox` (tabela em "Modos"). Não existe um "aceitar edições" exato no Codex; o mapeamento fica documentado e testado. |
| Cor do provider | `ACCENT_CODEX` entra antes em `docs/DESIGN.md` e na maquete (proposta: lilás `#9B87F5`, distinto do laranja do Claude, do azul do Antigravity e do verde de status). **Aprovar antes da etapa 1.** |
| Protocolo experimental | O `app-server` se declara `[experimental]`. Desserialização tolerante (`#[serde(default)]`, variantes desconhecidas viram um `Item::Notice` genérico ou são ignoradas) e fixtures reais por versão. |

## Fatos verificados (03/12/2026, `codex-cli 0.173.0-alpha.4.1`, app desktop 26.1123)

Sondados com chamadas **somente de leitura**, sem abrir conversa nem gastar cota.

- **Binário:** `~/.codex/.sandbox-bin/codex.exe` (0.173) e `~/.codex/plugins/.plugin-appserver/codex.exe` (0.163, mais antigo). O do pacote MSIX (`WindowsApps\OpenAI.Codex_*\app\resources\codex.exe`) não deve ser chamado direto.
- **Esquema:** `codex app-server generate-json-schema --out <pasta>` gera o JSON Schema completo (332 arquivos; `codex_app_server_protocol.v2.schemas.json` tem as 718 definições). É a referência do protocolo; gere numa pasta temporária, fora do repo.
- **Handshake:** `initialize` `{clientInfo: {name, title, version}}` → `{userAgent, codexHome, platformFamily, platformOs}`; depois, a notificação `initialized`. Leva cerca de 0,06 s. Chegam `configWarning` e `remoteControl/status/changed` espontâneos (ignorar).
- **Cota:** `account/rateLimits/read` →
  ```json
  {"rateLimits": {"limitId": "codex", "primary": {"usedPercent": 56, "windowDurationMins": 300, "resetsAt": 1796353430},
   "secondary": {"usedPercent": 9, "windowDurationMins": 10080, "resetsAt": 1796940230},
   "credits": {"hasCredits": false, "unlimited": false, "balance": "0"}, "planType": "plus", "rateLimitReachedType": null},
   "rateLimitsByLimitId": {"codex": {...}}, "rateLimitResetCredits": {...}, "accountId": "..."}
  ```
  A notificação `account/rateLimits/updated` traz o mesmo dado ao vivo durante o chat.
- **Conta:** `account/read` → `{account: {type: "chatgpt", email, planType: "plus", workspaceName} | null, requiresOpenaiAuth}`.
- **Conversas:** `thread/list` `{limit, cursor, sortKey: "updated_at", cwd?, sourceKinds?, archived?}` → `{data: [Thread], nextCursor}` em cerca de 0,07 s. Um `Thread` traz `id`, `cwd`, `name` (título), `preview` (1ª mensagem), `createdAt`/`updatedAt` (Unix s), `model`, `reasoningEffort`, `source` (`vscode`, `cli`, `exec`, `appServer`, `subAgent`...), `status` (`notLoaded`, `idle`, `active`, `systemError`), `ephemeral`, `path` (rollout) e `originator` ("Codex Desktop"). Inclui as conversas do app desktop e da extensão.
- **Histórico:** `thread/read` `{threadId, includeTurns: true}` → `Thread.turns[].items[]`.
- **Chat:** `thread/start` `{cwd, model, approvalPolicy, sandbox, ephemeral?}` → `{thread, model, reasoningEffort, approvalPolicy, sandbox}`; `thread/resume` `{threadId, cwd, model, approvalPolicy, sandbox}`; `turn/start` `{threadId, input: [UserInput], model?, effort?, approvalPolicy?, sandboxPolicy?}`; `turn/interrupt` `{threadId, turnId}`; `turn/steer` (mensagem no meio do turno).
- **`UserInput`:** `text`, `image`, `localImage {path}`, `mention {name, path}`, `skill {name, path}`, além de áudio.
- **Eventos (`ServerNotification`):** `turn/started`, `turn/completed {turn: {status: completed|interrupted|failed, error}}`, `item/started` / `item/completed {item: ThreadItem}`, `item/agentMessage/delta`, `item/reasoning/summaryTextDelta` / `textDelta`, `item/commandExecution/outputDelta`, `item/fileChange/patchUpdated`, `turn/diff/updated`, `turn/plan/updated`, `thread/tokenUsage/updated {tokenUsage: {total, last, modelContextWindow}}`, `thread/name/updated`, `thread/compacted`, `error {error, willRetry}`.
- **`ThreadItem`:** `userMessage`, `agentMessage {text}`, `reasoning {summary, content}`, `commandExecution {command, cwd, aggregatedOutput, exitCode, status, durationMs}`, `fileChange {changes: [{path, kind: add|delete|update, diff}], status}`, `mcpToolCall {server, tool, arguments, result, error}`, `webSearch {query}`, `plan {text}`, `imageView`, `contextCompaction`, `subAgentActivity`, `collabAgentToolCall` e outros.
- **Aprovações (`ServerRequest`, respondidas com o mesmo `id`):**
  - `item/commandExecution/requestApproval {itemId, command, cwd, reason}` → `{decision: "accept" | "acceptForSession" | "decline" | "cancel" | {acceptWithExecpolicyAmendment}}`.
  - `item/fileChange/requestApproval {itemId, reason, grantRoot}` → `{decision: "accept" | "acceptForSession" | "decline" | "cancel"}`; o diff vem do `fileChange` já recebido em `item/started`.
  - Também existem `item/permissions/requestApproval`, `item/tool/requestUserInput` e `mcpServer/elicitation/request`: no começo, recusar com uma mensagem clara.
- **Modelos:** `model/list` → `[{id, displayName, description, supportedReasoningEfforts: [{reasoningEffort, description}], defaultReasoningEffort, inputModalities: ["text", "image"], isDefault, hidden}]`. Hoje: `gpt-6.2-sol` (padrão) e `gpt-6.2-astra`, entre outros; esforços de `low` a `max`, mais `ultra`.
- **Sandbox no Windows:** `windowsSandbox/readiness` e `windowsSandbox/setupStart` existem; `workspace-write` depende do sandbox do Windows estar configurado (o app desktop já o configurou nesta máquina).
- **Terminal:** `codex resume <id>` (no cwd da conversa) retoma no TUI.

## Arquitetura

```text
src/
  model.rs                 Provider::Codex (slug "codex", label "Codex"), Provider::ALL.
  config.rs                codex_binary, codex_permission_mode, codex_model, codex_effort.
  sources/
    codex_bin.rs           Localiza o executável (config → PATH → ~/.codex/.sandbox-bin) e guarda o resultado.
    codex_rpc.rs           Cliente JSON-RPC síncrono do app-server: spawn sem janela (CREATE_NO_WINDOW,
                           sem shell), initialize/initialized, request com timeout, leitura do stdout
                           numa thread, StdinWriter para escrever, canal de notificações e de server requests.
    codex_usage.rs         account/rateLimits/read → ProviderUsage (300 min → Sessão, 10080 → Semanal;
                           um grupo por limitId quando houver mais de um).
    codex_sessions.rs      thread/list paginado → Vec<Thread>; thread/read → Vec<Item>.
    codex_transcript.rs    ThreadItem → Item (resumos PT-BR: "Rodou `cargo test`", "Editou `src/app.rs`").
    account.rs             codex_status (account/read), codex_login/codex_logout (console próprio).
  chat/
    codex_protocol.rs      Tipos serde do protocolo (params, respostas, notificações, ThreadItem).
    codex.rs               CodexBackend: impl ChatBackend.
  worker.rs                Serviço do Codex: um app-server de serviço; lista conversas (com notify em
                           ~/.codex/sessions + releitura a cada 30 s) e lê a cota no intervalo das sondagens.
  ui/                      Seletor de provider, sidebar, cotas, configurações e cor do Codex.
tests/fixtures/codex/      Respostas e capturas reais (com dados pessoais trocados por genéricos).
scripts/codex_captura.py   Captura de uma conversa real para fixtures (gasta cota: só com aval do usuário).
```

### Modos

| Modo do Prumo | `approvalPolicy` | `sandbox` | Efeito |
| --- | --- | --- | --- |
| `plan` (Planejar) | `on-request` | `read-only` | Só lê; qualquer escrita pede aprovação. |
| `default` (Perguntar) | `untrusted` | `workspace-write` | Pede aprovação para comandos fora da lista de confiáveis. |
| `acceptEdits` (Aceitar edições) | `on-request` | `workspace-write` | Edita e roda no projeto sem perguntar; pede para sair do sandbox. |
| `bypassPermissions` (Sem perguntas) | `never` | `danger-full-access` | Sem sandbox e sem aprovações (aviso igual ao dos outros providers). |

A troca de modo com o chat rodando vale a partir do próximo turno (`turn/start` aceita `approvalPolicy` e `sandboxPolicy`). Se `windowsSandbox/readiness` disser que o sandbox não está pronto, os modos com `workspace-write` mostram um aviso e um botão para configurar (`windowsSandbox/setupStart`).

### Aprovações

| Prumo | Comando | Arquivo |
| --- | --- | --- |
| Permitir | `accept` | `accept` |
| Permitir sempre nesta conversa | `acceptForSession` | `acceptForSession` |
| Negar | `decline` | `decline` |

`supports_reason = false` (o protocolo não aceita motivo). O cartão de arquivo mostra o diff do `fileChange` com o mesmo `itemId`.

## Etapas (cada uma é um commit e deixa o repo verde)

0. **Plano.** Este documento, mais a referência no `CLAUDE.md`.
   *`docs: plano da integração com o Codex (v0.8.0)`*

1. **Provider e binário.** `Provider::Codex` e `Provider::ALL`, com os `match` exaustivos atualizados (o Codex responde "sem suporte" onde ainda não há implementação). Entram também `sources/codex_bin.rs` com testes da ordem de busca, `ACCENT_CODEX` em `style.rs` + `DESIGN.md` + maquete, e os campos novos no `config.toml` (teste de ida e volta). O Codex ainda não aparece na UI.
   *`feat: provider Codex e localização do binário`*

2. **Cliente do app-server.** `sources/codex_rpc.rs` + `chat/codex_protocol.rs`: spawn, handshake, `request` com timeout, notificações e server requests. Testes com um app-server falso (um script que ecoa respostas) e com as fixtures de `initialize`/`model/list`. Um teste `#[ignore]` `dados_reais_codex` sobe o app-server real e faz só leituras.
   *`feat: cliente JSON-RPC do codex app-server`*

3. **Cota do Codex no pace.** `codex_usage.rs` + a fixture `tests/fixtures/usage/codex-ratelimits.json` (`accountId` genérico). O worker de cotas passa a sondar os três providers pelo app-server de serviço, e as Cotas e a sidebar mostram o Codex com pace e avisos do Windows. O `dados_reais` passa a incluir a sondagem do Codex.
   *`feat: cota do Codex no pace`*

4. **Conversas na sidebar.** `codex_sessions.rs` com `thread/list` paginado (`sortKey: updated_at`), ignorando `ephemeral` e `source: subAgent*`. O worker de sessões ganha o serviço do Codex (notify em `~/.codex/sessions` + releitura a cada 30 s). As conversas entram no projeto pelo `cwd`, com fixar, arquivar e busca pela `Thread::key` (`codex:<id>`), e "Continuar no terminal" abre `codex resume <id>`.
   *`feat: conversas do Codex na sidebar`*

5. **Transcrição somente leitura.** `codex_transcript.rs`: `thread/read` → `Item` (usuário, assistente, raciocínio, `commandExecution`/`fileChange`/`mcpToolCall`/`webSearch` como `Tool` com diff, compactação e erros como `Notice`), lido numa thread. Para detectar mudança de fora, compara o `updatedAt` (ou o mtime do `path`). Testes com uma fixture de `thread/read` capturada.
   *`feat: transcrição das conversas do Codex`*

6. **Chat básico.** `chat/codex.rs` (`CodexBackend`): `thread/start` no primeiro envio, `thread/resume` nas existentes e `turn/start` com texto e menções (`@arquivo` → `mention`). Faz streaming de `agentMessage` e do raciocínio, monta os itens por `item/completed`, implementa `turn/interrupt`, `TurnDone` e erros, e encerra por ociosidade. O modo começa fixo em `plan` (somente leitura) até a etapa 7. O seletor "Nova conversa" passa a oferecer o Codex.
   *`feat: chat do Codex (envio, streaming e interrupção)`*

7. **Aprovações e modos.** Server requests de comando e de arquivo → `Approval` com diff; respostas conforme a tabela; os demais pedidos são recusados com mensagem. Os 4 modos mapeados, com troca por turno, checagem do `windowsSandbox/readiness` e aviso. Testes do mapeamento e do casamento de ids.
   *`feat: aprovações e modos de permissão do Codex`*

8. **Modelos, esforço, imagens e contexto.** `model/list` alimenta o seletor (favoritos `codex:<id>`, esforços por modelo). As imagens vão como `localImage`, gravadas numa pasta temporária do Prumo pela thread de preparo (nada pesado na UI). `thread/tokenUsage/updated` vira `Context`, e `account/rateLimits/updated` atualiza a cota ao vivo.
   *`feat: modelos, imagens e contexto no chat do Codex`*

9. **Conta.** `account/read` nas Configurações (e-mail, plano), com "Entrar" e "Sair" por `codex login` / `codex logout` num console. O erro de login no chat (`requiresOpenaiAuth`, `account: null` ou erro de auth no turno) vira a mesma mensagem clara do Claude. Aqui entra também o campo "Caminho do codex" nas Configurações.
   *`feat: conta do Codex nas configurações`*

10. **Release.** Versão 0.8.0 em `Cargo.toml`/`Cargo.lock`/`README.md`, mais a tag `v0.8.0`.
    *`chore: versão 0.8.0 (Codex)`*

As etapas 1 a 5 não gastam cota. A partir da 6, os testes manuais seguem a armadilha do projeto descartável (`python scripts/config_teste.py usar`) e usam o modelo mais barato com esforço `low`. As capturas para as fixtures rodam só com o aval do usuário.

## Riscos

- **Protocolo experimental:** nomes e campos podem mudar entre versões do `codex`. Mitigação: serde tolerante, fixtures com a versão anotada, `dados_reais_codex` para checar rápido, e o Codex se desliga sozinho (com aviso) se o `initialize` falhar.
- **Binário que muda de lugar:** o app desktop atualiza o `.sandbox-bin` sozinho. Mitigação: buscar de novo a cada abertura de processo e aceitar o caminho manual.
- **Sandbox do Windows:** sem a configuração, `workspace-write` falha. Mitigação: `windowsSandbox/readiness` antes do primeiro turno e aviso com ação.
- **Conversas do app desktop:** `thread/list` mostra também as conversas abertas no app do Codex; retomar uma delas no Prumo enquanto o app a usa pode gerar conflito de escrita (`thread-writer-locks`). Mitigação: tratar o erro do `thread/resume` com uma mensagem clara ("aberta em outro app").
- **Custo dos testes:** chat real gasta a cota do plano Plus, que é pequena. Mitigação: as etapas 1 a 5 sem cota; depois, o modelo mais barato e capturas curtas.

## Depois

- MCP do Codex (`~/.codex/config.toml [mcp_servers]`, `codex mcp`, `mcpServerStatus/list`) na página de MCPs.
- Comandos `/` e skills do Codex (`skills/list`) no autocomplete.
- `turn/steer` para mandar mensagem com o turno rodando (hoje a mensagem fica na fila, como nos outros providers).
- `review/start` (revisão de código) e `thread/fork` como ações da conversa.
- Arquivar e renomear no próprio Codex (`thread/archive`, `thread/name/set`) em vez de só no Prumo.
- Plano do turno (`turn/plan/updated`) e diff agregado (`turn/diff/updated`) no painel de mudanças.
- Subagentes (`subAgentActivity`, `collabAgentToolCall`) como blocos próprios.
- Camada "Fast" (`serviceTier: priority`) no seletor de modelo.
