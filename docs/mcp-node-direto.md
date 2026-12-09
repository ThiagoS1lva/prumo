# MCP por `node` direto, sem `npx`

Objetivo: reduzir os `node.exe` abertos por sessão do Claude. Cada MCP por `npx` abre dois
(`npx-cli.js` e o servidor); chamando `node <entrypoint>` sobra um. A troca vale **só na sessão**
(`--mcp-config` gerado pelo Prumo), sem regravar `~/.claude.json`, `.mcp.json` nem a config do
Antigravity/Codex.

## Etapas

1. `feat(mcp): resolve entrypoint de MCPs npx para node direto` — `sources/mcp/node_direct.rs`.
2. `feat(processos): mostra a contagem de node.exe no modal` — `ProcessSnapshot::node_count`.
3. Experimento de sobreposição de nomes (abaixo).
4. Injeção por sessão no `ClaudeBackend::send_turn`.
5. Doc final, versão `0.X.0` e a sugestão de versão HTTP/remota.

## Como funciona (etapa 4)

Opção **Configurações › Claude › "MCPs com menos processos"** (`Config::mcp_node_direct`,
desligada por padrão). Ligada, ao subir o processo do Claude de uma conversa o Prumo:

1. descobre a pasta global do npm (`npm root -g`) numa thread em segundo plano (na primeira vez
   leva centenas de ms; enquanto não termina, a sessão segue com o `npx`);
2. lê os MCPs do Claude (`discover_claude_local`) e, para cada stdio `npx -y <pacote>` já instalado
   com `npm i -g`, troca por `node <entrypoint>` (`node_direct::resolve_node_direct`);
3. grava só os trocados em `--mcp-config` (sem `--strict-mcp-config`): o nome repetido substitui o
   original e conectores/plugins seguem valendo. Com MCPs desligados no projeto vale o fluxo
   antigo (lista completa com `--strict-mcp-config`), já com a troca aplicada.

Não troca: servidores do escopo `.mcp.json` (precisam de aprovação do usuário), desligados, ou
cuja versão pedida (`pkg@2`) não bate com a instalada. O que o `npx` buscaria como "última versão"
vira a versão global instalada: atualize com `npm update -g`. A configuração do usuário nunca é
regravada. A opção vale para conversas que sobem o processo depois de ligada.

Medida do ganho: modal de processos, métrica `node.exe` (`ProcessSnapshot::node_count`).

## Medição (09/12/2026)

`scripts/mcp_node_direto_medida.py`: pacote falso `pkg-exemplo` (MCP stdio em Node) instalado num
projeto temporário, `claude -p` com o haiku e `--strict-mcp-config`, contando os descendentes do
`claude` pelo nome do processo (3 rodadas por cenário, servidor `connected` nos dois):

| Cenário | `node.exe` | Outros processos |
|---|---|---|
| `npx.cmd -y pkg-exemplo` | 2 | `cmd.exe`, `conhost.exe` |
| `node <entrypoint>` | 1 | `conhost.exe` |

Cada MCP trocado economiza um `node.exe` **e** o `cmd.exe` do `npx.cmd`. A medição usa a config
montada à mão; a conversão em si (`resolve_node_direct`/`session_servers`) é coberta por testes
unitários, e a rodada pelo app (modal de processos) ainda é manual.

## Depois

- **Versão HTTP/remota:** sugerir, na página de MCPs, a versão remota de um MCP que tem uma (tabela
  curada, ex.: o endpoint HTTP do Supabase), com "Adicionar versão HTTP" e `claude mcp login` para
  o OAuth. MCP por URL não sobe processo local nenhum. Nunca substituir sozinho.
- Botão "Otimizar" que regrava a configuração (escopo A): descartado a favor da troca por sessão.
- Antigravity e Codex: o `agy acp` recebe `mcpServers` no `session/new`, mas não validamos a
  sobreposição por nome lá; o Codex lê o `config.toml`.

## Experimento: `--mcp-config` com nome repetido, sem `--strict-mcp-config` (09/12/2026)

Pergunta: dá para injetar a versão `node` de um servidor sem `--strict-mcp-config` (que derrubaria
conectores do claude.ai e MCPs de plugins) e sem subir o servidor duas vezes?

Método (`scripts/mcp_nome_duplicado.py`, haiku, uma chamada, pasta temporária): o `.mcp.json` do
projeto define `exp-dup` (marcador A) e o `--mcp-config` define o mesmo nome (marcador B). Cada
servidor falso grava uma linha ao subir.

| Cenário | A (`.mcp.json`) | B (`--mcp-config`) | `source` no `init` | Servidores no `init` |
|---|---|---|---|---|
| Com `--mcp-config` | 0x | 1x | `dynamic` | 11 |
| Controle, sem `--mcp-config` | 1x | 0x | `project` | 11 |

Conclusão: com nome repetido o `--mcp-config` **substitui** a definição das outras fontes e sobe
uma vez só; as demais fontes continuam valendo (o total de servidores não muda).

Mesmo teste nos escopos **user** e **local** (`--escopo user|local`): o servidor A vem de
`claude mcp add` num `CLAUDE_CONFIG_DIR` temporário (sem login e sem tocar na config real; a
chamada ao modelo falha por falta de login, mas o `init` e o marcador saem antes).

| Escopo do original | Sem `--mcp-config` (controle) | Com `--mcp-config` |
|---|---|---|
| `user` | A 1x, `source: user` | A 0x, B 1x, `source: dynamic` |
| `local` | A 1x, `source: local` | A 0x, B 1x, `source: dynamic` |

Os três escopos se comportam igual: o `--mcp-config` substitui o original e sobe uma vez só.

Não verificado: servidores de plugins e conectores do claude.ai com nome repetido (não há motivo
para repetir nome com eles); e versões futuras do `claude`, por isso o teste fica no script.
