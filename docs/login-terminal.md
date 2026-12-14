# Prumo: logins pelos CLIs num terminal embutido

Todo login que o Prumo pede a um CLI (conta e MCP, de todos os providers) passa a rodar numa pseudoconsole oculta, mostrada num modal com a grade do terminal integrado. Complementa [`mcp.md`](mcp.md), [`mcp-conectar.md`](mcp-conectar.md) e [`opencode.md`](opencode.md), com as regras de [`CLAUDE.md`](../CLAUDE.md).

## O problema

Caso real (14/12/2026): o botão **Autenticar** de um MCP HTTP do Claude falha sempre com

> Couldn't complete authentication for "supabase-app": this isn't an interactive terminal. Re-run in one — e.g. `ssh -t` — and paste the redirect URL when prompted.

O `claude` 2.1.337 passou a cancelar o `claude mcp login` quando a entrada não é um terminal. Trecho do binário:

```js
onWaitingForCallback: (l) => { if (!process.stdin.isTTY) { u = !0, s.abort(); return } ... }
```

O Prumo roda o comando por `probe::run_with` (`src/sources/mcp/cli.rs::claude_login`), com a entrada nula e sem console, então o login nunca termina. E antes de abrir o navegador o CLI chama `revokeServerTokens`: **cada tentativa que falha apaga o login que o servidor já tinha.**

A causa de fundo é que cada login usa um jeito diferente de chamar o CLI, e nenhum deles é um terminal de verdade que o Prumo controle:

| Login | Onde | Como roda hoje | Problema |
| --- | --- | --- | --- |
| `claude mcp login <nome>` | `mcp/cli.rs::claude_login` (faixa do chat em `app/mcp_login.rs`, página de MCPs em `ui/mcp_page/state.rs`) | oculto, entrada nula | **quebrado** desde o 2.1.337 |
| `codex mcp login <nome>` | `mcp/codex.rs::login` | oculto, entrada nula | o mesmo pode acontecer a qualquer versão; sem como colar a URL de retorno |
| `claude auth login` | `account.rs::claude_login_for` | `CREATE_NEW_CONSOLE` | janela preta fora do app; o Prumo só vê o código de saída |
| `codex login` / `logout` | `account.rs::codex_cli_action` | `CREATE_NEW_CONSOLE` | idem |
| `agy acp --login` | `agy_accounts.rs::login` | `CREATE_NEW_CONSOLE` | idem |
| `opencode auth login` / `logout`, `opencode acp --login` | `account.rs::opencode_console` | `CREATE_NEW_CONSOLE` | idem; o `logout` tem menu de setas |

## Objetivo

Um clique em entrar/sair de qualquer provider ou MCP abre um modal do Prumo com o CLI rodando numa pseudoconsole. O navegador abre como antes, e o usuário pode responder ao CLI ali mesmo: colar a URL de retorno, escolher no menu, apertar Enter. O resultado é conferido pelo estado do provider, não só pelo código de saída. Nenhuma janela de console aparece.

O Prumo continua sem ler tokens: ele só mostra o terminal e repassa o teclado.

## Decisões

