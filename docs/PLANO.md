# Prumo: plano

> ADE minimalista em Rust, para Windows, que mostra **o ritmo (pace) de uso** das cotas do Claude e do Antigravity e organiza as conversas **por projeto**.
>
> Este plano saiu de uma sessão de perguntas e respostas (grill) em 01/12/2026. O t7code (`D:\Documents\GitHub\t7code`, fork do T3 Code) serviu só de referência.

## 1. Decisões

| Tema | Decisão |
| --- | --- |
| Público | Só o autor, em dois PCs Windows (pessoal e empresa). |
| Instalação | Instalador `.exe` com auto-update (Velopack), publicado nas GitHub Releases. |
| Repositório | Público, `ThiagoS1lva/prumo`. |
| UI | GUI nativa com `eframe`/`egui`. Só tema escuro. Janela sem moldura nativa com barra de título customizada (sem bandeja) que lembra tamanho e posição. |
| Idioma | Strings da UI em PT-BR e EN via `src/i18n/` (`Config::language`, selecionável em Configurações → Geral). Identificadores em inglês; comentários e commits em português. |
| Providers | Só Claude e Antigravity. |
| Relação com o t7code | Só referência. Nada é compartilhado (banco, formato, código). |
| Configuração | Por máquina, em `%APPDATA%\prumo\config.toml`, sem sincronização. |
| Escopo v0.1 | Somente leitura: sidebar por projeto + painel de pace + detalhes da thread com "Continuar no terminal". |
| Escopo v0.2 | Chat do Claude dentro do app, para substituir o terminal no dia a dia (como o T3 Code). Integrado na release v0.3.0; detalhes na seção 10. |
| Escopo v0.3 | Chat do Antigravity via `agy acp` ([`docs/v0.3.md`](v0.3.md)), refinamento de UI/UX ([`docs/v0.4.md`](v0.4.md)), autocomplete `/`, leitor lateral `.md`, Solar Icons, rolagem virtualizada e imagens no chat ([`docs/imagens.md`](imagens.md)). |
| Escopo v0.4 | Integração com Git e GitHub via `git` e `gh`, em [`docs/github.md`](github.md): estado da branch na sidebar (feito), **aba "Alterações"** no painel lateral direito com os arquivos alterados (+/-, letra de estado) e o diff de cada um sem abrir o arquivo (só leitura), card de PR/CI, issues e ponte para o chat. |
| Testar MCPs | Desde a v0.12.0, a página de MCPs tem o botão "Conectar" por linha, com clique e prazo de 120 s ([`mcp-conectar.md`](mcp-conectar.md)). |
| MCPs compartilhados | Desde a v0.11.0, os MCPs globais são sincronizados entre Claude, Antigravity e Codex pelos CLIs oficiais ([`mcp-sync.md`](mcp-sync.md)). |
| Worktrees | O menu do projeto gerencia worktrees locais e cada conversa pode usar uma pasta própria. Veja [`worktrees.md`](worktrees.md). |
| Orquestração (proposta) | [Plano do escopo 3](orquestracao.md) para equipes de agentes, delegação entre providers, revisão, recuperação e entrega. |
| **Credenciais** | **O Prumo nunca lê nem usa tokens OAuth.** Toda informação de cota vem dos binários oficiais (`claude`, `agy`). Os dois fornecedores proíbem usar o token da assinatura em ferramentas de terceiros, sob risco de suspensão da conta. |

## 2. Arquitetura

Um único crate binário (`prumo`), com módulos:

