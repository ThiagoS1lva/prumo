# Auditoria e Plano de Endurecimento — Modo Orquestração

> Documento de continuidade (handoff) gerado em 15/12/2026 na branch `docs/modo-orquestracao` (HEAD `f789d6f`, árvore limpa) para que outro agente retome o trabalho sem perder contexto.
>
> Leia também [CLAUDE.md](../CLAUDE.md) e [orquestracao.md](orquestracao.md) antes de editar qualquer arquivo.

---

## 1. Ponto de partida e restrições do repositório

- **Branch:** `docs/modo-orquestracao` · **Commit base:** `f789d6f` · **Status:** limpo.
- **Estado dos testes em `f789d6f`:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passando (`797 passed; 0 failed; 32 ignored`).
- **Regras rígidas de `CLAUDE.md` (não quebrar):**
  1. **Máximo de 800 linhas** em todo `.rs` de `src/` (validado por `arquivos_em_src_respeitam_limite_de_linhas`). **Atenção:** `src/app/mod.rs` está em **799 linhas** — não adicione linhas lá sem extrair para submódulo antes.
  2. **CRLF obrigatório** em todos os `.rs` e `.md` (`cargo fmt` e escritas novas geram LF no Windows; reconverta para CRLF antes de commitar).
  3. **Segurança/credenciais:** nunca ler nem copiar tokens OAuth; abrir bancos locais dos providers sempre em modo somente leitura.
  4. **Idiomas:** textos visíveis na UI em PT-BR e EN (`Language` / `lang.t(...)`); identificadores em inglês; comentários, docs e commits em português.
  5. **Fonte do egui:** não usar glifos Unicode que viram quadrado na fonte padrão (`▸`, `▾`, etc.) — usar `widgets::collapse_arrow` ou ícones SVG.
  6. **Thread da UI:** nunca executar subprocessos (`git`, `gh`, `claude auth status`), rede ou queries pesadas síncronas em `App::ui()` / `Driver::poll()`.
  7. **Cota real:** testes `#[ignore]` (`PRUMO_ORQUESTRACAO_ENSAIO`) só devem ser rodados quando o usuário pedir explicitamente.
  8. **Commits:** **uma fatia coesa por commit**, sempre após `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` verdes. Não fazer `git push` nem merge em `main` sem pedido explícito.

---

## 2. Decisões tomadas com o usuário (15/12/2026)

1. **Escopo:** **Escopo 3** (ambicioso), executado na ordem das fatias da seção 6.
2. **Modelo dos cargos/papéis no editor de equipes:** **Híbrido**. Um arquétipo escolhido em dropdown define `capabilities`, `can_delegate`, `fresh_session`, `fallbacks` e o prompt base; o nome e as instruções continuam personalizáveis. Cargos personalizados já gravados em `teams.json` são preservados.

---

## 3. Diagnóstico: causa raiz e inventário completo de problemas verificados

**Problema recorrente identificado:** muitas peças da orquestração funcionam no caminho feliz isolado, mas ligam entre si com contratos frouxos (strings livres em vez de dados estruturados), fallbacks silenciosos em vez de erros explícitos, I/O síncrono na thread da UI e estado desconectado entre `Orchestrator`, `Scheduler`, `Driver`, SQLite e UI.

Todos os itens abaixo foram verificados diretamente no código em `f789d6f`.

### 3.1 Críticos (perda de dados, travamento, segurança ou fluxo quebrado)

#### C1. Limpeza de memória apaga `teams.json`, `links.json`, `memory.sqlite` e `.sqlite` ativos — e ignora worktrees
- **Arquivos:** `src/orchestration/memory.rs:208-241`, `src/app/orchestration/memory_metrics.rs:186-226`, `src/app/orchestration/mod.rs:196-209`, `src/orchestration/store.rs:88`
- **Mecanismo:** `memory::preview_cleanup` varre `<data_dir>/orchestration/` e enfileira **todo arquivo no topo** (`path.is_file()`). Esse diretório contém `teams.json`, `links.json`, o `memory.sqlite` aberto e os `<uuid>.sqlite` de execuções vivas (travados com `PRAGMA locking_mode=EXCLUSIVE`). Ao clicar em *Prévia de limpeza -> Confirmar limpeza*, ele apaga `teams.json`/`links.json`/bancos antigos e falha no meio no Windows por sharing violation nos SQLites abertos. Enquanto isso, as pastas `worktrees/` e `candidates/` são ignoradas por `path.is_file()`.

#### C2. "1. Aprovar Commit" pode commitar direto no repositório principal, burla `PublishApproval` e `ci_status` tem falso-verde
- **Arquivos:** `src/app/orchestration/delivery.rs:214-223, 267-271, 291-296, 368-455`, `src/orchestration/github_flow.rs:225-246, 278-416`, `src/orchestration/workspace.rs:168-255`
- **Mecanismo:**
  1. Quando `ds.candidate` é `None`, `delivery.rs:267-271` faz fallback de `target_dir` para `base.repo_root`, e o botão `1. Aprovar Commit` (`delivery.rs:291-296`) fica **sempre habilitado** (sem exigir candidata nem revisão). Clicar nele executa `git checkout -B orquestracao/entrega && git add -A && git commit` (`github_flow.rs:297-302`) diretamente na árvore principal do usuário, trocando a branch e commitando tudo que estiver sujo/untracked.
  2. `delivery.rs:378` constrói um novo `PublishApproval::for_preview(&preview)` a cada clique, anulando a validação de `PublishApproval::verify` (mudanças de branch/base/candidata entre Commit e Push passam batido).
  3. Remontar a candidata (`delivery.rs:446-449`) não limpa `ds.review` nem `ds.publish.{committed_sha, pushed, pr, ci}`.
  4. **Falso-verde no CI:** em `CliGitHubService::ci_status` (`github_flow.rs:397-415`), se `gh run list` retornar runs não-vazios mas **nenhum** com `headSha == commit_sha`, o laço pula todos e retorna `Ok(CiVerdict::Passed)` em vez de `Pending`.
  5. `create_or_update_draft_pr` (`github_flow.rs:337-370`) só chama `gh pr create --draft` (não atualiza PR existente quando `existing.head_sha != sha`). `CliGitHubService::run` nunca produz `RemoteError::Ambiguous`.
  6. `collect_changeset` (`workspace.rs:212`) só lê `git status --porcelain -uall`; se o executor fizer commit dentro do próprio worktree, coleta 0 mudanças. `delivery.rs:428` passa `&[]` para `allowed_prefixes` e `PathReservations` (`workspace.rs:168`) não é usado. O veredito de revisão (`delivery.rs:217`) é um campo manual com `reviewer: SessionKey(u64::MAX)` (não amarrado a sessão independente).

