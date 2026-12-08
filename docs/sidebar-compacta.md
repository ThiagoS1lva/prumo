# Sidebar compacta (três estados)

Plano de implementação da v0.22.0. Leia antes o `CLAUDE.md` (regras e armadilhas), o `docs/DESIGN.md` (seções 5, 6.2, 7 e 8) e o código citado abaixo. Este documento é o contrato: não mude decisões daqui sem anotar o motivo no fim, em "Desvios".

## Objetivo

A sidebar da esquerda passa a ter três estados:

| Estado | O que aparece | Como se chega |
|---|---|---|
| **Aberta** (hoje) | Busca, Fixadas, Projetos, Sugestões, bloco de cotas | Ícone de painel na coluna compacta, `Ctrl+Shift+B` |
| **Compacta** (novo) | Coluna de 56 px com o monograma de cada projeto, o estado das conversas e um indicador de cota | Ícone de painel no cabeçalho da sidebar aberta, `Ctrl+Shift+B` |
| **Escondida** (hoje) | Nada | Ícone Conversas da faixa, `Ctrl+B` (como hoje) |

O estado (escondida ou não, compacta ou não) e a largura da sidebar aberta ficam no `config.toml` e voltam ao reabrir o app. Trocar entre aberta e compacta é animado (150 ms).

## Decisões já tomadas (não reabrir)

1. **Estado em dois campos do `Config`** (em `src/config.rs`, junto dos valores simples, **antes** de `projects`, porque o TOML pede valores simples antes das tabelas):
   - `sidebar_visible: bool`, `#[serde(default = "default_true")]`;
   - `sidebar_compact: bool`, `#[serde(default)]`;
   - `sidebar_width: Option<f32>`, `#[serde(default)]` (largura da sidebar **aberta**, gravada quando o usuário arrasta a borda).
   - Lembre de preencher os três no `impl Default for Config` (se existir) com os mesmos padrões.
   - O campo `PrumoApp::show_sidebar` deixa de existir: todo uso passa a ler/gravar `self.config.sidebar_visible`, e cada mudança chama `self.save_config()` (o mesmo que as `Action`s fazem em `src/app/actions.rs`).
2. **Enum derivado só para desenhar:** `pub enum SidebarMode { Expanded, Compact, Hidden }` com `PrumoApp::sidebar_mode(&self) -> SidebarMode` (Hidden se `!sidebar_visible`, senão Compact se `sidebar_compact`, senão Expanded). Não é serializado.
3. **Atalhos** em `global_shortcuts` (`src/app/ui_shell.rs`):
   - `Ctrl+Shift+B` alterna `sidebar_compact` e força `sidebar_visible = true` (com a mesma regra de janela estreita do `Ctrl+B`: se a sidebar não cabe, fecha o painel direito).
   - `Ctrl+B` continua só alternando a visibilidade (`toggle_projects_sidebar`), sem mexer em `sidebar_compact`.
   - **Armadilha:** o `consume_key(COMMAND, B)` do egui casa também com Ctrl+**Shift**+B (o Shift extra é ignorado). Consuma `COMMAND | SHIFT` + `B` **antes** do `COMMAND` + `B`, na mesma closure de `input_mut`. Há teste para isso (etapa 2).