```
src/
  main.rs            inicializa o eframe e o ícone/janela sem bordas nativas
  app.rs             estado da UI (PrumoApp), ações e o loop de desenho
  alerts.rs          notificações do Windows (pace, cota no fim, turno/aprovação)
  config.rs          config.toml (projetos, recolhidos, preferências de chat, favoritos, fixadas/arquivadas/excluídas)
  identity.rs        monograma e cor do projeto (regra do t7code)
  model.rs           Thread, Provider, UsageWindow, UsageGroup, ProviderUsage
  pace.rs            cálculo do ritmo (funções puras, bem testadas)
  projects.rs        agrupa threads por projeto
  terminal.rs        terminal PowerShell integrado e "Abrir pasta"
  time_fmt.rs        "agora" / 26m / 21h / 2d, "reseta em 2d 17h", datas locais
  transcript.rs      carregamento em background e cache das transcrições
  updater.rs         checagem e aplicação de atualizações via Velopack
  worker.rs          threads de sessões (notify + releitura), de cotas (sondagem periódica) do Git (notify em .git + releitura) e dos MCPs (notify nas três configurações + releitura)
  chat/
    mod.rs           constantes de modelos/esforços e exports
    backend.rs       trait ChatBackend comum aos providers
    session.rs       estado de conversa ao vivo (fila, aprovações, contexto, itens)
    process.rs       spawn sem console e StdinWriter em thread dedicada
    protocol.rs      protocolo stream-json do Claude Code
    claude.rs        adaptador ClaudeBackend
    acp_protocol.rs  protocolo JSON-RPC do agy acp
    acp.rs           adaptador AcpBackend (Antigravity)
    attachment.rs    validação, redimensionamento e preparo de imagens em thread
  sources/
    probe.rs             executa o binário oficial sem console e com tempo limite
    claude_sessions.rs   lê ~/.claude/projects/*/*.jsonl -> Thread (cache por mtime/tamanho)
    claude_transcript.rs interpreta JSONL do Claude em árvore de itens (texto, tools, diffs, imagens)
    claude_cost.rs       custo equivalente em API deduplicado por requestId
    claude_get_usage.rs  pede o `get_usage` ao `claude` (stream-json), com as cotas estruturadas
    claude_usage.rs      reserva: roda `claude -p /usage` e interpreta o texto
    agy_sessions.rs      lê ~/.gemini/*/conversation_summaries.db (somente leitura) -> Thread
    agy_transcript.rs    atalho local: lê transcript_full.jsonl / transcript.jsonl do CLI do Antigravity
    agy_usage.rs         roda `agy -p /usage --output-format json` e interpreta o JSON
    commands.rs          descoberta de comandos `/` e skills locais + ao vivo por provider
    git.rs               `git status --porcelain=v2 --branch` -> GitStatus (branch, ↑/↓, alterações)
    mcp.rs               descoberta RO, CRUD via CLI (`claude mcp`/`agy mcp`/`codex mcp`), importador JSON e overrides por projeto
    mcp_sync.rs          planejador puro da sincronização de MCPs e o histórico
    mcp_apply.rs         executa o plano pelos CLIs, com releitura e cópia de segurança
    mcp_probe.rs         testa um servidor MCP (processo local ou `curl` HTTP) e explica a falha
  ui/
    titlebar.rs      barra de título customizada (marca, breadcrumb, controles da janela)
    rail.rs          faixa de ícones (conversas, nova, alterações, GitHub, cotas, configurações)
    side_pane.rs     painel lateral único (Alterações/.md, GitHub ou Cotas)
    sidebar.rs       busca, fixadas, projetos, threads, seleção múltipla e ações em massa
    sidebar_quota.rs bloco de cotas no pé da sidebar e linha de status dos agentes
    usage_panel.rs   pane de cotas + contexto + seção rápida de MCPs
    settings.rs      modal de configurações com navegação e páginas
    mcp_page.rs      página "Servidores MCP" (CRUD, colar JSON, cópia entre providers, OAuth)
    mcp_sync_card.rs cartão "Sincronização" da página de MCPs
    transcript.rs    transcrição virtualizada, citações, aprovações, diffs e bolhas com imagens
    composer.rs      compositor multi-linha com Markdown ao vivo, anexos, fila e popups `/` e `@`
    model_picker.rs  seletor unificado de 3 colunas (favoritos, provider/modelos, esforço)
    md_viewer.rs     leitor lateral de arquivos e `/artifact`; em `md_viewer/`: `links` (menções do chat), `load` (leitura em thread), `code` (linhas e cores) e `find` (busca)
    changes_panel.rs aba "Alterações" no painel da direita (arquivos alterados e diff, só leitura)
    github_panel.rs  card do GitHub na barra superior (PR da branch, checks, review, CI e issues)
    images.rs        ImageCache em thread e visualizador de imagem em tela cheia
    detail.rs        tela vazia / nova conversa e detalhes
    settings.rs      modal de configurações
    widgets.rs       logos, Solar Icons, monograma, linha de thread, barra de cota
    style.rs         tema escuro em 3 camadas, fontes do Windows e helpers de botões
assets/icons/        logos SVG (Claude; Antigravity do lobe-icons, MIT) e Solar Icons (solar/)
scripts/             acp_captura.py para capturas reais anonimizadas do agy acp
```

A geometria da janela (tamanho e posição) fica com a persistência do próprio eframe (`%APPDATA%\Prumo\data\app.ron`), não no `config.toml`.

**Concorrência:** sem `tokio`. Os workers, leitura de transcrições, decodificação/preparo de imagens, diálogos `rfd` e escrita no stdin dos processos rodam em `std::thread` e devolvem resultados por canal (`crossbeam-channel`). A UI chama `ctx.request_repaint()` quando chega dado novo.
- Worker de sessões: observa `~/.claude/projects` com `notify` e relê os bancos do Antigravity a cada 30 s.
- Worker de cota: roda as duas sondagens a cada 5 min (configurável), ao fim de turnos do Antigravity (com throttle de 1 min) ou quando o usuário clica em "Atualizar".

**Crates:** `eframe`/`egui` 0.38 (backend `glow`), `egui_extras` (SVG), `egui_commonmark` (Markdown com `pulldown_cmark` e realce de sintaxe), `image` (PNG/JPEG/GIF/WebP), `base64`, `similar` (diffs), `serde`/`serde_json`, `toml`, `chrono`, `directories`, `rusqlite` (feature `bundled`), `notify`, `crossbeam-channel`, `memchr`, `regex`, `rfd`, `tauri-winrt-notification`, `uuid`, `anyhow`, `velopack` e `winresource` (build). O texto do `/usage` do Claude vem no fuso local da máquina, então não precisa de `chrono-tz`.

## 3. Fontes de dados

### 3.1 Sessões do Claude
- Local: `~/.claude/projects/<cwd-codificado>/<sessionId>.jsonl` (ou `CLAUDE_CONFIG_DIR`).
- Cada linha é um JSON com `type`. Campos úteis observados (Claude Code de dez/2026):
  - `cwd`, `sessionId` e `timestamp` aparecem nos registros `user`/`assistant`.
  - `type: "custom-title"` traz `customTitle`, o título que o Claude gera.
  - `type: "cost-state"` traz `totalCostUSD` acumulado da sessão e `modelUsage` por modelo, calculados pelo próprio Claude Code. Vale o último registro.
  - `message.model` e `message.usage` aparecem nos registros `assistant`.
- Título: o último `customTitle`; sem ele, a primeira mensagem do usuário, truncada.
- Última atividade: o maior `timestamp`, ou o mtime do arquivo como atalho barato.
- Projeto: a thread pertence ao projeto cuja pasta contém o `cwd`, comparando caminhos normalizados e sem diferenciar maiúsculas e minúsculas (Windows).
- Ignorar sessões de subagentes (`isSidechain`) e sessões com `cwd` dentro de `%LOCALAPPDATA%\prumo\sonda`.