#### C3. Escalação de privilégio via prompt injection em `parse_role_from_prompt` e spoofing de UI
- **Arquivos:** `src/orchestration/mcp.rs:167`, `src/orchestration/core.rs:179, 291-298`, `src/orchestration/driver_policy.rs:184-199, 210-222, 241-251`, `src/orchestration/projection.rs:244-258`
- **Mecanismo:**
  1. `Task` (`state.rs:52-67`) guarda apenas o `prompt: String` montado, não `role`/`objective` estruturados.
  2. `role` é opcional em `mcp.rs:167` (`required: ["request_id", "target", "objective"]`) e `core.rs:179`. Quando `req.role` vem vazio, `task_prompt` emite `"Papel: \n"`.
  3. `parse_role_from_prompt` (`driver_policy.rs:241-251`) pula a linha vazia e continua lendo `objective` e `context`. Texto não confiável (Issue/PR no `context`) contendo `Papel: Implementação` ou `Papel: Coordenação` engana `should_grant_child_bridge` (concedendo ponte MCP privada) e `role_overrides_for_session` (aplicando modelo/esforço).
  4. `projection.rs:244-258` (`parse_role_objective`) percorre todas as linhas sem `break`, permitindo que qualquer `Papel: ` / `Objetivo: ` posterior no `context` sobrescreva o rótulo exibido na UI.

#### C4. Deadlock de entrega, confirmação prematura e `shutdown`/`cancel_task`/`open_children` quebrados no modo `external_root`
- **Arquivos:** `src/orchestration/driver.rs:327-329, 384-390, 412-425, 613-619`, `src/orchestration/driver_ui.rs:48, 119-170`, `src/orchestration/state.rs:313-330`, `src/orchestration/signals.rs:26-32`, `src/app/orchestration/run.rs:247-264`
- **Mecanismo:**
  1. `Action::Deliver` marca `root.busy = true` e `Driver::perform` (`driver.rs:614-617`) retorna `true` logo ao enfileirar em `pending_root_deliveries`, commitando `Entry::Confirmed` no SQLite **antes** do chat externo receber ou iniciar o turno.
  2. Ao enviar a entrega, `poll_orchestration` (`run.rs:257`) chama `notify_external_root_turn_started(None)` com `root.busy` já `true`, gravando `Entry::Ignored("sessão já em turno")` em toda entrega.
  3. **Deadlock permanente:** se `chat.send(...)` falhar ou `self.chats.get_mut(&chat_id)` for `None` (`run.rs:262`), `Signal::SendFailed` nunca é emitido; `root.busy` fica `true` para sempre e a entrega removida da fila se perde.
  4. `notify_external_root_turn_done` (`driver_ui.rs:134-159`) não verifica `paused()` / `storage_error.is_some()` (ao contrário de `turn_started`).
  5. Com `self.slots` vazio em `external_root`: `Driver::shutdown` (`driver.rs:385`) pula `cancel_run()`; `Driver::cancel_task` (`driver.rs:413`) retorna `Forbidden("execução fechada")`; `Driver::open_children` (`driver.rs:328`) usa `slots.len().saturating_sub(1)`, subcontando em 1.

#### C5. Pausa -> Retomar e Reabrir execução quebrados de ponta a ponta
- **Arquivos:** `src/app/orchestration/run.rs:333-436`, `src/app/orchestration/commands.rs:21-74`, `src/app/orchestration/panels.rs:213-216, 391-394`, `src/orchestration/driver.rs:200-249, 393-415`, `src/orchestration/reconcile.rs:28-57, 119-121`, `src/orchestration/store.rs:189-204`, `src/orchestration/state.rs:86`
- **Mecanismo:**
  1. **Raiz oculta ao reabrir:** `reopen_saved_run` chama `Driver::reopen_with_history` -> `Driver::start` (`external_root: false`), abrindo um `ChatSession` raiz invisível em `driver.slots[root]` em vez de ligar ao chat visível `self.chats[chat_id]`. Sem chat selecionado (`panels.rs:216`), salva sob chave `"nova"`. Se já houver `LiveRun` no chat selecionado, `live.insert` sobrescreve sem encerrar o anterior.
  2. **Pausa -> Retomar falha com tarefas incertas:** `PauseRun` chama `pause_and_save()` (`slots.clear()` + `self.store = None`) sem limpar `chat.private_mcp` nem revogar a ponte raiz. Ao clicar `ResumeRun` com `has_uncertain`, `confirm_recovery_resume` roda sem reabrir SQLite -> `cancel_task` falha (`"execução fechada"`) e `driver.resume` falha (`self.store.is_none()`). Em execuções em memória, `PauseRun` só altera `view.status` e `poll_orchestration` sobrescreve para `Active` no frame seguinte.
  3. **Equipe congelada e worktrees perdidos:** `Store::set_metadata`/`get_metadata` (`store.rs:189-204`) nunca são chamados fora de testes; `reopen_saved_run` usa `teams.default_for(&cwd)` (violando congelamento) e nunca chama `enable_worktrees`.
  4. **ID da sessão raiz errado em `reconcile::summary`:** `reconcile.rs:120` filtra `session.0 == 0`, mas `RunState::ROOT` é `SessionKey(1)` (`state.rs:86`).
  5. **`Scope::capture` desativa persistência silenciosamente:** `persist_external` captura contas de *todos* os providers em `Provider::chat_providers`; se qualquer provider não utilizado estiver deslogado, a execução cai silenciosamente para memória (`persisted = false`). `Scope::verify` (`reconcile.rs:54`) também bloqueia reabertura após qualquer mudança de `HEAD` no Git.

