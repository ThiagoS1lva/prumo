# Prumo: integração com Git e GitHub

Plano para mostrar **o estado do repositório e do GitHub de cada projeto** (branch, alterações locais com diff, PR da branch, CI, issues) e para **levar esse contexto ao chat** (corrigir CI, começar conversa a partir de uma issue), sem que o Prumo vire cliente de Git. Rascunho de 02/12/2026; as decisões marcadas com **(a confirmar)** saem de um grill antes da Fase 1.

## Decisões

| Tema | Decisão |
| --- | --- |
| Papel do Prumo | **Painel de estado, envio de commits e ponte para o chat.** O painel executa o Git para enviar commits ou publicar a branch escolhida. Commit, criação de PR e respostas a reviews ficam com o agente ou com o terminal. |
| Fonte dos dados | Só os binários oficiais: `git` para o estado local e `gh` para o GitHub, sempre via `std::process::Command` com argumentos literais, `CREATE_NO_WINDOW` e tempo limite (o mesmo `sources/probe.rs`). Nada de HTTP direto nem de crate de API (`octocrab`, `git2`). |
| **Credenciais** | **O Prumo nunca lê o token do `gh`** (keyring do Windows, `hosts.yml`) nem chama `gh auth token`. Sem `gh` instalado ou logado, a parte do GitHub mostra "Instale o GitHub CLI" / "Faça login no GitHub CLI (`gh auth login`)" e a parte do Git segue funcionando. |
| Escopo de projeto | Um projeto do Prumo é uma pasta. O repositório é detectado com `git rev-parse --show-toplevel`; o GitHub, pelo remote `origin` (`git remote get-url origin`, formatos `https://github.com/dono/repo(.git)` e `git@github.com:dono/repo.git`). Outro host (GitLab, Azure DevOps) fica só com a parte do Git. |
| Worktrees | Chat, Terminal e Alterações usam a pasta da conversa. O painel do GitHub continua vinculado à pasta do projeto; na sidebar, cada worktree mostra o PR e o CI dela ([central de worktrees](sidebar-worktrees.md)). Veja [`worktrees.md`](worktrees.md). |
| Concorrência | Sem `tokio`. Um worker novo (`worker.rs`) com cache por projeto e canal `crossbeam-channel`; a UI nunca espera o `gh` (medido: `gh pr list` 4,4 s, `gh run list` 1,6 s). |
| Cota da API | O `gh` usa a cota REST do usuário (5000/h). Sondagem só dos projetos visíveis, com intervalo mínimo e sem repetir enquanto uma chamada estiver em andamento. Meta: < 200 chamadas/h no uso normal. |
| Versão | Feature nova relevante: entra como **v0.4.0** (Fase 1 e 2); as fases seguintes podem sair em `0.4.Y` se forem polimento, ou `0.5.0` se crescerem. |

## Fatos verificados (02/12/2026)

- `gh` 2.98.0 e `git` 2.55 no PC pessoal; `gh auth status` informa conta e armazenamento (`keyring`) sem expor o token (não usar `--show-token`).
- `git status --porcelain=v2 --branch` dá tudo do estado local numa chamada, sem rede:
  ```
  # branch.head main
  # branch.upstream origin/main
  # branch.ab +3 -0
  1 .M N... 100644 100644 100644 <hash> <hash> src/ui/transcript.rs
  ```
  Linhas `1`/`2` são alterações rastreadas (o par `XY` separa staged e não staged), `u` conflitos, `?` arquivos novos. Sem upstream, não vem `branch.ab`; HEAD destacado vem como `(detached)`.