### 3.2 Conversas do Antigravity
- Local: `~/.gemini/*/conversation_summaries.db` (SQLite, cobrindo `~/.gemini/antigravity-cli/` do CLI e `~/.gemini/antigravity/` do IDE), aberto com `?mode=ro`. O `agy` escreve nesse banco enquanto roda.
- Tabela `conversation_summaries`. Colunas úteis:
  - `conversation_id`.
  - `title` (pode vir vazio; nesse caso usar `preview`).
  - `last_modified_time`.
  - `workspace_uris`: lista JSON de URIs `file:///d%3A/...` que precisam ser decodificadas.
  - `nesting_depth`: filtrar `> 0`, que são subagentes.
  - `source`: vazio no IDE, `CORTEX_TRAJECTORY_SOURCE_CLI` no CLI.
- O formato não é documentado. Se o schema mudar, a UI mostra "Não foi possível ler as conversas do Antigravity" e o resto continua funcionando.
- `agy conversations list` não mostra a pasta da conversa, então não serve para a sidebar.

### 3.3 Cota do Claude: `get_usage` e, na reserva, `claude -p /usage`
- Fonte principal (v0.28): o pedido de controle `get_usage` do `stream-json`, o mesmo que o Agent SDK usa. O Prumo sobe `claude -p --input-format stream-json --output-format stream-json --verbose --no-session-persistence --strict-mcp-config`, escreve só o pedido e fecha o stdin; o `claude` responde e sai, sem rodar turno (cerca de 1 a 2 s). A resposta traz `rate_limits.five_hour`, `seven_day`, `seven_day_opus`/`sonnet` e `model_scoped` com `utilization` e `resets_at` em ISO 8601, e `behaviors` para a dica. Sem login ou sem assinatura vem `rate_limits: null`. Fixture: `tests/fixtures/usage/claude-get-usage.ndjson` (`scripts/get_usage_captura.py`).
- A API é marcada como experimental: qualquer falha do `get_usage` cai no `/usage` de texto descrito abaixo, que também classifica falta de login e conta de API.
- Comando: `claude -p "/usage" --output-format json --no-session-persistence --strict-mcp-config`, rodado com cwd em `%LOCALAPPDATA%\prumo\sonda`. Sem `--no-session-persistence`, cada sondagem gravaria uma sessão em `~/.claude/projects`; sem `--strict-mcp-config`, subiria os servidores MCP do usuário, que piscavam consoles.
- Custo: 0 turnos e 0 tokens (`num_turns: 0`, `local_command: "usage"`), cerca de 0,4 s.
- O campo `result` é **texto para humanos**. Exemplo em `tests/fixtures/usage/claude-usage.json`:
  ```
  Current session: 10% used · resets Dec 2, 1:10am (America/Sao_Paulo)
  Current week (all models): 32% used · resets Dec 4, 2pm (America/Sao_Paulo)
  ```
- Interpretação: uma regex por linha `^(Current [^:]+): (\d+)% used · resets (.+) \((.+)\)$`.
  - "Current session" vira a janela de Sessão (300 min); "Current week (...)" vira uma janela semanal (10080 min), com o rótulo entre parênteses.
  - A data vem sem ano: usar o ano corrente e, se a data resultante ficar no passado, somar um ano. Aceitar `2pm` e `1:10am`.
- O bloco "What's contributing to your usage?" vai inteiro para o tooltip do painel do Claude.
- Se a interpretação falhar (e o `get_usage` também), o painel mostra "Formato do /usage mudou" com o texto bruto no tooltip.

### 3.4 Cota do Antigravity: `agy usage --json`
- Custo: 0 turnos, 0 tokens, `conversation_id` vazio (não cria conversa).
- JSON estruturado em `command.data.groups[]`. Cada grupo tem `name` e `buckets[]` com:
  - `id`.
  - `window`: `"5h"` ou `"weekly"`.
  - `remaining_fraction` (0..1).
  - `reset_time` em ISO.

  Exemplo em `tests/fixtures/usage/agy-usage.json`.
- Grupos atuais: "Gemini Models" e "Claude and GPT models", cada um com uma janela de 5h e uma semanal.
- `reset_time` em `1970-01-01T00:00:00Z` significa janela ainda não iniciada: mostrar "Não iniciada", sem pace.
- `usedPercent = (1 - remaining_fraction) * 100`.

### 3.5 Gasto estimado (só Claude)
- Custo **equivalente em API** de cada resposta: `message.usage` × preço do modelo (`sources/claude_cost.rs`), deduplicado pelo `requestId` (o Claude Code repete a resposta em várias linhas) e incluindo os subagentes (`<sessão>/subagents/*.jsonl`).
- Preços calibrados pelo `cost-state` do próprio Claude Code, que traz tokens e `costUSD` por modelo; os testes reproduzem amostras reais. Sessões sem `usage` caem no `totalCostUSD` do último `cost-state`.
- Mostrado no detalhe da thread e, por janela (5h/semana), no tooltip das barras do Claude.

## 4. Cálculo do pace

O mesmo do t7code (`packages/shared/src/usageLimits.ts`):

```
duração   = 300 min (sessão) ou 10080 min (semanal)
decorrido = clamp01((duração - (reset - agora)) / duração)
gap       = usado% - decorrido * 100
estado    = "Acima do ritmo" se gap > 5
            "Abaixo do ritmo" se gap < -5
            "No ritmo" caso contrário
tracinho  = posição (1 - decorrido) * 100 na barra de "restante"
```

- Tooltip, no formato: `Semanal: 68% restante` / `Abaixo do ritmo · 39% da janela restante` / `Reseta em 2d 17h · 04/12 14:00`.
- Sem `resetsAt`, ou com a janela não iniciada, o estado de pace não é mostrado.

## 5. UI

### Barra de título customizada
- Janela sem moldura nativa: alternar sidebar, marca do Prumo, breadcrumb `projeto / conversa`, botão de alternar o card de Cotas e controles da janela (minimizar, maximizar, fechar). Arrastar na área livre move a janela e duplo clique maximiza/restaura.

