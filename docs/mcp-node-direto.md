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

Não verificado: a mesma sobreposição contra um servidor de escopo **user** (`~/.claude.json`) ou
**local**; o teste não mexeu na config real. A etapa 4 precisa repetir o experimento nesses
escopos antes de depender disso (em pasta temporária e com `CLAUDE_CONFIG_DIR`, sem credenciais
copiadas: use um servidor `claude mcp add` de nome descartável e remova ao fim).

Se a sobreposição falhar nesses escopos, a alternativa é desligar o original por sessão e injetar
a cópia com outro nome, ou voltar ao botão "Otimizar" que regrava a config (escopo A).
