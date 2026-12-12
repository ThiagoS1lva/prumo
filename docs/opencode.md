# Prumo: integração com o OpenCode (v0.30.0)

Plano para trazer o **OpenCode** como quarto provider, ao lado do Claude, do Antigravity e do Codex, com **paridade completa**: pace e gasto, conversas na sidebar, transcrição, chat integrado com aprovações e perguntas, modelos e agentes, MCPs e conta. Tudo passa pelo binário oficial `opencode` e pelo servidor local que ele mesmo sobe, seguindo as regras de [`CLAUDE.md`](../CLAUDE.md).

## Revisão de 12/12/2026

**Etapas 0 a 9 implementadas.** A meta é a v0.30.0. A base é a v0.29.0 (`036f874`). Este plano recupera a proposta de `ba80a21` e mantém a [maquete atual](design/maquete.html). O aplicativo reconhece quatro providers. Configurações › OpenCode permite verificar o caminho, com busca automática pelo PATH e pelo npm. Os campos de modelo, agente e esforço já são preservados no TOML. O painel abre o histórico local e permite enviar mensagens. O seletor oferece modelos, variantes e agentes. Configurações › OpenCode mostra a conta e os padrões das conversas novas, e o chat faz o login quando o ACP pede. A sidebar, o painel de Cotas e o modal de tokens mostram a cota oficial ou o gasto estimado. A página de MCPs lista, adiciona, edita, liga, desliga e remove os servidores do OpenCode. As perguntas do OpenCode viram o cartão de formulário, validado numa conversa real com modelo gratuito. A próxima entrega é o release.

`Provider::ALL` reúne os quatro identificadores. `Provider::ENABLED` mantém as operações implementadas nos três providers atuais. `Provider::chat_providers` acrescenta o OpenCode quando o executável é encontrado, sem alterar cotas e MCPs. Sem executável, o seletor e os atalhos ignoram os favoritos do OpenCode.

Revalidei o executável do npm no Windows, a versão 2.0.28, o handshake ACP v1 com `loadSession` e a resposta dos catálogos de modelos e agentes. A rota de limites continua respondendo 404. Nenhum prompt foi enviado. Os detalhes de banco e as contagens da sondagem de 05/12 são referências para os testes.

### Cliente ACP compartilhado · etapa 2

- `chat/opencode.rs` resolve o executável e cria o perfil. `chat/acp/profile.rs` separa argumentos, capacidades, modos e padrões. Contas, bancos, imagens externas e injeção de MCPs do Antigravity ficam restritos ao perfil dele.
- `chat/acp/sessions.rs` negocia abertura, retomada e listagem paginada. O OpenCode confirma modelo, esforço e agente antes do primeiro prompt. A retomada sem replay exige histórico local completo e suporte do servidor.
- O cliente anuncia autenticação em terminal, formulários e compactação. O login interativo, a apresentação de compactação e os cartões de formulário pertencem às etapas seguintes (o cartão de formulário entrou na etapa 9).
- `cargo test chat::acp` usa um servidor simulado por stdio e a captura existente do Antigravity. `cargo test dados_reais_opencode -- --ignored` executa apenas `initialize` e `session/list` no CLI local. A fixture de abertura do OpenCode é sintética. Guardar capturas reais depende de autorização.

### Histórico e transcrição · etapa 3

- O worker de sessões verifica o executável e acompanha `opencode.db` e `opencode.db-wal`. Mudanças no `time_updated` invalidam a transcrição com precisão de milissegundos. A leitura usa uma transação SQLite somente leitura. Uma falha temporária preserva o índice anterior.
- O registro de `session_v2` prevalece sobre `session` mesmo quando arquivado, vazio ou filho. Títulos automáticos dão lugar à primeira linha da mensagem inicial. Na sondagem de 12/12 havia 242 IDs compartilhados entre os esquemas. O índice final reuniu 196 conversas atuais e 78 antigas. A reserva ACP cobriu as 196 atuais.
- O painel abre o histórico sem iniciar ACP. Mostra texto, raciocínio, anexos de imagem incorporados, ferramentas, resultados, diffs e avisos. Referências externas nunca são abertas durante a leitura.
- Compactação no histórico: no formato atual, a linha `compaction` traz `summary` e `reason` (`manual` ou `auto`; 45 linhas nesta máquina, todas `completed`); no antigo, é uma mensagem do usuário com a parte `compaction` (`auto`, `overflow`) seguida de uma resposta com `summary: true` e `mode: "compaction"`, cujo texto é o resumo. Os dois viram o aviso "Contexto compactado" (ou "... automaticamente") com o resumo no detalhe, e o resumo antigo deixa de aparecer como fala do agente. No chat, o `compaction_update` com `reason: "auto"` usa o mesmo texto.
- Se o esquema do índice mudar, `session/list` consulta todas as páginas em um processo. Na v2.0.28 local, 86 sessões-filhas vieram sem o marcador `_meta["opencode/child-session"]`. A reserva cruza os IDs com `parent_id` e arquivamento. Se nem o vínculo de parentesco puder ser lido, o app preserva o índice anterior. A reserva cobre a listagem, e a transcrição ainda depende de um esquema local compatível.
- `cargo test dados_reais_opencode -- --ignored --nocapture` confere a listagem, abre um histórico de cada formato, renderiza o painel e compara o índice com uma projeção temporária anonimizada. A projeção preserva duplicidades e condições de visibilidade usando identificadores e conteúdo fictícios.

### Etapa 4 — Chat integrado

- Nova conversa e Nova conversa ao lado oferecem o OpenCode quando instalado. O seletor usa só os ícones se faltar espaço. A ação de verificar o executável atualiza a disponibilidade. O compositor mostra o modelo e o agente.
- Abrir um rascunho ou ler o histórico não inicia processo de chat. O primeiro envio cria a sessão; numa conversa existente, chama `session/resume` sem replay quando o histórico do `opencode.db` foi lido por inteiro (sem o aviso de trecho ilegível), e `session/load` com replay nos outros casos ou se o servidor recusar a retomada. Cada conversa tem processo próprio, inclusive em worktrees. O encerramento por ociosidade preserva a transcrição.
- O chat recebe texto, raciocínio, imagens, ferramentas, permissões, título e comandos do diretório. O cabeçalho separa os tokens do turno do custo acumulado em USD. O anel indica o contexto usado. O chat mostra a próxima tentativa e a compactação. Texto e ferramentas de sessões-filhas não alteram os indicadores da sessão-pai.
- `cargo test opencode` inclui os fluxos de criação e reabertura com servidor simulado, as três respostas de permissão e o painel em PT-BR e EN. Os testes com dados reais permanecem somente leitura. A conversa com modelo real no projeto descartável está prevista na etapa 9.