### Sidebar
- Cabeçalho de projeto: monograma (duas letras, cor por hash do nome, regra do `projectIdentity.ts` do t7code), nome, `+` (abre conversa nova no último provider) e seta para recolher.
- Linha de thread: **logo do provider à esquerda**, título truncado com "…", indicador de estado (rodando, aguardando aprovação, concluído não lido) e tempo compacto à direita (`agora`, `26m`, `21h`, `2d`), atualizado a cada minuto.
- Ordem: projetos e threads por última atividade (ou ordem manual). Até 10 threads por projeto, depois "Mostrar mais".
- Menu de contexto do projeto: "Mover para cima/baixo", "Voltar a ordenar por atividade" e "Remover projeto".
- `+` no topo da sidebar abre o seletor de pastas (`rfd`); engrenagem abre o modal de configurações.
- Seleção múltipla com `Shift+Click` / `Ctrl+Click` e exclusão em massa (marca em `deleted` no `config.toml`, sem apagar arquivos do provider).

### Busca, fixar, arquivar e ícone
- Busca no topo da sidebar (`Ctrl+F` foca, `Esc` limpa), sem diferenciar maiúsculas nem acentos.
- Menu da conversa: "Fixar no topo", "Arquivar", "Excluir", "Abrir pasta". As fixadas saem da lista do projeto e vão para a seção "Fixadas", no topo da sidebar (o tooltip mostra o projeto). Fixadas, arquivadas e excluídas ficam no `config.toml` pela chave `provider:id`.
- Ícone do app (prumo de pedreiro) gerado por `assets/make_icon.py`, embutido no `.exe` pelo `build.rs` (`winresource`), na janela e no instalador (`vpk --icon`). Ícones da interface em SVG (Solar Icons em `assets/icons/solar/`).

### Painel de pace, contexto e MCPs
- Card no canto superior direito, aberto/fechado pelo ícone de Cotas na barra de título.
- Um bloco por provider: o Claude tem Sessão + Semanal; o Antigravity tem os grupos Gemini e Claude/GPT, cada um com 5h + Semanal. Na base do mesmo card aparecem a barra de contexto da conversa ativa e a seção **MCP** (toggles por projeto/ao vivo e botão **Gerenciar…** para o modal completo; ver [`docs/mcp.md`](mcp.md)).
- Cada janela: rótulo, barra de "restante" com o tracinho do ritmo, % restante e ícone do estado de pace.
- Botão "Atualizar" e indicação "atualizado há X min".
- Erros visíveis e específicos: "Claude não encontrado no PATH", "Faça login no Claude", "Formato do /usage mudou".

### Avisos do Windows
- Notificação quando uma janela passa para "Acima do ritmo", quando restam 10% ou menos (uma vez por janela até o reset), e quando um turno termina ou pede aprovação com a janela fora de foco. A primeira leitura de cotas depois de abrir o app só serve de referência.
- Liga e desliga no modal de configurações (`notifications` no `config.toml`), onde também há "Testar aviso".
- AppUserModelID `velopack.Prumo` quando instalado; fora da instalação, o do PowerShell.

### Painel principal (conversa e leitor de arquivos)
- Cabeçalho compacto com título e ações de fixar e arquivar. O painel direito tem uma aba Terminal com uma sessão de PowerShell por projeto. Encerrar uma sessão pela aba ou fechar o Prumo com terminais abertos pede confirmação.
- Transcrição com rolagem virtualizada fluida (`TranscriptLayout` + cache de Markdown), seleção de texto com **Copiar** e **Citar** no menu de botão direito, ferramentas e raciocínio recolhíveis, e aprovações inline.
- Compositor com destaque de Markdown ao vivo, seletor unificado de provider/modelo/esforço/favoritos (`Ctrl+1..9`), autocomplete dinâmico de comandos `/` e skills (incluindo `/artifact`), menções de arquivos com `@caminho`, anexar imagens (`Ctrl+V`, arrastar e soltar, botão de clipe) e fila de mensagens.
- **Leitor lateral de Markdown (`.md`):** abre à direita ao clicar em caminhos `.md` no chat ou via `/artifact`, com abas recentes, recarga automática se o arquivo mudar e alternância Estilizado/Puro. Fecha automaticamente ao trocar de conversa.
- **Leitor de código:** o mesmo painel abre SQL e outros arquivos de texto citados no chat, só para leitura, com cores (`syntect`, o mesmo dos blocos de código), números de linha, busca e copiar. `arquivo.sql:42` e `#L42` abrem na linha. A leitura roda em thread, aceita UTF-8, UTF-16 e Windows-1252 e mostra no máximo os primeiros 2 MB, com aviso. HTML continua abrindo no navegador. Arquivos de credenciais (`.env`, `auth.json`, `*_token.json`) e caminhos de rede não viram link.

## 6. Distribuição

- **Velopack:** instalador `.exe` por usuário (sem admin), atalho no menu Iniciar e `Prumo-win-Portable.zip`. O app checa as Releases ao abrir, a cada 6 h e pelo botão "Procurar atualizações" em Sobre. A engrenagem indica uma nova versão. O usuário escolhe quando baixar e quando reiniciar para aplicar.
- **GitHub Actions:**
  - `ci.yml`: `cargo fmt --check`, `cargo clippy -D warnings` e `cargo test` em `windows-latest`, a cada push.
  - `release.yml`: a cada tag `v*` (igual à versão do `Cargo.toml`), `cargo test`, `cargo build --release`, `vpk download` (para gerar o delta), `vpk pack` e `vpk upload github --publish`.
- **Executável sem dependências:** CRT estático (`+crt-static`) e SQLite embutido (`rusqlite` com `bundled`). A máquina de destino só precisa ter o `claude` e o `agy` instalados e logados.
- **Assinatura de código:** fora do escopo da v0.1. O SmartScreen avisa na primeira instalação. Se a TI da empresa bloquear executáveis não assinados, as alternativas estão em "Depois".

