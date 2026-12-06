# Prumo: botão "Conectar" nos MCPs

Cada linha da página de MCPs passa a poder **testar o servidor** e dizer, em português, por que ele não sobe. Complementa [`mcp.md`](mcp.md) e [`mcp-sync.md`](mcp-sync.md), com as regras de [`CLAUDE.md`](../CLAUDE.md).

## O problema

Hoje a única checagem é "Verificar conexões" (`claude mcp list`): só vale para o Claude, tem prazo fixo de 30 s por servidor e responde "tempo esgotado" sem motivo.

Caso real (05/12/2026): três servidores `npx` falhavam porque o IPv6 da máquina não saía para a internet. O Node recebia só o endereço IPv6 do `registry.npmjs.org` e ficava esperando, enquanto o `curl` e o navegador funcionavam.

## Objetivo

Para qualquer servidor, de qualquer provider, um clique responde: **conectou** (com a contagem de ferramentas) ou **o motivo** de não conectar e o que fazer.

O botão não conserta rede nem instala nada além do que o próprio comando do servidor faz.

## Decisões

| Tema | Decisão |
| --- | --- |
| Quem testa | O Prumo, com o comando ou a URL da configuração. Não depende do CLI de cada provider. |
| Quando | Só com clique. Nunca ao abrir a página nem em segundo plano. |
| Prazo | 120 s, com **Cancelar**. O primeiro download do `npx` cabe nele. |
| Local (`stdio`) | Inicia o processo, faz `initialize` e `tools/list`, e encerra a árvore. |
| HTTP | `curl.exe` do Windows com o `initialize`. Headers vão pela entrada padrão (`--config -`), nunca como argumento. Sem dependência nova. |
| `.mcp.json` não aprovado | Sem botão: o comando vem do repositório, e testar seria executá-lo sem a aprovação que o Claude exige. |
| Login (OAuth) | O Prumo não lê tokens, então não testa um servidor autenticado. Diz "pede login" e oferece **Autenticar** (Claude já tem; entra o Codex). |
| Segredos | Valores de `env` e `headers` são trocados por `••••` em qualquer saída mostrada. Nada de saída em disco. |
| Estado | Por linha, só na memória. Não bloqueia os outros botões da página. |
| Configurações | O teste não grava em nenhuma. |

## Resultados possíveis

| Resultado | Como se detecta | O que a linha diz |
| --- | --- | --- |
| Conectado | Resposta ao `initialize` | "Conectado · N ferramentas" |
| Comando não existe | Falha ao iniciar | "`npx` não foi encontrado no PATH" |
| Processo encerrou | Saiu antes de responder | Código de saída e as últimas linhas do erro |
| Sem rede para o npm | `ETIMEDOUT`, `ENOTFOUND` ou `EAI_AGAIN` na saída | "O npm não alcançou o registro" |
| **IPv6 quebrado** | Prazo estourado ou erro de rede, e o endereço responde por IPv4 mas não por IPv6 | "O IPv6 desta máquina não responde; o Node pode ficar esperando por ele" |
| Prazo esgotado | 120 s sem resposta | "Não respondeu em 120 s" e as últimas linhas do erro |
| Pede login | HTTP 401 ou 403 | "Pede login", com **Autenticar** onde houver |
| Não testado | Depende de algo que só o provider resolve (`${VAR}` sem valor, `bearer_token_env_var`) | O motivo |

Para o `npx`, o teste define `npm_config_loglevel=http` só no processo filho, para o erro de rede aparecer na saída em vez de silêncio.

## Limites

- O ambiente do Prumo pode diferir do ambiente do provider (variáveis, pasta de trabalho, PATH). "Conectou no Prumo" não garante o mesmo no provider.
- O `curl` recua para IPv4 sozinho; um servidor HTTP pode passar no teste e falhar num cliente em Node.
- SSE fica como "não testado" nesta versão.
- O Antigravity não tem comando de login de MCP.
- Fechar o Prumo no meio de um teste fecha a entrada do servidor, mas um `npx` ainda baixando pode ficar vivo.

## Arquivos

```text
src/
  sources/
    mcp_probe.rs   Resolve o comando, fala o protocolo, classifica e mascara. Sem UI.
    mcp.rs         Login do Codex.
  ui/
    mcp_page.rs    Botão, estado por linha, resultado e Cancelar.
```

## Etapas

Cada etapa é um commit, com `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passando. Os testes usam um servidor MCP falso local, sem rede e sem as configurações reais.

1. [x] **Maquete.** Botão, estados e resultado na `docs/design/maquete.html` e no `docs/DESIGN.md`. O usuário pediu para seguir as etapas sem parar para aprovar o desenho.
   *`docs: desenha o botão Conectar dos MCPs`*
2. [x] **Teste local.** `mcp_probe.rs`: resolver `npx`/`.cmd` pelo PATH e `PATHEXT`, `initialize` e `tools/list`, prazo, cancelamento e encerramento da árvore. Testes: responde, não responde, encerra cedo, comando inexistente, cancelado.
   *`feat: testa um servidor MCP local`*
3. [x] **Diagnóstico.** Classificar a saída, comparar IPv4 e IPv6 por conexão TCP e mascarar segredos. Testes com saídas reais anonimizadas e com a comparação de rede falsa.
   *`feat: explica por que um MCP não conecta`*
4. [x] **Botão na linha.** "Conectar" com andamento, Cancelar e resultado; sem botão em `.mcp.json` não aprovado. O resultado vale para as linhas com a mesma configuração.
   *`feat: adiciona o botão Conectar aos MCPs`*
5. [x] **HTTP.** Teste pelo `curl.exe`, com servidor falso local, incluindo 401.
   *`feat: testa servidores MCP por HTTP`*
6. [x] **Autenticar no Codex.** `codex mcp login`, que abre o navegador: só com clique, prazo, encerrando apenas o `codex`; sucesso confirmado pelo `auth_status` de `codex mcp list --json`.
   *`feat: autentica MCPs no Codex`*
7. [x] **Docs e versão.** `README.md`, `docs/PLANO.md`, `docs/mcp.md` e a próxima versão minor: v0.12.0, sem tag até o merge na `main`.
   *`docs: documenta o botão Conectar`*

## Pronto significa

- Um servidor local que funciona mostra "Conectado" e as ferramentas, nos três providers.
- Cada linha da tabela de resultados tem um teste que a produz.
- Nenhum segredo aparece na tela, nem na lista de processos no caso HTTP.
- Depois do teste, com qualquer resultado, não sobra processo do servidor.
- Nada é executado sem clique, e nenhuma configuração muda.
- Com o IPv6 quebrado como no caso real, a linha aponta o IPv6.

## Como verificar

1. `cargo test`, com o servidor falso.
2. Teste ignorado por padrão contra um servidor `npx` real, sem chaves.
3. Na interface, só com o projeto descartável (`scripts/config_teste.py`).

## Riscos

| Risco | Mitigação |
| --- | --- |
| Executar comando de repositório não confiável | Sem botão em `.mcp.json` não aprovado. |
| Processos órfãos | `taskkill /T` no prazo, no cancelamento e depois do sucesso. |
| Segredo vazar na saída de erro | Mascarar pelos valores configurados antes de mostrar; teste dedicado. |
| Culpar o IPv6 por engano | Só apontar quando o teste falhou **e** o IPv4 responde e o IPv6 não. |
| Servidor com efeito colateral ao iniciar | O mesmo que acontece numa sessão do provider; só com clique. |

## Depois

- Testar SSE.
- "Testar todos".
- Login de MCP no Antigravity, se o `agy` ganhar o comando.
