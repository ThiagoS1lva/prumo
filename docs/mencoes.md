# Prumo: autocomplete de arquivos com `@`

Plano de implementação do autocomplete de menções a arquivos do projeto (`@caminho`) no compositor, para os dois chats (Claude e Antigravity). Por ser uma feature nova relevante, entra em uma próxima minor (`0.6.0`), seguindo o versionamento do `CLAUDE.md`.

## Escopo

**Entra:**

- gatilho `@` em qualquer posição do texto do compositor (suportando várias menções na mesma mensagem);
- listagem assíncrona dos arquivos do projeto (via `git ls-files` em repositórios Git, respeitando `.gitignore`, com fallback de caminhada de pastas fora do Git);
- busca e ranqueamento por nome do arquivo e caminho relativo (sem acentos, case-insensitive, com correspondência fuzzy simples);
- popup acima do cartão do compositor no mesmo padrão visual do menu `/` (`style::popover_frame()`), com navegação por teclado (`↑`, `↓`, `Enter`, `Tab`, `Esc`) e clique;
- destaque visual de `@caminho` no compositor (preservando o texto exato).

**Fica fora (pode ir para "Depois" se fizer falta):**

- ler e embutir o conteúdo do arquivo no prompt (o `@caminho` vai no texto para o próprio agente ler com suas ferramentas nativas, sem duplicar contexto nem inflar o JSONL);
- menção de intervalos de linha (`@arquivo:10-20`) — hoje já existe o fluxo de "Citar linhas" no painel Alterações;
- menção de símbolos de código (`@funcao`) ou arquivos fora da pasta do projeto.

## Decisões

| Tema | Decisão |
| --- | --- |
| Formato enviado | Texto literal `@caminho/relativo` com barras `/` (mesmo no Windows). Se o caminho tiver espaços, completar como `@"pasta com espaco/arquivo.rs"`. Tanto o Claude (`stream-json`) quanto o Antigravity (`agy acp`) resolvem caminhos relativos ao `cwd` da conversa. |
| Fonte da lista (Git) | `git --no-optional-locks ls-files --cached --others --exclude-standard -z` na raiz do projeto. Respeita `.gitignore`, não disputa lock do índice com outras ferramentas e é rápido mesmo em repositórios médios. |
| Fonte da lista (sem Git) | Caminhada recursiva em `std::fs::read_dir` ignorando pastas pesadas conhecidas (`.git`, `node_modules`, `target`, `dist`, `build`, `.next`, `.venv`, `__pycache__`, `.cache`), com teto de segurança (10.000 arquivos e profundidade máxima 12). |
| Thread e cache | A listagem **sempre roda em thread de fundo**, nunca na thread da UI. Cache em memória por `PathBuf` do projeto com TTL curto (30 s); se vencer ou o projeto mudar, recarrega em segundo plano mantendo a lista anterior visível enquanto atualiza. |
| Gatilho `@` | Ativa quando o cursor está num token que começa com `@`, precedido pelo início do texto, espaço, quebra de linha ou pontuação de abertura (`(`, `[`, `{`, `"`, `'`). **Ignora emails** (caractere alfanumérico, `.`, `_`, `+` ou `-` antes do `@`). |
| Convivência com `/` | O menu `/` só ativa no início da primeira linha; se `/` estiver aberto, `@` não abre. Fora isso, `@` funciona em qualquer linha e permite várias menções na mesma mensagem. |
| Ranqueamento | Prioridade: (1) prefixo do nome do arquivo, (2) substring no nome do arquivo, (3) fuzzy no nome do arquivo, (4) substring no caminho relativo, (5) fuzzy no caminho relativo. Desempate: arquivos alterados no Git (se disponíveis no `GitStatus`/painel), depois caminho mais curto e ordem alfabética. |
| Visual do popup | `egui::Area` em `Order::Foreground` com `style::popover_frame()`, ancorada em `Align2::LEFT_BOTTOM` a 6 px acima do cartão do compositor (mesmo padrão do menu `/`). Máximo de 40 linhas renderizadas por consulta. Cada linha mostra o nome do arquivo em `TEXT_PRIMARY` (mono) e a pasta relativa em `TEXT_MUTED`. |
| Teclado | Mesmas regras do menu `/`: `↑`/`↓` navegam com rolagem automática, `Enter` e `Tab` completam e inserem um espaço ao final, `Esc` fecha e grava `dismissed` para aquele token (não reabre até editar o termo ou mover o cursor). |

## Arquitetura

### 1. `src/sources/files.rs` (novo)

- `pub struct ProjectFile { pub path: String, pub name: String, pub dir: String }`
  - `path` sempre com `/` (ex.: `src/ui/composer.rs`), `name` = `composer.rs`, `dir` = `src/ui` (vazio na raiz).
- `pub fn list_project_files(dir: &Path) -> Vec<ProjectFile>`
  - Tenta `git --no-optional-locks ls-files --cached --others --exclude-standard -z` (com `CREATE_NO_WINDOW`). Se falhar ou não for repositório Git, cai na caminhada recursiva com lista de exclusões e teto de 10.000 itens.
