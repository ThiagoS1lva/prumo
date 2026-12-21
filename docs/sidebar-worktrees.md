# Central de worktrees na sidebar

Plano de 21/12/2026. Com vários agentes em paralelo, a sidebar mistura as conversas de todas as worktrees numa lista só por projeto, e só abrindo cada conversa dá para saber em qual cópia do código ela mexe. O plano separa as conversas por worktree, mostra o estado de cada uma (alterações, PR, CI, dois agentes na mesma pasta) e ajuda a limpar as que já foram mescladas. Continua o [gerenciamento de worktrees por conversa](worktrees.md).

**Andamento:** etapas 1 a 7 feitas em 21/12/2026 e lançadas na v0.35.0. A conferência que falta está na etapa 8.

## Contrato

**Objetivo:** olhar a sidebar e saber onde cada agente trabalha, em que estado está a branch dele e o que já pode ser removido.

**Limites:**

- Projeto sem conversa em worktree fica idêntico ao de hoje.
- Fixadas, arquivadas e subagentes continuam onde estão. Worktree sem conversa visível, como as do pool da orquestração, não vira grupo.
- A pasta usada para retomar a conversa (`Thread::cwd` e o vínculo salvo) não muda. A pasta atual do agente serve só para escolher o grupo.
- O Prumo não faz merge, não apaga branch, não usa `--force` e nunca remove worktree sem confirmação.
- GitHub só pelo `gh`, sem ler token. Nada de Git, disco ou `gh` na thread da UI.

**Pronto significa:**

- A pasta principal vem primeiro, as worktrees seguem por atividade e as removidas ficam juntas num último grupo, fechado.
- "Mostrar mais", busca, arrastar, Shift+clique e Ctrl+clique funcionam dentro e entre os grupos.
- PR e CI de um grupo correspondem à branch e ao commit daquela worktree, nunca aos de outra.
- A limpeza só oferece worktree cujo PR foi mesclado com o mesmo commit que está na pasta.

## Fatos verificados (21/12/2026)

- **O estado do Git já chega por worktree.** `regroup` passa `worktree_paths()` ao worker do Git, então branch, commit e contagem de alterações já estão em `self.git`, sem consulta nova.
- **Uma chamada cobre os PRs de todas as worktrees.** `gh pr list --state all --limit 30 --json number,state,headRefName,headRefOid,mergedAt,isCrossRepository,isDraft,reviewDecision,statusCheckRollup,url` levou 1,1 s neste repositório (7 PRs) e trouxe `headRefOid` e `mergedAt` preenchidos.
- **Mudar de worktree no meio da conversa é raro.** De 197 sessões do Claude, 33 mudaram de pasta, todas para subpastas da inicial, e só 1 passou por uma pasta de worktree. Nas 124 do Codex, nenhuma mudou. O OpenCode e o Antigravity informam uma pasta por conversa.
- **A limpeza atual quase nunca passaria em projeto Rust ou Node.** `removal_check` recusa worktree com qualquer arquivo ignorado, e `target/` ou `node_modules/` são ignorados. Veja a decisão 1.
- **`worktrees::remove` não solta os MCPs da pasta.** Só o caminho da orquestração chama `mcp_hub::release_dir`; sem isso a remoção pode dar "Permission denied" até 60 s depois de a conversa fechar.
- **Sem folga de linhas:** `app/mod.rs` tem 800, `app/updates.rs` 799, `app/actions.rs` 793 e `ui/sidebar/mod.rs` 766, para o limite de 800.

## Decisões

1. **Arquivos ignorados na limpeza (aprovado em 21/12/2026).** Continuar recusando alterações, arquivos novos e submódulos, e aceitar ignorados só com o PR mesclado, depois de listar os nomes de primeiro nível (`target/`, `.env`) numa confirmação por worktree, desmarcada por padrão. Isso muda o contrato de `worktrees.md` só para a limpeza após o merge; a remoção avulsa continua recusando ignorados.
2. **PR e CI por worktree entram no escopo.** `github.md` dizia que não e o `PLANO.md` os listava no "Depois"; vale o segundo. O painel do GitHub continua sendo o do projeto; a worktree ganha só o indicador na sidebar.
3. **"Mesclado" é `state = MERGED` com `headRefOid` igual ao commit da worktree.** Comparar commits com a `main` falha em squash merge. Se houve commit depois do merge, não é elegível. PR de fork (`isCrossRepository`) não é associado pelo nome da branch.
4. **Dois agentes na mesma pasta** conta conversas abertas no Prumo e respondendo agora, inclusive na pasta principal, mas só em projeto que já mostra os grupos: os outros ficam como eram. Subagentes da orquestração ficam de fora. Agente rodando fora do Prumo não é detectado.
5. **O limite de 10 conversas vale por grupo**, para uma worktree movimentada não esconder as outras.

## Desenho

```text
 P  projeto-exemplo            main  +  ⋯  v
    v Pasta principal
      Ajuste do compositor               5 min
    v tarefa/atalhos      • 3    #12 ok    +
      Atalhos entre painéis               agora
      Revisão dos atalhos                 agora   (aviso: 2 agentes nesta pasta)
    > Worktrees removidas                  4
```