| Tema | Decisão |
| --- | --- |
| Terminal | `portable_pty` + `vt100`, os mesmos do terminal integrado (`terminal/embedded.rs`). `Session` ganha um construtor para um comando qualquer. Dentro da ConPTY a entrada e a saída são TTY, e os netos (MCPs, `taskkill`) herdam a pseudoconsole: não piscam janelas. |
| Tela | Modal com a grade do terminal (cerca de 100×18), título "Entrar em `<nome>`" e **Cancelar**. A grade reaproveita a pintura e o teclado do `ui/terminal_panel.rs`, extraídos para um widget. |
| URL de retorno | Sem campo à parte: o usuário cola no próprio terminal (Ctrl+V, colagem delimitada que já existe). Um botão **Abrir link de novo** aparece quando há uma URL `https://` na tela. |
| Largura | Colunas largas (200) e quebra lógica do `vt100`, para a URL de autorização não sair cortada na detecção. |
| Esc | Vai para o terminal (o CLI usa para cancelar menus). O modal só fecha por **Cancelar** ou ao fim do processo. Consumir a tecla como em `settings_search_box`, para o `egui::Modal` e o compositor não reagirem. |
| Prazo | 5 min, com o tempo restante no rodapé, contados só enquanto o CLI roda (o aviso do Claude e a conferência ficam de fora). No prazo ou no Cancelar, encerra a árvore do CLI (`process_job`), nunca o navegador. |
| Sucesso | Código de saída **e** conferência por provider: `claude mcp list` (o servidor não pode continuar pedindo login), `auth_status` do Codex (já em `codex_login`), `claude auth status --json`, contas do `agy` e do OpenCode. |
| Revogação | Antes do `claude mcp login`, o modal avisa em uma linha que o login atual do servidor é substituído. Testes nunca rodam o `claude mcp login` real. |
| Segredos | A saída fica só na memória do modal. Nada em disco ou log. O erro mostrado é a última linha útil, como hoje em `McpLogins::finish`. |
| Um por vez | Um modal de login aberto por vez; um segundo pedido enquanto há um aberto é ignorado com aviso. |
| Textos | PT-BR e EN em `src/i18n/` (novo `i18n/login.rs`). |
| Visual | Entra primeiro em `docs/DESIGN.md` e na maquete (`docs/design/maquete.html`), com classes prefixadas (`lg-`). Cor do modal: `style::PRUMO`, não a do provider. |

## Etapas (um commit cada, repo verde em todas)

1. **`docs: plano do login pelos CLIs num terminal embutido`**: este arquivo, a armadilha do `claude mcp login` no `CLAUDE.md` e o link na lista de docs.
2. **`feat(terminal): sessão da pseudoconsole roda um comando qualquer`**: `Session::start_command(cwd, program, args, envs, size, ctx, lang)` e o código de saída em `Status::Exited`. Testes: `[Console]::IsInputRedirected` sai `False` dentro da sessão; código de saída 3 chega como 3; `stop` encerra a árvore.
3. **`refactor(ui): grade do terminal vira widget reutilizável`**: `paint`, `input`, `paste` e `encode_key` saem de `ui/terminal_panel.rs` (719 linhas) para `ui/terminal_view.rs`. Sem mudança de comportamento; os testes atuais do painel continuam passando.
4. **`docs(design): modal de login no terminal`**: seção no `DESIGN.md` e o modal na maquete, conferido com screenshot headless do Edge.
5. **`feat(login): modal de login no terminal`**: `app/cli_login.rs` (estado: chave, sessão, prazo, conferência) e `ui/login_modal.rs`. Testes com um CLI falso (script do PowerShell que imprime uma URL, lê uma linha e sai com 0 ou 1): sucesso, falha com motivo, Cancelar, prazo e "um por vez".
6. **`fix(mcp): claude mcp login pelo modal do terminal`**: os dois pontos de chamada (`app/mcp_login.rs` e `ui/mcp_page/state.rs`) passam a usar o modal; `mcp::cli::claude_login` sai. É a correção do bug, que pode virar a `v0.31.3` (ver "Em aberto").
7. **`feat(mcp): codex mcp login pelo modal do terminal`**: mantém a conferência por `auth_status`.
8. **`feat(contas): login do Claude e do Codex pelo modal`**: `claude auth login`, `codex login`/`logout`.
9. **`feat(contas): login do agy e do OpenCode pelo modal`**: `agy acp --login` (com o `configure_acp_env` por conta), `opencode auth login`/`logout` e `opencode acp --login`. O menu de setas do `logout` é testado com o CLI falso. Sai o `CREATE_NEW_CONSOLE` que sobrar.
10. **`test(dados_reais): confere a interface de login dos CLIs`**: teste `#[ignore]` que roda só os `--help` (`claude mcp login`, `claude auth login`, `codex mcp login`, `agy acp`, `opencode auth login`) e confere os argumentos que o Prumo passa. Não abre navegador nem gasta cota. Entra no comando de diagnóstico do `CLAUDE.md`.
11. **`release: Prumo v0.32.0`**: feature nova relevante, versão minor.