- `gh pr list --json number,title,state,headRefName,isDraft,reviewDecision,statusCheckRollup,url,updatedAt` devolve JSON estruturado (lista vazia `[]` neste repo). `gh pr view` sem PR na branch termina com erro `no pull requests found for branch "main"`, o que é um estado normal, não um erro de UI.
- `gh run list --json databaseId,workflowName,status,conclusion,headBranch,headSha,event,url,createdAt` devolve as execuções do Actions. Exemplo real: na tag `v0.3.9` o `Release` deu `success` e o `CI` deu `failure`, e nada no Prumo avisou. É o caso de uso que motiva a Fase 2.
- `gh api rate_limit --jq .resources.core` mostra a cota restante (útil para o diagnóstico, não para a UI).
- **Painel de alterações, só com o `git`, sem rede:**
  - Alterações da árvore de trabalho (staged + não staged juntos): `git diff --numstat HEAD` (`+ - caminho`; binário vem como `- -`) e `git diff --name-status HEAD` (letra `M`/`A`/`D`/`R`).
  - Arquivos novos: `git ls-files --others --exclude-standard`; a contagem e o diff de cada um saem de `git diff --no-index --numstat NUL <arquivo>` (código de saída **1** quando há diferença, que é o normal, não erro).
  - Commitado na branch: base = `git symbolic-ref refs/remotes/origin/HEAD` (aqui `origin/main`); `git diff --numstat origin/main...HEAD` (três pontos = desde o merge-base). Neste repositório deu exatamente o que o print de referência mostra (`CLAUDE.md +3 -1`, `mcp_modal.rs +22 -17`).
  - Diff de um arquivo: `git diff HEAD -- <arquivo>` (ou `<base>...HEAD -- <arquivo>`). Levou 2,8 s na primeira chamada, então também vai para thread.
  - O `git` escreve avisos de CRLF (`LF will be replaced by CRLF`) no stderr: ignorar o stderr e ler só o stdout.

- **Verificação da Fase 0 para o `gh` (02/12/2026, `gh` 2.98.0 no PC pessoal):**
  - `gh pr view <branch> --json number,title,state,headRefName,isDraft,reviewDecision,statusCheckRollup,url,updatedAt`: ~1,6 s (comparável a `gh pr list` ~1,7 s). Sem PR na branch: exit code **1** e `no pull requests found for branch "<branch>"`. Cada item de `statusCheckRollup` traz `__typename` (`CheckRun`), `status`, `conclusion`, `name`, `workflowName`, `detailsUrl`.
  - `gh run list --limit 10 --json databaseId,workflowName,status,conclusion,headBranch,headSha,event,url,createdAt`: ~1,9 s; exit code **0**.
  - `gh issue list --state all --limit 10 --json number,title,state,author,assignees,labels,url,updatedAt,body`: ~0,9–1,6 s; exit code **0** (`[]` quando vazio).
  - `gh run view <id> --log-failed`: ~1,9 s; saída no formato `<job>\t<step>\t<timestamp> <linha>` com **códigos ANSI** (`\x1b[...]`) e possível **BOM UTF-8** na primeira linha — limpar ANSI/BOM antes de inserir no compositor (no run falho real `46934756573` deu 31 linhas / 4,4 KB; manter corte de ~200 linhas para logs maiores).
  - **Erros e exit codes do `gh`:**
    - Sem login: exit code **4** (`To get started with GitHub CLI, please run:  gh auth login` em `run list`/`pr view`; `gh auth status` retorna exit code **1** e `You are not logged into any GitHub hosts`).
    - Remote fora do GitHub: exit code **1** e `none of the git remotes configured for this repository point to a known GitHub host`.
    - Sem rede / proxy indisponível: exit code **1** e `Get "https://api.github.com/..."` ou `Post "https://api.github.com/graphql"`.
  - **Pendente apenas se for usar no PC da empresa:** validar `gh` com proxy / SSO de organização e medir tempos lá.

## Arquitetura

```text
src/
  sources/
    git.rs        git status --porcelain=v2 --branch -> GitStatus { branch, upstream, ahead, behind,
                  staged, unstaged, untracked, conflicts, detached }; detecção do toplevel e do
                  remote GitHub (dono/repo). Funções puras de parse, testadas com fixtures.
    github.rs     wrappers do gh (pr da branch, runs recentes, issues, log de falha) -> structs
                  próprias; classificação de erros (sem gh, sem login, sem rede, sem PR).
  worker.rs       worker de repositório: atualiza o Git local por evento e o GitHub por sondagem.
  model.rs        RepoState { git: Option<GitStatus>, github: GithubState, updated_at }.
  ui/
    sidebar.rs    branch + indicadores no cabeçalho do projeto.
    changes_panel.rs painel lateral de alterações (lista com +/- e diff em sanfona, só leitura).
    github_panel.rs  card do GitHub (PR, CI, issues) aberto pela barra de título.
    titlebar.rs   ícone do GitHub com ponto de estado do CI.
tests/fixtures/git/     saídas reais anonimizadas de git status e gh --json.
```