4. **Ícone novo `SolarIcon::Sidebar`**: arquivo `assets/icons/solar/sidebar.svg`, 24×24, traço 1,5, cantos arredondados, `stroke="#ffffff"` (como `chat.svg`): um retângulo arredondado (`rect x=3 y=4 width=18 height=16 rx=3`) com uma linha vertical em `x=9` de cima a baixo. Entra no enum e no `solar_source` de `src/ui/widgets.rs`. O ícone Conversas da faixa **não** muda.
5. **Botão de recolher** (sidebar aberta): no cabeçalho "Projetos" de `PrumoApp::sidebar` (`src/ui/sidebar/mod.rs`), à direita, **à esquerda** do "+" de adicionar projeto: `style::icon_button_small` com `SolarIcon::Sidebar`, tooltip "Recolher sidebar (Ctrl+Shift+B)" / "Collapse sidebar (Ctrl+Shift+B)". Ele precisa de id fixo para o teste: se `icon_button_small` não aceitar id, desenhe com `ui.interact` usando `egui::Id::unique("sidebar_collapse")`, no mesmo visual do `icon_button_small`. Clique: `sidebar_compact = true` + `save_config()`.
6. **Coluna compacta** (`src/ui/sidebar/compact.rs`, novo, método `PrumoApp::sidebar_compact(&mut self, ui)`), de cima para baixo, tudo centralizado na coluna:
   - **Expandir:** botão 28×28 com `SolarIcon::Sidebar`, id `egui::Id::unique("sidebar_expand")`, tooltip "Expandir sidebar (Ctrl+Shift+B)" / "Expand sidebar (Ctrl+Shift+B)". Clique: `sidebar_compact = false` + `save_config()`.
   - 8 px de espaço.
   - **Um bloco por projeto**, na mesma ordem de `self.views`, dentro de um `ScrollArea::vertical()` com `auto_shrink([false, false])` (barra de rolagem fina, sem largura extra):
     - quadrado de 36×36 com id `egui::Id::unique(("compact_project", view.config_index))` e `Sense::click()`, cursor de mão;
     - monograma de 24 px no centro (reuse a lógica de `widgets::monogram`; se precisar desenhar num `Rect` dado, crie `widgets::paint_monogram(painter, rect, name)` e faça o `monogram` existente chamá-la, sem duplicar a cor e o texto);
     - fundo `style::BG_SURFACE` e traço de 2 px `style::PRUMO` na borda esquerda da coluna quando o projeto contém a conversa selecionada (`self.selected()`); `style::BG_HOVER` no hover (com `animate_bool_with_time`, 0,12 s, como em `thread_row`);
     - **ponto de estado** no canto superior direito (raio 3,5 com anel de 5 em `BG_PANEL`, como o `Badge::Dot` de `rail.rs`), pelo estado agregado das conversas do projeto que estão em `self.chats` (veja a função pura abaixo): `Approval`/`Question` → `style::AMBER`; `Running` → ponto pulsante na assinatura do provider da conversa que está rodando (`style::accent_of(provider)`, mesma conta de `thread_row`, com `request_repaint_after(33 ms)` **só** nesse caso); `Unseen` → assinatura do provider; `None` → sem ponto;
     - tooltip: nome do projeto e, se houver, um resumo ("2 respondendo · 1 aguardando você" / "2 responding · 1 waiting for you"), por função em `src/i18n/sidebar.rs`;
     - **clique esquerdo** abre um popover à direita do bloco (`egui::Popup::menu(&resp).id(popup_id)` com `.align(egui::RectAlign::RIGHT_START)` e `.width(300.0)`; confira a API na fonte em `~/.cargo/registry/src/*/egui-0.38.0/src/containers/popup.rs`), com: linha de título (monograma 18 px + nome em Medium + botão "+" que faz `Action::NewChat(self.config.last_provider, view.path.clone())`), e até 10 conversas (as fixadas do projeto primeiro, depois as normais, sem arquivadas), cada uma com o `thread_entry` existente (`Entry::Normal`, sem `project_path`, sem ordem). Clicar numa conversa seleciona (o `thread_entry` já empurra `Action::Select`) e fecha o popover. Sem conversas: o texto "Nenhuma conversa ainda" / "No conversations yet". `popup_id = egui::Id::unique(("compact_project_popup", view.config_index))`;
     - **clique direito** abre o mesmo `project_menu` do cabeçalho de projeto da sidebar aberta (`header.context_menu(...)` em `sidebar/mod.rs`; torne `project_menu` `pub(super)` se preciso).
   - **Pé da coluna** (fixo, fora da rolagem, num `egui::Panel::bottom("pe_sidebar_compacta")`): bloco de 36×40 com o ícone `SolarIcon::Gauge` (16 px) e, embaixo, o percentual usado da janela mais cheia do provider ativo (`sidebar_quota::fullest_window`, provider de `style::active_provider(...)` como em `sidebar_footer`) em mono 10 px, `TEXT_SECONDARY` (sem dado: "–" não; use "--"). Tooltip: "Cotas" / "Quotas". Clique: `self.side_pane = Some(SidePane::Usage)`.