#### C6. `+ Nova equipe` abre formulário com rascunho zerado/sujo
- **Arquivos:** `src/ui/orchestration_teams.rs:150, 244-245, 548-574`
- **Mecanismo:** `TeamAction::CreateNew` cria a equipe com `Coordenação` + `TeamLimits::default()` e seta `editor.editing_id = Some(id)` sem preencher `draft_name`, `draft_max_tasks`, `draft_max_depth` nem `draft_roles`. No frame seguinte, `show_edit_form` abre com valores zerados ou da equipe editada anteriormente; clicar `Salvar` apaga `Coordenação` (`roles: []`), reduz limites para `1` ou sobrescreve com os papéis de outra equipe.

#### C7. Duas caixas de entrada competindo quando armada; compositor principal ignora `orch.armed`
- **Arquivos:** `src/ui/transcript/mod.rs:81-85`, `src/app/orchestration/panels.rs:119-201`, `src/app/chats.rs:18-159`
- **Mecanismo:** Armar a orquestração abre uma `TextEdit::singleline` + botão `Iniciar` acima do compositor normal, que continua ativo. Digitar no compositor e apertar Enter/`Enviar` chama `send_chat`, que não checa `self.orch.armed` e envia um turno comum enquanto a faixa continua dizendo `"Orquestração armada"`. Já a caixa do lançador não trata Enter (exige clique em `Iniciar`).

#### C8. Deletar ou arquivar o coordenador faz subagentes sumirem da sidebar e vaza o `Driver`
- **Arquivos:** `src/ui/sidebar/mod.rs:293, 580-613`, `src/ui/sidebar/orchestration_group.rs:22-31, 43-50`, `src/app/actions.rs:161-190, 579-583`, `src/app/mod.rs:637-643`
- **Mecanismo:**
  1. `ConfirmDeleteThreads` adiciona a chave em `self.config.deleted` sem removê-la de `self.threads`. `existing_root_ids(&self.threads, &self.chats)` lê `self.threads` sem filtrar deletados/arquivados, mantendo `is_hidden_subagent == true` -> todos os subagentes somem (escondidos da lista principal, sem pai visível para o dropdown). O mesmo ocorre ao arquivar o pai (`listing.archived` não chama `subagent_dropdown`), e subagentes deletados continuam aparecendo dentro do dropdown (`threads_by_key(&self.threads)`).
  2. `ConfirmDeleteThreads` e `ReloadChat` não encerram/removem `self.orch.live` (nem limpam `views`, `ui_state`, `delivery`, `armed`, `draft_objective`, `recovery_choices`, `inspecting_task`, `expanded_groups`), vazando servidor HTTP `Bridge` e processos filhos até fechar o app.

#### C9. `strip_coordinator_kickoff` falha em títulos achatados (Claude/Antigravity) e vaza `<prumo-orchestration>`
- **Arquivos:** `src/orchestration/teams.rs:376-390`, `src/sources/claude_sessions.rs:376-380`, `src/sources/agy_sessions.rs:192`, `src/ui/widgets.rs:501-522`, `src/ui/transcript/mod.rs:370-396`, `src/app/pane_tabs.rs:51-62`, `src/ui/sidebar/entry.rs:59`, `src/app/updates.rs:508-518`
- **Mecanismo:**
  1. `ORCH_BLOCK_START` exige `"\n\n<prumo-orchestration>"`, mas `claude_sessions.rs:376` e `agy_sessions.rs:192` achatam títulos com `split_whitespace().collect().join(" ")`, removendo quebras de linha e vazando `<prumo-orchestration> [Modo Orquestração...` na sidebar.
  2. Não verifica fechamento `</prumo-orchestration>`, falha com `\r\n`, não é aplicado em tooltip (`widgets.rs:511-522`), cabeçalho (`transcript/mod.rs:370-396`), abas (`pane_tabs.rs:51-62`), drag payload (`entry.rs:59`) nem toast (`updates.rs:508-518`).
  3. Para origens Issue/PR (`run.rs:137-177`), `untrusted_context` coloca o banner `[DADO NÃO CONFIÁVEL ...]` antes do bloco, expondo-o na bolha e no título.

---

### 3.2 Altos (I/O bloqueante na UI, vazamentos, políticas/cargos quebrados e falhas de UI/Sidebar)

#### A1. Cargos em texto livre + contradições entre editor, `Testar` e política em runtime
- **Arquivos:** `src/ui/orchestration_teams.rs:21-28, 298, 403-489, 515-527, 611-651`, `src/orchestration/driver_policy.rs:38-149, 181-199, 253-264`, `src/orchestration/policy.rs:2, 39, 111-123, 166-174`, `src/app/orchestration/run.rs:76, 91-102`, `src/app/orchestration/panels.rs:75-82`
- **Mecanismo:**
  1. Novo cargo gera `id = name.to_lowercase().replace(' ', "-")` mantendo acentos; `eq_ignore_ascii_case` falha em maiúsculas/minúsculas acentuadas (`"IMPLEMENTAÇÃO"` vs `"Implementação"`) ou se o LLM omitir acentos -> cai silenciosamente em `RoleSpec` vazio (ignora modelo, esforço, fallbacks, permissões).
  2. `role.instructions` vai no kickoff do coordenador mas **nunca** é injetado no prompt do subagente (`core.rs:291-304`).
  3. Editor permite apagar `Coordenação` (quebrando `role_overrides_for_session`, que procura literalmente `"coordenacao"`), apagar todos os papéis (`roles: []`), deixar nomes vazios ou duplicados.
  4. `DraftRole` omite `fallbacks`, `capabilities`, `can_delegate` e `fresh_session` -> cargos novos nascem sem nenhuma flag; cargos editados preservam `capabilities` ocultas (ex.: mudar `Interface` para `Codex` fica verde em `Testar`, mas falha/troca em runtime porque `default_capabilities_for` só dá `UiDesign` a Antigravity/Claude).
  5. **Troca silenciosa indevida:** `driver_policy.rs:108-149` re-roda `select_target` com `explicit_target: None` e sobrescreve `req.target`, podendo inclusive escolher provider **fora** de `role.fallbacks` (porque `preference_rank` só ordena com `usize::MAX`, não filtra). Além disso, todos os campos de candidato (`project_allowed`, `account_authorized`, `model_exists`, `quota_*`, `enforceable_permissions`) são constantes hardcoded em `driver_policy.rs:74-101`.
  6. **Clamping silencioso de limites:** editor permite `max_tasks: 1..=48` e `max_depth: 1..=4`, mas `run.rs:76` congela com `TeamLimits::default()` (`12` e `2`).
  7. **Padrão do projeto ignorado:** armar orquestração em `panels.rs:75-82` pega `active_teams().first()` em vez de `default_for(&cwd)` (e pode cair em `"desenvolvimento"` mesmo se arquivada).

