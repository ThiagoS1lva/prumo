# Prumo: MCPs compartilhados entre os providers

Um MCP global instalado no **Claude Code**, no **Antigravity**, no **Codex** ou no **OpenCode** passa a ficar disponível nos outros, mesmo quando foi instalado fora do Prumo. A base é o gerenciamento descrito em [`mcp.md`](mcp.md) e as regras de [`CLAUDE.md`](../CLAUDE.md).

## Decisões

| Tema | Decisão |
| --- | --- |
| Escopo | Sincronização automática entre as configurações nativas. Sem proxy ou hub: os MCPs continuam funcionando com o Prumo fechado. |
| Quando sincroniza | Com o Prumo aberto: ao iniciar e quando a lista de MCPs de um provider muda. O que mudou com o app fechado é visto na próxima abertura. |
| Primeira sincronização | **Inclui os MCPs que já existem**, mas mostra o que vai fazer e espera a aprovação. Nada é gravado antes disso. |
| MCP novo (depois da primeira) | Replicado automaticamente, com aviso do que foi feito. Dá para desligar no cartão "Sincronização". Exceção: HTTP para o Codex espera um clique, porque pode abrir o navegador. |
| Remoção | **Sempre perguntar.** Opções: remover dos outros, manter nos outros ou restaurar onde foi removido. |
| Edição | Também pergunta antes de aplicar nos outros (mesmo risco da remoção). |
| Conflito | Mesmo nome com configuração diferente nunca é sobrescrito sozinho: o usuário escolhe qual vale, ou mantém as diferentes. |
| Escrita | Pelos CLIs oficiais (`claude mcp`, `agy mcp`, `codex mcp`, `opencode mcp add --global`). A exceção é o OpenCode, que não tem subcomando para trocar ou remover: aí o Prumo edita só o trecho do servidor no `~/.config/opencode/opencode.json(c)` (`sources::jsonc`), com cópia, conferência de conflito e releitura. |
| Provider que entra depois | O OpenCode, ou um agente instalado depois da aprovação, **espera a aprovação dele**: nada é copiado para ele nem a partir dele até o usuário clicar em "Aprovar e copiar" de novo. O `sync.json` guarda os aprovados em `joined`; num histórico de antes do campo, valem os três primeiros. |
| Credenciais | Nunca ler nem copiar tokens OAuth. Cada provider autentica por conta própria. |

## Limites

Ficam de fora da sincronização:

- MCPs locais de um projeto e `.mcp.json`.
- Conectores do claude.ai e MCPs de plugins (não estão em `mcpServers`).
- MCPs internos de um provider, como o `node_repl` do Codex. A lista de ignorados também aceita nomes escolhidos pelo usuário.
- Servidores desativados na origem (aparecem na revisão como "desativado", sem cópia).
- O estado ligado/desligado, global ou por projeto: cada provider mantém o seu.

Exige aprovação do usuário: a primeira sincronização, remoções, edições e a resolução de conflitos.

### O que não dá para copiar

A revisão mostra o motivo, em vez de copiar pela metade.

| Origem | Destino | Motivo |
| --- | --- | --- |
| HTTP com headers | Codex | `codex mcp add` não tem opção de header, só `--bearer-token-env-var`. |
| SSE | Antigravity, Codex | O `agy mcp add` aceita `stdio` e `http`; o Codex só oferece HTTP "streamable". |
| Campos próprios do Codex (`env_vars`, `bearer_token_env_var`) | Claude, Antigravity | Sem equivalente direto. |

Segredos em `env` e `headers` são copiados para a configuração do destino, em texto, como já estão na origem, e passam como argumento do CLI. A revisão marca quais servidores levam segredos (valores mascarados).

## Fatos verificados (05/12/2026, em pastas temporárias)

Repetir com `python scripts/mcp_cli_teste.py` (`--oauth` inclui o teste que pode abrir o navegador). Versões: Claude Code 2.1.337, `agy` 1.5.25, `codex-cli` 0.173.0-alpha.4.1. Fixtures: `tests/fixtures/mcp/sync-*`.

