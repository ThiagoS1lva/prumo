# Gerenciamento de worktrees por conversa

O mesmo projeto pode ter duas conversas lado a lado, cada uma com sua pasta e branch. Chat, Terminal e Alterações usam a pasta da conversa. A sidebar reúne as conversas no projeto cadastrado. O menu do projeto permite listar, criar, abrir e remover worktrees. O ponto de partida é o risco de dois agentes editarem os mesmos arquivos, registrado no [plano dos painéis](v0.17.md#riscos-e-sinal-de-alerta).

## Contrato

- A primeira versão atende repositórios Git locais no Windows. O Git fornece o inventário das worktrees, inclusive as criadas fora do Prumo. O usuário escolhe uma worktree existente ou cria uma com branch nova a partir de uma referência local explícita. Conversas novas continuam usando a pasta do projeto por padrão.
- O vínculo é escolhido ao criar a conversa. O diretório de uma conversa existente permanece o mesmo ao alternar painéis e após reiniciar o app. Se a pasta vinculada sumir ou passar a pertencer a outro repositório, o histórico continua disponível e as ações que exigem a pasta ficam bloqueadas até a restauração do vínculo. Conversas antigas sem metadados novos continuam usando seu diretório original.
- A remoção exige confirmação com pasta e branch. O Prumo protege a worktree principal e recusa worktrees bloqueadas, ausentes, em uso no app ou com alterações, arquivos não rastreados, arquivos ignorados ou submódulos. A operação usa o Git sem `--force` e preserva a branch e o histórico da conversa. Falhas de inspeção impedem a remoção. Exceção: a [limpeza após o merge](sidebar-worktrees.md) aceita arquivos ignorados, listados e confirmados por worktree.
- As ações de Git rodam fora da thread da UI. Cada commit entrega um estado compilável, com as verificações específicas aprovadas. Antes de commitar, rodar `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test`. Testes usam pastas descartáveis e configuração isolada.

## Commits

### 1. `docs: desenha o fluxo de worktrees do projeto`

Atualizar `docs/DESIGN.md` e `docs/design/maquete.html`. Desenhar a entrada **Worktrees** no menu do projeto, a lista com branch, pasta e estado, o seletor em **Nova conversa**, o diretório efetivo no cabeçalho e a confirmação de remoção. Mostrar também erro de criação e pasta indisponível. Usar os componentes existentes da sidebar e dos painéis.

**Verificação.** Na maquete, percorrer o fluxo da sidebar aberta e compacta. Conferir o alvo da conversa e da remoção em janela estreita e com caminhos longos.

### 2. `feat: descobre worktrees registradas no Git`

Começar pela fixture de um repositório temporário com pasta principal e worktree irmã, com espaço e acento no caminho. Em `src/sources/git/`, ler `git worktree list --porcelain -z` e obter o diretório Git comum, normalizado no Windows, para reconhecer as pastas que pertencem ao mesmo repositório. Preservar estados de branch, HEAD destacado, worktree bloqueada e entrada ausente sinalizada pelo Git. Retornar estado indisponível para projetos sem Git ou falhas de leitura. Manter a descoberta fora da UI.

**Verificação.** A fixture reconhece raiz e irmã a partir de qualquer uma das duas pastas e detecta uma worktree criada externamente. Cobrir HEAD destacado, pasta ausente e projeto sem Git. [Formato e operações do Git](https://git-scm.com/docs/git-worktree)

### 3. `feat: cria worktrees com branch nova e destino validado`

Adicionar operação de criação ao worker. Validar branch, referência e caminho absoluto com o Git. Exigir destino inexistente, fora das árvores de trabalho existentes, e branch nova. Executar com argumentos separados, sem shell. Serializar operações pelo diretório Git comum. Depois de sucesso, falha ou cancelamento, reler o inventário e conferir quais recursos o Git deixou. Exibir destinos ou branches criados parcialmente e permitir que o usuário decida como prosseguir.

**Verificação.** Duas solicitações concorrentes para a mesma branch ou destino produzem no máximo uma criação bem-sucedida. Cobrir referência inválida, diretório preexistente, caminho com acento e falha parcial com atualização do inventário.

### 4. `feat: protege a remoção de worktrees e preserva branches`

Aplicar as proteções do contrato no serviço de remoção. Reler registro, identidade do destino e estado da pasta imediatamente antes do comando, dentro da fila por repositório. Contar terminais abertos, conversas com trabalho ativo e operações pendentes entre os usos que impedem remoção. Se houver concorrência externa, o Git ainda aplica suas próprias proteções. A inspeção dos arquivos ignorados cobre o estado observado antes do comando. Ela não é atômica em relação a uma escrita externa.

**Verificação.** Confirmar na fixture que uma worktree limpa sai do inventário e sua branch continua disponível. Em cada cenário protegido, conferir que a pasta e seus arquivos seguem presentes. Cobrir falha de inspeção, revalidação após o pedido de remoção e corrida com uma sessão ativa do Prumo.

### 5. `feat: fixa a pasta de trabalho da conversa no workspace`

Escrever primeiro o teste com duas conversas do mesmo projeto e pastas diferentes. Em `src/projects.rs` e `src/app/`, distinguir o projeto da sidebar do diretório efetivo da conversa. Usar o catálogo do Git para agrupar worktrees irmãs. Preservar o agrupamento existente para conversas antigas e projetos comuns. Passar o diretório da conversa ao chat, ao Terminal e a Alterações, com estados e respostas assíncronas identificados pela pasta. Manter a integração GitHub no contexto do projeto nesta entrega. Ocultar informações de PR e CI no painel da worktree quando elas se referirem a outra branch.

**Verificação.** Em um primeiro cenário com Claude e repositório descartável, editar arquivos distintos pelas duas conversas ou pelo Terminal e conferir o diretório de execução e o diff de cada painel. Alternar o foco com uma consulta Git em andamento e confirmar que o resultado aparece no painel correto. Expandir só após esse cenário passar.

### 6. `feat: restaura o vínculo da conversa com a worktree`

Persistir, na configuração local do Prumo, o projeto e a worktree vinculados à identidade da conversa. Resolver o vínculo ao restaurar abas e painéis, inclusive após o primeiro envio quando o provider atribui a identidade definitiva. Manter leitura compatível com configurações anteriores. Após a remoção de uma worktree, manter o vínculo histórico para distinguir indisponibilidade de uma conversa da raiz.

**Verificação.** Criar, enviar, fechar e reabrir uma conversa. Conferir o mesmo destino com e sem layout de múltiplos painéis. Repetir com configuração antiga, pasta removida, pasta recriada como outro repositório e retomada das ações quando o vínculo voltar a ser válido. Conferir que o Prumo bloqueia chat, Terminal e Alterações enquanto o destino está indisponível.

### 7. `feat: gerencia worktrees no menu do projeto e em nova conversa`

Implementar a maquete em egui com PT-BR e EN. Conectar lista, criação, abertura da pasta e remoção confirmada ao worker. Habilitar os destinos **Pasta do projeto**, **Worktree existente** e **Nova worktree** em Nova conversa. Após criar uma worktree, abrir a conversa só depois que o Git confirmar o novo destino. Atualizar a lista e os estados de Git após operações do Prumo e na atualização do menu, incluindo mudanças feitas externamente. Mostrar o diretório efetivo no cabeçalho do painel.

**Verificação.** Percorrer criação, abertura, erro e remoção nas duas formas da sidebar. Conferir que cancelar a confirmação preserva a worktree e que um erro de criação não abre conversa. Medir que o painel segue responsivo enquanto o worker processa Git.

### 8. `test: valida worktrees por conversa nos três providers`

Repetir o cenário de duas conversas e o de retomada com Claude, Antigravity e Codex. Exercitar nova conversa, retomada, Terminal e Alterações com cada provider. Cobrir diferenças de diretório informado pelo processo ou protocolo com testes quando houver regressão observável. Fazer o teste manual com o Prumo configurado só para o projeto descartável, conforme `CLAUDE.md`. Atualizar `README.md`, `docs/PLANO.md` e `docs/github.md` com o comportamento entregue e registrar as verificações que dependerem de execução manual.

**Verificação.** Em cada provider, o diretório observado corresponde ao do cabeçalho, os diffs correspondem à pasta em foco e o vínculo sobrevive ao reinício. Se um provider falhar, corrigir ou limitar sua disponibilidade antes de declarar o escopo concluído. A publicação segue o processo de release do repositório.

## Prazo e primeiro corte

A estimativa inicial é de 5–8 dias. Um trigésimo disso, cerca de 13–21 minutos em jornadas de 8 horas, cobre uma sondagem de Git no Windows e a definição da fixture, como a que confirmou listagem com NUL, diretório Git comum e preservação de branch. A sondagem também confirmou que `git worktree remove` pode apagar arquivos ignorados mesmo sem `--force`.

- **Restrições reais** — preservar arquivos locais e manter o alvo de cada ação correto durante troca de foco, operações concorrentes e reinício.
- **Etapas adiáveis** — PR e CI por worktree, arquivamento automático, operações em lote e recuperação assistida de caminho.
- **Verificações a criar primeiro** — fixture de Git, isolamento entre dois painéis e restauração de vínculo. Se o cenário com um provider falhar, estabilizá-lo antes de estender a integração.

## Verificação da implementação

Os testes usam Git e PowerShell em um repositório descartável no Windows. Conferem recusa de remoção com arquivos locais, preservação da branch, diretórios distintos no Terminal e resultados distintos em Alterações. O teste do workspace exercita o roteamento e a serialização para Claude, Antigravity e Codex com os modelos de sessão do aplicativo e cobre a recusa de um diretório com identidade Git diferente.

A validação com os três CLIs autenticados requer a configuração descartável descrita em `CLAUDE.md`. No Antigravity, o teste de retomada deve rodar no terminal normal do Windows, onde `agy acp` tem acesso à autenticação da conta. A conferência dos turnos com os CLIs reais permanece manual.