#### A2. Subprocessos, rede e SQLite síncronos rodando na thread da UI
- **Arquivos:** `src/orchestration/driver_policy.rs:69-72`, `src/orchestration/driver_ui.rs:257`, `src/app/orchestration/delivery.rs:156-158, 365-455`, `src/app/orchestration/memory_metrics.rs:30, 108-113, 250`, `src/app/orchestration/run.rs:88, 120, 241, 312, 335, 421`, `src/sources/account.rs:88-96`
- **Mecanismo:**
  - `Driver::poll` chama `self.factory.account(...)` para *todo* agente a cada `delegate_task` (`claude auth status --json`, timeout 30s, + `codex app-server`), bloqueando a UI e podendo estourar `bridge::CALL_TIMEOUT` (30s).
  - `delivery.rs` executa `git checkout/add/commit/push`, `gh pr list/create`, `gh run list` e montagem de candidata dentro de `App::ui()`.
  - `memory_tab_section` executa `Path::canonicalize()` e **2 queries SQLite por frame** enquanto a aba está aberta.

#### A3. Vazamento permanente de git worktrees e fallback silencioso para o repo principal
- **Arquivos:** `src/orchestration/driver_ui.rs:241-264`, `src/app/orchestration/delivery.rs:438-444`, `src/orchestration/workspace.rs:191-201`, `src/orchestration/projection.rs:141`
- **Mecanismo:** Worktrees (`worktrees/<uuid>-s<N>`) e candidatas (`candidates/<uuid>`) são criados com `git worktree add --detach` e **nunca** removidos (`git worktree remove` / `prune` não existem no código). Se `create_worktree` falhar, `prepare_session_cwd` engole o erro e executa o subagente direto no diretório real do projeto sem avisar.

#### A4. Ponte HTTP (`bridge.rs`): DoS pré-auth, `Origin: null` e chamadas fantasma após timeout
- **Arquivos:** `src/orchestration/bridge.rs:23, 34-37, 91, 123-164, 219-236`, `src/mcp_hub/http.rs:9, 20-26, 87-91`, `src/orchestration/driver.rs:353-363`
- **Mecanismo:**
  1. `http::read_request` lê até **64 MiB** antes de validar `Origin`, caminho ou `Authorization`, com criação ilimitada de threads OS por conexão.
  2. `bridge.rs:148` aceita `Origin: null` e não valida `Host`.
  3. Quando uma chamada MCP dá timeout de 30s (`bridge.rs:233-236`) porque `Driver::poll` estava pausado ou bloqueado, o `Incoming` fica na fila `bridge.rx` e é executado depois como efeito colateral fantasma (com resposta descartada silenciosamente em `bridge.rs:36`).
  4. Todas as 7 ferramentas MCP são expostas para qualquer sessão (raiz ou filha).

#### A5. Bugs graves de interação e layout na UI, Sidebar e ciclo de vida do app
- **Arquivos:** `src/ui/sidebar/orchestration_group.rs:71-107, 178-184, 225-238`, `src/ui/rail.rs:18, 131-143`, `src/ui/transcript/mod.rs:81-92, 388-392`, `src/ui/orchestration.rs:173-208`, `src/app/orchestration/mod.rs:237-264`, `src/app/orchestration/commands.rs:21-93, 142-147`, `src/app/orchestration/panels.rs:20-37, 419-421`, `src/app/mod.rs:793-798`, `src/app/ui_shell.rs:56, 89`, `src/app/pane_tabs.rs:104-110`, `src/app/orchestration/run.rs:181-194, 440-489`, `src/app/chats.rs:145-158`
- **Mecanismo:**
  1. **Clique em subagente ao vivo nunca funciona:** `driver_ui.rs:224` gera `task_label` minúsculo (`"t1"`), mas `orchestration_group.rs:230` chama `.strip_prefix('T')`. Além disso, `OpenTaskChat` não seleciona o chat pai, então o painel lateral fica mostrando outro chat.
  2. **Glifos quebrados:** `orchestration_group.rs:83, 90` usa `"▸"`/`"▾"` (viram quadrados no egui; usar `widgets::collapse_arrow`).
  3. **Dropdown não colapsa quando um filho está selecionado** (`is_open = child_selected || expanded_groups.contains(parent_id)` em `orchestration_group.rs:71-107`).
  4. **Estouro de `TOOLBAR_WIDTH`:** `rail.rs:18` reserva 118 px (4 botões), mas com Orquestração ativa há 5 botões (148 px), invadindo 30 px sobre o título da conversa.
  5. **Botões mortos em chat ocioso e pós-término:** `view_or_idle` usa `RunStatus::Paused`, exibindo `Retomar`/`Cancelar` inoperantes; `Completed` ainda mostra `Cancelar` vermelho; depois de cancelar/concluir, `orch.views` nunca libera o chat para armar nova execução.
  6. **`running_chats()` ignora subagentes vivos** (`app/mod.rs:793-798`): `keep_awake`, confirmação ao fechar janela e confirmação ao fechar aba não protegem execuções com filhos ativos.
  7. **Dessincronias ao reiniciar/rekey/enfileirar:** `start_orchestration_run` (`run.rs:181-194`) não reinicia backend se `chat.private_mcp` ainda tiver token velho de uma execução pausada; `rekey_orchestration` (`run.rs:440-489`) não reindexa `orch.metrics` nem `orch.pending`; `send_chat` (`chats.rs:145-158`) notifica `Driver` mesmo quando o turno só entrou na fila do chat.