**Quando atualizar:**
- **Git local** (barato, ~50–250 ms): ao abrir o app, ao fim de cada turno do chat naquele projeto (o agente provavelmente mexeu em arquivos), por `notify` na pasta `.git` (ignorando `objects/`, `logs/` e `*.lock`) e a cada 60 s para pegar edições feitas fora do Git. Os eventos em `.git` agendam a leitura sem adiá-la (outras ferramentas regravam o `index` a cada poucos segundos) e respeitam 5 s entre leituras. Não observar a árvore de trabalho inteira.
- **GitHub** (caro, 1–5 s e cota): do projeto selecionado a cada 2 min com a janela em foco, 10 min fora de foco; dos outros projetos só quando abertos. Após um `git push` detectado (o `ahead` cai a 0), agenda uma consulta de runs em 15 s e, enquanto houver run `in_progress`, a cada 30 s.

## UI/UX

### 1. Cabeçalho do projeto na sidebar
- Depois do nome: branch em texto secundário (`main`, truncada com "…") e, se houver, `↑3 ↓1` e um ponto âmbar de "alterações locais". Como a fonte padrão não tem setas (`CLAUDE.md`), desenhar com o `painter` ou usar Solar Icons.
- Tooltip: upstream, contagem de staged/não staged/novos/conflitos e "atualizado há X".
- Menu de contexto do projeto ganha "Abrir no GitHub" (`gh browse`, ou a URL do remote) e "Abrir PR da branch".

### 2. Painel de alterações (`ui/changes_panel.rs`)
Lista os arquivos alterados com a contagem de linhas e mostra o diff **dentro do Prumo**, sem abrir o arquivo no editor. Fica no painel lateral direito, o mesmo do leitor `.md` (abas "Alterações" e os `.md` abertos), e abre pelo ponto âmbar do cabeçalho do projeto, por um botão na barra de título ou por `Ctrl+Shift+G`.

```
Alterações · prumo                          5
v ALTERAÇÕES  4                       Ver tudo
   CLAUDE.md                     +1  -1   M
   github.md  docs              +110      U
   PLANO.md  docs                +1       M
   transcript.rs  src/ui       +370  -9   M
v COMMITADO NA BRANCH  2              Ver tudo
   CLAUDE.md                     +3  -1   M
   mcp_modal.rs  src/ui         +22 -17   M
```

- **Linha do arquivo:** ícone pelo tipo, nome, pasta em texto secundário, `+N` verde, `-N` vermelho e a letra do estado (`M` alterado, `U` novo, `D` apagado, `R` renomeado, `C` conflito), colorida como no Explorer do VS Code.
- **Clicar no arquivo** abre o diff logo abaixo da linha (sanfona), com o mesmo visual de diff da transcrição (`similar`, verde/vermelho, números de linha). **Ver tudo** abre os diffs da seção um embaixo do outro, com rolagem virtualizada como a da transcrição.
- **Commitado na branch** compara com a branch padrão do remoto (`origin/main`). Na própria branch padrão, mostra os commits ainda não enviados (`@{upstream}..HEAD`); sem nada, a seção some.
- Limites: diff acima de ~2000 linhas e arquivos binários aparecem só como "Diff grande (N linhas)" / "Arquivo binário", com "Mostrar mesmo assim" no primeiro caso.
- **Citar no chat:** selecionar linhas do diff abre o mesmo popover **Citar** da transcrição e manda o trecho com `arquivo:linha` para o compositor.
- Atualiza junto com o estado do Git (fim de turno, `.git/index`, troca de branch); a lista é barata, o diff só é calculado quando o arquivo é aberto.
- **Só leitura.** Sem stage (`+`) nem descartar (↶): descartar apaga trabalho do agente sem volta. No lugar, um botão **Pedir ao agente para commitar**, que coloca no compositor um pedido com a lista dos arquivos.

### 3. Card do GitHub (`ui/github_panel.rs`)
O painel abre com o estado da branch e consulta o upstream em segundo plano. **Atualizar** consulta o remoto Git e atualiza PR e CI. **Push (N)** e **Pull (N)** mostram as contagens e ficam ao lado das listas recolhíveis de commits a enviar e a trazer. Uma falha na consulta mantém a última contagem identificada como desatualizada e bloqueia as ações até uma nova consulta.

