# Prumo

ADE minimalista em Rust para Windows. Organiza as conversas do Claude Code e do Antigravity por projeto e mostra se você está no ritmo (pace) das suas cotas de 5h e semanais.

Status: v0.1 em construção. O que já funciona: sidebar por projeto, painel de cotas e detalhe da conversa. Instalador e auto-update via Velopack. Veja [docs/PLANO.md](docs/PLANO.md).

## Instalar

Baixe o `Prumo-win-Setup.exe` (ou o `Prumo-win-Portable.zip`) da [última release](https://github.com/ThiagoS1lva/prumo/releases/latest). O app se atualiza sozinho. Na máquina precisam estar instalados e logados o `claude` e/ou o `agy`.

## Rodar a partir do código

Requer Rust (toolchain MSVC) e, na máquina, o `claude` e/ou o `agy` instalados e logados.

```
cargo run --release
```

Os projetos ficam em `%APPDATA%\prumo\config.toml`. O Prumo nunca lê tokens OAuth: as cotas vêm de `claude -p /usage` e `agy -p /usage`.