---

### 3.3 Médios (subsistemas parcialmente ligados ou no-op em runtime + polimento de UI)

#### M1. `Scheduler`, delegação recursiva (nível 2), `send_message` e `submit_result` desconectados do `Driver`
- **Arquivos:** `src/orchestration/core.rs:174-178, 291-304`, `src/orchestration/state.rs:86`, `src/orchestration/scheduler.rs:97, 144-253, 341-378, 490-528`, `src/orchestration/driver_policy.rs:156-169, 203-238`, `src/orchestration/driver.rs:442-510, 531`, `src/orchestration/signals.rs:89-95`, `src/orchestration/mcp.rs:153-170, 207-236, 319-323`
- **Mecanismo:**
  1. `Orchestrator` usa `SessionKey(1)` para raiz e `Scheduler` usa `SessionKey(0)` -> qualquer chamada não-raiz em `sched.delegate` ou `sched.send_message` falha por chave desconhecida.
  2. `core.rs:174-178` bloqueia delegação de qualquer sessão `!= root`, e `core.rs:301` escreve `"Não delegue esta tarefa a outro agente."` em todo prompt filho — contradizendo `can_delegate: true` e `should_grant_child_bridge` (que também não checa profundidade real da sessão).
  3. `dispatch_ready`, `set_session_busy`, `park_waiting_for_children`, `submit_result` e `cancel_subtree` do `Scheduler` nunca são chamados fora de testes -> `max_concurrent_per_run`, `max_concurrent_per_account`, `max_turns`, `max_attempts_per_task`, `active_budget_ms`, `fresh_session` e DAG (`depends_on` nem está em `mcp.rs`) não são aplicados em runtime.
  4. `apply_delegation_policy` muta `Scheduler` **antes** do check de idempotência (`request_id`) e do `checkpoint()` -> retries idempotentes vazam vagas no `Scheduler` e podem causar `Conflict` se o destino mudar.
  5. `SendMessage` (`driver.rs:455-477`) grava na inbox do `Scheduler` que nada lê, engole erro com `let _ =`, aceita sessão fechada e responde `"queued"`.
  6. `SubmitResult` (`driver.rs:478-510`) descarta `tests`, `files` e `pending` (`get_result` é só alias de `get_status`), `task_prompt` nunca informa o `attempt_id` (`aN`) ao filho, `driver.rs:362` mata a sessão filha logo após responder a tool call (no meio do turno), e aceita `Canceling` devolvendo `accepted: true`.
  7. Detalhes de validação no MCP: `cancel_task.reason` descartado; `delegate_task.target` sensível a maiúsculas (`"Codex"` rejeitado); `core.rs:184` mede `MAX_REQUEST_CHARS` em bytes UTF-8 em vez de `chars().count()`.

#### M2. Memória, Issue/PR, Métricas, Orientação humana e `LinkIndex` incompletos
- **Arquivos:** `src/app/orchestration/memory_metrics.rs:30-37, 68-179, 250`, `src/app/orchestration/run.rs:137-176, 265-305, 526-528`, `src/orchestration/driver_ui.rs:339-346, 407-426`, `src/orchestration/links.rs:27, 40-101`, `src/orchestration/teams.rs:55-63, 281-302`
- **Mecanismo:**
  - `MemoryStore` aprovado nunca é injetado em `coordinator_kickoff` ou nos subagentes; `dirty_files` vem de uma entrada arbitrária de `orch.delivery.values()` (pode ser de outro projeto); `revision` é hardcoded `"HEAD"`; `editing_id` global vaza entre projetos; erros de DB são descartados.
  - Modos `Issue #` e `PR #` no lançador não consultam GitHub (`repo: "local"`, `body: ""`, número inválido vira `#0`).
  - `MetricsLedger` não é persistido em disco (reseta a cada abertura; `promotable` nunca acumula), grava `active_ms: 0` na raiz, `wait_ms: 0`, `accepted_first_review: None`, e soma `chat.context.0` como se fossem tokens do turno.
  - `send_task_guidance` (`driver_ui.rs:407-426`) enfileira no filho, mas `Action::CloseSession` ao fim do turno ativo mata o filho antes da orientação rodar; na UI, limpa `guidance_draft` sem checar o `bool` de retorno.
  - `answer_approval` (`driver_ui.rs:339-346`) permite aprovar tarefas em `TaskState::Canceling`, e na aba `Aprovações` não mostra `task`/`attempt` nem opções para `RequestKind::Questions`.
  - `LinkIndex`: `save()` silencia falhas retornando `Ok(())`; `rekey_root` com `new_root_id` vazio apaga os filhos; `task_label` (`"t2"`) reinicia numa segunda execução no mesmo chat e sobrescreve o vínculo da execução anterior; `groups` não separa por `Provider`.
  - `teams.json`: sem migração para prompts padrão atualizados; `TeamLimits` sem `#[serde(default)]`; erro de parse volta silenciosamente aos defaults sem backup.

#### M3. Polimento de abas, sidebar e i18n
- **Arquivos:** `src/ui/orchestration.rs:118-136, 334-344, 428-521`, `src/orchestration/projection.rs:112-113, 132-140, 182-188`, `src/ui/sidebar/mod.rs:345, 434-440, 500, 551-562`, `src/ui/sidebar/compact.rs:240-269`, `src/app/orchestration/panels.rs:134, 170-190, 360-394, 419-498`, `src/app/orchestration/delivery.rs:273-278, 391-452`, `src/ui/orchestration_teams.rs:195-221, 458-527, 643`
- **Mecanismo:**
  - `Conversa da tarefa` renderiza fora do `match tab` e fica colada no rodapé em todas as abas.
  - `waiting_count()` conta em dobro tarefas com aprovação pendente; `task.model` mostra modelo global em vez do override do papel; `Quadro` fica em branco sem estado vazio; `Saved runs` mostra apenas 12 chars de UUID sem projeto/data/equipe; `Branch:` + `Base:` estoura `MIN_SIDE_PANE` (320 px); `orchestration_strip` aparece até em chats read-only; `orch.last_error` é global entre chats.
  - Sidebar: contador de projeto colapsado inclui subagentes ocultos; busca duplica subagentes (aparecem na lista e dentro do dropdown com todos os filhos); sidebar compacta (`compact.rs`) ignora agrupamento; links órfãos sem thread ficam como `"(ao vivo)"` para sempre; ícone da rail não mostra badge de aprovação/execução ativa.
  - Editor de equipes: trocar de equipe descarta alterações sem aviso; digitar em `new_role_*` e clicar `Salvar` sem `+` perde o cargo; textos fixos em PT-BR quando `Language::En` (`panels.rs:134`, `orchestration_teams.rs:643`, `delivery.rs:391-452`, `run.rs:73, 127`).