### Etapa 5 — Modelos, esforço e agentes

- `sources/opencode_api.rs` usa `opencode api get` com o cabeçalho `x-opencode-directory`. O compositor consulta o catálogo em segundo plano, com cache por executável e diretório efetivo. A validade é de cinco minutos e, em caso de erro, há nova tentativa manual ou automática após 15 segundos. Uma falha ao recarregar mantém o catálogo anterior. As opções da sessão ACP têm prioridade.
- O seletor agrupa por `providerID` e usa `id` para distinguir variantes rápidas com o mesmo `modelID`. A busca inclui a origem e o identificador. Favoritos usam `opencode:<provider>/<id>`. Os atalhos Ctrl+1 a Ctrl+9 atuam apenas no painel em foco.
- O controle de esforço aparece quando há variantes. Trocar o modelo limpa o esforço anterior. Planejar guarda o agente anterior e só aparece se houver `plan` e outro agente. Em painéis estreitos fica dentro da lista de agentes.
- Os padrões salvos valem para novas conversas. Reabrir uma conversa respeita o estado do servidor. Uma mudança durante o turno fica para a próxima mensagem, com confirmação sequencial pelo ACP.
- Em 12/12/2026 a consulta local retornou 162 modelos e dois agentes visíveis no diretório do Prumo. `cargo test dados_reais_opencode_catalogo -- --ignored --nocapture` repete a leitura sem enviar prompts. Os testes automatizados do seletor usam dados simulados.

### Etapa 6 — Conta e configurações

- O status vem de `opencode auth list --format json`: só o nome de cada integração com conta e a quantidade de conexões. Rótulos e IDs de credencial são descartados, e as entradas `mcp_*` (OAuth de MCP) ficam de fora. O `/api/integration` lista todas as integrações conhecidas (335 na sondagem de 12/12), por isso não serve como status.
- Entrar roda `opencode auth login` e Sair roda `opencode auth logout` num console próprio. O próprio logout pergunta qual conta sair, e fechar o console cancela; essa é a confirmação.
- Os padrões de modelo, esforço e agente usam o catálogo da pasta selecionada. Trocar o modelo devolve o esforço ao padrão, e um valor salvo fora do catálogo continua na lista.
- Quando a abertura da sessão ou o prompt volta com `auth_required`, a mensagem já está na transcrição e o backend guarda o prompt recusado. O cartão roda `opencode acp --login` no diretório da conversa; ao concluir, o Prumo reabre o ACP e reenvia a mensagem. Uma falha no login vira o erro da conversa.
- `cargo test dados_reais_opencode_conta -- --ignored --nocapture` roda só o `auth list` e imprime a contagem.

### Etapa 7 — Cotas e gasto

- `sources/opencode_usage.rs` tenta `GET /api/experimental/usage/limits` pelo `opencode api`. A resposta só vale com `go.rolling`, `go.weekly` ou `go.monthly` e `percent` numérico; `limited` leva a janela a 100%. Em 12/12 a rota respondeu `HTTP 404` com código de saída 1, e o Prumo usa o gasto local.
- O gasto soma o `cost` das mensagens `assistant` em 5 h, 7 dias e 30 dias. **A mesma mensagem existe em `message` e `session_message` com o mesmo id** (19.751 no banco desta máquina, com custos iguais): o formato antigo só entra quando o id não está no novo. Subagentes somam na conversa de origem. O raciocínio conta como saída.
- `WindowKind::Monthly` não tem duração fixa, então não gera ritmo, projeção nem alerta. `ProviderUsage::spend` guarda o gasto em US$ separado das janelas percentuais.
- Sidebar: com cota oficial, 5 h e semana como nos outros agentes; com gasto, o valor e "estimado", sem barra; com tudo zerado, "Sem dados de cota". O gasto nunca concorre à terceira linha. O painel de Cotas mostra 5 h, 7 dias e 30 dias, e o custo da conversa usa primeiro o `usage_update` do ACP.
- O modal de tokens recebe os eventos do OpenCode e ganha o filtro "OpenCode". A leitura custa cerca de 0,5 s para 25 mil mensagens e roda no máximo uma vez por minuto, depois de o banco mudar. A projeção semanal só usa a cota oficial.
- Em 12/12 as 25.022 mensagens locais somavam US$ 0 nas três janelas, então esta máquina mostra "Sem dados de cota". `cargo test dados_reais_opencode_gasto -- --ignored --nocapture` repete a leitura e imprime só os totais.

### Etapa 8 — MCPs