Push e Pull conferem a branch, o upstream e os SHAs revisados. O Pull opera apenas por fast-forward e usa o SHA remoto exibido. O Push exige que a referência remota ainda aponte para o ancestral revisado. Uma branch local pode ser publicada no remoto escolhido. A publicação só cria uma referência nova e configura o upstream local após o envio. Em caso de divergência, as duas listas ficam disponíveis e **Investigar no chat** preenche o compositor com o contexto da branch.

O resumo do CI e o ponto na barra superior acompanham a branch e o SHA atual. Execuções anteriores ou de outras branches aparecem no histórico recolhível. Depois do envio, o painel busca o resultado do novo commit em segundo plano.

- **Pull request.** Mostra número, título, rascunho, revisão e resumo dos checks. Uma branch secundária publicada sem PR oferece **Preparar PR no chat**.
- **CI.** Mostra o estado do commit atual e oferece **Corrigir no chat** quando há uma execução correspondente que falhou.
- **Minhas issues.** Lista recolhível de issues abertas atribuídas a você, com **Começar conversa**.
- Rodapé: "atualizado há X", Atualizar, e o erro específico quando houver (sem `gh`, sem login, sem rede, remote fora do GitHub).

### 4. Ponte para o chat
- **Corrigir no chat:** busca `gh run view <id> --log-failed` em thread, corta para as últimas ~200 linhas (limite a calibrar na Fase 0) e **insere no compositor** da conversa selecionada daquele projeto (ou de uma nova) como bloco citado, com um texto inicial editável ("O CI falhou em `<workflow>`. Investigue e corrija:"). Nunca envia sozinho.
- **Preparar PR no chat / Começar conversa a partir da issue.** Preenche o compositor com o contexto da branch ou da issue. A abertura do PR pelo agente segue as aprovações normais do chat.
- **Avisos do Windows:** "CI falhou em `<projeto>`" e "PR aprovado / pediu mudanças", com a mesma chave `notifications`, só para runs disparadas depois que o app abriu (a primeira leitura serve de referência, como nas cotas).

### 5. Configurações
- "Integração com o GitHub" (liga/desliga a sondagem do `gh`; o Git local fica sempre ligado) e o intervalo de sondagem. `ProjectConfig` ganha `github: Option<bool>` para desligar por projeto (ex.: repositório de cliente com SSO).

## Fases

