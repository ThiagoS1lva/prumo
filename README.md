# Prumo

ADE minimalista em Rust (`eframe`/`egui`) para Windows. Reúne as conversas do **Claude Code**, **Antigravity**, **Codex** e **OpenCode** por projeto, com chat integrado e acompanhamento do ritmo (*pace*) das cotas de 5h e semanais.

Versão atual: **v0.35.0**. Veja [docs/PLANO.md](docs/PLANO.md) para arquitetura e decisões.

## Recursos

- **Sidebar por projeto:** busca (`Ctrl+F`), conversas fixadas, arquivamento, seleção múltipla (`Shift+Click` / `Ctrl+Click`) com exclusão em massa, ordem manual ou por atividade e indicadores de estado ao vivo (rodando, aguardando aprovação, concluído não lido).
- **Chat integrado (Claude, Antigravity, Codex e OpenCode):** usa os binários oficiais (`claude` via `stream-json`, `agy acp`, `codex app-server` e `opencode acp`), com múltiplos chats em paralelo, fila de mensagens, interrupção (`Esc`), aprovações inline, barra de contexto e aviso de alteração externa.
- **Imagens no chat:** cole com `Ctrl+V`, arraste arquivos sobre a conversa ou escolha pelo botão de clipe (PNG, JPEG, GIF e WebP), com miniaturas na transcrição e visualizador em tela cheia.
- **Comandos `/` e skills:** autocomplete dinâmico por provider, combinando comandos nativos, skills locais e a lista ao vivo do processo (incluindo `/artifact`).
- **Menções `@arquivo`:** autocomplete de arquivos do projeto (`git ls-files` com fallback recursivo), com busca fuzzy, destaque no compositor e suporte a caminhos com espaços.
- **Leitor lateral de arquivos:** clique em caminhos citados no chat (`.md`, `.sql`, `.rs`, `.py`, `.json` e outros) para ler no painel lateral, com recarga automática e botão de copiar. Código abre com cores, números de linha, busca e direto na linha citada (`arquivo.sql:42`); Markdown alterna entre estilizado e texto puro. `/artifact` abre os artefatos da conversa.
- **Worktrees por conversa:** o menu do projeto lista, cria e remove worktrees Git locais. Em Nova conversa, escolha a pasta de trabalho para usar a mesma branch e pasta no Chat, no Terminal e em Alterações. A sidebar separa as conversas por worktree, com alterações, PR, CI e aviso de agentes na mesma pasta, e remove as que já foram mescladas. [Detalhes](docs/worktrees.md)
- **Terminal integrado:** abre uma sessão de PowerShell na pasta de trabalho da conversa ou na pasta do projeto. A sessão continua rodando ao trocar de pasta, abrir outra aba ou recolher o painel direito.
- **Citar trechos:** arraste o mouse sobre qualquer texto da conversa para citar no compositor com comentário opcional.
- **Seletor unificado de modelo e esforço:** troca rápida de provider (em conversas novas), modelo, nível de esforço e favoritos com atalhos `Ctrl+1..9`.
- **Painel de cotas, ritmo (*pace*) e MCPs:** acessível pelo ícone Cotas e contexto no topo direito, mostra janelas de 5h e semanais com o tracinho do ritmo, gasto estimado do Claude, barra de contexto, toggles de servidores MCP por projeto e gerenciador completo de Claude, Antigravity, Codex e OpenCode (adicionar, editar, colar JSON, copiar entre providers, testar conexões e autenticar OAuth).
- **Botão "Conectar" nos MCPs:** testa um servidor pela configuração (local ou HTTP) e mostra se responde, quantas ferramentas tem e, se falhar, o motivo: comando que não existe, erro de rede do `npm`, IPv6 quebrado, pedido de login. Segredos aparecem mascarados, e nada roda sem clique.
- **MCPs compartilhados:** um servidor global instalado em um provider passa a valer nos quatro. A primeira sincronização é revisada e aprovada por você; depois, os novos são copiados sozinhos (dá para desligar), e remoções, edições e conflitos sempre viram perguntas.

## Instalar

Baixe o `Prumo-win-Setup.exe` (ou o `Prumo-win-Portable.zip`) da [última release](https://github.com/ThiagoS1lva/prumo/releases/latest). O Prumo avisa quando há uma nova versão. Abra **Configurações → Sobre o Prumo** para procurar, baixar ou aplicar uma atualização. Instale e faça login no provider que quiser usar (`claude`, `agy`, `codex` ou `opencode`).

## Rodar a partir do código

Requer Rust (toolchain MSVC) e, na máquina, os CLIs dos providers que quiser usar instalados e logados.

```
cargo run --release
```

Os projetos e preferências ficam em `%APPDATA%\prumo\config.toml`. O Prumo nunca lê tokens OAuth: cota, conta e conversas do Codex vêm do `codex app-server`; os chats usam os binários oficiais de cada provider.

## Documentação

- [docs/PLANO.md](docs/PLANO.md) — visão geral, decisões, arquitetura, fontes de dados e backlog ("Depois").
- [docs/v0.3.md](docs/v0.3.md) — chat do Antigravity via `agy acp`.
- [docs/v0.4.md](docs/v0.4.md) — refinamento visual e evoluções de UI/UX (v0.3.1–v0.3.8).
- [docs/imagens.md](docs/imagens.md) — suporte a imagens no chat (Claude e Antigravity).
- [docs/opencode.md](docs/opencode.md) — integração com o OpenCode.
- [docs/mcp.md](docs/mcp.md) — gerenciamento completo de servidores MCP.
- [docs/mcp-sync.md](docs/mcp-sync.md) — MCPs compartilhados entre Claude, Antigravity, Codex e OpenCode.
- [docs/mcp-conectar.md](docs/mcp-conectar.md) — botão "Conectar" e o diagnóstico de falhas dos MCPs.
- [docs/orquestracao.md](docs/orquestracao.md) — Modo Orquestração (em validação, desligado por padrão; matriz real de 16 pares em andamento).

## Contribuir

Veja [CONTRIBUTING.md](CONTRIBUTING.md) ([English](CONTRIBUTING.en.md)), o [Código de Conduta](CODE_OF_CONDUCT.md) e a [política de segurança](SECURITY.md).

## Licença

[MIT](LICENSE).