---

## 4. Três escopos propostos (metodologia `/tarefa-ambiciosa`)

| Escopo | O que resolve | Mudança de abordagem |
|---|---|---|
| **Escopo 1 — Original (Cargos + Editor de Equipes)** | **C3, C6, A1** (parte de cargos/editor): arquétipo estruturado (fixo ou híbrido), `Coordenação` protegida, `role` estruturado em `Task` (fim do `parse_role_from_prompt`), injeção de `role.instructions` no subagente, erro explícito em `role` desconhecido no MCP, correção de `+ Nova equipe`, validação de duplicatas/limites e `default_for(&cwd)`. | Trocar strings livres + `unwrap_or_else` silencioso por tipos estruturados e validação explícita no editor e no MCP. |
| **Escopo 2 — Causa raiz / Endurecimento do fluxo real (Recomendado)** | Tudo do Escopo 1 **+** **C1, C2, C4, C5, C7, C8, C9, A2, A3, A4, A5**: limpeza segura + `git worktree remove/prune`, bloqueio de commit no repo principal + `PublishApproval` real + `ci_status` exato, `external_root` sem deadlock + `Pause -> Resume`/`Reopen` ligados ao chat visível com `FrozenTeam` no SQLite, zero I/O bloqueante na UI, `bridge.rs` endurecido, compositor unificado quando armado, sidebar/dropdown/títulos/toolbar/botões ociosos/`running_chats()` corrigidos. | Tratar cada fronteira (UI <-> `PrumoApp` <-> `Driver` <-> `Store` <-> Git) como invariante testado: zero fallback silencioso, zero subprocesso/SQLite por frame na UI, limpeza determinística de recursos. |
| **Escopo 3 — Ambicioso (Orquestração 100% real)** | Tudo do Escopo 2 **+** **M1, M2, M3**: unificar `Orchestrator` + `Scheduler` num só espaço de `SessionKey` (concorrência, `max_turns`, `max_attempts_per_task`, `active_budget_ms`, DAG `depends_on`, recursão nível 2 real, `send_message` entregando de fato, `submit_result` completo sem matar filho no meio do turno); `MemoryStore` injetado nos prompts com staleness por projeto; `Issue #`/`PR #` via `gh` real + update de PR + `fresh_session`; `MetricsLedger` persistido com métricas reais; migração de `teams.json`; polimento completo de abas/sidebar/i18n. | Substituir módulos isolados + adaptadores finos por uma máquina de estados única e workers assíncronos cobertos por testes ponta a ponta com fakes de CLI/Git/GH. |

---

## 5. Verificações que ainda não existem (criar PRIMEIRO)

Antes de corrigir cada bloco, criar o teste automatizado que reproduz o defeito (falha antes, passa depois):

1. **Cargos e segurança de `role`:**
   - Payload não confiável no `context` contendo `"Papel: Implementação"` **não** concede ponte MCP nem altera modelo/esforço.
   - `delegate_task` com `role` ausente ou fora da equipe retorna erro explícito listando os papéis válidos.
   - `role.instructions` chega ao prompt do executor; `+ Nova equipe` -> `Salvar` preserva `Coordenação` e limites padrão; `Coordenação` não pode ser apagada.
2. **Limpeza e worktrees:**
   - `preview_cleanup` em diretório contendo `teams.json`, `links.json`, `memory.sqlite`, `<run>.sqlite` ativo e `worktrees/` **nunca** marca os arquivos de configuração/ativos para remoção e lista worktrees/candidatas órfãs com remoção segura.
3. **Entrega Git/GitHub:**
   - Commit bloqueado sem candidata montada e revisão válida.
   - `PublishApproval::verify` rejeita quando branch/base/candidata muda entre prévia e confirmação.
   - `CliGitHubService::ci_status` (ou parser extraído) retorna `CiVerdict::Pending` quando existem runs no JSON mas nenhum tem `headSha == commit_sha`.
4. **Ciclo `external_root` + Pausa/Retomada + Reabertura:**
   - Falha em enviar entrega ao chat externo não trava `root.busy` nem confirma entrega no SQLite.
   - `Driver::shutdown` e `Driver::cancel_task` funcionam com `slots` vazio em `external_root`.
   - `Pause -> Resume` (com e sem tarefas incertas) e `reopen_saved_run` preservam `FrozenTeam` (via `Store::set_metadata`), restauram `root_id` (`SessionKey(1)`) e ligam no chat visível.
5. **UI e Sidebar:**
   - Deletar ou arquivar o chat coordenador faz os subagentes voltarem a aparecer (ou não somem silenciosamente) e encerra `orch.live`.
   - Clique em subagente ao vivo com `task_label = "t1"` seleciona o chat pai e abre `Conversa da tarefa`.
   - `strip_coordinator_kickoff` limpa títulos achatados em 1 linha (`"... <prumo-orchestration> ..."`), preserva texto normal sem tag de fechamento e não vaza no tooltip/cabeçalho/aba.
   - `TOOLBAR_WIDTH` comporta os 5 botões quando `orchestration_enabled == true`.
   - Armar orquestração usa `teams.default_for(&cwd)` e o envio unificado no compositor dispara a orquestração.

---

## 6. Contrato da tarefa e ordem sugerida de execução (1 commit por fatia)