- `sources/mcp/opencode.rs` lê `mcp.servers` em `~/.config/opencode/{opencode.json,opencode.jsonc}` e, como o OpenCode, em cada pasta da raiz do disco até o projeto: primeiro os `opencode.json(c)` diretos, do mais distante ao mais próximo, depois os de `.opencode/` na mesma ordem (qualquer `.opencode` vale mais que um arquivo direto). Em nomes repetidos vale o arquivo de maior precedência. Conferido com `opencode debug config` em 12/12: o `config.json` da pasta global não é lido, e `XDG_CONFIG_HOME`, `OPENCODE_CONFIG` e `OPENCODE_CONFIG_DIR` não mudam as fontes na v2.0.28. O `opencode mcp add` sem `--global` grava no `opencode.json` da própria pasta. O formato antigo, com os nomes direto em `mcp`, ainda é lido pela v2.0.28 (conferido com `opencode mcp list` em pastas novas, 12/12): no mesmo arquivo, `mcp.servers` ganha num nome repetido; entre arquivos vale a precedência do arquivo. Cada formato só respeita a própria chave de desligar: `disabled: true` em `mcp.servers` (lá `enabled: false` não desliga) e `enabled: false` no formato antigo (lá `disabled` não desliga). Ler, ligar, desligar, trocar e remover seguem essas regras; o `opencode mcp add` sempre grava em `mcp.servers`.
- O status vem do `GET /api/mcp` (`connected`, `pending`, `disabled`, `failed` com `error`, `needs_auth`). **A primeira consulta de um diretório volta com `data: []`** enquanto o serviço sobe os MCPs; a página tenta de novo depois de 3 s. O reload é `POST /api/location/reload`.
- Adicionar usa `opencode mcp add [--global] [--env k=v | --url u --header k=v] <nome> [-- comando...]`. Testado numa pasta temporária: ele **sobrescreve um nome existente sem avisar**, preserva os comentários do `.jsonc` e grava no `opencode.jsonc` quando ele existe. O Prumo relê a configuração antes (nome existente é recusado) e depois (o servidor precisa estar lá).
- Ligar, desligar, editar e remover editam o JSONC com `sources/jsonc.rs`, que guarda a posição de cada valor e troca só o trecho do servidor. A edição é recusada se o arquivo não tem mais o servidor como a página o mostrou ("recarregue a lista"); há cópia em `%LOCALAPPDATA%\prumo\mcp\backup`, escrita por temporário, releitura e volta ao conteúdo anterior se ela falhar. A validação confere `$schema`, o efeito pedido e que o resto do arquivo não mudou. Desligar grava `disabled: true`; ligar troca `disabled` para `false` e um `enabled: false` antigo para `true`.
- Servidores com `cwd`, `oauth`, `codemode`, `timeout`, `protocol` ou outro campo desconhecido não são editados nem copiados pelo Prumo. Editar regrava o bloco do servidor (comentários dentro dele se perdem; o formulário avisa).
- Página: filtro OpenCode e destino no formulário só com o executável; escopo Global ou Projeto (Projeto só com uma conversa de projeto aberta; o "Local" do Claude vira Global no OpenCode); toggle; Autenticar abre `opencode mcp auth <nome>` num console quando o status é `needs_auth`; o menu ⋯ dos remotos tem Sair da conta, que roda `opencode mcp logout <nome>` sem console (sem credencial guardada ele também sai com 0 e "No stored credentials"). SSE é recusado.
- Sincronização entre agentes ([mcp-sync.md](mcp-sync.md)): o OpenCode é o quarto destino, lido da pasta global. Copiar usa `opencode mcp add --global`; trocar e remover editam o JSONC; há cópia dos arquivos globais antes da primeira escrita. Como entrou depois da aprovação, ele espera a dele: com o histórico já aprovado, nada vai para o OpenCode nem sai dele até "Aprovar e copiar" (o `sync.json` ganha `joined`). O observador também olha os `opencode.json(c)` globais. O hub continua com os três providers anteriores (veja "Depois").
- `cargo test dados_reais_opencode_mcp -- --ignored --nocapture` lê a configuração e o status reais e imprime só escopo, transporte e estado.

### Etapa 9 — Perguntas e polimento

- `elicitation/create` com `mode: "form"` vira o mesmo cartão de formulário das elicitações MCP do Claude e do Codex (`chat/form.rs`): texto, número, sim/não, escolha única ou múltipla, obrigatórios e validação. Um campo `<chave>_custom` do schema aparece como o campo de texto que é. Sem nome de servidor, o título é "O OpenCode pede informações".
- Enviar responde `accept` com o `content` validado; Recusar, `decline`; Cancelar, interromper o turno ou encerrar o processo, `cancel`. Outro `mode` recebe `decline`. Enviar fica sempre clicável: com pendência, os erros aparecem em vermelho junto a cada campo e o foco vai para o primeiro inválido; Enter num campo de texto envia, e Tab percorre campos e opções, que ganham o anel de foco. O cartão não é gravado em `pendentes/` e as respostas não vão para o disco.
- `cargo test opencode_pergunta` roda as três respostas contra o servidor ACP simulado.
- No histórico lido do banco, o `task` (subagente) mostra o tipo e a descrição; o `question`, a primeira pergunta; `webfetch`, `websearch` e `skill`, a URL, a busca ou o nome.
- **Conversa real em 12/12** (`opencode/deepseek-v4.1-flash-free`, pasta temporária, pelo `AcpBackend` do Prumo): o modelo gravou o arquivo pedido com `write` (sem pedido de permissão no agente `build` padrão), chamou o `question`, que chegou como `elicitation/create` com os campos `q0` (escolha única) e `q0_custom` (texto), ambos opcionais e com título e descrição; o `accept` com a primeira opção chegou ao modelo, que a citou na resposta. Turno em 9 a 13 s, custo US$ 0. Desde então o teste também encerra o processo e reabre a conversa com `session/resume` e o histórico do banco: o segundo turno lembrou a cor escolhida (5 s, US$ 0, sem replay). Para repetir (gasta cota; sem a variável o teste não faz nada): `PRUMO_OPENCODE_MODELO=opencode/<modelo>-free cargo test dados_reais_opencode_conversa -- --ignored --nocapture`. No fim, o teste bifurca a conversa, confere a cópia no banco e apaga as duas: as execuções a partir de 12/12 não deixam sessão no `opencode.db` (as das três primeiras continuam lá, ligadas a pastas temporárias que não são projeto do Prumo).
- **Bifurcar e apagar.** O menu da conversa do OpenCode na sidebar tem Bifurcar: um `opencode acp` curto faz `session/fork` na pasta da conversa (o OpenCode recusa conversa vazia) e a cópia, com o mesmo título e o histórico até ali, abre sozinha quando a lista a trouxer do banco. Na confirmação de Excluir, com alguma conversa do OpenCode, a caixa "Apagar também no OpenCode (não dá para desfazer)" começa desmarcada; marcada, o Prumo chama `session/delete`, que tira a sessão do `opencode.db` de vez (um id que não existe também responde `{}`). Sem a caixa, como nos outros agentes, a conversa só some da lista do Prumo. Andamento e resultado aparecem numa linha da sidebar.

### Mudanças desde o plano original