| Comportamento | Claude | Antigravity | Codex |
| --- | --- | --- | --- |
| `add` com nome que já existe | Recusa (código 1) | **Sobrescreve** | **Sobrescreve**, com código 0 |
| `add` sobre servidor desativado | Não se aplica | **Reativa** | **Reativa** |
| `remove` de nome inexistente | Código 1 | Código 1 | **Código 0** |
| `add` de HTTP contata o servidor | Não | Não | **Sim** (procura OAuth) |
| SSE | Aceita | Recusa | Sem opção |
| Isolar a configuração nos testes | `CLAUDE_CONFIG_DIR` | `USERPROFILE` e `HOME` | `CODEX_HOME` |
| Arquivo | `.claude.json` | `.gemini/config/mcp_config.json` | `config.toml`, `[mcp_servers.<nome>]` |

- **`codex mcp add --url` em servidor com OAuth** grava a configuração, registra um cliente no servidor, **abre o navegador e fica bloqueado** esperando o login. Encerrar o processo mantém a configuração gravada.
- **O Codex reescreve o bloco `mcp_servers`** a cada `add`: os campos dos outros servidores ficam, mas os comentários do bloco somem, inteiros viram decimais (`30` vira `30.0`) e tabelas em linha viram subtabelas. Comentários presos a outras chaves sobrevivem.
- No `agy`, o HTTP é gravado como `serverUrl` com `headers`, o desativado como `disabled: true`, e um `add` preserva os campos extras dos outros servidores.
- No Codex, o desativado é `enabled = false`, e `codex mcp list --json` devolve a lista estruturada.

### Consequências

- **HTTP para o Codex nunca é automático.** Só com clique do usuário, avisando que o navegador pode abrir. O processo roda em segundo plano, com prazo.
- **O sucesso de `add` e `remove` é confirmado relendo a configuração**, não pelo código de saída.
- **Cópia de segurança do `config.toml`** antes da primeira escrita de cada sincronização, e aviso na revisão de que comentários do bloco de MCPs se perdem.
- A leitura do Codex aceita os prazos como inteiros ou decimais.

## Desenho

### Comparação em três pontas

O Prumo guarda o último estado sincronizado em `%LOCALAPPDATA%\prumo\mcp\sync.json`: por nome, a impressão digital da configuração e em quais providers ela estava. **Não guarda comando, URL, `env` nem headers.** A impressão digital usa um hash estável entre versões do Rust (não o `DefaultHasher`).

| Situação | Ação |
| --- | --- |
| Nome novo em um provider | Adicionar nos outros (na primeira vez, pedir aprovação) |
| Igual em todos | Só registrar |
| Diferente entre providers, sem histórico | Conflito |
| Um provider mudou desde o histórico | Perguntar se aplica nos outros |
| Sumiu de um provider onde estava | Perguntar o que fazer |
| Nome parecido (`-` e `_`) ou mesmo comando/URL com outro nome | "Possível duplicata": não copiar até o usuário decidir |
| Formato sem suporte no destino | Mostrar o motivo |

### Proteções

- **Falha de leitura não é remoção.** Arquivo ausente, ilegível, pela metade ou CLI não instalado tiram aquele provider do ciclo; nada é proposto a partir dele. Exceção: sem arquivo (ou vazio), um provider instalado e que o histórico nunca viu conta como vazio, para poder receber a primeira cópia.
- **Reler o destino logo antes de cada `add`.** Se o nome apareceu, vira conflito (o `agy` e o Codex sobrescreveriam).
- **Cópia de segurança** antes da primeira escrita em cada provider, em `%LOCALAPPDATA%\prumo\mcp\backup` (as 5 últimas). Do Claude vai só o bloco `mcpServers`: o resto do `~/.claude.json` tem dados da conta. Do OpenCode, cada arquivo global que existe.
- **Atualização aprovada:** no Claude é `remove` + `add-json`, restaurando se o segundo falhar.
- **Falha parcial:** o histórico só registra o que foi confirmado relendo o destino. Cópia pendente não segura o registro do que já existe, para uma remoção virar pergunta em vez de o servidor voltar.
- **Sem laço:** rodar de novo sobre o resultado não gera ação.
- **Fora da thread da UI**, e o `~/.claude.json` muda o tempo todo: comparar só a parte de MCPs, sem adiar a leitura a cada evento (veja a armadilha do `.git/index` no `CLAUDE.md`).

