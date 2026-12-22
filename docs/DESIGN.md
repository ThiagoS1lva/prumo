# Prumo: sistema visual (v0.5)

Guia do visual do Prumo a partir da v0.5: princípios, tokens, layout, componentes e como implementar tudo no `egui` sem perder desempenho. A referência aprovada é a maquete em [`docs/design/maquete.html`](design/maquete.html) (abra no navegador do Windows, para usar as fontes reais). Na dúvida entre este texto e a maquete, vale este texto; o que só existe na maquete está listado em [Fora do escopo](#10-fora-do-escopo).

## 1. Princípios

1. **Cinza neutro, sem tom.** Fundos e bordas não puxam para o azul nem para o quente. O azul-acinzentado da v0.4 era o que dava a cara de "tema escuro genérico".
2. **Cor tem função.** A interface é branca e cinza. Cor só aparece para:
   - **assinatura, que segue o agente da conversa** (terracota no Claude, azul no Antigravity, lilás no Codex): foco do compositor, seleção de texto, links, linha da conversa e o indicador de "respondendo". A cor diz com quem você está falando;
   - **cor do Prumo** (`PRUMO`, o âmbar do ícone): o destaque de tudo que **não é status e não depende do provider**: barra do ícone ativo, interruptores ligados, painéis de Alterações e de MCP, e o modal de uso;
   - **status**: verde, âmbar e vermelho para sucesso, atenção e erro;
   - **identidade do provider**: os logos do Claude e do Antigravity.
3. **O botão principal é claro**, com texto escuro. A cor de assinatura não é a cor dos botões.
4. **Painéis flutuantes.** A janela tem o fundo mais escuro; sidebar, conversa e painel lateral são cartões com cantos arredondados, separados por um espaço de 6 px.
5. **Toda ação é um botão.** Não existe texto clicável solto (o antigo "Gerenciar…" azul). Os níveis são primário, secundário, ghost, só ícone e destrutivo.
6. **Poucos tamanhos de fonte; a hierarquia vem do peso e da cor.** Números (tokens, percentuais, valores, caminhos) em monoespaçada.
7. **Desempenho primeiro.** Tudo aqui é constante de estilo ou desenho simples com o `painter`. Nada de blur, degradê grande ou sombra por item da transcrição (veja a [seção 8](#8-implementação-no-egui)).

## 2. Cores

Constantes em `src/ui/style.rs`. Os nomes novos substituem os da v0.4.

| Token | Hex | Uso |
|---|---|---|
| `BG_BASE` | `#0B0B0C` | Moldura da janela, faixa de ícones, fundo de inputs e do bloco de cotas |
| `BG_PANEL` | `#141415` | Cartões flutuantes: sidebar, conversa, painel lateral, modal de configurações |
| `BG_SURFACE` | `#1B1B1D` | Cartões dentro dos painéis, campo de mensagem, popovers, item selecionado |
| `BG_HOVER` | `#232326` | Hover de linhas, botões ghost e ícones |
| `BG_ACTIVE` | `#2B2B2F` | Segmento ativo, trilho das barras, botão parar |
| `BG_CODE` | `#0F0F10` | Blocos de código e diffs |
| `BORDER` | `#222225` | Borda dos cartões e separadores |
| `BORDER_STRONG` | `#34343A` | Borda de controles (secundário, select, campo de mensagem, popover) |
| `TEXT_PRIMARY` | `#EDEDED` | Texto principal |
| `TEXT_SECONDARY` | `#A1A1A6` | Texto de apoio, ícones em repouso |
| `TEXT_MUTED` | `#6B6B70` | Rótulos de seção, metadados, placeholders |
| `ACCENT_CLAUDE` | `#CF6B47` | Assinatura nas conversas do Claude (terracota) |
| `ACCENT_ANTIGRAVITY` | `#3F88FC` | Assinatura nas conversas do Antigravity (azul do logo) |
| `ACCENT_OPENCODE` | `#2DD4BF` | Assinatura proposta para o OpenCode (verde-água) |
| `ACCENT_CODEX` | `#9B87F5` | Assinatura nas conversas do Codex (lilás) |
| `PRUMO` | `#F59E0B` | Cor do Prumo (âmbar do ícone, `assets/icon.png`): destaque independente do provider. `prumo_line()` é ela a 45% (borda do editor de MCP). Fixa: não muda com o agente |
| `accent(provider)` | uma das três cores acima | A assinatura em uso; nunca use as constantes direto nos widgets |
| `accent_soft(provider)` | assinatura a 14% | Fundo de itens com assinatura (Planejar ligado, cartão de permissão, seleção múltipla). A seleção de texto usa a assinatura a 35%, com o texto em `TEXT_PRIMARY` |
| `accent_line(provider)` | assinatura a 45% | Borda com assinatura (permissão, anel de foco, sublinhado de link) |
| `PRIMARY_BG` / `PRIMARY_FG` | `#EDEDED` / `#111112` | Botão primário e botão enviar |
| `GREEN` | `#5FC98A` | Sucesso, CI passou, arquivo adicionado, linhas `+` |
| `AMBER` | `#E0A84A` | Atenção, cota acima do ritmo, arquivo modificado, "precisa autenticar" |
| `RED` | `#E0625C` | Erro, CI falhou, arquivo removido, linhas `−`, ações destrutivas |

Regras:

- **Fundos de status** usam a cor a 8% com borda a 25% (pílulas, linhas de diff a 8%).
- **Qual assinatura vale:** a do provider da conversa aberta. Sem conversa aberta (nova conversa, configurações), vale a do agente escolhido no segmentado da nova conversa ou, se não houver, a do provider padrão das configurações. Trocar o agente na nova conversa troca a cor na hora. A assinatura vale só para o que depende do provider; o resto (rail, configurações, Alterações, MCP, modal de Uso) usa `PRUMO`, que não muda.
- **A assinatura não aparece em mais de 2 ou 3 lugares por tela.** Se ela começar a se espalhar, troque por `TEXT_PRIMARY`. Vale em dobro para o azul, que chama mais atenção que a terracota em fundos tingidos.
- **Status e cotas não seguem o agente.** Verde, âmbar e vermelho são fixos; as barras de cota e de contexto usam `TEXT_SECONDARY` (ou âmbar e vermelho pelo ritmo) e se identificam pelo logo do provider.
- **A terracota é parecida com o laranja do logo do Claude (`#D97757`), e o azul vem do logo do Antigravity.** É intencional: a assinatura reforça o agente.
- **Realce de sintaxe** (blocos de código): palavra-chave `#E29A76`, string `#A9C98C`, função `#E6D3A3`, tipo `#93BCCB`, número `#D7A9C9`, comentário `#66666B` em itálico. Isso vale para o tema do `syntect` usado pelo `CommonMarkViewer`.

## 3. Tipografia

| Papel | Fonte | Tamanho | Peso | Exemplo |
|---|---|---|---|---|
| Display | Segoe UI Variable Display | 20 | Semibold | Título de página das configurações |
| Título | Segoe UI Variable Display | 15 | Semibold | Títulos no Markdown, título de modal |
| Corpo | Segoe UI Variable Text | 13,5 | Regular | Mensagens, itens da sidebar |
| Botão | Segoe UI Variable Text | 12,5 | Medium | Botões e abas |
| Secundário | Segoe UI Variable Text | 12,5 | Regular | Descrições, linhas de ferramenta |
| Rótulo | Segoe UI Variable Text | 11,5 | Medium | "Projetos", "Fixadas", "Pull request" |
| Mono | Cascadia Mono | 12,5 (11 a 12 em metadados) | Regular | Caminhos, comandos, tokens, percentuais |

- **Rótulos de seção ficam em caixa normal**, não em CAIXA ALTA. "ALTERAÇÕES", "PULL REQUEST" etc. da v0.4 passam para "Alterações", "Pull request".
- **Todas as fontes vêm do Windows 11** (`C:\Windows\Fonts`) e não aumentam o binário.
  - A Segoe UI Variable é `SegUIVar.ttf`, uma fonte variável. O `egui` usa só a instância padrão dela, sem escolher peso. **Teste a renderização antes de adotar**; se a instância padrão não ficar boa, mantenha `segoeui.ttf` para o corpo.
  - O peso de destaque passa a ser o **Semibold** (`seguisb.ttf`), não o Bold (`segoeuib.ttf`), que fica pesado demais nos tamanhos pequenos.
  - Mono: `CascadiaMono.ttf`, com `consola.ttf` como reserva (já é assim hoje).

## 4. Espaço, cantos e sombras

- **Grade de 2 px**, com os valores mais usados: 4, 6, 8, 10, 12, 14, 18, 24.
- **Cantos:** 10 px nos cartões e painéis, 12 px no campo de mensagem, 14 px no modal de configurações, 8 px nos popovers internos e itens da faixa de ícones, 6 px em botões, inputs e linhas, 4 px em código inline e segmentos.
- **Alturas:** botão 28 px (pequeno 24), linha de lista 28 a 30 px, input 30 px, cabeçalho de painel 46 px, barra de título 38 px.
- **Sombras só em sobreposições:** popover `0 12 32` preto a 55%; modal `0 24 70` preto a 60%. Cartões não têm sombra; a separação vem do tom e da borda.

## 5. Layout

```
┌──────────────────────────────────────────────────────────────────────────┐
│ ▣ Prumo / projeto / título da conversa                        — □ ×     │ barra de título (38)
├────┬───────────────┬──────────────────────────────┬──────────────────────┤
│ 💬 │ Buscar        │ Título da conversa       ⋯   │ >_   ◔   ⎇•   ±5     │
│ ＋ │ Fixadas       │                              │ Alterações | X.md    │
│    │ Projetos      │   transcrição (até 740)      │   painel lateral     │
│    │  conversas    │                              │   (400)              │
│    │ Sugestões     │                              │                      │
│    │ ┌Cotas──────┐ │  ┌ campo de mensagem ─────┐  │                      │
│ ⚙  │ └───────────┘ │  └────────────────────────┘  │                      │
│ TO │ ● status  v.. │  chips: projeto · branch · ctx│                      │
└────┴───────────────┴──────────────────────────────┴──────────────────────┘
 faixa  sidebar (264)   conversa (flexível)
 (48)
```

- **Barra de título:** marca, trilha `projeto / conversa` e os botões da janela. As cotas **não** ficam aqui.
- **Faixa de ícones** (48 px, sobre o `BG_BASE`, sem cartão), de cima para baixo:
  - Conversas (mostra ou esconde a sidebar);
  - Nova conversa;
  - espaço;
  - Configurações;
  - avatar.
  
  O item ativo tem fundo `BG_SURFACE` e um traço de 2 px da assinatura à esquerda.
- **Cabeçalho do painel direito:** quatro ícones fixos no topo direito: Terminal, Cotas e contexto, GitHub e Alterações. O GitHub mostra o ponto de status do CI, e Alterações mostra a contagem de arquivos. O ícone ativo tem fundo `BG_SURFACE` e um traço de 2 px na base. Um clique abre ou troca o conteúdo, e clicar no ícone ativo recolhe o painel sem mover os botões.
- **Terminal:** o nome do shell e do projeto ficam acima da grade monoespaçada sobre `BG_CODE`, ao lado de **Encerrar terminal**. O encerramento pede confirmação. A mesma posição oferece **Iniciar terminal** depois que a sessão acaba. Com a grade em foco, `Ctrl+C` vai para o PowerShell e `Ctrl+Tab` devolve o foco à interface. A roda percorre o histórico de saída.
  - **Seleção e cópia:** arrastar com o mouse marca as células com um realce azul translúcido sobre a grade. **Ctrl+C** copia a seleção (e a solta); sem seleção continua sendo o ^C que interrompe o programa. **Botão direito** copia a seleção ou, sem seleção, cola. **Ctrl+V** e **Ctrl+Shift+V** colam. Clicar, rolar ou digitar solta a seleção.
- **Arquivos:** abrir Alterações ou seguir um link para um Markdown traz o conteúdo pedido para a frente, mesmo quando ele já estava aberto. O PowerShell continua rodando em segundo plano.
- **Janela estreita:** a lista de projetos sai temporariamente de cena quando o painel direito toma seu espaço. O ícone Conversas, `Ctrl+B` e `Ctrl+F` podem trazê-la de volta, recolhendo o painel direito. A compacta só precisa de 56 px, então continua cabendo onde a aberta (mínimo de 220 px) não cabe.
- **Sidebar, três estados:**
  - **Aberta:** busca, Fixadas, Projetos (com conversas) e Sugestões. No pé, o **bloco de cotas** e a linha de status dos agentes com a versão.
  - **Compacta:** coluna de 56 px com o botão de expandir, um bloco por projeto (monograma e ponto de estado das conversas) e, no pé, o indicador de cota do agente ativo. O clique esquerdo num projeto abre um popover com as conversas; o direito, o mesmo menu do cabeçalho do projeto. `Ctrl+Shift+B` alterna aberta e compacta; `Ctrl+B` continua mostrando ou escondendo a sidebar.
  - **Escondida:** nada. O ícone Conversas da faixa ou `Ctrl+B` traz a sidebar de volta na última forma visível.
  - O estado (visível, compacta) e a largura da aberta ficam no `config.toml` e voltam ao reabrir o app. A troca entre aberta e compacta é animada em 150 ms; esconder e mostrar não é animado.
- **Conversa:**
  - Cabeçalho com o título e as ações de fixar e arquivar. O modelo fica no campo de mensagem.
  - A transcrição e o campo de mensagem ficam numa coluna centralizada de até 740 px.
- **Painel lateral** (400 px): Alterações, leitor de Markdown, GitHub ou Cotas. Quando Alterações e um `.md` estão abertos juntos, viram abas no cabeçalho do painel.

## 6. Componentes

### 6.1 Botões e controles

| Tipo | Visual | Quando usar |
|---|---|---|
| Primário | Fundo `PRIMARY_BG`, texto `PRIMARY_FG` | A ação principal da área (Permitir, Salvar, Novo). No máximo um por área |
| Secundário | `BG_SURFACE` com borda `BORDER_STRONG` | Ações de apoio (Pedir commit, Verificar conexões, Recarregar) |
| Ghost | Só texto `TEXT_SECONDARY`; fundo `BG_HOVER` no hover | Ações leves (Ignorar, Configurar, Começar conversa). Substitui todos os `small_link` |
| Só ícone | 28×28 (24 no pequeno), ícone `TEXT_SECONDARY` | Fechar, atualizar, ⋯, anexar. Sempre com tooltip |
| Destrutivo | Texto `RED` (ghost) ou fundo `RED` (no botão final de confirmação) | Negar, Excluir |

- **Segmentado:** trilho `BG_BASE` com borda; o segmento ativo em `BG_ACTIVE`. Use para Esforço, Puro/Estilizado, filtros e o provider.
- **Toggle** (30×18): desligado em `BG_ACTIVE`; ligado em `PRUMO`, com a bolinha branca.
- **Select:** parece um botão secundário com uma seta à direita.
- **Input:** fundo `BG_BASE`, borda `BORDER`; no foco, borda `accent_line` e um anel de 3 px em `accent_soft`.
- **Pílula:** 20 px de altura, raio total. Neutra, de status ou de assinatura (ex.: "Rascunho").
- **Atalhos de teclado** aparecem como `kbd`: mono 10,5, borda `BORDER_STRONG`.

### 6.2 Sidebar

- **Item de conversa** (30 px): logo do provider à esquerda; quando a conversa está respondendo, o logo dá lugar a um ponto pulsante na assinatura do provider dela (terracota ou azul, mesmo que a conversa aberta seja de outro agente). O título é truncado com reticências e o tempo relativo fica à direita. Um ponto `AMBER` antes do tempo marca a conversa esperando você, e o tooltip diz se é "Aguardando aprovação" (permissão) ou "Aguardando sua resposta" (pergunta, plano ou pedido de MCP); o aviso do Windows segue a mesma diferença ("Claude tem uma pergunta"). Selecionado: fundo `BG_SURFACE`.
- **Projeto:** seta para recolher, nome em Medium e a branch em `TEXT_MUTED` à direita. Os botões "+" e ⋯ só aparecem no hover.
- **Worktrees:** ação no menu ⋯ do projeto. Na coluna compacta, o cabeçalho do popover oferece o mesmo menu e o clique direito no monograma também o abre.
- **Grupos por worktree:** quando alguma conversa do projeto está numa worktree, a lista se divide em grupos. O cabeçalho (24 px, 11,5 em `TEXT_MUTED`, seta à esquerda) mostra **Pasta principal**, a branch ou **HEAD destacado · pasta**; o tooltip traz o caminho. A pasta principal vem primeiro e as worktrees seguem por atividade. As conversas de pastas que não existem mais ficam juntas em **Worktrees removidas**, no fim e fechado. O clique no cabeçalho recolhe o grupo, que passa a mostrar a contagem. Sem conversa em worktree, a lista fica sem cabeçalhos. "Mostrar mais" vale por grupo.
- **Estado do grupo:** à direita da branch, contagem de alterações em `AMBER` e o número do PR na cor do CI; "+" e o menu só no hover. Com duas conversas respondendo na mesma pasta, uma linha em `AMBER` abaixo do cabeçalho diz "2 agentes nesta pasta".
- **"Mostrar mais N"** é um botão ghost pequeno, não um link.
- **Bloco de cotas no pé da sidebar:** fundo `BG_BASE` e borda; fica `BG_SURFACE` no hover, e o clique abre o painel de Cotas. O cabeçalho ("Cotas", "há N min") tem à direita o botão secundário **Uso** (22 px, ícone de barras), com área de clique própria, que abre o modal de uso de tokens (6.8). Tem 3 linhas, cada uma com logo, nome da janela, barra de 4 px com o tracinho de ritmo e o percentual em mono:
  - **Conversa aberta do Claude:** Sessão e Semana do Claude, e na terceira linha a janela **mais cheia** do Gemini (5 h ou semana).
  - **Conversa aberta do Antigravity:** 5 h e Semana do Gemini, e na terceira linha a janela mais cheia do Claude.
  - **Sem conversa aberta:** usar o provider padrão das configurações.
  - A terceira linha fica separada por um tracejado, e o tooltip dela mostra as duas janelas do outro agente.
  - A barra fica âmbar quando passa do ritmo, e vermelha a partir de 90%. "Não iniciada" aparece no lugar do percentual, sem barra (veja a armadilha do `reset_time` no `CLAUDE.md`).
- **Coluna compacta** (56 px, mesmo cartão da sidebar aberta):
  - **Expandir** no topo: botão de 28×28 com o ícone de painel e o tooltip "Expandir sidebar (Ctrl+Shift+B)".
  - **Um bloco por projeto**, na mesma ordem da sidebar aberta, dentro de uma rolagem vertical fina. Cada bloco tem 36×36, o monograma de 24 px no centro e fundo `BG_SURFACE`; no hover, `BG_HOVER` em 120 ms. O projeto que contém a conversa selecionada ganha um traço de 2 px `PRUMO` na borda esquerda da coluna.
  - **Ponto de estado** no canto superior direito do bloco (raio 3,5 com anel de 5 em `BG_PANEL`), agregado das conversas abertas do projeto: `Approval` e `Question` em `AMBER`; `Running` pulsante na assinatura do provider que está rodando; `Unseen` na assinatura do provider; `None` sem ponto. A prioridade é aprovação > pergunta > rodando > não visto > nada.
  - **Tooltip:** nome do projeto e, quando houver, o resumo por estado ("2 respondendo · 1 aguardando você").
  - **Clique esquerdo:** popover de 300 px à direita do bloco, com monograma e nome do projeto, botão "+" de conversa nova e até 10 conversas (fixadas primeiro, sem arquivadas). Clicar numa conversa seleciona e fecha o popover; sem conversas, "Nenhuma conversa ainda".
  - **Clique direito:** o mesmo menu do cabeçalho do projeto na sidebar aberta.
  - **Pé** (fixo, fora da rolagem): bloco de 36×40 com o ícone de Cotas (16 px) e, embaixo, o percentual usado da janela mais cheia do agente ativo em mono 10 `TEXT_SECONDARY` (sem dado, "--"). O tooltip diz "Cotas" e o clique abre o painel de Cotas.

### 6.3 Transcrição

- **Mensagem do usuário:** cartão `BG_SURFACE` alinhado à direita (até 88% da coluna). Citações ficam dentro dele, com um traço da assinatura à esquerda; imagens aparecem como miniaturas.
- **Resposta do modelo:** texto direto sobre o painel, sem cartão. No rodapé da última mensagem de texto de cada turno concluído, o ícone de duas folhas copia o Markdown de todos os trechos do agente naquele turno. O botão compacto tem o rótulo “Copiar resposta” e mostra um visto com “Resposta copiada” por dois segundos.
- **Raciocínio e ferramentas:** linhas de 28 px com ícone, texto em `TEXT_SECONDARY`, caminhos e comandos em mono, e a duração à direita. Grupos se expandem com um fio vertical à esquerda.
- **Edição:** cartão `BG_CODE` com cabeçalho (ícone, caminho, `+N` verde e `−N` vermelho) e o diff com números de linha.
- **Menção a arquivo** (`.md`, `.sql`, código): chip mono com borda, ícone de documento na assinatura e fundo `accent_soft` no hover; abre o leitor no painel lateral. Links da web: sublinhado em `accent_line`.
- **Pedido de permissão:** cartão com borda `accent_line` e fundo `accent_soft`; o título traz o nome do agente ("Claude quer rodar um comando", "Antigravity quer…"); o comando fica num bloco mono. A linha de ações tem o motivo (input), Negar (destrutivo), Permitir sempre nesta conversa (secundário) e Permitir (primário).
- **Permissão com opções do agente** (ACP com opções fora de permitir/negar): o mesmo cartão de permissão, mas a linha de ações vira um botão por opção, na ordem do agente, com recusas em ghost vermelho e o resto em secundário.
- **Pergunta do agente:** o mesmo cartão da permissão, com o título "Claude tem uma pergunta" (ou "N perguntas"). Cada pergunta tem a etiqueta curta (mono 11, borda `BORDER_STRONG`) e o texto forte; embaixo, uma linha por opção com o marcador (círculo na escolha única, quadrado na múltipla, preenchido na assinatura quando marcado), o rótulo, a descrição em `TEXT_SECONDARY` e o número do atalho em `kbd` à direita; hover `BG_HOVER`. Quando o agente aceita, um campo "Outra resposta…" fecha a lista. Ações: motivo (input), Não responder (ghost) e Responder (primário, desligado até toda pergunta ter resposta).
- **Plano para aprovar** (Claude no modo Plano): o mesmo cartão, título "Claude propõe um plano"; o plano em Markdown num bloco `BG_CODE` com borda e rolagem própria (até 360 px). Ações: o que mudar (input), Continuar planejando (ghost, manda o texto como comentário), Aprovar (secundário, volta ao Supervisionado) e Aprovar e aceitar edições (primário).
- **Pedido de um MCP** (elicitação): o mesmo cartão, título "O MCP `nome` pede informações". A mensagem do servidor em `TEXT_PRIMARY`; cada campo com o nome forte, "obrigatório" em `TEXT_MUTED` 11 e a descrição em `TEXT_SECONDARY` 12; texto e número em input (número estreito, 160 px), booleano e opções nas mesmas linhas de opção da pergunta, sem números de atalho. A primeira pendência ("Preencha \"Projeto\".") fica em `TEXT_MUTED` 12 acima das ações: Recusar (ghost) e Enviar (primário, desligado com pendência). No modo link, Abrir link (secundário) e a URL em mono truncada; as ações viram Recusar e Concluí.
- **Trabalhando:** ponto pulsante na assinatura, o texto "Trabalhando…" com brilho e o tempo e os tokens em mono; `Esc` interrompe.
- **Mensagem na fila:** borda tracejada, com a pílula "na fila".
- **"Conversa alterada fora do Prumo":** faixa âmbar acima do campo de mensagem, com Ignorar (ghost) e Recarregar (secundário).
- **MCP pedindo login (Claude):** a mesma faixa âmbar, com "`nome` pede login para as ferramentas funcionarem.", **Ignorar** (ghost, vale para esse servidor em todas as conversas, gravado na configuração) e **Autenticar** (secundário). Durante o login a faixa só diz que espera o navegador; se falhar, mostra o motivo e **Tentar de novo**. Um servidor por vez. Os conectores do claude.ai ficam de fora, porque se autorizam no site.

### 6.4 Campo de mensagem

- **Cartão** `BG_SURFACE` com borda `BORDER_STRONG` e raio 12. De cima para baixo:
  1. **Anexos:** miniaturas de imagem e chips de citação, todos com ×.
  2. **Texto.**
  3. **Barra:** anexar (ícone), **Planejar** (toggle; ligado fica na assinatura), espaço, botão do modelo (logo + nome + "· esforço" + seta), enviar (quadrado claro de 30 px com seta) e parar (quadrado `BG_ACTIVE`) enquanto o turno roda.
- **Chips abaixo do cartão:** pasta do projeto, branch com `+N −N`, anel com o contexto usado (abre Cotas) e, no Claude quando há dado de cache, o chip de tempo restante (`Cache · 42 min` com ponto `GREEN`, `AMBER` nos últimos minutos, ou `Cache expirado` em `TEXT_MUTED`; some quando não há dado). À direita, a dica "Enter envia · Shift+Enter quebra linha".
- **Aviso de cache expirado:** no Claude, quando o cache expirou e o contexto da conversa passa do limite configurado nas configurações do Claude (padrão 50 mil tokens), um banner `AMBER` acima do cartão avisa o tamanho em tokens que será reenviado, com **Compactar antes** (secundário) e **Ignorar** (ghost). Ao tentar enviar antes de ignorar, o banner pede confirmação com **Enviar mesmo assim** (secundário) e **Cancelar** (ghost).
- **Seletor de modelo:** popover de 320 px **centralizado no botão do modelo e logo acima dele**, cobrindo parte do campo de mensagem. Se não couber, desliza horizontalmente para dentro da área da conversa (margem de 8 px), sem ser cortado. Conteúdo:
  - busca. Os resultados vêm por relevância: primeiro o nome que começa com o termo, depois o início de uma palavra, depois o que contém o termo e, por último, as letras em ordem (`o55` acha "Opus 5.5"). Com várias palavras, todas precisam aparecer;
  - **filtro** em segmentado logo abaixo da busca: "Todos", estrela (Favoritos) e o logo de cada provider disponível, com o nome e a quantidade de modelos ao passar o mouse. Durante a busca, cada segmento mostra quantos resultados tem, e os que ficam com zero aparecem apagados. Com o OpenCode selecionado, aparece ao lado um menu "Todas as origens" para escolher uma origem. O filtro é lembrado entre aberturas e entre sessões, e só aparece quando há mais de um provider na lista;
  - Favoritos, com atalho `Ctrl+1..9`;
  - Recentes: os 3 últimos modelos usados que não estão nos Favoritos, só no filtro "Todos" e sem busca;
  - grupos por provider (o outro provider fica desabilitado, com a nota "Troca de provider disponível em conversas novas"). Clicar no título recolhe ou abre o grupo (seta à esquerda), e o estado fica guardado enquanto o app estiver aberto. A busca mostra todos os grupos, inclusive os recolhidos;
  - teclado: com o foco na busca, ↑↓ movem o destaque (a lista rola até a linha; com busca, o primeiro resultado já vem destacado), Enter escolhe e fecha (o clique não fecha, para escolher o esforço em seguida), Alt+←/→ trocam o filtro e Esc fecha. A dica "↑↓ Enter · Alt+←→" aparece à direita do filtro;
  - a lista tem a altura da vista "Todos" (até 300 px) enquanto o seletor está aberto: filtrar ou buscar não muda o tamanho nem a posição do popover;
  - Esforço em segmentado no rodapé.
- **Menu `/`:** popover de 380 px **alinhado à borda esquerda do campo de mensagem e logo acima dele**. Cada linha tem o comando em mono, a descrição e a pílula "Skill" quando for o caso. ↑↓ e Enter navegam.
- **Menu `@`:** popover com a mesma âncora e estilo do menu `/`, acionado por `@` (ignorando emails) para mencionar arquivos do projeto. Cada linha mostra o nome do arquivo em mono (`TEXT_PRIMARY`) e a pasta relativa em `TEXT_MUTED`, ranqueados por nome/caminho e arquivos alterados no Git. ↑↓, Tab, Enter e Esc navegam/dispensam.

### 6.5 Painel lateral

- **Cabeçalho** (46 px): título ou abas, ações e fechar.
- **Alterações:**
  - Linha de arquivo com a seta, a letra do tipo colorida (M âmbar, A verde, D vermelho), o caminho (pasta em `TEXT_MUTED`) e `+N −N`.
  - O diff abre embaixo, num cartão `BG_CODE`.
  - A seção "Commitado na branch" vem depois.
  - "Pedir commit" é secundário.
- **Leitor de Markdown:** abas com Alterações quando os dois estão abertos; segmentado Puro/Estilizado; ícones para copiar e fechar. Uma trilha com voltar, o caminho e "atualizado há N".
- **Leitor de código** (SQL e outros): o mesmo cabeçalho e a mesma trilha, sem o segmentado. Embaixo, o campo "Buscar no arquivo" com a contagem (`3/12`) e as setas. O código fica num cartão `BG_CODE`, mono 12,5 com linhas de 18 px, sem quebra (rola para os lados), e os números em mono 11,5 `TEXT_MUTED`. A linha citada no link e os resultados da busca têm fundo âmbar `PRUMO` translúcido, mais forte no resultado atual. **Copiar** vira "Copiado" por 2 s.
- **GitHub:**
  - O topo mostra a branch, o upstream e os botões **Push (N)** e **Pull (N)**. Os commits de cada direção ficam em listas recolhíveis. A ação disponível recebe o destaque primário. A primeira publicação oferece **Publicar branch**. Uma branch divergente mostra as duas contagens e oferece **Investigar no chat**.
  - Após o envio, aparece o estado do CI do commit atual. Histórico de execuções e issues começam recolhidos.
  - Cartão do PR (pílula de estado, número, branches, título, checks; ações Ver no GitHub e Corrigir no chat).
  - Execuções do CI com ponto de status, nome, branch, tempo e duração; Corrigir no chat nas que falharam.
  - Issues atribuídas, cada uma com "Começar conversa".
- **Cotas:**
  - Um cartão por provider: barras de 6 px com o tracinho de ritmo (2 px, `TEXT_PRIMARY`, com contorno da cor do cartão), percentual em mono e, embaixo, o ritmo e a renovação. Nas janelas semanais, uma linha curta de previsão em `TEXT_MUTED` sob a barra ("Acaba Sex 14:00 · 1d 3h antes do reset", "Chega ao reset com ~52%", "Cota esgotada · reseta em …"); a janela de sessão mostra a previsão só no tooltip. Mesma conta da projeção do modal de Uso (`pace::forecast`).
  - Cartão do contexto da conversa, com o gasto estimado.
  - Resumo dos MCPs com o ponto de status e o botão ghost **Configurar**, que abre as configurações na página de MCP.

### 6.6 Configurações (modal)

- **Abre** pela engrenagem da faixa de ícones ou por `Ctrl+,`.
- **Fecha** pelo X, pelo `Esc` ou pelo clique fora.
- **Tamanho fixo e proporcional à janela:** `min(980, largura − 48)` × `min(680, altura − 48)`, raio 14. A rolagem ocupa todo o conteúdo e o modal **não muda de tamanho** ao trocar de página. Isso também evita a armadilha do `ScrollArea` com `auto_shrink` dentro de `egui::Modal` (veja o `CLAUDE.md`).
- **Navegação à esquerda** (232 px, `BG_BASE`): título com o atalho, busca e grupos:
  - **App:** Geral, Avisos, Cotas;
  - **Agentes:** Claude, Antigravity, Servidores MCP (com o total);
  - **Integrações:** GitHub;
  - **Outros:** Sobre o Prumo.
- **Busca** ("Buscar configuração"): ao digitar, a navegação mostra só as páginas que batem, cada uma com os títulos encontrados logo abaixo (12 px, `TEXT_MUTED`, recuados até o texto do item); clicar na página ou num título abre a página. Ignora maiúsculas e acentos, cada palavra precisa aparecer, e o nome da página conta para os títulos dela ("claude modelo"). Enter abre a primeira página encontrada; Esc com texto limpa a busca e só o Esc seguinte fecha o modal. Sem resultado: "Nada encontrado." O índice fica em `ui/settings/search.rs`: linha nova numa página entra lá também.
- **Página:** título Display, frase de apoio em `TEXT_MUTED` e grupos.
  - Cada grupo é um cartão `BG_SURFACE` com linhas: título e descrição à esquerda, controle à direita.
  - Mudanças são salvas na hora, sem botão Salvar.
- **Geral → Conversas apagadas:** linha "Excluir conversas arquivadas" com a descrição "Tira da lista do Prumo as N conversas arquivadas. Os arquivos do agente não são alterados." e o botão "Excluir…" (ghost vermelho), que abre a confirmação "Excluir N conversas?" de sempre. Conta só as arquivadas que ainda estão na lista; sem nenhuma, a descrição vira "Nenhuma conversa arquivada." e o botão fica desativado. (A maquete diz "Remove do disco": o Prumo nunca apaga os arquivos dos agentes.)
- **Sobre o Prumo:** mostra a versão em uso, o estado da busca e os caminhos de configuração e de dados locais. O indicador âmbar na engrenagem sinaliza uma versão disponível e abre Sobre. "Procurar atualizações" verifica, "Baixar atualização" inicia o download e "Reiniciar para atualizar" aplica o pacote. Uma cópia sem atualizador oferece "Ver versões no GitHub". Cada caminho tem um botão para abrir a pasta no Explorer.
- **Conta** (primeiro grupo das páginas Claude e Antigravity):
  - **Claude:** uma linha com o estado (`claude auth status`): "Conectado" com e-mail e plano e o botão Sair (secundário), ou "Desconectado" com Entrar (primário). Se as cotas acusarem falta de login, o título vira "Sessão expirada" e aparece "Entrar de novo" (primário). Entrar abre o `claude auth login` no modal de login; enquanto espera, uma linha com spinner; no fim, o resultado em `GREEN`/`RED`.
  - **Antigravity:** Entrar abre o modal na conta selecionada.
- **Erro de login fora das configurações:** no cartão de cotas e no erro do chat, a mensagem em `RED` ganha embaixo o botão secundário "Entrar no Claude"/"Entrar no Antigravity", que abre a página do provider.
- **Servidores MCP** é uma página do modal, não mais um modal separado (`mcp_modal.rs` vira página).
  - **Barra:** busca, segmentado Todos/Claude/Antigravity/Codex, Verificar conexões (secundário) e Novo (primário).
  - **Linha:** três logos (Claude, Antigravity, Codex), apagado quando o provider não tem um servidor com aquele nome.
  - **Menu ⋯:** "Copiar para o …" só para quem não tem o servidor, e "Copiar para todos" quando faltam dois. O que não dá para copiar ou editar fica desabilitado, com o motivo no hover.
  - **Destino do formulário:** Claude, Antigravity, Codex ou Todos. Avisos em `AMBER` para o que o Codex ou o Antigravity não aceitam.
  - **Cartão Sincronização:** entre o formulário e a lista, na mesma rolagem. Cabeçalho com **Aprovar e copiar** (primeira vez) ou **Sincronizar agora** (primários); embaixo, um bloco por pendência, separados por linha: perguntas (conflito, duplicata, edição, remoção) antes das cópias e dos bloqueios. Comandos em mono `TEXT_MUTED` com segredos mascarados, avisos em `AMBER`, resposta principal em botão secundário e as demais em ghost. "Remover dos outros" pede um segundo clique no botão de perigo. O texto do cabeçalho avisa que, depois de aprovado, os MCPs novos são copiados sozinhos; cada cópia automática gera o aviso na página e, com as notificações ligadas, um toast do Windows. Depois de aprovado, uma linha logo abaixo do cabeçalho traz o interruptor "Copiar os MCPs novos sozinho" (ligado por padrão); desligado com cópias pendentes, uma nota avisa que ligar as copia na hora. Um provider que entrou depois da aprovação (o OpenCode) traz de volta o **Aprovar e copiar** no cabeçalho, com uma nota em `TEXT_SECONDARY` dizendo que nada vai para ele até a aprovação; as cópias dele têm o botão "Copiar para o OpenCode" uma a uma.
  - **Computer use:** botão secundário entre Verificar conexões e Novo. Abre o formulário já preenchido (destino Todos, stdio, `uvx windows-mcp`) com um aviso AMBER de que o servidor controla mouse, teclado e apps do PC; nada é salvo até o usuário confirmar. É a forma de ter computer use no Windows, já que o nativo do Claude Code não roda em `-p`.
  - **Formulário de novo servidor:** abre como cartão no topo da lista, com o segmentado Formulário/Colar JSON.
  - **Cada linha:** ponto de status, nome em mono, pílula do transporte, pílula de problema ("precisa autenticar", "falhou ao conectar"), comando ou URL em mono `TEXT_MUTED`, logos dos providers (apagados onde não está ativo), toggle e menu ⋯. "Autenticar" aparece como botão secundário na própria linha.
  - **Conectar:** na segunda linha, à direita do comando, botão ghost pequeno (ausente em SSE e em `.mcp.json` não aprovado). Durante o teste vira **Cancelar**, com "Conectando… N s" embaixo; os outros botões da página continuam livres. O resultado fica numa terceira linha: `GREEN` "Conectado · N ferramentas", `AMBER` "Pede login" ou "não testado", `RED` o motivo, com as últimas linhas do erro em mono `TEXT_MUTED` e segredos mascarados.
- **Confirmações** (excluir conversas, fechar com turno rodando): modal pequeno de 400 px, por cima do de configurações. Título, texto e as ações Cancelar (ghost) e a ação final (destrutiva sólida).

### 6.7 Nova conversa

- **Pergunta centralizada** ("O que vamos fazer em *projeto*?") em Display, com a branch e o número de arquivos alterados embaixo.
- **Escolha do agente:** segmentado Claude/Antigravity.
- **Compositor:** o campo cresce de três até cerca de dez linhas. Mensagens maiores rolam dentro do campo, com os controles de envio sempre à vista.
- **Pasta de trabalho:** seletor acima do compositor com a pasta do projeto como padrão. As worktrees existentes aparecem por branch e mostram o caminho completo ao selecionar. A opção **Nova worktree…** usa o mesmo formulário do gerenciador. Depois de criar, a worktree fica selecionada no rascunho e o usuário envia a primeira mensagem quando quiser. Em caso de erro, o formulário mantém os valores e exibe o motivo junto aos campos.
- **Campo de mensagem** com os chips.
- **Atalhos das issues atribuídas:** cartões em duas colunas que começam a conversa com o contexto da issue.

### 6.8 Uso de tokens (modal)

Modal com o mesmo tamanho e moldura das configurações (6.6), aberto pelo botão **Uso** do bloco de cotas. Cabeçalho fixo e corpo com rolagem. Referência: `docs/design/maquete.html` (`#uso`) e [docs/tokens.md](tokens.md).

- **Cabeçalho:** título Display, frase de apoio e uma barra de controles: segmentado Hora/Dia, segmentado do período (Hora: 24, 48 e 72 h; Dia: 7, 30 e 90 dias) e, à direita, os selects de agente, projeto e modelo. Trocar Hora/Dia reinicia o período.
- **Cartões de total (4):** Tokens, Custo equivalente (US$; "—" sem preço conhecido, como no Codex), Respostas e Cache reaproveitado. Cada um mostra a variação sobre o período anterior de mesmo tamanho (mais uso em âmbar, menos em verde) **só quando o histórico lido cobre esse período** nos agentes com uso; senão, "sem histórico do período anterior" (o Claude Code apaga transcrições com cerca de 30 dias).
- **Gráfico de barras empilhadas** desenhado com o `painter`, em cartão `BG_SURFACE`: cache lido `#34343A`, cache escrito `#5A5A60`, entrada `TEXT_SECONDARY` e saída em `PRUMO` (a única cor). Eixo Y com 4 divisões de passo redondo, rótulos em mono; eixo X com um rótulo a cada N barras. Passar o mouse destaca a coluna, apaga as outras (35%) e abre um popover com o detalhe e o total. O segmentado **Tudo / Sem cache lido** (padrão Tudo) tira o cache lido das barras, porque ele costuma ser mais de 90% dos tokens e achata o resto. Ao lado, o botão **Período anterior** (desligado por padrão) sobrepõe o período anterior de mesmo tamanho: uma linha tracejada de 1,5 px em `TEXT_PRIMARY` a 55%, com um ponto de 2,5 px no centro de cada barra, ligando o total de cada barra anterior (a barra 1 do período anterior sobre a barra 1 do atual, respeitando o "Sem cache lido"). O eixo Y cobre as duas séries, a legenda ganha o traço "Período anterior" e o popover acrescenta a linha "Período anterior" com a data e o total dela. O botão fica desativado, com a dica "Sem histórico do período anterior", quando o histórico lido não cobre esse período (a mesma regra dos cartões).
- **Mapa de calor** (hora do dia × dia da semana, no mínimo 7 dias), célula de 3 px de raio: `BG_ACTIVE` sem uso, e `PRUMO` cada vez mais forte conforme o uso (raiz quadrada, para o uso leve aparecer). Hover mostra "Qui, 14h: 12 M".
- **Onde foi o gasto:** barras de participação (6 px, `TEXT_SECONDARY`) com o valor em mono; abas Projeto, Modelo e Agente; os grupos além do sexto viram "Outros (N)".
- **Conversas que mais consumiram:** as 5 primeiras por tokens, com título, agente · projeto · modelo e as colunas Tokens, Respostas e US$ (mono, alinhadas à direita).
- **Projeção da cota semanal:** uma linha por agente com cota lida (Claude e Codex): barra de 8 px com o usado, marca branca no ritmo esperado (âmbar acima do ritmo, vermelha a partir de 90%) e a frase "No ritmo médio desta janela a cota acaba *Ter 14:28*, cerca de *2d 4h* antes de resetar" (ou "você chega ao reset com cerca de *N%* usado"), mais o dia mais pesado da janela. É linear, sobre o ritmo médio desde o início da janela, e some até 3% dela decorrido. Os percentuais dizem "usado", ao contrário da sidebar, que mostra o que resta.
- **Exportar CSV:** botão secundário à direita da barra de controles; abre o diálogo de salvar e grava as barras do período mostrado (vírgula, ponto decimal, hora local). O resultado aparece em verde ou vermelho sob a barra por 8 s.
- **Antigravity** entra no gráfico e nos totais quando o banco tem contadores válidos. O custo equivalente usa a tarifa de texto do Gemini quando houver preço conhecido para o modelo. O rodapé indica quantas respostas ficaram fora do custo.
- **Vazio:** "Sem uso neste período com esses filtros." (ou "Lendo as conversas…" até a primeira leitura) no lugar do gráfico.

### 6.9 Faixa de subagentes e tarefas em background

Cartão compacto (`BG_PANEL`, borda `BORDER`, raio 10 px) logo acima do compositor, exibido só quando a conversa tem subagentes ou tarefas em background (`src/ui/transcript/tasks_strip.rs`). Referência: `#tasksStrip` em `docs/design/maquete.html`.

- **Cabeçalho:** `"Subagentes · N rodando"` (ou `"Tarefas em background · N rodando"` quando há comandos/hooks), clicável para recolher/expandir.
- **Linhas ativas (em árvore indentada por `parent_id`):** ícone distinto por tipo (quadro de subagente com ponto de status no canto inferior direito para `Subagent`; `>_` para `Shell`; ponto simples para `Hook`), título em destaque, tempo decorrido compacto à direita (`53s`, `1m`, `2m`) e botão fantasma **Parar** quando o provider suporta parada individual.
- **Concluídos recolhidos no pé:** linha `"Subagentes anteriores  N >"` (clicável para expandir o histórico já finalizado sem poluir os ativos).

### 6.10 Cache do prompt e aviso de contexto longo

Duas peças acima do compositor (src/ui/transcript/cache_strip.rs), referência #cacheLine e #cacheWarn em docs/design/maquete.html.

- **Linha de cache:** texto pequeno em TEXT_MUTED com ponto de status: GREEN \"Cache ativo · 42 min\" (tempo que resta, em minutos; abaixo de 1 min mostra segundos), cinza \"Cache expirado há 12 min\". Só aparece quando há dado. O tooltip explica que a mensagem seguinte ao fim do cache reenvia o contexto inteiro.
- **De onde vem o tempo:** *Claude* informa o TTL em cada resposta (ephemeral_1h ou ephemeral_5m), então a contagem é exata. *Codex* não informa: o cache é automático e some depois de ~5 a 10 min parado, então a linha diz \"estimado\". *Antigravity* (Gemini, cache implícito sem garantia) não traz dado pelo ACP: não há contagem, só o aviso quando a conversa ficou parada.
- **Aviso (anner âmbar, o mesmo da conversa alterada fora):** aparece quando o cache acabou (ou, no Antigravity, ficou 30 min parada) e o contexto passa do limite configurado (padrão 50 mil tokens). Texto: \"O cache expirou. A próxima mensagem reenvia ~N mil tokens do contexto e consome mais cota.\" Ações: **Ignorar** (ghost, esconde até a próxima resposta) e **Compactar antes** (secundário, só Claude e Codex).
- **Limite:** Configurações → Geral, \"Avisar contexto longo a partir de\" com 25 mil, 50 mil, 100 mil ou 200 mil tokens.

### 6.11 Worktrees do projeto

- **Lista:** modal com o nome do projeto no título e rolagem no corpo. Cada linha mostra branch, caminho absoluto em mono e estado em texto. A pasta principal vem primeiro. Uma worktree indisponível permanece visível com seu último caminho.
- **Ações:** **Nova worktree** abre um formulário com branch nova, referência local de origem e pasta de destino. **Abrir pasta** abre o Explorer. A linha exibe **Remover** apenas quando elegível e informa o motivo quando houver impedimento. A confirmação destrutiva exibe branch e caminho por extenso e informa que a branch será mantida. Cancelar volta à lista.
- **Limpar worktrees mescladas (N):** no menu do projeto, só com N maior que zero. Abre o mesmo modal com uma linha por worktree cujo PR foi mesclado. Com arquivos ignorados, a linha lista os nomes de primeiro nível (`target/`, `.env`) e a caixa nasce desmarcada. As bloqueadas aparecem com o motivo. O texto informa que a branch e o histórico são mantidos.
- **Cabeçalho da conversa:** a linha de contexto abaixo do título, ou das abas, mostra a branch e a pasta usadas pelo painel. Em largura reduzida, o caminho pode ser truncado ali, com o valor integral no tooltip. No gerenciador e na confirmação, o caminho quebra em várias linhas.
- **Pasta indisponível:** o contexto usa `AMBER` com o rótulo **Pasta indisponível** e mostra o último caminho. O histórico continua visível. Compositor, Terminal e Alterações apresentam o estado indisponível para aquele painel.

### 6.12 OpenCode (proposta para a v0.30.0)

Manter o fundo neutro e a densidade das outras conversas. Usar verde-água no foco e na seleção da conversa. Conexão e sucesso continuam em verde. Na maquete, selecionar OpenCode na barra de demonstração ou em Nova conversa.

- Em Nova conversa, oferecer o OpenCode quando instalado. Em larguras pequenas, manter os quatro ícones e mostrar o nome ao passar o mouse. O cabeçalho mostra custo e tokens do turno. A transcrição indica novas tentativas, compactação e atividade das sessões-filhas.
- O seletor agrupa modelos do OpenCode por provedor de origem. A busca inclui o identificador completo. Favoritos e resultados mostram a origem junto do nome. O rodapé só exibe esforço se houver variantes.
- O compositor mostra o modelo e o agente do diretório. Planejar ativa `plan` e volta ao agente anterior ao desligar. Ocultar o controle quando não houver `plan`.
- A sidebar mostra 5 h e semana. Para gasto estimado, mostrar moeda e “estimado” sem barra ou marcador de ritmo. O detalhe mensal fica em Cotas.
- O cartão de pergunta segue a largura da transcrição. Exibir rótulos, campos obrigatórios, erros junto ao campo e as ações Responder, Recusar e Cancelar. Ao validar, focar o primeiro campo inválido.
- Configurações reúne conta, executável e padrões. MCPs usa o filtro existente. Em painéis estreitos, priorizar o campo de mensagem e manter os seletores acessíveis por teclado.

### 6.13 Login no terminal

Na maquete, abra **Login** ou use `#login` (o estado de falha está em `#login-falha`). Modal `BG_PANEL` de até 800 px, raio 14, sobre a tela de origem. Título com o nome do destino e, para MCP do Claude, aviso em âmbar e confirmação antes de substituir o login.

A grade em `BG_CODE` recebe o teclado, inclusive Esc, setas e Ctrl+V. São 18 linhas com rolagem para caber em janelas menores. No rodapé, tempo restante em mono e destaque `PRUMO`, **Abrir link de novo** (secundário, enquanto houver URL HTTPS) e **Cancelar** (ghost). O tempo só aparece enquanto o CLI roda. Clique fora não fecha. O sucesso fecha o modal e volta à tela de origem; uma falha o mantém aberto com a grade, o motivo em `RED` e **Fechar** (primário) no lugar de Cancelar, para a saída do CLI continuar legível.

### 6.14 Modo Orquestração

A conversa continua no centro. O modo é optativo por conversa e segue a paleta neutra (`BG_PANEL`, `BG_SURFACE`, `BORDER`), com destaque `PRUMO` para navegação da orquestração, assinatura do provider em cada agente e cores fixas de status (`GREEN`, `AMBER`, `RED`).

- **Compositor:** chip de equipe (ex.: **Desenvolvimento**) ativa o modo na conversa após revisar projeto, base Git, destinos, permissões e teto de trabalho. Permissões do chat comum não se misturam com o modo.
- **Faixa acima do compositor:** cartão `BG_PANEL` com borda `BORDER` e raio 10. Mostra quem está trabalhando, quantos aguardam e o próximo bloqueio (ou aprovação). Expandir ou recolher mantém a posição de leitura; mudanças de estado atualizam a linha sem roubar o foco.
- **Painel lateral (Orquestração):** entra no `SidePane` com `ScrollArea` vertical (`auto_shrink([false, false])`) e vistas em segmentado: **Árvore**, **Quadro**, **Aprovações**, **Equipes**, **Memória** e **Entrega**. Selecionar uma tarefa realça pré-requisitos e dependentes, e mostra o detalhe (contrato, modelo efetivo, pasta, mensagens, evidências e tentativas) com ações de pausar, cancelar ou retomar.
- **Agrupamento na sidebar:** conversas de subagentes vinculadas a uma execução ficam ocultas da lista principal (exceto durante busca ou se a conversa pai for removida) e aparecem num dropdown recolhível (`▸ N subagentes` / `▾ N subagentes`) indentado logo abaixo da conversa coordenadora, com ponto colorido do provider, papel e acesso direto à transcrição.
- **Janela estreita e múltiplos painéis:** cada ação atua sobre a execução da conversa/painel em foco; fechar uma aba não cancela tarefas em execução. Todos os estados têm rótulo em texto (sem depender apenas de cor) em PT-BR e EN.

## 7. Interação

- **Cursor de mão em tudo que é clicável:** linhas, chips, bloco de cotas, abas, toggles, opções de menu e botões. No `egui`, use `on_hover_cursor(CursorIcon::PointingHand)` em respostas de `interact` e `Sense::click()` (o `interact_cursor` global só cobre widgets padrão).
- **Hover:** transição de cor de ~100 ms com `lerp_color` e `ctx.animate_bool_with_time`. O egui só redesenha enquanto a animação está em curso.
- **Foco por teclado:** anel `accent_soft` de 3 px com a borda `accent_line`.
- **`Esc`, em ordem:** fecha a confirmação; depois o modal de configurações; depois o popover aberto; por fim, interrompe o turno.
- **Atalhos:**
  - `Ctrl+B` sidebar (mostra ou esconde)
  - `Ctrl+Shift+B` alterna a sidebar entre aberta e compacta (e mostra, se estiver escondida)
  - `Ctrl+N` nova conversa
  - `Ctrl+F` busca (com a sidebar compacta, abre a forma aberta, onde a busca existe)
  - `Ctrl+Shift+G` alterações
  - `Ctrl+,` configurações
  - `Ctrl+1..9` modelo favorito
  - `1..9` marca a opção da pergunta ativa (a primeira sem resposta) e `Enter` responde, só com o campo de mensagem vazio e sem foco em outro campo; os números aparecem em `kbd` só na pergunta ativa
- **Tooltips:** em todo botão só de ícone, com o atalho quando houver.

## 8. Implementação no egui

- **Assinatura por agente:** `accent(provider)`, `accent_soft` e `accent_line` em `style.rs`. Quando a conversa ativa (ou o agente da nova conversa) muda, atualize `visuals.selection` e o que mais o tema guardar com a assinatura; nos widgets, passe a cor calculada uma vez por quadro, sem recalcular por item. Não custa redesenho extra.
- **Painéis flutuantes:** o painel externo usa `BG_BASE` sem margem; cada área é um `egui::Frame` com `fill(BG_PANEL)`, `stroke(BORDER)`, `corner_radius(10)` e `inner_margin` próprio. O espaço de 6 px vem da margem externa entre os painéis.
- **Ícones:** os SVGs Solar em `assets/icons/solar`, recoloridos com `tint`. Ícones que faltam (ex.: conversa, pasta, sino, tomada, ⋯, atualizar) entram como SVG no mesmo estilo (traço 1,5, cantos arredondados). Não use símbolos Unicode; a fonte não tem a maioria deles.
- **Barras, tracinho de ritmo, pontos, anel de contexto e toggle:** desenhe com o `painter` (`rect_filled`, `circle_filled`, arcos via `Shape::Path`). É barato e não depende de widget.
- **Ponto pulsante e brilho do "Trabalhando…":** anime a opacidade ou a cor pelo tempo e peça `request_repaint_after` só enquanto o turno roda. Parado, nada se redesenha.
- **Popovers:** use `egui::Area` com `Order::Foreground`, ancorado ao `Rect` do botão do quadro atual. Calcule a posição como na maquete: centralizar no botão, ficar acima dele e limitar à área da conversa.
- **Modal de configurações:** `egui::Modal` com `Frame` de tamanho fixo e `ScrollArea` com `auto_shrink([false, false])`. Se o `Modal` atrapalhar (Esc, clique fora, empilhar a confirmação), troque por um `egui::Area` próprio com o fundo escurecido pintado.
- **Não fazer:**
  - blur ou vidro;
  - imagem de fundo;
  - degradê em áreas grandes;
  - sombra em itens da transcrição;
  - qualquer cálculo por quadro em `ui/transcript.rs` além do que já existe (veja as armadilhas de virtualização no `CLAUDE.md`).
- **Campo novo que muda a altura de um item da transcrição** entra no `fingerprint` (regra já existente).

## 9. Ordem de implementação

Cada etapa é um commit (ou mais), validado com `fmt`, `clippy` e `test`. Juntas, formam a **v0.5.0**.

1. **Tokens e fontes:** cores (com a assinatura por agente), Semibold, Segoe UI Variable (se passar no teste), realce de sintaxe e rótulos em caixa normal.
2. **Moldura:** painéis flutuantes, barra de título enxuta e faixa de ícones (`ui/rail.rs`), que leva os botões que hoje estão na barra de título.
3. **Botões:** os helpers `primary_button`, `secondary_button`, `ghost_button`, `icon_button` e `danger_button` em `style.rs` ou `widgets.rs`; troca de todos os `small_link` e do "Gerenciar…".
4. **Sidebar:** item de conversa com logo e ponto pulsante, e o bloco de cotas no pé (com a regra do agente da conversa).
5. **Configurações em modal com navegação;** MCP vira página (`mcp_modal.rs` → página dentro de `settings.rs` ou `ui/settings/`).
6. **Campo de mensagem em cartão,** com os chips e os popovers reposicionados (seletor de modelo e menu `/`).
7. **Transcrição:** cartão do usuário, linhas de ferramenta, cartão de edição, chip de `.md` e cartão de permissão.
8. **Painel lateral:** cabeçalhos e listas de Alterações, Markdown, GitHub e Cotas no novo padrão.
9. **Nova conversa:** estado vazio com a pergunta, o agente e as issues.

## 10. Fora do escopo

Itens que aparecem na maquete só como ilustração e **não** fazem parte da v0.5. Os que valem a pena estão na seção "Depois" do [`PLANO.md`](PLANO.md):

- heatmap de uso por dia;
- "Ordem da sidebar" (Atividade/Manual) nas configurações;
- aviso de "turno terminou com o app em segundo plano";
- "Abrir pasta de dados" em Sobre;
- "Ligar o GitHub em todos os projetos";
- tema claro.

### Worktrees da orquestração

Em Geral, o modo de orquestração revela controles compactos para novas execuções. Usar os mesmos seletores numéricos e interruptores da seção. A aba Entrega mostra, em texto secundário, as worktrees de escrita e de leitura, as operações de preservação e falhas. Desabilitar a montagem enquanto os resultados estão sendo salvos.