7. **Função pura de estado agregado**, em `src/ui/sidebar/compact.rs`: `pub(crate) fn aggregate_status(statuses: impl IntoIterator<Item = RowStatus>) -> RowStatus`, prioridade `Approval` > `Question` > `Running` > `Unseen` > `None`. O mapa de `RowStatus` por conversa hoje é montado dentro de `project_list`: extraia-o para um método `PrumoApp::chat_statuses(&self) -> HashMap<String, RowStatus>` e use nos dois lugares (não duplique o `match`).
8. **Layout** (`src/app/ui_shell.rs`):
   - constantes `COMPACT_SIDEBAR: f32 = 56.0` e `DEFAULT_SIDEBAR: f32 = 264.0`;
   - `projects_sidebar_fits` passa a usar a largura mínima do modo atual (`COMPACT_SIDEBAR` na compacta, `MIN_SIDEBAR` na aberta);
   - **o painel compacto e o aberto usam o mesmo id `"sidebar"`**; compacta: `exact_size(COMPACT_SIDEBAR)`, `resizable(false)`, `panel_frame()` com `inner_margin` 6 (não 10);
   - aberta: como hoje, mas `default_size(self.config.sidebar_width.unwrap_or(DEFAULT_SIDEBAR))`; depois do `show`, se a largura do painel mudou mais de 0,5 px em relação a `sidebar_width` **e** nenhum arrasto está em curso (`ctx.dragged_id().is_none()`), grave `sidebar_width` e chame `save_config()` (só ao soltar, nunca a cada quadro de arrasto);
   - **animação:** `let t = ctx.animate_bool_with_time(egui::Id::unique("sidebar_compact_anim"), self.config.sidebar_compact, 0.15);`. Se `0 < t < 1`, desenhe o painel com `exact_size(lerp(largura_aberta, COMPACT_SIDEBAR, t))` e **só o cartão vazio** (`panel_frame` sem conteúdo); o conteúdo do modo novo aparece quando a animação termina. Quando `t` é 0 ou 1, siga as regras acima. O `clamp` da largura obedece à armadilha do `f32` (`(teto).max(piso)`);
   - a moldura do `CentralPanel` (`left: if show_projects { 0 } else { 2 }`) continua valendo para as duas formas visíveis.
9. **Faixa** (`src/ui/rail.rs`): o botão Conversas continua igual (ativo quando a sidebar está visível, em qualquer forma). Só troque `self.show_sidebar` por `self.config.sidebar_visible`.
10. **`Ctrl+F`** com a sidebar compacta: abre a forma **aberta** (`sidebar_compact = false`), porque a busca só existe nela.
11. Fora do escopo (vai para o "Depois" do `docs/PLANO.md` na etapa 1): animação ao esconder/mostrar; arrastar conversas a partir do popover compacto; conversas fixadas como blocos próprios na coluna compacta; busca na coluna compacta.

## Limites

- Não mexa no bloco de cotas da sidebar aberta, no painel direito, na transcrição, nos providers nem nas sondagens.
- Nenhum arquivo `.rs` em `src/` pode passar de 800 linhas. `src/ui/sidebar/mod.rs` tem ~732 e `src/app/tests.rs` ~778: **não** acrescente nada que os leve além do limite; código novo vai em `compact.rs` e testes novos em `src/app/sidebar_mode_tests.rs` (registre como `#[cfg(test)] mod sidebar_mode_tests;` em `src/app/mod.rs`, junto dos outros).
- Testes nunca leem nem gravam a config real (`config::config_dir()` já devolve pasta temporária em `cfg(test)`); use `Config::default()` e `PrumoApp::with_workers(...)` como em `src/app/tests.rs`.
- Nomes genéricos em testes e docs (`projeto-exemplo`), nada da máquina.
- Strings da UI em PT-BR e EN (`lang.t(...)` ou função em `src/i18n/`). Identificadores em inglês; comentários, docs e commits em português.
- Não suba versão, não crie tag, não faça push.
- Arquivos `.rs` e `.md` do repo são CRLF: mantenha CRLF ao editar; arquivo novo também deve sair em CRLF (o `.svg` pode ficar LF).

## Etapas (cada etapa = um commit, repo verde ao fim de cada uma)

