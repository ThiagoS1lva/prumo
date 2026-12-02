# Prumo

ADE minimalista em Rust para Windows. Organiza as conversas do Claude Code e do Antigravity por projeto e mostra se você está no ritmo (pace) das suas cotas de 5h e semanais.

Status: v0.1 em construção. O que já funciona: sidebar por projeto, painel de cotas e detalhe da conversa. Falta o instalador. Veja [docs/PLANO.md](docs/PLANO.md).

## Rodar

Requer Rust (toolchain MSVC) e, na máquina, o `claude` e/ou o `agy` instalados e logados.

```
cargo run --release
```

Os projetos ficam em `%APPDATA%\prumo\config.toml`. O Prumo nunca lê tokens OAuth: as cotas vêm de `claude -p /usage` e `agy -p /usage`.
