# Prumo

ADE minimalista em Rust (`eframe`/`egui`) para Windows. Reúne as conversas do **Claude Code** e do **Antigravity** por projeto, com chat integrado e acompanhamento do ritmo (*pace*) das cotas de 5h e semanais.

Versão atual: **v0.7.0**. Veja [docs/PLANO.md](docs/PLANO.md) para arquitetura e decisões.

## Recursos

- **Sidebar por projeto:** busca (`Ctrl+F`), conversas fixadas, arquivamento, seleção múltipla (`Shift+Click` / `Ctrl+Click`) com exclusão em massa, ordem manual ou por atividade e indicadores de estado ao vivo (rodando, aguardando aprovação, concluído não lido).
- **Chat integrado (Claude e Antigravity):** usa os binários oficiais (`claude` via `stream-json` e `agy acp`), suportando múltiplos chats em paralelo, fila de mensagens, interrupção (`Esc`), aprovações inline com diff colorido, barra de contexto e aviso de alteração externa.
- **Imagens no chat:** cole com `Ctrl+V`, arraste arquivos sobre a conversa ou escolha pelo botão de clipe (PNG, JPEG, GIF e WebP), com miniaturas na transcrição e visualizador em tela cheia.
- **Comandos `/` e skills:** autocomplete dinâmico por provider, combinando comandos nativos, skills locais e a lista ao vivo do processo (incluindo `/artifact`).
- **Menções `@arquivo`:** autocomplete de arquivos do projeto (`git ls-files` com fallback recursivo), com busca fuzzy, destaque no compositor e suporte a caminhos com espaços.
- **Leitor lateral de Markdown (`.md`):** clique em caminhos `.md` citados no chat ou use `/artifact` para abrir no painel lateral com recarga automática e alternância entre visualização estilizada e texto puro.
- **Citar trechos:** arraste o mouse sobre qualquer texto da conversa para citar no compositor com comentário opcional.
- **Seletor unificado de modelo e esforço:** troca rápida de provider (em conversas novas), modelo, nível de esforço e favoritos com atalhos `Ctrl+1..9`.
- **Painel de cotas, ritmo (*pace*) e MCPs:** acessível pela barra de título, mostra janelas de 5h e semanais com o tracinho do ritmo, gasto estimado do Claude, barra de contexto, toggles de servidores MCP por projeto e gerenciador completo (adicionar, editar, colar JSON, copiar entre Claude e Antigravity, testar conexões e autenticar OAuth).

## Instalar

Baixe o `Prumo-win-Setup.exe` (ou o `Prumo-win-Portable.zip`) da [última release](https://github.com/ThiagoS1lva/prumo/releases/latest). O app se atualiza sozinho via Velopack. Na máquina precisam estar instalados e logados o `claude` e/ou o `agy`.

## Rodar a partir do código

Requer Rust (toolchain MSVC) e, na máquina, o `claude` e/ou o `agy` instalados e logados.

```
cargo run --release
```

Os projetos e preferências ficam em `%APPDATA%\prumo\config.toml`. O Prumo nunca lê tokens OAuth: as cotas vêm de `claude -p /usage` e `agy -p /usage --output-format json`, e os chats falam diretamente com `claude` e `agy acp`.

## Documentação

- [docs/PLANO.md](docs/PLANO.md) — visão geral, decisões, arquitetura, fontes de dados e backlog ("Depois").
- [docs/v0.3.md](docs/v0.3.md) — chat do Antigravity via `agy acp`.
- [docs/v0.4.md](docs/v0.4.md) — refinamento visual e evoluções de UI/UX (v0.3.1–v0.3.8).
- [docs/imagens.md](docs/imagens.md) — suporte a imagens no chat (Claude e Antigravity).
- [docs/mcp.md](docs/mcp.md) — gerenciamento completo de servidores MCP (Claude e Antigravity).