Validação obrigatória antes de cada commit, nesta ordem, todos passando:

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Se algum falhar, corrija antes de comitar. Mensagens de commit no padrão do repo (`git log --oneline -15`), em português, com corpo dizendo o quê e por quê. Use `git commit -m "assunto" -m "corpo"`. Comite só os arquivos da etapa.

### Etapa 1: desenho primeiro

Commit: `docs(design): sidebar compacta com três estados`

- `docs/DESIGN.md`: na seção 5 (faixa e "Janela estreita"), na 6.2 (novo item "Coluna compacta" com as medidas da decisão 6) e na 7 (atalho `Ctrl+Shift+B` sidebar compacta), descreva os três estados e as interações das decisões 3, 5, 6 e 10.
- `docs/design/maquete.html`: um botão com o ícone de painel no cabeçalho "Projetos" da sidebar e uma variante `.sidebar.compact` (56 px) com o botão expandir, quatro blocos de projeto de exemplo (um selecionado, um com ponto âmbar, um com ponto pulsante, um sem ponto), um popover aberto de exemplo e o indicador de cota no pé. O clique no botão alterna as duas formas (JS simples, no estilo do arquivo).
- `docs/PLANO.md`: itens da decisão 11 na seção "Depois"; e este arquivo (`docs/sidebar-compacta.md`) citado na lista de documentos do `CLAUDE.md` (primeira seção, junto dos outros `docs/*.md`).

### Etapa 2: estado salvo, atalhos e verificações

Commit: `feat(sidebar): estado da sidebar salvo e atalho Ctrl+Shift+B`

- Decisões 1, 2, 3, 9 e 10, o ícone (decisão 4) e o botão de recolher (decisão 5). Nesta etapa a forma compacta ainda pode desenhar a sidebar aberta (a coluna entra na etapa 3), mas o estado e os atalhos já funcionam.
- Testes novos (`src/app/sidebar_mode_tests.rs` e `src/config.rs`):
  1. `Config` sem os campos no TOML carrega `sidebar_visible = true`, `sidebar_compact = false`, `sidebar_width = None`; e um `Config` com os três mudados sobrevive a `toml::to_string` + `toml::from_str`.
  2. `Ctrl+Shift+B` alterna `sidebar_compact` e **não** muda `sidebar_visible` (com a sidebar visível); `Ctrl+B` alterna `sidebar_visible` e **não** muda `sidebar_compact`. Envie as teclas como `egui::Event::Key { key: B, pressed: true, modifiers: ... , .. }` num `RawInput` e rode `app.ui` (veja como `src/app/tests.rs` monta o `PrumoApp` e o `eframe::Frame::_new_kittest()`).
  3. Com a sidebar compacta e escondida, `Ctrl+Shift+B` mostra a sidebar (`sidebar_visible = true`).
  4. Clicar no botão `sidebar_collapse` deixa `sidebar_compact = true`. **Armadilha do egui:** o clique só chega ao widget se o ponteiro já estava sobre ele num quadro anterior: mande um quadro com `PointerMoved` para o centro do botão, depois `PointerButton { pressed: true }` e, no quadro seguinte, `pressed: false`. Leia o `rect` com `ctx.read_response(egui::Id::unique("sidebar_collapse"))`.
  5. `Ctrl+F` com a sidebar compacta deixa `sidebar_compact = false`.

### Etapa 3: coluna compacta

Commit: `feat(sidebar): coluna compacta com projetos, estado das conversas e cota`

- Decisões 6, 7 e 8 (sem a animação, que é a etapa 4).
- Testes novos:
  1. `aggregate_status`: vazio → `None`; `[Unseen, Running]` → `Running`; `[Running, Question]` → `Question`; `[Question, Approval, Running]` → `Approval`.
  2. Com um projeto em `app.views` (um `ProjectView` com `config_index: 0`, `name: "projeto-exemplo"`, `path` = pasta temporária, uma `Thread` de exemplo) e `sidebar_compact = true`, numa tela de 1100×700: `read_response(Id::unique(("compact_project", 0)))` existe, tem largura ≤ 40 e `left` < `RAIL_WIDTH + COMPACT_SIDEBAR`; e `read_response(Id::unique("sidebar_expand"))` existe. Com `sidebar_compact = false`, o bloco compacto **não** existe e o `sidebar_collapse` existe.
  3. Clicar no bloco do projeto (com o `PointerMoved` antes) abre o popover: `egui::Popup::is_id_open(&ctx, Id::unique(("compact_project_popup", 0)))` é `true`.
  4. Regra da janela estreita: com o painel direito aberto (`app.side_pane = Some(SidePane::Usage)`), uma largura em que a aberta não cabe mas a compacta cabe (calcule pelas constantes) mostra a coluna compacta; a aberta, na mesma largura, some (comportamento atual).