## 7. Fases e tarefas (v0.1)

### Fase 0: ambiente
- [x] Instalar o Rust (`winget install Rustlang.Rustup`, toolchain `stable-x86_64-pc-windows-msvc`) e o Visual Studio Build Tools (workload C++).
- [x] `cargo init`, `.gitignore`, `rustfmt.toml`, CI básico.
- [x] `.cargo/config.toml` com `rustflags = ["-C", "target-feature=+crt-static"]` para `x86_64-pc-windows-msvc`: o runtime do C vai dentro do `.exe`, que deixa de depender do `vcruntime140.dll` (Visual C++ Redistributable) na máquina.
- [x] **Teste de bloqueio no PC do trabalho:** teste do executável sem assinatura concluído, conforme confirmado pelo usuário.

### Fase 1: esqueleto
- [x] Janela eframe com tema escuro, layout sidebar + painel principal, geometria persistida.
- [x] `config.rs` com leitura e gravação do `config.toml`.

### Fase 2: fontes de sessões
- [x] `claude_sessions.rs` com testes sobre JSONL de exemplo.
- [x] `agy_sessions.rs` com testes sobre um banco SQLite montado no teste.
- [x] Associação thread → projeto (normalização de caminhos no Windows) e sugestões.
- [x] Worker com `notify` + releitura periódica.

### Fase 3: sidebar
- [x] Monograma, linha de thread com logos SVG, tempo compacto.
- [x] Recolher, "Mostrar mais", adicionar e remover projeto, sugestões.

### Fase 4: pace
- [x] `pace.rs` com testes da fórmula, incluindo limites e janela não iniciada.
- [x] `agy_usage.rs` com teste sobre `agy-usage.json`.
- [x] `claude_usage.rs` com testes sobre `claude-usage.json` e variações (`2pm`, `1:10am`, virada de ano).
- [x] Worker de sondagem a cada 5 min + "Atualizar".
- [x] `usage_panel.rs` com barras, tracinho, tooltip e erros.

### Fase 5: detalhe da thread
- [x] Painel de detalhes + gasto estimado (do `cost-state`).
- [x] "Continuar no terminal" (falta testar à mão com o `agy --resume` em conversas do IDE).

### Fase 6: distribuição
- [x] Integração com o Velopack (checagem de update ao abrir), testada com a versão portátil gerada localmente.
- [x] `release.yml`.
- [x] Primeira tag `v0.1.0` publicada (01/12/2026). Falta instalar nos dois PCs.

## 8. Riscos

| Risco | Mitigação |
| --- | --- |
| O texto do `claude -p /usage` muda | Fonte principal estruturada (`get_usage`), testes com fixtures reais, erro visível com o texto bruto. |
| O schema do `conversation_summaries.db` muda | Erro isolado na fonte do Antigravity; o resto do app segue funcionando. |
| O formato dos JSONL do Claude muda | Ler só campos estáveis (`cwd`, `sessionId`, `timestamp`) e tratar o resto como opcional. |
| Rodar `/usage` por um shell que converte o argumento | Sempre usar `std::process::Command` com o argumento literal, nunca via shell (veja `CLAUDE.md`). |
| SmartScreen avisa ao abrir o instalador | Aceito no uso pessoal: "Mais informações → Executar assim mesmo", ou `Unblock-File` no PowerShell. |
| AppLocker, WDAC ou antivírus corporativo bloqueiam executáveis não assinados em `%LOCALAPPDATA%` | Teste de bloqueio na fase 0. Se bloquear: pedir liberação à TI ou assinar o executável (ver "Depois"). |
| PC sem o Visual C++ Redistributable | CRT estático (`+crt-static`). |

### Próxima versão proposta · v0.30.0

[OpenCode como quarto provider](opencode.md). Etapas 0 a 9 implementadas sobre a v0.29.0. O app lê os dois formatos de histórico, conversa via ACP com escolha de modelo, esforço e agente, mostra a conta e os padrões nas Configurações, exibe a cota oficial ou o gasto estimado, gerencia os MCPs e responde às perguntas em formulário do OpenCode. A próxima etapa é o release da v0.30.0.

## 9. Depois

Itens conscientemente deixados de fora (conferidos contra o código em 12/12/2026, na v0.27.2). Mantenha esta lista atualizada.

- **Leitor de código (21/12/2026):** central de SQL (lista de migrations, resumo do que cada uma altera e aviso em `DROP` ou `DELETE` sem `WHERE`); achar no projeto um arquivo citado só pelo nome; busca também no Markdown; sintaxe própria de TypeScript e TOML (hoje usam a de JavaScript e a de `.properties`).