### Contrato
- **Objetivo:** eliminar falhas silenciosas, riscos de perda de dados/segurança e travamentos da orquestração dentro do escopo escolhido pelo usuário.
- **Limites:** respeitar todas as regras da seção 1 (<= 800 linhas/arquivo, CRLF, zero OAuth, zero cota real sem pedido, zero `git push`/merge sem pedido).
- **Pronto significa:** cada defeito do escopo tem teste de regressão dedicado; zero fallback silencioso de `role`/worktree/cleanup/commit; zero subprocesso/SQLite por frame na thread da UI; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` verdes.

### Andamento

- **Fatia 1 — concluída (15/12/2026):** `c7eb21f` (arquétipos em `orchestration/roles.rs`, migração de `teams.json`, teto do app em `TeamLimits::app_ceiling`), `bdfbe54` (papel e objetivo estruturados em `Entry::TaskCreated`/`Task`, `delegate_task` exige `role` e recusa papel desconhecido, instruções do papel no prompt do executor, troca automática só para alternativas do papel) e `c61917b` (editor com arquétipos, Coordenação fixa, validação ao salvar, `+ Nova equipe` com rascunho preenchido, `default_for(&cwd)` ao armar). Cobre C3, C6 e A1 (o A1.5 continua com candidatos fixos no código, como `account_authorized`, e o `account(...)` síncrono, que ficam para a Fatia 4).

- **Editor validado no app (15/12/2026):** build de debug isolado com `PRUMO_DEV_DIR`. `+ Nova equipe` abre preenchida, a recusa aparece em vermelho, o papel digitado sem `+` entra ao salvar e o `teams.json` grava o arquétipo.
- **Fatia 2 — concluída (15/12/2026):** `9ae4b1e` (limpeza só lista bancos de execuções fechadas e worktrees/candidatas órfãs, `workspace::remove_worktree`, falha ao criar worktree de tarefa não cai mais na pasta do projeto) e `02c2eb1` (commit exige candidata + revisão válida e recusa checkout principal, aprovação guardada para push/PR, reset ao remontar, `parse_ci_runs` sem falso-verde, `gh pr edit` em PR existente, `RemoteError::Ambiguous` em erro de rede, `collect_changeset` contra a revisão base). Ficaram de fora do C2.6: `allowed_prefixes`/`PathReservations` (sem reserva de caminhos por tarefa ainda) e o veredito de revisão amarrado a uma sessão revisora real (`reviewer: SessionKey(u64::MAX)` continua manual) — entram na Fatia 6.
- **Fatia 3 — concluída (15/12/2026):** `b06ab34` (C4: entrega à raiz externa só confirmada no diário quando a conversa visível começa o turno; envio recusado volta à fila com espera; `shutdown`/`cancel_task`/`open_children` com `slots` vazio), `616b0ed` (C5: `Driver::pause` fecha só as filhas e mantém o `.sqlite`; `resume` vale para execução em memória; `reopen_external` sem raiz escondida, ligada à conversa do diário ou à selecionada do mesmo projeto, recusando conversa com execução ativa; `FrozenTeam` e `BaseSnapshot` nos metadados; `RunState::ROOT` no resumo; `Scope` tolera executor deslogado e HEAD movido, que vira aviso), `acef96d` (C8/A5.6: apagar ou recarregar a raiz pausa ou cancela a execução e limpa o estado da conversa; `running_chats` conta execuções com filhas abertas) e `6a17f74` (A4.1–A4.3: corpo lido só depois de origem, `Host`, caminho e credencial, teto de 4 MiB, 16 conexões, `Origin: null` recusado, chamada vencida abandonada atomicamente). Descoberta real (Codex e OpenCode) conecta na ponte endurecida. Ficou para a Fatia 4: o A4.4 (ferramentas por sessão), junto com o M1, que mexe na mesma delegação recursiva.
- **Fatia 4 — concluída (15/12/2026):** `c32ae2f` (Entrega: montar candidata, commit, push, PR e CI em thread, botões desligados com indicador enquanto rodam), `30539f7` (worktree da tarefa criada em thread; o `SendTask` espera numa fila e só confirma quando a sessão abre; interromper/fechar/pausar descarta e remove a worktree sem uso), `ee671e0` (`AccountCache` lê as contas de Claude e Codex em segundo plano, com validade de 10 min; `account_authorized` real na política; iniciar e reabrir esperam as contas como `Deferred`, sem travar), `9e6ec73` (aba Memória com lista em cache e id do projeto memorizado) e `b4ba141` (A4.4: credencial com lista de ferramentas; a raiz não vê `submit_result`). Continuam na thread da interface, por serem uma vez por clique e locais: o `git status`/`inspect_base` e o `canonicalize` ao iniciar, e a abertura do `.sqlite` ao reabrir.
- **Fatia 5 — concluída (15/12/2026):** `60a398a` (sidebar: subagente clicável, que seleciona o pai e abre a tarefa, com `parse_task_label` aceitando `t1`/`T1`; seta de `widgets::collapse_arrow`; grupo que fecha de verdade; conversas apagadas e arquivadas fora de `existing_root_ids`/`threads_by_key`), `a687882` (o bloco `<prumo-orchestration>` sai de qualquer posição do título, inclusive no formato achatado antigo, na sidebar, no cabeçalho da transcrição e nos avisos), `f6f3ed6` (conversa sem execução mostra "Ociosa" em vez de "Pausada", sem Cancelar morto; execução concluída ou cancelada volta ao lançador; barra com largura para cinco botões) e `29b9cb0` (C7/A5.7: com a conversa armada, o envio pelo compositor inicia ou adia a execução com o texto como objetivo, e o lançador perdeu o campo próprio e o Iniciar; mensagem que entra na fila da raiz ocupada só avisa o núcleo quando o turno dela começa; a troca de id da raiz leva a fila, as métricas e os comandos pendentes).

- **Fatia 6 — entregas e revisão (15/12/2026).** `4b27824` integrou ao núcleo a fila de tarefas, as dependências, as vagas, a delegação recursiva, as mensagens e os resultados (M1). `378cf2b` integrou a memória aos pedidos, persistiu as métricas e ajustou orientação, aprovações e vínculos. `1188310` passou a ler issues e PRs via `gh` em segundo plano (M2). `3798862` ajustou abas, sidebar, traduções e confirmação de descarte no editor de equipes (M3).
- **Retomada (C5)** — `993b9e7` envia o resumo aprovado pela conversa visível e avisa o núcleo quando o turno começa. Se a conversa estiver ocupada ou recusar o envio, a faixa informa o erro e o resumo continua disponível. O teste `resumo_de_retomada_so_e_consumido_quando_a_conversa_visivel_aceita` reproduziu a falha antes da correção e cobre nova tentativa sem alterar o rascunho.
- **Validação local** — `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passaram (855 testes aprovados, 32 ignorados). O teste novo usa um backend simulado. O critério de envio é o início do turno em `ChatSession`, sem esperar a resposta do provedor.