- Para montar `Thread` e `ProjectView` nos testes, procure um helper existente (`grep -rn "fn thread(" src`, `grep -rn "ProjectView {" src`) antes de criar outro.

### Etapa 4: animação e largura salva

Commit: `feat(sidebar): anima a troca aberta/compacta e salva a largura`

- Decisão 8 (animação e `sidebar_width`).
- Testes novos: logo depois de ligar `sidebar_compact`, num quadro com `RawInput::time` avançado 0,05 s, a largura do painel fica entre `COMPACT_SIDEBAR` e a largura aberta e o bloco compacto ainda não existe; com o tempo avançado 1 s, o bloco existe. (Meça a largura pelo `rect` de algum widget fixo ou exponha a largura animada num campo `pub(crate)` do app só para leitura.)

### Etapa 5: relatório

Sem commit de código. Escreva no fim deste arquivo, em "Desvios", o que saiu diferente do plano e por quê, e em "Não verificado" o que não tem teste (ex.: aparência real). Comite só este arquivo: `docs(sidebar): desvios e pendências da sidebar compacta`.

## Desvios

- **`sidebar_width` entrou na etapa 3, não na 4.** O painel aberto precisava restaurar e gravar a largura para a volta da forma compacta funcionar; a etapa 4 ficou só com a animação e os testes da largura.
- **Largura do painel ao voltar da compacta:** como as duas formas usam o id `"sidebar"`, o egui guarda a largura da compacta (56 px) e a reaplicaria à aberta. Fora do arrasto da borda, o `PanelState` do id é reescrito com a largura aberta sempre que difere dela (`ui_shell::sidebar_panel`), o que cobre a volta da compacta, o fim da animação e a janela que estreita e alarga de novo.
- **A forma desenhada segue o valor animado, não só o `Config`:** em `t == 1` desenha a coluna compacta e em `t == 0` a aberta, mesmo no quadro em que o `Config` já mudou, para não piscar um cartão vazio na largura cheia.
- **Gravação da largura:** só no quadro em que o usuário solta a alça de redimensionar do painel (`dragged_id` igual ao id `__resize` do painel no quadro anterior). A primeira versão gravava qualquer diferença entre a largura desenhada e a salva, e uma janela que estreitava e alargava de novo sobrescrevia a largura escolhida (teste `estreitar_e_alargar_a_janela_nao_muda_a_largura_salva`).
- `PanelState` (egui) é usado direto para ler e reescrever a largura; `SidebarMode` não é mais consultado para escolher o painel (só em `show_projects` e nos atalhos).
- `RowStatus` ganhou `Debug` (os testes de `aggregate_status` comparam valores). As constantes de largura de `ui_shell.rs` viraram `pub(super)` para os testes.

## Observações

- Expandir a compacta (`Ctrl+Shift+B`, `Ctrl+F` ou o botão) numa janela estreita com o painel direito aberto fazia a sidebar sumir, porque o "cabe" era calculado com a largura da compacta. Corrigido: `show_sidebar_form` calcula com a forma nova e fecha o painel direito quando ela não cabe.

## Não verificado

- Aparência real (cores, tamanho do ponto de estado, pulso, posição do traço de seleção, popover ao lado do bloco): nenhum teste olha pixels e o app não foi aberto.
- A suavidade da animação de 150 ms e a ausência de piscada na troca.
- Arrastar a borda no app real (o teste `arrastar_a_borda_grava_a_largura_ao_soltar` simula o arrasto com eventos do egui).
- Clique direito no bloco (menu do projeto) e o "+" do popover.
- Tooltip do bloco (nome e resumo) e do pé de cota; o percentual do pé com dados reais.
- Comportamento com mais de uma tela/escala (DPI) e com muitos projetos (rolagem da coluna).