- **[Modo Orquestração](orquestracao.md) (proposta de 14/12/2026):** implementar e homologar a matriz de 16 pares. O plano cobre PR e CI da entrega de integração. Ficam para depois o funcionamento com o app fechado, a sincronização entre máquinas e a automação de merge, fechamento de issues e releases.
- **Orquestração (16/12/2026).** Validar com providers reais o [pool de worktrees](orquestracao.md#reutilização-de-worktrees-16122026), incluindo a retomada após encerrar o aplicativo, o espaço ocupado por arquivos ignorados e o tempo de preparação num projeto grande. Repetir o ensaio E2E de 15/12 com os ajustes de aprovações, tentativas por tarefa, títulos, largura do editor, busca na worktree, métrica de primeira revisão e clique no nome do projeto. Incluir uma delegação com escopo de escrita e uma revisão real da candidata conforme o [fluxo de entrega](orquestracao.md).
- **Orquestração: achados do E2E de 16/12/2026, corrigidos no mesmo dia** (Codex como raiz, executor e revisão; projeto descartável). Corrigidos e conferidos de novo no app: reciclagem da worktree (o hub encerra os MCPs da pasta antes de `git worktree move/remove`), revisão independente (modo só leitura sem aprovações no Codex), reabertura com executores em worktrees, conversa da revisora agrupada na execução, comandos e caminhos sem escapes nem `\\?\` e tokens por turno do Codex. O histórico da raiz ao reabrir sem a conversa aberta foi corrigido, coberto por teste e conferido no app. Falta:
  - Revisão independente com o Claude como revisor: desde 16/12 ela abre em Acesso total (como os executores), mas ainda não foi ensaiada com o provider real.
  - Tokens das tentativas só são medidos no Codex; Claude, Antigravity e OpenCode seguem sem a contagem por turno, e a primeira tentativa de uma conversa retomada fica sem medida.
- **Worktrees:** separação por worktree na sidebar, PR e CI por worktree e limpeza após o merge estão na v0.35.0, com a conferência em dados reais pendente: [central de worktrees](sidebar-worktrees.md). Continuam adiados a recuperação assistida de pastas movidas, os avisos do Windows para o CI de worktrees que não estão abertas, o painel do GitHub completo por worktree e a detecção de agentes fora do Prumo.
- **Imagens antigas do Antigravity, o que ficou fora (feito em 06/12/2026):** só as imagens das mensagens do usuário (PNG/JPEG) são recuperadas, casando por ordem com os passos `step_type = 14`; se as contagens divergirem, nada é anexado. As imagens de ferramentas (`step_type = 132`) e o conteúdo WebP não entram. O formato do banco é privado: se uma versão do `agy` mudar, o histórico volta só com o texto.
- **Edição de imagem antes de enviar** (recortar). Outros arquivos (PDF, texto, planilhas etc.) já anexam por caminho; o que ficou fora é enviar o conteúdo nativamente (bloco `document` do Claude, `resource` do ACP, `localFile` do Codex) e pastas inteiras. Colar arquivo copiado no Explorer (`CF_HDROP`) já funciona para imagens (`composer/clipboard_files.rs`: o egui descarta o Ctrl+V sem texto nem imagem, então o atalho é detectado por `GetAsyncKeyState` e a lista vem do `arboard`); falta o teste manual.
- **Testes manuais de imagens na UI:** conferir pendências em [`docs/imagens.md`](imagens.md) (Ferramenta de Captura, Explorer, "Copiar imagem" do navegador).
- **Skill no meio da mensagem (sondado em 06/12/2026):** o menu `/` abre em qualquer palavra e, ali, oferece só skills. Sondagem com uma skill descartável e o texto enviado sem reescrita: o `claude` (haiku, `-p`) invocou a skill via ferramenta `Skill` em `por favor use /skill agora` e em `Oi, tudo bem? /skill` (2 de 2), enquanto no começo da mensagem o CLI expande o comando direto; o `codex exec` carregou a skill com `por favor use $skill agora`. Nos dois a invocação no meio é decisão do modelo, não do CLI, então não é garantida. O `agy` não foi sondado (decisão de 06/12/2026: tratar como só no começo); no Antigravity o menu e o destaque de `/` ficam restritos ao começo da mensagem. Se um dia testar com `agy -p` numa pasta temporária com `.agent/skills/`, libere o meio do texto em `matches_for` (`slash_menu.rs`) e o `anywhere` de `SlashLinks` (`slash_links.rs`, que decide o destaque).
- **Sondagem do `agy` sem MCP:** `agy -p /usage` (e o subcomando `agy usage --json`, que dá o mesmo JSON) sobe todos os servidores MCP do usuário a cada sondagem. Eles ganham consoles que piscavam a cada 5 min (em teste: a sondagem roda numa desktop invisível, `sources::hidden_desktop`), mas continuam gastando processos e tempo. O `--settings` não tem chave para desligar MCP (`mcpEnabled`, `allowMcpServers`, `allowedMcpServers` e `mcpServers` dão "unknown setting"; testado em 04/12/2026). Retomar se uma versão nova do `agy` trouxer algo como o `--strict-mcp-config` do Claude.
- **Modelos lidos dos CLIs (21/12/2026), o que ficou fora:** o seletor usa os modelos que o `claude` (`initialize`) e o `agy models` anunciam (`sources/cli_models.rs`), sondados ao abrir o app e pelo botão "Atualizar" da linha "Modelos disponíveis" nas Configurações de cada provider. Ficam de fora: sondar sozinho quando o CLI se atualiza com o app aberto; a lista das contas extras do Antigravity (vale a da conta padrão); os esforços por modelo que o `claude` anuncia (`supportedEffortLevels`; o Haiku 4.5 não tem esforço, e o seletor ainda mostra a lista fixa); e o preço do Gemini Helium em `agy_cost.rs` (sem tarifa pública conferida, o gasto dele não aparece no Uso).
- **Atualizar CLI (21/12/2026), o que não foi conferido:** o botão roda `claude update`, `agy update`, `codex update` e `opencode upgrade` no modal de terminal, mas nenhuma atualização real foi feita nos testes. Conferir numa máquina com versão antiga: (1) o `codex update` quando o binário é a cópia do app desktop (`~/.codex/.sandbox-bin`), que o app gerencia; (2) a troca do executável com processos do mesmo CLI abertos (o `app-server` do Codex, conversas do `claude` e do `agy acp`), que no Windows pode falhar por arquivo em uso; (3) o `opencode upgrade` instalado pelo npm (pode pedir `--method`).
- **Assinatura de código**, só se o teste de bloqueio da fase 0 falhar: SignPath Foundation (gratuito para open source, sujeito a aprovação), Azure Trusted Signing (pago, conferir se atende pessoa física no Brasil) ou pedir liberação à TI.
- **Tema claro.**
- **Codex:** seguem na seção "Depois" de [`codex.md`](codex.md): `/plan` com modo de colaboração, `turn/steer`, `thread/fork` e outros escopos de `/review`, arquivar e renomear no próprio Codex, status ao vivo dos MCPs (`mcpServerStatus/list`), plano e diff do turno no painel de mudanças, camada "Fast" (`serviceTier`) e subagentes como blocos próprios na transcrição (já aparecem como tarefas em background). A v0.9.0 adicionou comandos `/` e skills, incluindo `/compact` e `/review` das alterações locais.
- **Botão "Conectar" nos MCPs:** o que ficou fora (SSE, "testar todos", login de MCP no Antigravity) está na seção "Depois" de [`mcp-conectar.md`](mcp-conectar.md).
- **Testes do OpenCode** — complementar os dados simulados com capturas reais anonimizadas após autorização.
- **OpenCode após a v0.30.0** — [pendências](opencode.md#depois), incluindo hub, fork e retomada sem replay.
- **MCPs compartilhados:** o que ficou fora de [`mcp-sync.md`](mcp-sync.md) está na seção "Depois" de lá (controle por projeto no Codex, headers HTTP no Codex e estado ligado/desligado).
- **MCP por `node` direto** ([`mcp-node-direto.md`](mcp-node-direto.md), v0.25.0): a troca por sessão vale só para o Claude. Ficaram para depois a sugestão de versão HTTP/remota (MCP por URL não sobe processo local), o `agy acp` e o Codex (sobreposição por nome não validada) e a conferência pelo app aberto (modal de processos) além da medição por script.
- **Uso de tokens** ([`tokens.md`](tokens.md)): o índice em disco só entra se a leitura pesar com meses de histórico. (Abrir a conversa ao clicar no ranking e sobrepor o período anterior ao gráfico entraram em 12/12/2026; só abrem as conversas que estão na sidebar, e a sobreposição só aparece quando o histórico cobre o período anterior.)
- **Hub de MCPs** ([`mcp-hub.md`](mcp-hub.md)): uma instância por projeto (ou global, por marcação do usuário) para Claude e Codex, validado com agentes reais em 12/12/2026. Ficaram para depois o Antigravity (sem troca de MCP por sessão no `agy`; exigiria um hub de pé sem o Prumo) e o repasse de notificações e pedidos `roots`/`sampling` do servidor.
- **Perguntas e pedidos do agente (feito em 06/12/2026, o que ficou fora):**
  - **Pergunta pendente depois que o processo morre (feito em 06/12/2026, o que ficou fora):** `chat/pending.rs` guarda o cartão de pergunta ou plano do Claude e o devolve ao reabrir a conversa, com a resposta enviada como mensagem normal (`--resume`). Fica de fora: só vale para o Claude (no Codex e no Antigravity o pedido é uma requisição JSON-RPC que morre com o processo); permissões de comando não são restauradas; o cartão só volta quando a conversa é aberta (a sidebar não avisa antes); o cartão é descartado se a conversa andou mais de 10 s depois dele.
  - **Verificação com os agentes reais:** o Claude foi conferido com capturas reais (`tests/fixtures/stream/pergunta*.ndjson`, `plano*.ndjson`). Para o Codex há `scripts/codex_captura.py` (`comando`, `comando-negado`, `edicao`, `pergunta`; a saída vai para `%LOCALAPPDATA%\prumo\codex-captura`, e vira fixture em `tests/fixtures/codex/` depois de anonimizada); o handshake e a listagem de modelos foram validados, e os turnos de `comando`, `comando-negado`, `edicao` e `pergunta` foram capturados em 06/12/2026 (0.173, `gpt-6-luna`; fixture `tests/fixtures/codex/pedidos.ndjson`: o `edicao` veio como `commandExecution`, não `fileChange`). As permissões extras (`item/permissions`), o `item/fileChange/requestApproval` e a elicitação de MCP do Codex seguem o schema do `codex app-server generate-json-schema` (0.173), sem captura de um turno de verdade (o `requestUserInput` é experimental e o Prumo não usa o modo de colaboração `plan`). As opções próprias do ACP foram testadas só com pedidos sintéticos, e a recusa de um `requestUserInput` manda `answers` vazios sem confirmação de como o Codex trata isso.
  - **Elicitação de MCP no Claude e no Antigravity:** só o Codex manda o pedido hoje pelo protocolo que o Prumo fala. Se o `stream-json` ou o ACP trouxerem um pedido equivalente, reaproveitar `chat/form.rs` e o cartão de formulário.
- **Extras de configuração vistos na maquete da v0.5** ([`DESIGN.md`](DESIGN.md), seção 10): "Ligar o GitHub em todos os projetos" já é coberto pelo interruptor geral (`github_enabled`), que vale para todo projeto sem escolha própria; falta só desfazer as escolhas por projeto de uma vez. ("Excluir conversas arquivadas" entrou em Geral em 12/12/2026.)
- **Sidebar compacta (v0.22.0), o que ficou fora:** animação ao esconder e mostrar a sidebar (só a troca aberta/compacta é animada); arrastar conversas a partir do popover compacto para os painéis; conversas fixadas como blocos próprios na coluna compacta; e busca na coluna compacta. O plano está em [`sidebar-compacta.md`](sidebar-compacta.md).
- **Gerenciador de skills ([`skills.md`](skills.md)):** implementado com CRUD, sincronização entre providers, watcher `notify` em tempo real, edição de `.claude/commands/*.md` legado, importação via URL Git, overrides por projeto (`skills_disabled`) e maquete em `docs/design/maquete.html`. Fica de fora apenas o teste de disparo ao vivo nos 3 CLIs (Escopo C).

## 10. v0.2: chat do Claude

Decidido no grill de 01/12/2026. O chat substitui o terminal no dia a dia; "Continuar no terminal" fica como saída.

### Princípios
- As conversas do Prumo são **sessões normais do Claude Code** (`~/.claude/projects/...`): aparecem na sidebar sozinhas e são retomáveis nos dois sentidos (`claude --resume` no terminal, ou abrir no Prumo uma conversa do terminal).
- Protocolo: `claude --input-format stream-json --output-format stream-json`, com aprovações pelo pedido de controle `can_use_tool` (`--permission-prompt-tool stdio`, o mesmo que o Agent SDK usa). Nada de token nem de SDK.
- Antigravity fica na v0.3; a arquitetura já nasce preparada para mais de um provider.

### v0.2.0: transcrição somente leitura
- Clicar numa conversa do Claude mostra a **transcrição** lida do JSONL; os detalhes de hoje viram um cabeçalho compacto (com "Continuar no terminal", fixar e arquivar). O Antigravity continua com a tela de detalhes.
- Respostas em markdown com blocos de código destacados.
- Ferramentas como linhas recolhidas ("Leu `src/app.rs`", "Rodou `cargo test`"); expandidas mostram a saída e, nas edições, o diff colorido. Raciocínio (thinking) e subagentes também recolhidos.
- Ocultar o raciocínio é opção do usuário ("Mostrar o raciocínio", `show_thinking`).
- Respostas do modelo num tom mais claro que o resto da interface.
- **Modal de configurações** já nesta versão (engrenagem desenhada na sidebar), com o que existe hoje: mostrar o raciocínio, intervalo das cotas (5, 10, 15 ou 30 min, aplicado na hora) e avisos do Windows. A v0.2.1 acrescenta as opções do chat.
- Atualizar as actions do GitHub (`checkout`, `setup-dotnet`) para versões fora do Node 20.
- Serve de primeiro teste real do auto-update a partir da v0.1.0.

### v0.2.1: chat
- **Compositor** embaixo, várias linhas: Enter envia, Shift+Enter quebra a linha. Durante um turno, Enviar vira **Parar**; Esc também interrompe.
- Seletores de **modelo** ("Padrão do Claude Code", `opus`, `sonnet`, `haiku`, `fable`) e **esforço** ("Padrão", `low`, `medium`, `high`, `xhigh`, `max`). Padrão = não passar a flag, respeitando o `settings.json` do Claude Code.
- **Modos de permissão:** Supervisionado, Aceitar edições, Plano e Acesso total. Padrão **Acesso total**; conversa nova começa no último modo usado.
- **Cartão de aprovação** na transcrição: comando ou diff, com Permitir, Permitir sempre nesta conversa e Negar (motivo opcional).
- **Fila:** mensagem enviada durante um turno fica "na fila" e vai quando o turno acabar; dá para cancelar.
- **Barra de contexto** ao lado do compositor (pelo `usage` do último turno), âmbar a partir de 50% e vermelho a partir de 80% (v0.16), tokens no tooltip.
- **Rate limit ao vivo:** os eventos do `stream-json` atualizam o painel de cotas do Claude na hora; a sonda de 5 min continua para quando nada estiver rodando.
- **Vários chats em paralelo.** Estado na linha da sidebar: spinner rodando, âmbar esperando aprovação, ponto **azul** terminou e não foi visto.
- **Toast** quando um turno termina ou pede aprovação, só com a janela fora de foco (mesma chave "Avisos do Windows").
- **Processos:** um `claude` vivo por conversa aberta. Parado por 15 min (configurável: 15 min, 30 min, 1 h), é encerrado e volta com `--resume` na próxima mensagem. Com o agente trabalhando, **nunca** é encerrado.
- Fechar o Prumo com conversa rodando pede confirmação ("N conversas estão rodando. Fechar mesmo assim interrompe todas.").
- **Conversa nova:** "+" no cabeçalho do projeto ou Ctrl+N (no projeto da conversa selecionada). A sessão só é criada na primeira mensagem.
- **Alteração por fora:** se o JSONL de uma conversa aberta mudar fora do Prumo, aviso "Conversa alterada fora do Prumo" com Recarregar. Sem trava; enviar nesse estado avisa antes.
- **Modal de configurações** ganha as opções do chat: tempo de inatividade, modo de permissão padrão, modelo e esforço padrão.

### Como o chat fala com o `claude`
- Processo: `claude -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio --allow-dangerously-skip-permissions --permission-mode <modo> [--model] [--effort] (--resume <id> | --session-id <uuid>)`.
- Modo de permissão troca ao vivo (`set_permission_mode`); modelo e esforço reabrem o processo com `--resume` antes da próxima mensagem.
- "Permitir sempre nesta conversa" devolve as `permission_suggestions` do Claude Code com `destination: "session"`, para não gravar regras no `settings.local.json` do projeto.
- Mensagem enviada no meio do turno seria encaixada pelo CLI no turno atual; a fila fica no Prumo e só envia depois do `result`.

### Desenvolvimento
- Capturar o protocolo conversando de verdade com o `claude` usando **haiku**, numa pasta descartável. As transcrições vão anonimizadas para `tests/fixtures/` e alimentam os testes.

### Fases
- [x] v0.2.0: leitor da transcrição (JSONL → blocos), render em markdown, ferramentas/diff recolhidos, cabeçalho compacto.
- [x] v0.2.0: modal de configurações, ocultar raciocínio, texto do modelo mais claro.
- [x] v0.2.0: actions atualizadas (`checkout@v7`, `setup-dotnet@v6`, Node 24), versão 0.2.0 no `Cargo.toml`.
- [x] v0.2.1: captura do protocolo (haiku, `tests/fixtures/stream/captura.ndjson`), processo `claude` por conversa, compositor, aprovações, fila, interrupção, estados na sidebar, barra de contexto (`get_context_usage`), rate limit ao vivo, toasts, confirmação ao fechar, opções do chat nas configurações.
- [x] v0.2.1: aviso de conversa alterada fora do Prumo (conta mensagens novas no JSONL com o chat parado; título e estado não contam).
- [x] Release integrada na `v0.3.0` (com chat do Antigravity) e teste do auto-update a partir da v0.1.0.
