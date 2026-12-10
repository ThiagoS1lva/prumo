# Hub de MCPs: uma instância por projeto

Objetivo: parar de subir uma cópia de cada MCP stdio por conversa. Sem o hub, cada conversa do
Claude e do Codex abre os próprios processos (um MCP por `npx` são dois `node.exe`); com cinco
conversas abertas no mesmo projeto são cinco cópias de cada servidor. Com o hub, cada MCP sobe
uma vez por projeto e todas as conversas daquele projeto (Claude e Codex juntos) usam essa
instância. A config do usuário nunca é regravada: a troca vale só na sessão.

## Como funciona

Opção **Configurações › Claude › "Compartilhar MCPs entre conversas"** (`Config::mcp_shared`).
Vem ligada para Claude e Codex quando não há uma preferência salva. Vale para conversas que
sobem o processo depois de ligada.

1. O hub (`src/mcp_hub/`) escuta em `127.0.0.1:<porta aleatória>`, com um token aleatório no
   caminho: `http://127.0.0.1:<porta>/<token>/<chave>`. Pedido com `Origin` de página (DNS
   rebinding) leva 403; token errado, 404.
2. A **chave** da instância sai da config do servidor: comando, args, env e pasta do projeto
   (`instance_key`). O nome só entra para deixar a URL legível. MCP novo entra sozinho, sem lista
   de pacotes; o mesmo MCP configurado no Claude e no Codex cai na mesma instância.
3. **Claude:** ao subir o processo da conversa (`ClaudeBackend::send_turn`), cada MCP stdio dos
   escopos usuário/local vira `{"type": "http", "url": ...}` no `--mcp-config` da sessão, pelo
   mesmo caminho do `node` direto (`session_mcp_servers`). Com as duas opções ligadas, o hub sobe
   o servidor já com `node` direto.
4. **Codex:** o `-c` não aceita trocar `command` por `url` (mescla com a config e recusa os dois
   juntos), mas aceita trocar `command` e `args`. O Prumo passa
   `-c mcp_servers.<nome>.command=<prumo.exe>` e `args=["--mcp-bridge", <url>]`
   (`sessions::codex_overrides`): a ponte (`bridge.rs`) é um processo nativo pequeno que repassa
   cada linha JSON-RPC do stdin como POST ao hub. Só entram servidores ligados com nome simples
   (`[A-Za-z0-9_-]`, chave TOML sem aspas).
5. **Instância compartilhada** (`upstream.rs`): o servidor só aceita um `initialize`, então o hub
   faz o dele uma vez e responde o de cada sessão com o resultado guardado. Os pedidos ganham id
   novo (sessões diferentes usam os mesmos ids) e a resposta volta com o id original;
   `notifications/cancelled` é repassado com o id traduzido. Resposta demorada vai em SSE com
   comentário de keepalive a cada 20 s.
6. **Ciclo de vida:** cada conversa segura um `Lease` por MCP; ao fechar, solta. Sem nenhuma
   conversa, o servidor fica de pé por 60 s (conversa reaberta reaproveita) e depois é encerrado
   com `taskkill /T` (árvore `npx.cmd` → `node`). Os processos entram no job do Prumo
   (`process_job::attach`) e morrem com ele.
7. **Falha ao subir:** a sessão que pediu recebe erro JSON-RPC; por 5 minutos as conversas novas
   usam o MCP próprio, como sem o hub.

## Instância própria

MCPs com estado (navegador, terminal, transação aberta) não podem ser divididos: duas conversas
mexeriam na mesma aba. Na página MCP, cada servidor compartilhável tem
**"Instância própria por conversa"** (`Config::mcp_exclusive`); marcado, ele volta a subir uma
cópia por conversa. Não aparece para MCP do escopo de projeto (`.mcp.json`), que o Claude sobe
sozinho.

## Limites conhecidos

- **Antigravity fora:** o `agy` não tem `--mcp-config` nem `-c`. Restaria reescrever a config de
  MCP dele apontando para o hub, mas o hub só existe com o Prumo aberto (o `agy` aberto fora dele
  ficaria sem MCP) e o Prumo não regrava config do usuário.
- **Notificações do servidor são descartadas** (progresso, logs, `list_changed`): não há fluxo
  GET de notificações (o hub responde 405, que o transporte permite).
- **Pedidos do servidor ao cliente** (`roots`, `sampling`, `elicitation`) são recusados; o hub
  não anuncia essas capacidades e responde só `ping`.
- **Por projeto, não global:** a pasta entra na chave porque muitos MCPs dependem dela
  (filesystem, git, `.env`).

## Testes

`src/mcp_hub/tests.rs`, com um MCP falso em memória: várias sessões num processo só e ids iguais
sem colisão, encerramento depois do prazo sem sessões, volta ao MCP próprio quando o servidor não
sobe, SSE/token/origem, chave por config e pasta, expansão de `${VAR}`, os `-c` da ponte do Codex
e o pedido de instância sem esperar o `initialize` de um servidor que ainda está subindo (é
chamado da thread da UI).

## Depois

- **Instância global** para MCPs que não dependem da pasta (wrappers de API remota, docs): um
  processo para todos os projetos. Não dá para detectar sozinho; seria uma marcação do usuário,
  como a "instância própria".
- **Antigravity no hub:** só com um hub que fique de pé sem o Prumo (serviço à parte) ou se o
  `agy` ganhar troca de MCP por sessão.
- **Repassar notificações** do servidor às sessões (fluxo GET em SSE) e os pedidos `roots`.
- **Verificação com os agentes reais** (projeto descartável, `scripts/config_teste.py`): contar os
  `node.exe` com várias conversas abertas e conferir a ponte no build release, em que o
  `prumo.exe` é `windows_subsystem`.