- `pub fn filter_files<'a>(files: &'a [ProjectFile], query: &str, limit: usize) -> Vec<&'a ProjectFile>`
  - Normaliza `query` (minúsculas, sem acentos, `\` → `/`). Com `query` vazia, devolve os primeiros `limit` arquivos (dando preferência a arquivos na raiz / mais rasos).

### 2. Cache assíncrono em `src/app.rs`

- `FileIndexEntry { files: Arc<Vec<ProjectFile>>, loading: bool, at: Option<Instant> }` num `HashMap<PathBuf, FileIndexEntry>` no `PrumoApp` + canal `(PathBuf, Vec<ProjectFile>)` sondado a cada quadro (`poll_file_index`).
- `ensure_project_files(&mut self, dir: &Path, ctx: &egui::Context)`: dispara uma `std::thread::Builder::new().name("files")` quando não há entrada ou quando o TTL (30 s) expirou e não há carga em andamento. É chamada assim que o gatilho `@` é detectado (não precisa indexar projetos que nunca usam `@`).

### 3. Compositor em `src/ui/composer.rs`

- `pub struct MentionMenuState { pub selected: usize, pub dismissed: Option<(usize, String)>, pub last_popup_rect: Option<Rect> }` (espelho de `SlashMenuState`).
- `struct MentionTrigger { start_byte: usize, end_byte: usize, query: String }`
  - `detect_mention_trigger(text: &str, cursor_chars: usize) -> Option<MentionTrigger>`
  - `apply_mention_completion(text: &mut String, start_byte: usize, end_byte: usize, path: &str) -> usize` (devolve a nova posição do cursor em caracteres).
- Integração com `lock_focus`, `Enter`, `Tab` e `Esc` no mesmo ponto onde `SlashMenuState` já intercepta as teclas (evitando que `Enter` envie a mensagem ou que `Esc` interrompa o turno enquanto o popup de `@` está aberto).
- Popup renderizado com `style::popover_frame()`:
  - cabeçalho: ícone de pasta/arquivo, `"Arquivos em <projeto>"`, contagem (ou `"Indexando…"` se `loading && files.is_empty()`).
  - lista rolável (`auto_shrink([false, false])`, altura máxima 280 px) com `mention_file_row`.
- Destaque no `composer_markdown_layouter`:
  - reconhece tokens `@caminho` fora de blocos cercados e inline code, aplicando `accent_color` (mantendo exatamente os mesmos bytes no `LayoutJob`).

## Fases

Cada fase gera um commit com `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passando.

### Fase 1: listagem e filtro de arquivos (`src/sources/files.rs`)

- [ ] Criar `src/sources/files.rs` com `ProjectFile`, `list_project_files` (`git ls-files -z` + fallback recursivo) e `filter_files`.
- [ ] Testes unitários com pasta temporária:
  - repositório Git respeita `.gitignore` e inclui arquivos não rastreados;
  - pasta sem Git ignora `node_modules`/`target`/`.git` e respeita o teto;
  - `filter_files` ordena prefixo do nome > substring do nome > fuzzy no nome > caminho, ignora maiúsculas/acentos e aceita `\`.

### Fase 2: gatilho `@` e completamento puros (`src/ui/composer.rs`)

- [ ] Implementar `MentionTrigger`, `detect_mention_trigger` e `apply_mention_completion`.
- [ ] Testes unitários:
  - `@` no início, no meio da frase, após quebra de linha e após `(`;
  - emails (`a@b.com`, `nome.sobrenome@empresa.com`) são ignorados;
  - múltiplas menções na mesma mensagem (`compare @a.rs com @b.rs`);
  - caminhos com espaço recebem aspas (`@"pasta com espaco/x.rs" `);
  - cursor volta para logo após o espaço inserido.

### Fase 3: cache assíncrono e popup no compositor (`src/app.rs`, `src/ui/composer.rs`)

- [ ] Adicionar `FileIndexEntry`, canal e `ensure_project_files` no `PrumoApp`.
- [ ] Adicionar `MentionMenuState` ao compositor e desenhar o popup em `style::popover_frame()` com navegação por teclado e clique.
- [ ] Garantir a precedência com o menu `/`, com o envio (`Enter`) e com a interrupção de turno (`Esc`).
- [ ] Conferir no app com o config de teste (`python scripts/config_teste.py usar|restaurar`): digitar `@`, filtrar, completar com `Tab`/`Enter` e fechar com `Esc`.

### Fase 4: destaque no compositor e acabamento

- [ ] Destacar `@caminho` no `composer_markdown_layouter` (estender `markdown_layouter_preserva_texto_exato` com exemplos de `@arquivo` e email).
- [ ] Atualizar `docs/DESIGN.md` (seção de popovers do compositor) e `docs/PLANO.md` / `README.md`.

## Riscos

| Risco | Mitigação |
| --- | --- |
| Repositório muito grande (dezenas de milhares de arquivos) travar a UI | Listagem sempre em thread; `filter_files` limita a exibição a 40 itens; cache com TTL de 30 s evita reler a cada tecla. |
| Falsos positivos ao digitar emails ou anotações (`@Override`, `@deprecated`) | Fronteira obrigatória antes do `@` elimina emails; `Esc` dispensa o popup para o token atual; sem resultados, o popup não bloqueia o `Enter` de envio. |
| Conflito de teclas entre menu `/`, menu `@` e envio da mensagem | Apenas um popup pode ficar ativo por vez; ambos compartilham a mesma flag de `lock_focus`, `handled_enter` e `handled_esc`. |
| Caminhos com espaços no Windows | Completar entre aspas (`@"..."`) e validar com Claude e `agy acp` antes de fechar a fase 3. |