### Arquivos

```text
src/
  sources/
    mcp.rs         Leitura e CLI do Codex, ao lado dos outros dois.
    mcp_sync.rs    Planejador puro (configurações + histórico -> ações) e o histórico.
    mcp_apply.rs   Executa as ações (releitura, cópia de segurança, CLIs) e grava o histórico.
  worker.rs        Observa os três arquivos e executa as ações.
  ui/
    mcp_page.rs    Filtro do Codex, revisão da sincronização e perguntas pendentes.
```

## Etapas

Cada etapa é um commit, com `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passando. As verificações vêm antes do código que elas cobrem.

1. [x] **Verificações dos CLIs.** Script `scripts/mcp_cli_teste.py` que roda os três em pastas temporárias, confere a tabela de fatos, responde aos itens "a verificar" e confirma que as configurações reais não mudaram (hash antes e depois). Fixtures anonimizadas em `tests/fixtures/mcp/`.
   *`test: verifica os CLIs de MCP em pastas isoladas`*
2. [x] **Ler o Codex.** `read_codex_mcp_config` (`config.toml`, só leitura), com os campos próprios em `McpServer::non_portable`. Ainda **fora de `discover_all_local`**: a página trataria "Editar" de um servidor do Codex como gravação no Claude; entra na etapa 4.
   *`feat: lê os MCPs do Codex`*
3. [x] **Gerenciar o Codex.** `codex mcp add/remove`, recusando `add` sobre nome existente; caminho do binário por `codex_bin::find`; sucesso pela releitura; HTTP com prazo de 120 s, porque o `add` bloqueia no OAuth, encerrando só o `codex` (não a árvore, que pode incluir o navegador). Para a etapa 4: passar o `codex_binary` configurado, tratar `CodexAdd::LoginPending` e avisar que editar (remover + adicionar) perde os campos extras. Conferir com `cargo test codex_cli_isolado -- --ignored`.
   *`feat: adiciona e remove MCPs do Codex`*
4. [x] **Codex na página de MCPs.** Codex em `discover_all_local`, filtro, três logos por linha, destino "Todos" e "Copiar para". Edição de servidor do Codex só quando o `codex mcp add` consegue regravar tudo (`edit_block_reason`). No painel de cotas, os do Codex aparecem sem toggle.
   *`feat: mostra o Codex na página de MCPs`*
5. [x] **Planejador.** `mcp_sync.rs`, função pura, com um teste por linha da tabela de situações, mais falha de leitura e idempotência. Fluxo para a etapa 6: `plan` → executar → reler → `plan` e `record`. Quem falha na leitura fica fora da lista (Claude e `agy` ainda precisam de leitura que devolva erro, como a do Codex). As respostas do usuário são `ignore`, `dismiss_duplicate`, `keep_different` e `keep_removal`; `approved` é marcado pelo executor.
   *`feat: planeja a sincronização de MCPs`*
6. [x] **Execução e histórico.** Aplicar ações com releitura, cópia de segurança e `sync.json`; testes com executor falso, incluindo falha parcial. Em `mcp_apply.rs`: `run_automatic`, `approve`, `add_one` e `decide`, sobre a trait `Providers` (`SystemProviders` é a real, com caminhos e ambiente trocáveis). Quem chama carrega e salva o histórico (`load_state`/`save_state`).
   *`feat: aplica a sincronização de MCPs`*
7. [x] **Um caso real.** Um MCP `stdio` de teste, do Claude para os outros dois: copiar, repetir sem mudança, editar e aplicar, remover e propagar. Só seguir se passar.
   - [x] Em pastas isoladas (05/12/2026): `cargo test ponta_a_ponta_isolado -- --ignored --nocapture`.
   - [x] Nas configurações reais (05/12/2026, aprovado pelo usuário): ciclo completo, e os MCPs e o resto do `config.toml` do Codex ficaram iguais aos de antes. Repetir: `PRUMO_MCP_REAL=1` e `cargo test ponta_a_ponta_real -- --ignored --nocapture`.
   *`test: sincroniza um MCP de ponta a ponta`*
8. [x] **Revisão e perguntas na UI.** Primeira sincronização, conflitos, remoções e edições pendentes, e ignorar um nome (e voltar atrás), em `ui/mcp_sync_card.rs`. Abrir a página só relê e anota o histórico; nada é escrito nos providers sem clique. Antes, a maquete (`docs/design/maquete.html`) e o `docs/DESIGN.md`.
   *`feat: revisa a sincronização de MCPs na interface`*
9. [x] **Automático.** Observar os três arquivos no worker e replicar os novos, só depois da primeira sincronização aprovada. HTTP para o Codex vira pendência com botão. O worker `mcp` olha as pastas (e relê a cada 60 s), compara só a parte de MCPs (`mcp_apply::watched`) e divide a trava `write_lock` com as escritas da página.
   *`feat: sincroniza MCPs automaticamente`*
10. [x] **Interruptor, docs e versão.** Dois commits.
    - [x] Ligar e desligar a cópia automática no cartão "Sincronização", depois da primeira aprovação. Desligada, o observador não escreve nos providers, e "Sincronizar agora" continua valendo. A escolha fica no `sync.json`, ligada por padrão, sem refazer a aprovação. Antes, a maquete e o `docs/DESIGN.md`; teste com o provider falso.
      *`feat: permite desligar a sincronização automática de MCPs`*
    - [x] `README.md`, `docs/PLANO.md`, `docs/mcp.md` e versão nova (minor): v0.11.0, sem tag até o merge na `main`.
      *`docs: documenta os MCPs compartilhados`*

## Pronto significa

- Um MCP adicionado em qualquer um dos três aparece nos outros dois, quando o formato permite.
- Rodar a sincronização de novo não muda nada.
- Nada é gravado antes da aprovação da primeira sincronização.
- Remover ou editar em um provider nunca altera os outros sem resposta do usuário.
- Nenhum servidor de mesmo nome e configuração diferente é sobrescrito sem escolha.
- O que não pode ser copiado aparece com o motivo.
- Um arquivo corrompido ou ausente não gera proposta de remoção.

## Como verificar

1. Testes do planejador e do executor (`cargo test`).
2. `python scripts/mcp_cli_teste.py` contra os CLIs reais, isolados.
3. Caso real da etapa 7.
4. Teste da interface só com o projeto descartável (`scripts/config_teste.py`). Ele não isola as configurações dos providers: fazer cópia de segurança das três antes.

## Riscos

| Risco | Mitigação |
| --- | --- |
| Sobrescrita silenciosa no `agy` e no Codex | Releitura antes do `add`; recusar nome existente. |
| Propagar uma remoção que foi só falha de leitura | Provider ilegível sai do ciclo; remoção sempre pergunta. |
| CLI mudar de formato | Script da etapa 1 repetível; leitura tolerante e falha visível. |
| MCP copiado exigir login no destino | Marcar "Precisa autenticar"; o login é de cada provider. |
| Um MCP não funcionar no outro provider | Falha aparece no status; o usuário pode ignorar o nome. |
| Navegador abrindo sozinho (OAuth no Codex) | HTTP para o Codex só com clique. |
| Codex apagar comentários do `config.toml` | Cópia de segurança e aviso na revisão. |
| Mais processos MCP em cada sessão e sondagem | Avisar na primeira sincronização quantos cada provider passará a subir. |

## Depois

- OpenCode como quarto destino na [etapa 8 da integração](opencode.md#etapas).
- Controle de MCPs por projeto no Codex.
- Headers HTTP no Codex, se o CLI ganhar a opção.
- Sincronizar o estado ligado/desligado.