- O cabeçalho do grupo é mais leve que o do projeto. Mostra a branch (ou "HEAD destacado"), o ponto de alterações, o PR com a cor do CI e, no hover, "+" para abrir conversa ali. O tooltip traz o caminho e a idade dos dados do GitHub.
- O menu do grupo tem Abrir pasta, Ver alterações, Abrir PR e Remover worktree (o diálogo atual).
- "Limpar worktrees mescladas (N)" fica no menu do projeto e só aparece com N maior que zero.
- A coluna compacta usa os mesmos grupos no popover.

## Commits

Cada etapa passa em `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test`.

### 1. `docs: desenha a central de worktrees na sidebar`

`DESIGN.md` (6.2 e 6.11) e maquete, com os estados: dois grupos, pasta removida, aviso de mesma pasta e PR com CI falhando.

**Verificação:** captura headless da maquete na largura mínima da sidebar, com nome de branch longo.

### 2. `refactor(sidebar): separa a lista de conversas do projeto`

Tira de `sidebar/mod.rs` a lista de conversas do projeto, sem mudar comportamento, para abrir espaço.

**Verificação:** os testes atuais da sidebar passam sem edição.

### 3. `feat(sidebar): separa as conversas por worktree`

Função pura em `app/worktrees/groups.rs` que recebe conversas, inventário e vínculos e devolve os grupos em ordem; vence a worktree mais específica, para cobrir as que ficam dentro do projeto (`.claude/worktrees/x`). Desenho na sidebar aberta e na compacta, com o clique no cabeçalho recolhendo o grupo (as removidas nascem fechadas). **É o caso representativo: parar aqui e mostrar ao usuário.**

**Verificação:** testes da função (sem worktree, irmã, aninhada, HEAD destacado, removida, projeto sem Git) e da sidebar (lista idêntica sem worktree, Shift+clique entre grupos, busca, "Mostrar mais" por grupo).

### 4. `feat(sidebar): ações e aviso de agentes na mesma worktree`

"+", menu, alterações e o aviso. A conversa criada pelo "+" já nasce vinculada à worktree.

**Verificação:** a conversa nova tem a pasta e o vínculo certos; o aviso aparece com duas respondendo, some quando uma termina e ignora subagentes.

### 5. `feat(claude): grupo acompanha a pasta atual do agente`

`claude_sessions.rs` guarda também a última pasta. Ela só troca o grupo quando cai em outra worktree conhecida do mesmo repositório; subpasta não muda nada.

**Verificação:** fixture genérica que sai da principal, entra na worktree e volta; `Thread::cwd` e o `--resume` continuam na pasta inicial.

### 6. `feat(github): PR e CI por worktree`

Consulta única por projeto, no worker do `gh`, só para o projeto ativo e se houver worktree com branch. Segue o intervalo configurado, sem entrar no ritmo de 30 s do CI em andamento. Sem PR, o CI vem das execuções já lidas (`GithubSnapshot::ci_state`). Falha dessa consulta não derruba o painel do GitHub.

**Verificação:** fixture anonimizada do `gh pr list`; testes de duas worktrees com PRs diferentes, fork com o mesmo nome de branch, commit novo depois do merge e integração desligada. Teste de que há no máximo uma consulta por intervalo e nunca duas ao mesmo tempo: com 2 min, são até 30 por hora a mais. Somadas às 3 do painel a cada 2 min (90 por hora), ficam abaixo da meta de 200 quando não há CI rodando.

### 7. `feat(worktrees): limpa as worktrees mescladas`

Desenhar antes a confirmação na maquete. Lista de elegíveis e bloqueadas, com motivo, no diálogo atual. Reconfere tudo logo antes de cada remoção, chama `mcp_hub::release_dir` e segue para a próxima se uma falhar, mostrando o resultado de cada uma. As worktrees da orquestração não entram.

**Verificação:** em repositório descartável, squash merge simulado, alteração local, arquivo novo, ignorado com e sem aceite, commit posterior ao merge, pasta em uso e falha no meio do lote. A branch e o histórico da conversa sobrevivem em todos.

### 8. `docs: registra a central de worktrees e o que falta conferir`

Atualiza `README.md`, `PLANO.md`, `worktrees.md` e `github.md`. Falta conferir com dados reais: um PR aberto com CI, a limpeza de uma worktree de um PR mesclado de verdade e uma sessão real do Claude que muda de worktree. A conferência visual no app isolado (`PRUMO_DEV_DIR`) com um repositório descartável, em PT-BR e EN, cobriu os grupos, PR, CI e contagem; o menu e a tela de limpeza só passaram por teste de interface. Sai como v0.35.0; a tag só com pedido do usuário.

## Riscos

| Risco | Tratamento |
|---|---|
| Limpeza apagar um `.env` que só existe na worktree | Decisão 1: nomes à vista e aceite por worktree |
| PR atribuído à worktree errada | Casar branch e commit, e ignorar forks |
| Sidebar poluída com muitas worktrees | Grupo só com conversa visível, recolher e juntar as removidas |
| Dados velhos do GitHub em projeto inativo | Idade no tooltip; a limpeza consulta de novo antes de listar |

**Sinal de alerta:** se a etapa 3 for refeita mais de uma vez por causa do visual, voltar à maquete antes de seguir para PR e limpeza.

## Fora deste plano

Avisos do Windows para o CI de worktrees que não estão abertas, painel do GitHub completo por worktree, recuperação de pastas movidas, detecção de agentes fora do Prumo e apagar a branch após o merge.
