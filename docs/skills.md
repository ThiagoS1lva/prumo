# Prumo: gerenciador e sincronização de skills

Planejamento para **visualizar, criar, editar, remover, desativar, importar e sincronizar skills** (`*/SKILL.md` e seus arquivos auxiliares) entre **Claude Code**, **Antigravity** e **Codex**, mantendo as skills utilizáveis pelos CLIs mesmo com o Prumo fechado e seguindo as regras de [`CLAUDE.md`](../CLAUDE.md).

## Decisões (Escopo B)

| Tema | Decisão |
| --- | --- |
| Fonte de verdade | **Nativo** em disco nas pastas de skills de cada provider (`*/SKILL.md`). Sem proxy: os CLIs continuam funcionando com o Prumo fechado. |
| Sincronização | Espelha [`mcp-sync.md`](mcp-sync.md): planejador puro (`skills_sync`) + executor com backup (`skills_apply`). Primeira sync, remoções, edições divergentes e conflitos exigem aprovação do usuário. |
| Cópia no Windows | Cópia real da pasta inteira da skill (incluindo scripts/anexos além de `SKILL.md`), sem depender de symlinks (que podem exigir Developer Mode no Windows). |
| Desativação | Move a pasta da skill para `%LOCALAPPDATA%\prumo\skills\disabled\<provider>\<nome>` (reversível sem apagar conteúdo). |
| Ponto de entrada na UI | Nova página **Skills** em Configurações (`SettingsPage::Skills`, grupo *Agentes*, abaixo de *Servidores MCP*), usando cor neutra `style::PRUMO` e strings em PT-BR e EN (`src/i18n/skills.rs`). |
| Built-ins e legado | Skills built-in dos providers e `.claude/commands/*.md` aparecem como **somente leitura**. |
| Concorrência | Sem `tokio`. Leitura, escrita e sincronização rodam em `std::thread`, nunca na thread da UI. |

## Fatos verificados (Etapa 0 — 08/12/2026)

Repetir com `python scripts/skills_cli_teste.py` (0 tokens, pastas temporárias via `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `USERPROFILE`/`HOME`, com checagem de integridade das pastas reais antes e depois).

Versões medidas: Claude Code `2.1.337`, `agy` `1.5.25`, `codex-cli` `0.173.0`.

| Comportamento | Claude | Antigravity | Codex |
| --- | --- | --- | --- |
| Subcomando CLI para skills | Não | Não | Não |
| Pasta global própria | `~/.claude/skills` | `~/.gemini/config/skills` | `~/.codex/skills` |
| Lê `~/.agents/skills` global | **Não** | **Sim** (já usado em `commands.rs`) | **Sim** (ignora `USERPROFILE` falso no Windows; lê o perfil real via API do SO) |
| Pasta de projeto própria | `<cwd>/.claude/skills` | `<cwd>/.gemini/skills` e `<cwd>/.agent/skills` | `<cwd>/.codex/skills` |
| Lê `<cwd>/.agents/skills` | **Não** | Não medido via ACP (harness sem auth) | **Sim** |
| Aceita anexos (`scripts/`) e campos extras no frontmatter | **Sim** | Sim (leitura local `SKILL.md`) | **Sim** |

### Consequências para o desenho

- **Claude não lê `~/.agents/skills`:** sincronizar para o Claude exige copiar para `~/.claude/skills/<nome>/`.
- **Antigravity e Codex leem suas pastas próprias e `~/.agents/skills`:** na descoberta, o Prumo precisa evitar duplicatas quando uma skill existe em `~/.agents/skills` e indicar claramente o caminho de origem.
- **Limpeza no Windows:** `codex app-server` pode segurar o diretório temporário por alguns instantes após encerrado (`WinError 32`); scripts de teste usam `ignore_cleanup_errors=True`.

## Arquitetura

```text
scripts/
  skills_cli_teste.py          Verificação isolada dos CLIs (Etapa 0)

src/
  sources/
    skills/
      mod.rs                   SkillEntry, descoberta RO (global/projeto/builtin), hash de pasta
      crud.rs                  Criar, editar, remover, desativar/reativar e importar pasta (com backup)
      tests.rs                 Testes em pastas temporárias
    skills_sync/
      mod.rs                   Planejador puro (3 providers + sync.json -> ações)
      tests.rs                 Um teste por situação + idempotência
    skills_apply/
      mod.rs                   Executor (releitura prévia, backup, cópia de pasta)
      tests.rs
  i18n/
    skills.rs                  Strings PT-BR e EN
  ui/
    settings/mod.rs            SettingsPage::Skills no grupo "Agentes"
    skills_page/
      mod.rs                   Layout da página + despacho em thread
      state.rs                 Filtros, modal de edição/importação e confirmações
      list.rs                  Lista filtrável com logos e ações inline
      editor.rs                Formulário + TextEdit::multiline + preview + importar pasta/colar
      sync_card.rs             Cartão de sincronização (primeira sync, conflitos, remoções)
```

## Etapas

1. [x] **Etapa 0 — Verificações dos CLIs em pastas isoladas:** `scripts/skills_cli_teste.py` e registro de fatos neste documento.
2. [x] **Etapa 1 — 1 caso representativo (`src/sources/skills/`):** leitura, hash determinístico de pasta inteira e CRUD com backup em `%LOCALAPPDATA%\prumo\skills\backup\` validados em 1 skill com anexo em pasta temporária.
3. [x] **Etapa 2 — Descoberta unificada + autocomplete `/`:** integrar os 3 providers (global, projeto, built-in) e reaproveitar em `src/sources/commands.rs`.
4. [x] **Etapa 3 — Motor de sincronização (`skills_sync` + `skills_apply`):** histórico em `%LOCALAPPDATA%\prumo\skills\sync.json`, matriz completa (nova, igual, conflito, alterada, removida, colisão case-insensitive), backup e testes de idempotência.
5. [x] **Etapa 4 — UI:** `SettingsPage::Skills`, `src/i18n/skills.rs` e `src/ui/skills_page/`.
6. [x] **Etapa 5 — Validação final e "Depois":** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` e atualização de `docs/PLANO.md`.

## Depois

- Teste de disparo ao vivo nos 3 CLIs (Escopo C).