- **Conversa e worktree.** Usar o diretório efetivo do painel em todas as chamadas. Separar o cache por executável e diretório. Testar dois painéis com worktrees diferentes. Trocar modelo, interromper e aceitar uma permissão em um deles deve preservar o outro.
- **ACP.** Separar a criação do processo em `chat/acp/process.rs`, o estado da sessão em `chat/acp/mod.rs` e o contrato de chat em `chat/acp/backend.rs`. Manter banco, imagens e contas do Antigravity no perfil dele. Testar os dois perfis antes de habilitar o seletor.
- **Seletor.** Atualizar também a lista explícita em `ui/model_picker.rs`, os favoritos e os atalhos. Uma configuração antiga deve abrir sem mudar o provider padrão. Sem executável, manter o diagnóstico nas Configurações e ignorar favoritos indisponíveis.
- **Cotas e tokens.** Manter gasto em dólares separado das janelas percentuais de `model.rs`. Não produzir ritmo, alertas ou comparações de cota a partir de custo. Só calcular ritmo mensal com início e fim conhecidos. No modal de tokens, agregar em `usage_stats.rs` uma vez por mensagem, sem somar registros duplicados dos dois esquemas.
- **MCPs.** Na etapa 8, integrar descoberta, diagnóstico, sincronização e aplicação em `sources/mcp*`. Testar a prévia e a reversão com um quarto destino. Manter o [hub](mcp-hub.md) restrito aos providers atuais até testar isolamento e colisões. O [ACP do OpenCode](https://opencode.ai/docs/cli/acp/) permite compartilhar servidores entre sessões do diretório durante a vida do processo. Usar um processo por conversa e evitar injetar servidores já configurados.
- **Validação.** Cobrir PT-BR e EN, sidebar compacta, painel estreito e instalação ausente. Testar limites com resposta simulada enquanto a rota retornar 404. Para leituras locais, usar um teste ignorado sem login, criação de sessão ou envio.

## Decisões

| Tema | Decisão |
| --- | --- |
| Canal | **`opencode acp`** (ACP v1, JSON-RPC 2.0, um JSON por linha no stdio). Um processo por conversa, encerrado por ociosidade (`idle_minutes`). O `AcpBackend` do Antigravity é generalizado com um perfil de provider. |
| Dados | **`opencode api`** conversa com o serviço local do OpenCode. O diretório do projeto vai no header `x-opencode-directory`. Serve para catálogo de modelos, agentes, MCPs e integrações. Não é uma API remota e não usa token do usuário. |
| Credenciais | **Nunca** ler `~/.local/share/opencode/auth.json`, a tabela `credential` (nem `account`/`account_state`) ou chamar `opencode auth export`. Conta e login vêm de `/api/integration`, `opencode auth list` (sem valores) e `opencode auth login`. |
| Binário | O executável real no Windows fica em `%APPDATA%\npm\node_modules\@opencode\cli\bin\opencode.exe`; o PATH costuma ter só `opencode.cmd`, que o `Command::new` do Rust não executa. Ordem de busca: `opencode_binary` no `config.toml` → `opencode.exe` no PATH → caminho do npm global. Sem binário, o OpenCode some da interface e as Configurações explicam como apontar o caminho. |
| Histórico | **SQLite somente leitura** em `~/.local/share/opencode/opencode.db`, nas tabelas `session`/`session_v2` e `session_message`/`message`/`part`. O ACP `session/load` complementa a transcrição ao abrir a conversa. Nunca escrever no banco. |
| Criação de conversa | `session/new` **só no primeiro envio**, como no `agy` e no Codex. O `session/new` do OpenCode cria uma linha vazia no banco; essas conversas ficam escondidas da sidebar. |
| Quotas | Usar `GET /api/experimental/usage/limits` quando existir. No `opencode v2.0.28` a rota responde **404**, então o fallback soma o `cost` por mensagem no banco local para 5 h, 7 dias e 30 dias, com o rótulo **estimado**. `WindowKind::Monthly` entra no modelo; a sidebar continua com 5 h/semana e o painel completo mostra a janela mensal. |
| Modelos e agentes | `/api/model` (154 modelos no binário local) e `/api/agent` alimentam o seletor. O ACP expõe `configOptions` com `model`, `effort` e `mode`. **Modo é agente**: `build`, `plan` e agentes customizados. O Prumo não oferece `bypassPermissions` no OpenCode. |
| MCP | A configuração persistente fica em `mcp.servers` no `opencode.jsonc` (global ou do projeto). **Adicionar** usa `opencode mcp add`; **editar, remover e desabilitar** usam edição JSONC com comentários, backup, escrita atômica, checagem de mtime/hash, validação e rollback. `PUT`/`DELETE` em `/api/experimental/mcp/{server}` só mudam o runtime. |
| Conta | Status por `opencode auth list --format json` (só nomes; ver etapa 6). Login por `opencode auth login` num console próprio. Quando o ACP devolve `auth_required`, o Prumo usa o método `opencode-login` como **terminal auth**: roda `opencode acp --login` e reconecta. |
| Cor | `ACCENT_OPENCODE` = **`#2DD4BF`** (verde-água). É assinatura, não status: nunca usar no lugar de `GREEN` em "Conectado", CI ou cota. Entra primeiro em `docs/DESIGN.md` e na maquete. |
| Versão | **0.30.0**, com tag `v0.30.0` no fim da etapa 10. |

## Sondagens originais

Sondagens de leitura em **05/12/2026**, com `opencode v2.0.28` no Windows, mais a documentação oficial do ACP do OpenCode (v2). Nenhuma leitura de token, `auth.json` ou tabela `credential`.

### Binário e comandos

- `opencode --version` → `opencode v2.0.28`.
- Comandos presentes: `acp`, `api`, `models`, `debug paths`, `debug agents`, `stats`, `mcp` (`list`, `add`, `auth`, `logout`) e `auth` (`list`, `login`, `logout`, `switch`).
- `opencode acp --help` mostra `--login`: roda o login e sai, em vez de abrir o servidor ACP.
- `opencode api` aceita `--standalone`, `--server`, `--data`, `--header` e `--param`; sem `--standalone`, fala com o serviço de fundo.
- `%APPDATA%\npm\node_modules\@opencode\cli\bin\opencode.exe` é o executável real nesta máquina. O PATH contém `opencode.cmd`, que não serve para `Command::new("opencode")`.
- `opencode debug paths` confirma: dados em `~/.local/share/opencode`, configuração em `~/.config/opencode`, banco em `~/.local/share/opencode/opencode.db`.

### ACP

- Transporte: stdio, JSON-RPC 2.0, ACP v1. O `opencode acp` sobe um servidor privado do OpenCode; não usa o serviço de fundo nem abre porta.
- `initialize` devolve `loadSession`, `promptCapabilities` (imagem e contexto embutido), `sessionCapabilities` (`list`, `resume`, `fork`, `close`, `delete`, diretórios adicionais) e as capacidades de MCP.
- O cliente pode anunciar `auth.terminal`, `elicitation.form`, `session.compaction` e `_meta["terminal-auth"]`. Sem esses anúncios, o OpenCode usa o fallback correspondente.
- Sessões: `session/new`, `session/load` (reproduz as mensagens salvas), `session/resume`, `session/fork`, `session/list`, `session/close` e `session/delete`. `session/list` devolve até 100 por página, com filtro por `cwd` e cursor; o marcador `_meta["opencode/child-session"]` pode faltar na versão instalada (ver etapa 3).
- `cwd` precisa ser absoluto. `session/load`, `resume` e `fork` exigem o diretório da sessão (ou outro diretório do mesmo projeto).
- `session/prompt` aceita texto, imagem, `resource` e `resource_link`; áudio é ignorado. O prompt devolve `usage` com tokens de entrada, saída e total.
- `configOptions`:
  | ID | Categoria | Valores |
  | --- | --- | --- |
  | `model` | `model` | Modelos habilitados no formato `provider/model`; o sufixo `/variant` também muda o esforço. |
  | `effort` | `thought_level` | Variantes do modelo e `default`; só aparece em modelos com variantes. |
  | `mode` | `mode` | Agentes primários visíveis (`build`, `plan`, customizados). |
- `session/set_config_option` recebe string; `session/set_mode` também define o agente. O OpenCode manda `config_option_update` quando a lista de modelos/agentes muda ou quando outro cliente altera a sessão.
- Depois de abrir a sessão, chega `available_commands_update` com os comandos do diretório, o `compact` embutido e as skills. Um prompt que começa com `/` e um comando/skill disponível é executado pelo OpenCode.
- Permissões: `session/request_permission` com as opções `once` (`allow_once`), `always` (`allow_always`) e `reject` (`reject_once`). Quando a mudança é em arquivo, o pedido pode trazer `diff`.
- Perguntas: se o cliente anuncia `elicitation.form`, o OpenCode manda `elicitation/create` com `mode: "form"`, `sessionId`, `toolCallId` opcional, `message` e `requestedSchema` (JSON Schema plano). A resposta é `accept` com `content`, `decline` ou `cancel`. O OpenCode não manda formulários que possam coletar segredos.
- Compactação: com `session.compaction`, chegam `compaction_update` e `compaction_summary_chunk`; sem ela, chega o marcador `session_info_update._meta["opencode/compaction"]`.
- Uso: `usage_update` traz `used`, `size` e `cost` (total da sessão e das filhas, em USD). `session_info_update` com `_meta["opencode/retry"]` informa tentativa e próximo retry; o retry é limpo quando a resposta do prompt chega.
- Sessões-filhas: os updates chegam na sessão-pai com `_meta["opencode/child-session"]`; permissões e perguntas da filha continuam chegando ao cliente. Os IDs de tool call são prefixados com `<childSessionId>:`.
- `session/cancel` encerra o prompt com `stopReason: "cancelled"` e rejeita permissões pendentes. Um segundo `session/prompt` com o primeiro ativo devolve erro.
- `auth_required`: quando falta login, o ACP devolve esse erro. O método de autenticação é `opencode-login`. Com `auth.terminal: true`, o cliente **não** manda `authenticate`; abre `opencode acp --login` num terminal, espera status 0 e reconecta.

### API local e catálogos

- `opencode api get /api/model` devolveu 154 modelos na sondagem original; `/api/agent`, `/api/mcp` e `/api/integration` também respondem no serviço de fundo.
- `opencode api --standalone` devolveu catálogos vazios nas sondagens; usar o serviço de fundo com `x-opencode-directory`.
- `GET /api/experimental/usage/limits` responde **404** no `v2.0.28`. Se uma versão futura oferecer essa rota, validar o formato antes de aceitar os seguintes campos candidatos:
  - `go.rolling`, `go.weekly`, `go.monthly`: `percent`, `limited`, `resetsAt`;
  - `budgets`: limites e gasto dos budgets do Console;
  - `workspace`: nome e URL do dashboard.
- `opencode stats --json --cost` existe e pode ser usado como conferência, mas não substitui a janela de 5 h nem o `resetsAt`.

### Banco local

- Caminho: `~/.local/share/opencode/opencode.db`.
- `session` (formato antigo) e `session_v2` (formato atual) têm `id`, `parent_id`, `directory`, `title`, `time_created`, `time_updated`, `cost`, `agent`, `model`, `time_archived` e tokens. `session_v2` é a fonte principal; `session` cobre conversas antigas.
- `session_message` (v2) tem `session_id`, `type` (`assistant`, `user`, `synthetic`, `idle`, `compaction`, `system`, `agent-switched`, `model-switched`), `seq`, `time_created` e `data` JSON. Mensagens `assistant` trazem `cost`, `tokens` e `content` (partes `text`, `reasoning`, `tool`); mensagens `user` trazem `text`/`content` e `files`.
- `message` + `part` são o formato antigo: `message.data` tem `role`, `cost`, `tokens`, `modelID` e `providerID`; `part.data` tem as partes. Usar como fallback das sessões que não estão em `session_v2`.
- `time_created`/`time_updated` estão em **milissegundos**.
- Sessões com `parent_id` são subagentes: não entram na sidebar.
- O `session/new` cria uma sessão vazia antes do primeiro prompt. Filtrar sessões sem mensagens de usuário/assistente.
- O custo por mensagem (`session_message.data.cost` ou `message.data.cost`) é mais confiável que o `session.cost` agregado para as janelas de gasto.

### MCP

- Configuração global: `~/.config/opencode/opencode.jsonc` (ou `.json`); do projeto: `<cwd>/opencode.jsonc` ou `<cwd>/.opencode/opencode.jsonc`. O sistema (`%ProgramData%\opencode`) tem precedência maior, mas o Prumo não escreve nele.
- O formato é `mcp.servers.<nome>`, com `type: "local"` + `command: [...]` ou `type: "remote"` + `url`; `disabled: true` desliga sem remover. O v2 não aceita mais nomes diretamente em `mcp`.
- `opencode mcp list` mostra o estado da conexão; `opencode mcp add <nome> [--global] --url ...` ou `-- <comando...>` grava a configuração; `opencode mcp auth <nome>` e `opencode mcp logout <nome>` cuidam do OAuth.
- Remover ou desabilitar não tem subcomando: é edição do JSONC. O `PUT`/`DELETE` de `/api/experimental/mcp/{server}` só altera o conjunto em runtime.
- `session/new`/`load`/`resume`/`fork` aceitam `mcpServers` por sessão, mas isso vale só enquanto o processo ACP estiver vivo e não persiste. O Prumo usa a configuração persistente para não divergir do que o OpenCode mostra no `/mcps`.
- O ACP do OpenCode anuncia MCP HTTP, não SSE.

### Conta e autenticação

- `opencode auth list` lista integrações/credenciais; usar só nomes e estado, nunca valores.
- `opencode auth login` abre o fluxo de login no terminal; `opencode auth logout` sai. `opencode auth export` imprime segredos e **não** deve ser chamado.
- O ACP usa o método `opencode-login`; com `clientCapabilities.auth.terminal = true`, o método vira terminal auth (`type: "terminal"`, `args: ["--login"]`). O cliente roda `opencode acp --login`, espera status 0 e manda `initialize` de novo.
- Com `_meta["terminal-auth"] = true`, o método inclui o comando e os argumentos de login; o Prumo usa esses valores quando existirem.

## Arquitetura

```text
src/
  model.rs                 Provider::Opencode (slug "opencode", label "OpenCode"), Provider::ALL
                           com quatro providers e WindowKind::Monthly.
  config.rs                opencode_binary, opencode_model, opencode_agent, opencode_effort.
  sources/
    opencode_bin.rs        Busca config → PATH (só .exe) → npm global; guarda o resultado.
    opencode_api.rs        Executa `opencode api` com `x-opencode-directory`; catálogos e integrações.
    opencode_usage.rs      `/api/experimental/usage/limits` + fallback de custo por mensagem.
    opencode_sessions.rs   SQLite somente leitura: sessões, título, cwd, custo e detecção de mudança.
    opencode_transcript.rs `session_message`/`message` + `part` → Vec<Item>.
    opencode_mcp.rs        Leitura da config, `opencode mcp add`, edição JSONC e validação.
    account.rs             opencode_status/login/logout (sem ler credenciais).
  chat/
    acp/mod.rs             AcpBackend genérico: spawn, handshake, sessões, prompt, permissões,
                           configOptions, elicitation e updates.
    acp_protocol.rs        Tipos e parser do ACP; opções `model`/`effort`/`mode`; `elicitation/create`.
    opencode.rs            Perfil do OpenCode: binário, args, defaults, modo-agente e banco.
  worker/mod.rs            Catálogo/uso do OpenCode em segundo plano; sessões e custo.
  ui/                      Quarta aba do provider, seletor de modelo/agente, conta, MCP e cor.
tests/fixtures/opencode/   Capturas ACP, catálogos, uso, banco e JSONC, sem dados pessoais.
```

### Modos e agentes

O OpenCode não tem os quatro modos canônicos do Prumo; o `mode` do ACP é a lista de **agentes primários** do diretório. O seletor de permissões vira um seletor de **Agente** na conversa.

| Prumo | OpenCode | Efeito |
| --- | --- | --- |
| Planejar | agente `plan`, quando existir | Leitura e plano; o agente decide o que pedir. |
| Perguntar | agente padrão do diretório (normalmente `build`) | Permissões pedidas pelo OpenCode. |
| Aceitar edições | agente com permissões equivalentes, se o usuário tiver um | Não inventar um modo; mostrar os agentes reais. |
| Sem perguntas | **não expor** | O ACP não oferece `bypassPermissions`; as políticas do OpenCode mandam. |

- A lista vem de `configOptions.mode`; `session/set_mode` ou `session/set_config_option({configId:"mode"})` troca o agente. A troca vale a partir do próximo turno.
- O toggle **Planejar** só aparece quando o agente `plan` existe; ligá-lo guarda o agente anterior para voltar.
- O agente atual aparece no compositor como uma pílula/select (ex.: `build`) ao lado do modelo, no lugar do modo fixo.
- O cartão de permissão continua igual: Permitir, Permitir sempre nesta conversa e Negar. `supports_reason = false`.
- Perguntas do OpenCode usam o cartão de formulário da seção 6.12 do `DESIGN.md`, com `Responder`, `Recusar` e `Cancelar`.

### Cotas e gasto

1. **Fonte oficial:** `GET /api/experimental/usage/limits` pelo `opencode api`. Se `go.rolling`, `go.weekly` e `go.monthly` existirem, mapear para `WindowKind::Session` (5 h), `Weekly` (7 d) e `Monthly`; `percent` vira `used_percent`, `resetsAt` vira `resets_at`, `limited` acende o vermelho. Os `budgets` do Console entram como detalhe no painel.
2. **Fallback local:** se a rota não existir (404) ou não tiver `go`, somar `cost` das mensagens `assistant` no banco local:
   - 5 h, 7 d e 30 d, usando `time_created` (ms) ou `data.time.created`;
   - todas as sessões e filhas, porque o gasto é da conta, não da conversa aberta;
   - o valor é **estimado e só deste PC**; não é a cota do plano Go.
3. **Sem dados:** se todos os custos forem 0 (modelos grátis ou plano sem custo por mensagem), não mostrar 0%: mostrar "Sem dados de cota" com o botão **Abrir uso no OpenCode**. O mesmo vale quando o banco não puder ser lido.
4. **Onde aparece:**
   - sidebar: 5 h e semana do OpenCode; a terceira linha continua sendo a janela mais cheia dos outros providers **com percentual** (gasto estimado não entra no "mais cheio");
   - painel de Cotas: cartão do OpenCode com 5 h, semana e mês/30 dias; oficial mostra `%` e reset, fallback mostra `US$` e a pílula `estimado`;
   - cartão de contexto da conversa: `usage_update.cost.amount` quando o ACP informar; senão, a soma das mensagens daquela sessão.
5. **Atualização:** usar `refresh_minutes` (5 min) e o botão de atualizar. A soma no SQLite roda fora da thread da UI e é cacheada por alguns segundos.
6. **Não fazer:** inferir percentual a partir de dólares sem o limite do plano; chamar a rota experimental a cada quadro; tratar o custo local como cota oficial.

### MCP

- **Ler:** combinar a configuração global e a do projeto na mesma ordem do OpenCode; para a lista com estado, usar `opencode mcp list` e `/api/mcp`. O Prumo mostra o arquivo de origem (Global/Projeto) e nunca edita `%ProgramData%`.
- **Adicionar:** `opencode mcp add <nome> [--global] --url <url> [--header k=v]` para remoto, ou `opencode mcp add <nome> [--global] [--env k=v] -- <comando...>` para local. O formulário valida nome, URL/comando e variáveis.
- **Editar:** edição JSONC no arquivo que já contém o servidor. Preservar comentários, vírgulas e a formatação; se o servidor veio de um arquivo de precedência menor e o projeto o substitui, avisar que a edição no global não terá efeito.
- **Remover/desabilitar:** editar `mcp.servers` (apagar a entrada ou gravar `disabled: true`). Não usar o `PUT`/`DELETE` experimental.
- **Conflito:** guardar hash e mtime do arquivo antes de editar; se mudou fora do Prumo, abortar com "O arquivo mudou; recarregue". Fazer backup `.bak-<timestamp>`, escrever num temporário, validar o JSONC e renomear; em erro, restaurar o backup.
- **Validação:** JSONC parseável, `$schema` intacto, `mcp.servers` objeto, `type` `local`/`remote`, campos obrigatórios e nenhum segredo em texto quando o valor pode vir de `{env:...}`. Depois, `opencode mcp list` ou `/api/mcp` precisa enxergar o servidor.
- **Recarregar:** `opencode reload` quando existir; senão `POST /api/location/reload`. Se o reload falhar, a próxima sessão ACP já lê a configuração nova; mostrar aviso, não desfazer a edição.
- **OAuth:** `opencode mcp auth <nome>` num console; o Prumo só abre o console e espera. Nunca lê o token OAuth.
- **UI:** filtros Todos/Claude/Antigravity/Codex/OpenCode; no OpenCode, transportes `local` e `remote` (sem SSE) e escopo Global/Projeto. O toggle chama a edição JSONC; o menu ⋯ tem Editar, Autenticar (quando precisa) e Remover.

### Conta

- **Status:** `/api/integration` primeiro; se não bastar, `opencode auth list` só para nomes/estado. Mostrar "Conectado" com os provedores/integrações e o workspace quando vierem; "Desconectado" com **Entrar** (primário).
- **Login:** `opencode auth login` num console próprio (`CREATE_NEW_CONSOLE`), como o `claude_login`. Enquanto espera, linha com spinner; no fim, resultado em `GREEN`/`RED`.
- **`auth_required` no chat:** cartão com "O OpenCode precisa de login" e **Entrar no OpenCode**. O Prumo roda `opencode acp --login` num console, espera status 0, reconecta o processo ACP e manda `initialize` de novo. O rascunho é preservado; o usuário reenvia (ou o Prumo tenta de novo quando o prompt não chegou a ser aceito).
- **Logout:** `opencode auth logout` num console, com confirmação. Não apagar arquivos de credencial.
- **Nunca:** ler `auth.json`, a tabela `credential`/`account` ou chamar `opencode auth export`.

## Etapas

Cada etapa é um commit (ou mais) e deixa `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` verdes.

0. **Plano e visual.** Este documento, a referência no `CLAUDE.md`, o `DESIGN.md` e a maquete com o quarto provider e o teal. Nenhum código.
   *`docs: plano da integração com o OpenCode (v0.30.0)`*

1. **Provider, binário e configuração.** `Provider::Opencode`, `Provider::ALL`, todos os `match` exaustivos e o `slug`/label. `sources/opencode_bin.rs` com testes da ordem config → PATH → npm. Campos `opencode_binary`, `opencode_model`, `opencode_agent` e `opencode_effort` no `config.toml` (ida e volta). `ACCENT_OPENCODE`, logo e a quarta aba/cor. Manter o envio desabilitado até a etapa 4.
   *`feat: provider OpenCode e localização do binário`*

2. **Cliente ACP generalizado.** Transformar `AcpBackend` em perfil + backend: binário/args, provider, defaults, IDs de configuração, modo-agente, banco e capacidades. `chat/opencode.rs` com o perfil do OpenCode. Handshake `initialize` com `auth.terminal`, `elicitation.form` e `session.compaction`; `session/new`, `session/load`, `session/resume`, `session/list` e `session/cancel`; prompt com texto, imagem e resource. Testes com um servidor ACP falso e fixtures reais anonimizadas. Um teste `#[ignore]` `dados_reais_opencode` só faz leituras.
   *`feat: cliente ACP do OpenCode (sessões e prompt)`*

3. **Histórico e transcrição.** `opencode_sessions.rs` lê `session_v2`/`session` e `session_message`/`message`/`part` em modo somente leitura. Filtra subagentes (`parent_id`), sessões vazias, arquivadas e títulos "New session - ..."; normaliza `directory`; detecta mudança fora do Prumo por `time_updated`. `opencode_transcript.rs` converte partes em `Item` (texto, raciocínio, ferramenta, diff, aviso) e cai para o `part` antigo. Testes com um banco temporário e uma cópia anonimizada.
   *`feat: conversas e transcrição do OpenCode na sidebar`*

4. **Chat integrado.** Primeiro envio cria a sessão; conversas existentes usam `session/load` com replay até validar a retomada sem replay. Streaming de texto/raciocínio, ferramentas, permissões (once/always/reject), interrupção, imagens, comandos/skills, título, uso/contexto/custo, retry, compactação, sessões-filhas e encerramento por ociosidade. O seletor de nova conversa passa a oferecer o OpenCode.
   *`feat: chat do OpenCode (streaming, permissões e contexto)`*

5. **Modelos, esforço e agentes.** `opencode_api.rs` lê `/api/model` e `/api/agent` com `x-opencode-directory`. O seletor ganha o grupo OpenCode, busca, subgrupos por provider upstream e favoritos `opencode:<provider/model>`. O `effort` aparece só quando o modelo tem variantes; o seletor de agente usa `mode`. Fixtures de catálogo e testes de favoritos/estado.
   *`feat: modelos e agentes do OpenCode no seletor`*

6. **Configurações e conta.** Página do OpenCode com caminho do binário, modelo/agente/esforço padrão, estado da conta e botão Entrar. `account.rs` ganha `opencode_status`, `opencode_login` e `opencode_logout`; o chat trata `auth_required` com o cartão de login e `opencode acp --login`.
   *`feat: conta e configurações do OpenCode`*

7. **Cotas e gasto.** `opencode_usage.rs`: rota oficial quando disponível, fallback local com 5 h/7 d/30 d, `WindowKind::Monthly`, rótulo "estimado" e "sem dados" quando todos os custos forem 0. Sidebar, painel de Cotas, cartão de contexto e notificações de ritmo. Testes com respostas simuladas e fixtures oficiais quando disponíveis e com um banco temporário.
   *`feat: cotas e gasto estimado do OpenCode`*

8. **MCP.** `opencode_mcp.rs`: leitura da config global/projeto, `opencode mcp add`, edição JSONC comment-preserving com backup/atômico/conflito/validação/rollback, `mcp list`/`/api/mcp` e reload. A página de MCP ganha o filtro e o formulário do OpenCode (local/remote, Global/Projeto, Autenticar). Testes de JSONC com comentários, conflito e rollback.
   *`feat: MCP do OpenCode (CLI, JSONC e status)`*

9. **Perguntas e polimento.** Cartão de `elicitation/create` com campos string/number/boolean/enum, `required`, `<key>_custom`, validação e respostas accept/decline/cancel. Agrupar sessões-filhas, mostrar retry/compactação, estados vazios/erro, foco por teclado e textos. Testes de schema e uma conversa real curta no projeto descartável.
   *`feat: perguntas e polimento do OpenCode`*

10. **Release.** Versão 0.30.0 em `Cargo.toml`/`Cargo.lock`/`README.md`, revisão do `CLAUDE.md`, tag `v0.30.0` e teste manual do fluxo completo.
    *`chore: versão 0.30.0 (OpenCode)`*

Até a etapa 3, usar apenas leituras e testes locais. A partir da 4, os testes manuais usam o projeto descartável (`python scripts/config_teste.py usar`) e um modelo grátis/barato; capturas para fixtures só com aval do usuário.

## Critérios de aceite

- `opencode` aparece como quarto provider no seletor, na sidebar, nas Configurações, nas Cotas e nos MCPs, com o teal `#2DD4BF` e o logo correto.
- Uma conversa nova cria a sessão só no primeiro envio; conversas vazias do `session/new` não aparecem. Uma conversa existente abre com o histórico e continua com `session/load`/`resume`.
- Texto, raciocínio, ferramentas, diffs, imagens, comandos, título, contexto, custo, retry, compactação e sessões-filhas aparecem na transcrição.
- Permissões respondem once/always/reject; o cartão mostra diff quando houver. Interromper cancela o prompt e limpa as permissões pendentes.
- O seletor mostra o catálogo do diretório ativo, busca, favoritos, esforço só com variantes e os agentes `build`/`plan`/custom. Não existe `bypassPermissions`.
- A conta mostra o estado sem ler tokens; `auth_required` abre o login no terminal e reconecta. `opencode auth export` nunca é chamado.
- A cota oficial é usada quando a rota existe; sem ela, o fallback mostra US$ estimado por 5 h/7 d/30 d, e "sem dados" quando não há custo. A sidebar não mostra a janela mensal.
- MCP: adicionar via CLI, editar/remover/desabilitar via JSONC, preservar comentários, detectar conflito, validar, recarregar e reverter em erro. O runtime experimental não é usado para persistência.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` passam. O teste real de leitura não gasta cota e não toca em credenciais.
- Nenhum caminho do código abre `auth.json`, a tabela `credential`/`account` ou chama `auth export`; uma busca no repositório confirma.

## Riscos

- **Versão do ACP:** o OpenCode evolui rápido; `session/fork`, compactação e `elicitation` podem mudar. Mitigação: parser tolerante, capability flags, fixtures por versão, teste `dados_reais_opencode` e degradação clara.
- **`opencode.cmd` no PATH:** `Command::new("opencode")` falha no Windows. Mitigação: resolver o `.exe`, aceitar caminho manual e testar os dois cenários.
- **Esquema do SQLite:** o banco é interno e pode mudar. Mitigação: ler só colunas conhecidas via `pragma table_info`, usar `session_v2` e cair para `session`/`message`/`part`; se falhar, usar `session/list` do ACP e não derrubar o app.
- **Custo local ≠ cota Go:** modelos grátis/Go podem gravar custo 0. Mitigação: nunca inferir percentual; mostrar "estimado" ou "sem dados"; oferecer o Console.
- **Rota de uso experimental:** 404 é normal no v2.0.28; a forma da resposta pode mudar. Mitigação: feature detection, parser opcional e fallback.
- **JSONC:** comentários, vírgulas e edições concorrentes. Mitigação: backup, hash/mtime, temporário + rename, validação e rollback; nunca usar `Set-Content`/reescrita cega.
- **Login:** o fluxo pode abrir navegador e pedir código. Mitigação: console próprio, status 0, reconexão e mensagem clara; nunca ler o token.
- **MCP runtime vs. persistente:** `PUT`/`DELETE` experimental não grava. Mitigação: toda mutação persistente passa por CLI/JSONC e reload.
- **Sessões vazias/filhas:** `session/new` cria linha e subagentes entram no banco. Mitigação: filtro por mensagens e `parent_id`; agrupar filhas no cartão do pai.
- **Muitos modelos:** 154 modelos em um popover. Mitigação: busca, subgrupos, `ScrollArea` e favoritos; não renderizar tudo sem rolagem.
- **Perguntas:** schema pode ter tipos não suportados. Mitigação: suportar os tipos planos documentados, validar, tratar desconhecido como texto e nunca persistir respostas.
- **Processos órfãos:** ACP e API podem ficar abertos. Mitigação: `taskkill /T` no drop, ociosidade e um único processo de serviço.

## Depois

- Compartilhamento de processos pelo hub após validar isolamento por diretório e conflitos de nomes. Experimento de 12/12 (v2.0.28, MCP stdio falso numa pasta temporária): um servidor em `mcpServers` do `session/new` com o mesmo nome de um da configuração substitui o da configuração, que chega a subir e é fechado logo depois; a ferramenta chamada foi a da sessão. O `initialize` anuncia `mcpCapabilities.http: true`. Falta: injetar `{type: "http", url}` do hub para os stdio ligados e sem campos extras, testar com o hub real e medir o custo da subida passageira.

- Diretórios adicionais/worktrees no `session/new`.
- Edição de agentes e políticas do OpenCode dentro do Prumo (por enquanto, JSONC).
- Forecast mensal e budgets do Console quando a API oficial estiver estável.
- Botão "Abrir uso no OpenCode" no "Sem dados de cota": falta saber o endereço do painel de uso (a rota oficial, quando existir, traz `workspace.url`).
- `opencode stats` detalhado no painel de gasto.
- MCP por sessão (`mcpServers`) para overrides temporários.
- Revisão dedicada dos estados vazios e de erro do OpenCode (a etapa 9 cobriu o cartão, os resumos do histórico e a conversa real).
- Login OAuth de MCP dentro do Prumo, em vez de console.