#### Fechamento da Fatia 6

As seis pendências da revisão foram tratadas em 15/12/2026.

1. **Sessão nova (M1).** Antes de conceder a ponte, o despacho consulta `fresh_session` no papel da equipe congelada. Recusa conversas com histórico, atividade, envio pendente, ID vazio ou ID já usado pelo mesmo provedor na execução.
2. **Tempo ativo (M1).** `active_budget_ms` limita a soma dos turnos da raiz e dos executores. Dois turnos paralelos de 10 s consomem 20 s. A espera pela confirmação do envio, a pausa e a ociosidade ficam de fora. O diário permite reconstruir o consumo até o último registro. Ao esgotar o tempo, o núcleo bloqueia novas delegações e cancela a execução. Cada tentativa conserva seu prazo próprio. Diários anteriores sem o novo campo mantêm os limites originais.
3. **Primeira revisão (M2).** Ao montar a candidata, a entrega guarda o identificador do último turno de cada sessão que forneceu alterações. O primeiro parecer independente com evidência para o hash atual registra o aceite ou a reprovação desses turnos em `metrics.jsonl`. Revalidar preserva o primeiro resultado. Sem parecer aplicável, o valor continua ausente.
4. **Gravação na troca de ID (M2).** Falhas ao salvar métricas e vínculos aparecem no status e na conversa de destino. Os dois avisos podem coexistir.
5. **Vínculos (M2).** A chave da raiz e o estado de expansão usam provedor e ID. Quando um vínculo antigo não identifica o provedor e há dois pais possíveis, o filho continua visível fora do grupo.
6. **Erros por conversa (M3).** Mensagens de erro acompanham o ID da conversa e saem ao encerrá-la. O aviso de leitura do arquivo de equipes continua global.

**Validação do fechamento.** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passaram com 860 testes aprovados e 32 ignorados. A validação local usou relógio controlado e sessões simuladas, sem consumir cota de provedores.

### Ordem recomendada (começar por 1 caso representativo e expandir só depois de verde)

1. **Fatia 1 (Caso representativo — Escopo 1):** Cargos estruturados (arquétipo + proteção de `Coordenação`), `role` estruturado em `Task` (remove `parse_role_from_prompt`), injeção de `role.instructions` no subagente, erro explícito em `role` desconhecido no MCP, correção de `+ Nova equipe` e `default_for(&cwd)`.
2. **Fatia 2 (Integridade de dados e entrega — Escopo 2):** `preview_cleanup` seguro + limpeza de worktrees (`git worktree remove/prune`) + bloqueio de fallback para repo principal; bloqueio de commit sem candidata/revisão + `PublishApproval` real + fix do falso-verde em `ci_status` + reset de estado ao remontar candidata.
3. **Fatia 3 (Ciclo de vida `external_root`, Pausa/Retomada, Reabertura e `bridge.rs` — Escopo 2):** corrigir confirmação/deadlock de entrega externa, `shutdown`/`cancel_task`/`open_children`, persistir `FrozenTeam` em metadata SQLite, religar `reopen_saved_run` ao chat visível, `SessionKey(1)` em `reconcile::summary`, limpeza ao deletar/recarregar chat, `running_chats()` cobrindo filhos, e endurecimento de `bridge.rs` (limite pré-auth, `Origin: null`, descartar timeouts).
4. **Fatia 4 (Zero I/O na UI — Escopo 2):** cache/background worker para `account(...)`, `git`/`gh` na aba `Entrega`, `create_worktree`, e cache por `cwd`/revisão na aba `Memória`.
5. **Fatia 5 (UI, Compositor e Sidebar — Escopo 2):** unificar envio no compositor quando armado, corrigir clique em subagente (`"t1"` + selecionar pai), trocar `▸`/`▾` por `widgets::collapse_arrow`, corrigir colapso do dropdown, filtrar deletados/arquivados em `existing_root_ids` e `threads_by_key`, corrigir `strip_coordinator_kickoff` em títulos achatados + todos os pontos de exibição, corrigir `TOOLBAR_WIDTH` e botões mortos em chats ociosos.
6. **Fatia 6+ (Somente se Escopo 3):** unificar `Scheduler` + `Orchestrator` (mesmo `SessionKey`, concorrência, DAG, recursão nível 2, `send_message`, `submit_result`), injetar `MemoryStore`, buscar `Issue #`/`PR #` via `gh`, persistir `MetricsLedger` real, migração de `teams.json` e polimento final de abas/compact sidebar/i18n.

---

## 7. Notas rápidas de armadilhas já conhecidas

- `src/app/mod.rs` tem **800 linhas** (no limite) — extraia para `src/app/orchestration/*.rs` ou `src/app/actions.rs` em vez de crescer `mod.rs`.
- `ChatSession` expõe `uses_working_directory()` (não `is_alive()`, que fica em `ChatBackend`).
- `Orchestrator` inicia raiz em `SessionKey(1)` (`RunState::ROOT`), enquanto `Scheduler::new` inicia em `SessionKey(0)` — se unificar (Escopo 3), alinhe ambos para `SessionKey(1)` de uma vez.
- No PowerShell 5.1 deste ambiente, não use `&&` nem `||` (use `;` e cheque `$LASTEXITCODE`) e reconverta `.rs`/`.md` alterados para CRLF após `cargo fmt`.