- [x] **Fase 0: verificação.** Fixtures reais de `git` (`status-*.txt`, `*-z.bin`, `diff-*.txt`) e do `gh` (`gh-pr-view.json`, `gh-run-list.json`, `gh-issue-list.json`, `gh-log-failed.txt`) em `tests/fixtures/git/`; tempos, formatos (ANSI/BOM no `--log-failed`) e exit codes de erro (sem login = 4, sem PR / sem rede / remote não-GitHub = 1) documentados acima. (Pendente apenas medir no PC da empresa quando aplicável.)
- [x] **Fase 1: Git local (v0.4.0).** `sources/git.rs` (parse do porcelain v2, `find_git_dir` com `.git` em arquivo) + testes; worker `git` em `worker.rs` (lê ao abrir, por `notify` em `.git` com debounce que não é adiado e intervalo mínimo de 5 s, ao fim de turno e a cada 60 s); `GitBadge` no cabeçalho do projeto (branch, ↑/↓ desenhadas, ponto âmbar/vermelho, nome do projeto com prioridade na largura) e tooltip com upstream, contagens e "atualizado há". Junto, o botão de Cotas ganhou o ícone de medidor (`assets/icons/solar/gauge.svg`).
- [x] **Fase 2: painel de alterações (v0.4.0).** `sources/git.rs` ganha `numstat`/`name-status` (`-z`), arquivos novos (linhas contadas do disco até 300 arquivos/2 MB), base da branch e o diff por arquivo, com fixtures reais (`tests/fixtures/git/*-z.bin`, `diff-*.txt`); `ui/changes_panel.rs` divide o painel da direita com o leitor `.md` (abas quando os dois estão abertos), lista virtualizada com `show_rows`, diff em sanfona, "Ver tudo"/"Recolher", diff grande com "Mostrar mesmo assim", citação por linhas marcadas (clique e Shift+clique, "Citar N linhas") e "Pedir commit". Abre pelo ícone na barra de título, `Ctrl+Shift+G`, clique no crachá do Git ou "Ver alterações" no menu do projeto. O `probe` passou a decodificar a saída com perdas (diff de arquivo CP1252 não some mais).
- [x] **Fase 3: PR e CI (v0.4.0).** `sources/github.rs` (detecção de remote GitHub, `gh pr view`/`gh run list`, classificação de erros e `CiState`) + testes com fixtures; worker `github` em `worker.rs` (sonda só o projeto ativo, sem chamadas simultâneas, 2 min em foco / 10 min fora de foco, 30 s enquanto há CI rodando e 15 s após `git push`); `ui/github_panel.rs` (card na barra superior, PR da branch, checks, review, runs clicáveis e liga/desliga por projeto); ícone do GitHub com ponto colorido de CI na barra de título (`assets/icons/solar/github.svg`); seção GitHub nas configurações (`github_enabled`, `github_refresh_minutes`, `ProjectConfig::github`); avisos do Windows (`GithubAlertTracker`: CI falhou e PR aprovado/pediu mudanças).
- [x] **Fase 4: ponte para o chat.** `sources/github.rs` ganha `fetch_run_log_failed` e `clean_failed_log` (limpa ANSI, BOM e timestamps repetidos e corta nas últimas 200 linhas, testado na fixture `gh-log-failed.txt`); no card do GitHub, runs falhos mostram **Ver no GitHub** e **Corrigir no chat** (baixa em thread e preenche o compositor com o log citado, sem enviar sozinho) e branches sem PR mostram **Pedir ao agente para abrir o PR**; menu de contexto do projeto na sidebar ganha **Abrir no GitHub** e **Abrir PR #N no GitHub**.
- [x] **Fase 5: issues.** `sources/github.rs` consulta `gh issue list --assignee @me --state open` (tolerando repositórios com issues desabilitadas) com teste na fixture `gh-issue-list.json`; `ui/github_panel.rs` exibe a seção **Issues atribuídas** com **Começar conversa** (abre uma conversa nova preenchida com o título, link e descrição citada da issue, sem enviar sozinho).

## Fora do escopo (decisão)

- Fazer commit, reconciliar branches divergentes por merge ou rebase, stage ou descartar alterações pela UI. Push e Pull de branches existentes aceitam apenas fast-forward.
- Webhooks, GitHub App, OAuth próprio ou qualquer token guardado pelo Prumo.
- Painel do GitHub completo por worktree. O indicador de PR e CI de cada worktree na sidebar entrou no plano em 21/12/2026: [`sidebar-worktrees.md`](sidebar-worktrees.md).

## Perguntas abertas (para o grill)

1. O "Corrigir no chat" deve abrir uma **conversa nova** por falha ou usar a conversa selecionada do projeto?
2. Os avisos de CI valem para **qualquer branch** do repositório ou só para a branch em checkout (e as do autor)?
3. A Fase 1 entra sozinha como `v0.4.0` (Git local é útil por si) ou espera a Fase 2?
4. No PC da empresa, os repositórios estão no GitHub? Se for Azure DevOps/GitLab, vale prever um segundo provider (`az repos` / `glab`) ou fica só o Git local?

## Riscos

| Risco | Mitigação |
| --- | --- |
| `gh` lento (1–5 s) ou sem rede | Sempre em thread com tempo limite; a UI mostra o último valor em cache e "atualizado há X". |
| Gastar a cota da API com muitos projetos | Sondar só o projeto selecionado, intervalos maiores fora de foco, nunca duas chamadas simultâneas do mesmo projeto. |
| `git status` lento em repositório grande | `--untracked-files=normal` (não `all`), sem rodar por quadro; só por evento e com debounce. |
| `git` reescrevendo o `index` (`refresh`) enquanto o agente trabalha | Usar `git --no-optional-locks status`, que não pega a trava do índice. |
| Log de CI enorme ou com segredos no chat | Cortar a saída, mostrar no compositor para o usuário revisar e nunca enviar automaticamente. O GitHub já mascara segredos do Actions. |
| SSO de organização no PC da empresa | O erro do `gh` aparece no card como está; desligar por projeto (`ProjectConfig::github`). |