## Pronto significa

- Nenhum login do Prumo abre uma janela de console (`scripts/janelas_sonda.py --observar` durante um login de cada provider mostra 0 janelas).
- **Autenticar** num MCP HTTP do Claude abre o navegador e, ao autorizar, o servidor aparece conectado sem reiniciar o app.
- Com o navegador sem conseguir voltar ao `localhost`, colar a URL de retorno no modal conclui o login.
- Cancelar ou estourar o prazo encerra o CLI e deixa a linha em estado de falha com motivo, pronta para tentar de novo.
- Nenhum teste roda um login real.

## Como verificar

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` em cada etapa.
- Testes novos: TTY dentro da sessão (etapa 2), fluxo do modal com CLI falso (5), menu de setas (9).
- `cargo test dados_reais -- --ignored --nocapture` com o teste de interface (10).
- Manual, pelo usuário, no build debug isolado (`PRUMO_DEV_DIR`): um login de MCP do Claude, um do Codex e um de conta de cada provider. O agente não consegue fazer esse passo: o OAuth precisa do navegador e da conta.

## Limites

- Não ler, copiar nem guardar tokens, URLs de retorno ou códigos de autorização.
- Não rodar `claude mcp login`, `codex mcp login` nem logins de conta reais em teste ou diagnóstico.
- Nada bloqueante na thread da UI: a sessão já roda em threads próprias.
- Nenhum `.rs` em `src/` passa de 800 linhas.

## Ajustes de implementação

- O login usa o fechamento da ConPTY para encerrar a árvore ligada ao console (teste com filho). O job global também incluiria um navegador novo e o encerraria ao sair do Prumo. Processos que se desanexam do console ficam de fora.
- Para evitar que o aviso chegue depois da revogação, o MCP do Claude aguarda **Continuar**. Em erros (saída diferente de zero, prazo, conferência negativa), o modal **continua aberto** com a grade e o motivo em vermelho, até o usuário clicar em **Fechar**: a linha do CLI fica apenas na grade. Fora dela mostramos o código ou o motivo da conferência, pois até a última linha pode conter um código ou uma URL de retorno.

- No Codex, a saída zero é obrigatória e a conferência só recusa `auth_status` igual a `not_logged_in`. Exigir um estado autenticado recusava login bom, porque o nome do estado OAuth não tem amostra real (só `bearer_token`, em `sync-codex-list.json`). No Claude vale o mesmo: só recusa se o `claude mcp list` ainda mostrar o servidor pedindo login; servidor desativado ou que caiu por outro motivo depois de entrar conta como login feito.

- O botão Sair da conta Claude também usa o modal e confere a desconexão, como o do Codex.

- O `opencode mcp auth` também usava o console externo. O modal o substitui e verifica o serviço local. Para contas, o OpenCode precisa listar uma integração após entrar ou perder uma conexão após sair. Reautenticação pode manter a mesma contagem. O agy confirma pelo `usage --json` da conta, sem consultar arquivos de credenciais.

## Em aberto

- **Correção rápida antes do plano?** O bug quebra o login de MCP hoje. Dá para lançar uma `v0.31.3` só com o `claude mcp login` num console próprio (`CREATE_NEW_CONSOLE`, como o `claude auth login`) e depois seguir as etapas. Ou adiantar as etapas 2, 5 e 6 e lançar a `v0.31.3` com elas.
- **`--no-browser`**: o `claude mcp login` tem a opção de só imprimir a URL. Pode virar um segundo botão ("Copiar link") para quem usa outro navegador ou perfil.
- **Logins no `agy` sem `SSH_CONNECTION`**: o `agy acp` cai no token em arquivo sob harness de agente. Conferir se a ConPTY herda alguma variável que provoque o mesmo.
