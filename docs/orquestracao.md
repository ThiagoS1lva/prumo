# Modo Orquestração · escopo 3

Plano de implementação de 14/12/2026, sobre a v0.32.0 (`79a39f9`). As decisões abaixo são propostas. Nenhum par de agentes foi homologado para delegação nesta versão.

**Objetivo.** O usuário inicia uma tarefa no chat do agente que preferir, acompanha a equipe, intervém quando necessário e recebe uma entrega verificável. Claude, Codex, Antigravity e OpenCode podem coordenar ou executar, inclusive em duas sessões do mesmo provider. Um executor autorizado também pode coordenar uma parte do trabalho. O Prumo mantém o estado da execução mesmo se um modelo perder contexto ou o aplicativo fechar.

A [referência orchestrate-agents](https://github.com/wdcarvalho/skills/tree/main/orchestrate-agents) orienta a separação entre decisão e execução, as instruções por tarefa, o trabalho em etapas e a revisão independente. Aqui o Prumo registra decisões e impõe limites em toda a árvore. A equipe pode ser reutilizada sem instalar a skill nos quatro agentes.

## 1. Experiência de ponta a ponta

Exemplo de pedido em uma conversa do Claude com a equipe **Desenvolvimento** selecionada.

> Resolva a issue de notificações. Delegue a implementação, peça uma revisão independente e prepare um PR em rascunho.

1. O Prumo mostra o projeto, a origem da issue, a base Git, os destinos que receberão contexto, as permissões, as substituições permitidas e o teto de trabalho. O usuário inicia a execução. Uma conversa comum continua comum até a ativação explícita.
2. O Claude define o contrato dos eventos e os critérios de aceite. O Codex implementa a emissão e o Antigravity implementa as preferências em pastas separadas. O Codex delega ao OpenCode uma análise dos testes existentes. Cada agente recebe a tarefa, os limites e o contexto necessário.
3. Se as duas implementações precisarem alterar o mesmo arquivo, o Prumo impede a combinação automática. O coordenador define uma tarefa de integração. O usuário pode inspecionar as diferenças antes de prosseguir.
4. Uma sessão nova revisa o resultado combinado e testa o comportamento definido na issue. Se falhar, volta apenas a parte afetada para correção. Mudar o resultado invalida a revisão anterior.
5. O usuário vê o resumo, o diff, as evidências, o consumo e as pendências. Pode ficar com a entrega local ou aprovar as ações de publicação separadamente. Interromper a publicação preserva o trabalho local.

**Pronto significa** reproduzir esse percurso, inclusive após fechar e reabrir o Prumo entre 2 e 3, sem duplicar turnos, misturar repositórios, perder arquivos ou publicar sem autorização. A seção 10 define os testes que sustentam essa afirmação.

## 2. Primeiro experimento e prazo

A estimativa inicial de 3 a 6 semanas equivale a 120–240 horas para uma pessoa. Dividir por 30 deixa **4–8 horas para reduzir a maior incerteza**. Reservar esse tempo para provar uma ida e volta. Reestimar o produto com os resultados dos quatro adaptadores, antes de anunciar uma versão.

| O que impede entregar tudo nesse intervalo | Tratamento |
| --- | --- |
| Restrições reais | Ferramentas por sessão, permissões efetivas, login, latência, cota e retomada variam. Medir por versão do binário em Windows. |
| Etapas dispensáveis na prova | Equipes editáveis, quadro, GitHub, escrita no projeto, memória durável e seleção automática ficam nas etapas seguintes. |
| Verificações ausentes | Criar primeiro um teste de delegação com dois backends falsos, relógio controlado, falha de envio, cancelamento e resultado duplicado. |

**Caso único.** Em uma pasta descartável, a fixture gera um valor aleatório acessível apenas ao executor pelo contexto de teste. O Claude solicita ao Codex a leitura desse valor. O Prumo cria outra sessão, entrega o valor ao Codex, recolhe o retorno e acorda o Claude. O Claude devolve o valor exato. Conferir a origem pelo registro dos dois turnos do coordenador e do turno do filho. Nenhum operador copia mensagens. Sem escritas no repositório, sem recursão e sem mudanças globais.

**Critério para avançar.** Primeiro passar a simulação, depois 5/5 rodadas reais consecutivas com identificadores distintos, uma delegação por rodada, um retorno entregue, até 180 s por rodada e nenhuma sessão ativa ao fim. Medir também uma recusa e um cancelamento sem entrega tardia. Ensaios reais consomem cota e exigem ativação explícita. Só então inverter o par e ampliar a matriz.

**Descarte.** Se começar em 14/12/2026, decidir em 16/12/2026. Se começar depois, fixar a data para dois dias após o início. Descartar o transporte experimental que não fechar o ciclo ou depender de configuração global. Distinguir indisponibilidade de conta de falha de protocolo. Registrar versão, prompt sanitizado, contexto e verificação que falhou em `IMPOSSIBLE.md` se o bloqueio persistir. Manter a simulação como teste de regressão.

## 3. Arquitetura e pontos de integração

O agente decide **o que delegar**. Um coordenador local em Rust valida **quem pode executar, quando e onde**. Cada tarefa com acesso a um modelo tem sessão própria. A árvore de autoridade e o grafo de dependências têm funções diferentes.

```text
Conversa raiz ou filha autorizada
    | solicitação de ferramenta                 ^ resumo na próxima oportunidade
    v                                           |
Ponte privada da sessão -> núcleo de orquestração -> caixa de entregas
                              |          |
                         registro local  fila de ações
                                         |
                      PrumoApp -> ChatSession -> ChatBackend
                                         |
                    eventos de turno, aprovação, uso e saída
```

| Base existente | Mudança prevista |
| --- | --- |
| [Provider](../src/model.rs) e [ChatBackend](../src/chat/backend.rs) | Descobrir capacidades por instalação, conta, modelo e sessão. Respeitar a habilitação do OpenCode. Separar capacidade de executar da de delegar. |
| [Criação de chats](../src/app/chats.rs) e [sessão](../src/chat/session.rs) | Extrair criação sem selecionar painel, com projeto, pasta, conta, modelo e restrições explícitos. Reutilizar envio, aprovação e interrupção. |
| [poll_chats](../src/app/updates.rs) | Coletar eventos durante a iteração. Só criar sessões e entregar mensagens depois de aplicar trocas de ID. Correlacionar por tentativa estável, inclusive quando o ACP atribuir o ID real. |
| [TaskTracker](../src/chat/tasks.rs) e [faixa de tarefas](../src/ui/transcript/tasks_strip.rs) | Projetar o estado do núcleo com origem e IDs próprios. Distinguir subagentes nativos, que continuam sob controle do provider. |
| [Hub MCP](mcp-hub.md) | Reaproveitar infraestrutura local pertinente. Isolar a ponte privada do compartilhamento por projeto, do catálogo, da sincronização e das sondagens. Funcionar com o hub compartilhado desligado. |
| [Worktrees](worktrees.md), [GitHub](github.md) e [tokens](tokens.md) | Reutilizar inventário, proteções, leitura de issues e métricas. Identificar separadamente a revisão candidata da execução. |

Criar `src/orchestration/` com módulos pequenos para domínio, políticas, agendamento, armazenamento, ponte e entregas. Em `src/app/`, um adaptador converte ações em operações de chat e devolve eventos. A UI lê projeções. Um único escritor ordena eventos e ações duráveis. Banco, pipes, Git, rede, leitura de arquivos e preparação de contexto ficam fora da thread de desenho. Manter o limite de 800 linhas por arquivo Rust.

### Transporte e compatibilidade

Primeira opção para coordenação automática: ferramentas MCP privadas por sessão, com contrato baseado na [especificação de ferramentas MCP](https://modelcontextprotocol.io/specification/2025-11-25/server/tools). Responder imediatamente com recibo ou erro tipado. O agente encerra o turno após delegar. Uma entrega posterior abre o próximo turno quando a sessão estiver livre. Isso evita manter uma chamada aberta enquanto um descendente precisa de uma vaga.

| Provider | Ponto verificado no Prumo | Prova necessária |
| --- | --- | --- |
| Claude | [Configuração temporária de MCPs](../src/chat/claude.rs) ao iniciar o processo | Compor a ponte com filtros do projeto, testar configuração estrita, retomada e limpeza. |
| Codex | [Overrides por processo](../src/chat/codex/mod.rs) e confirmação assíncrona de envio | Validar exposição privada com e sem compartilhamento, rejeição e retomada sem duplicar o envio. |
| Antigravity | [Abertura ACP](../src/chat/acp/sessions.rs) injeta servidores selecionados no perfil | Medir descoberta e chamada em sessão nova e retomada, com a conta correta. Validar login fora do harness quando necessário. |
| OpenCode | A mesma abertura ACP envia lista vazia no perfil atual. [Integração](opencode.md) distingue modelo, variante e agente. | Provar que o servidor respeita a lista privada sem alterar JSONC global. Conferir modelo efetivo antes de delegar. |

Se o processo já estiver aberto e não aceitar a ponte, oferecer nova sessão coordenadora com resumo aprovado. Se MCP falhar, avaliar ferramenta nativa de sessão com o mesmo contrato e testes. Sem transporte confiável, oferecer delegação **manual** por proposta confirmada na UI e conservar o papel de executor quando possível. Nunca executar comandos extraídos de texto livre. Marcar a célula automática como indisponível até passar. A meta de 16 pares permanece aberta.

### Contrato proposto das ferramentas

A ponte deriva execução, projeto e remetente da sessão autenticada. Não aceita esses campos como prova de identidade. Operações de escrita levam `request_id`, versão esperada e prazo. Repetir a chave com o mesmo conteúdo devolve o recibo anterior. Conteúdo divergente gera conflito.

| Operação | Entrada e retorno |
| --- | --- |
| `list_agents` | Capacidades necessárias → destinos permitidos, disponibilidade, modelo, esforço, origem e data da cota. |
| `delegate_task` | Papel, objetivo, contexto permitido, critérios, dependências, arquivos e limites → ID da tarefa, destino resolvido e estado inicial. |
| `get_status` / `get_result` | ID autorizado → estado e motivo de bloqueio ou resumo, evidências e referências a artefatos. |
| `send_message` | Destinatário, tópico, texto limitado e referências → recibo de entrega pendente. |
| `submit_result` | Tentativa ativa, veredito, síntese, testes, arquivos e pendências → recibo. Para executores sem ponte, capturar a resposta final do turno vinculado e validar o formato. |
| `cancel_task` | Tarefa subordinada e motivo → confirmação do pedido. Aguardar interrupção real para declarar o estado final. |

Validar tipos, tamanho, escopo e autoridade antes de agendar. Diferenciar `invalid_request`, `forbidden`, `cycle`, `limit_reached`, `unavailable`, `stale_attempt` e `conflict`. Devolver motivo legível e possibilidade de nova tentativa. Logs de diagnóstico omitem texto sensível e credenciais.

## 4. Equipes, roteamento e limites

Uma equipe é um modelo local versionado com nome, papéis, instruções, destinos preferidos, alternativas ordenadas, capacidades e limites. Permitir criar, duplicar, editar, testar disponibilidade, definir padrão por projeto e arquivar. Uma execução congela a versão da equipe. Reutilizar em outro projeto exige resolver novamente contas, permissões e caminhos. Alterar o modelo da equipe não amplia direitos de execuções ativas. A coordenação é a conversa raiz e usa sempre o modelo e o esforço dela (decisão de 16/12/2026); só os outros papéis fixam modelo e esforço.

| Papel na equipe Desenvolvimento | Preferência ilustrativa | Responsabilidade |
| --- | --- | --- |
| Coordenação | Agente da conversa | Definir contrato, dividir trabalho, ler resultados e decidir correções. |
| Implementação | Codex | Alterar a parte autorizada e executar os testes locais. |
| Interface | Antigravity | Seguir a maquete e validar os estados da interface. |
| Testes | OpenCode | Criar casos independentes a partir dos critérios. |
| Revisão | Claude em sessão nova | Examinar a entrega combinada e registrar evidência por critério. |

**Seleção.** Um destino explícito fica fixo. No modo automático, filtrar primeiro por projeto, conta autorizada, modelo existente, permissões que o adaptador consegue aplicar, ferramentas e capacidades. Ordenar os elegíveis pela preferência do papel, margem de cota recente, adequação à dificuldade, consumo histórico comparável e carga. Desempatar por ID estável. Exibir a escolha e os motivos de exclusão. Cota desconhecida continua desconhecida. Nunca inferir saldo a partir do custo equivalente.

**Substituição.** Só escolher uma alternativa pré-autorizada para aquele papel e aquele conjunto de dados. Registrar motivo, destino antigo e novo. Se faltar autorização, se a ação anterior puder ter produzido efeitos ou se o modelo efetivo divergir, pausar e mostrar opções. Nenhuma mudança silenciosa de conta, provider ou modelo. Respeitar o prazo de recuperação de cota informado. Falha de login pede intervenção.

**Padrões iniciais para medir.** Até 4 turnos simultâneos por execução, 2 por conta e 4 no aplicativo para orquestrações. Raiz no nível 0 e netos até o nível 2. Até 12 tarefas além da raiz, 32 turnos incluindo a raiz, 2 tentativas por tarefa e 60 minutos de execução ativa. Reservar o turno de síntese. Aplicar o menor teto entre aplicativo, projeto, equipe, execução e ancestral. Orçamentos de tokens ou custo estimados são alertas quando a medição chega atrasada. Se o usuário exigir teto rígido que o destino não consiga garantir, bloquear o destino.

A fila distribui vagas entre execuções por ordem de espera, priorizando interrupções, entregas e desbloqueios. Reservar vaga e debitar limites antes de enviar. Liberar a vaga ao encerrar o turno, inclusive quando o coordenador aguarda filhos. Uma aprovação com processo ainda ativo ocupa vaga. Nunca iniciar outro turno na mesma sessão ocupada. Sem progresso possível, mostrar a causa e oferecer pausa ou cancelamento.

## 5. Ciclo de vida, comunicação e memória

### Estados e invariantes

| Entidade | Estados e transições principais |
| --- | --- |
| Execução | Rascunho → validando → ativa → em revisão → concluída. Pode pausar, pedir intervenção, falhar ou entrar em cancelamento. Retomar exige nova validação. |
| Tarefa | Bloqueada por dependência → pronta → reservada → executando → resultado recebido → aceita. Pode aguardar aprovação, mensagem ou filhos. Rejeição cria tentativa com motivo ou encerra em falha. |
| Tentativa | Preparada → envio pendente → aceita pelo adaptador → encerrada. Saída inesperada ou envio incerto exige reconciliação. Resultado só vale após fim de turno bem-sucedido e validação. |
| Cancelamento | Suspender despachos, revogar autoridade, interromper descendentes e confirmar encerramento. Se houver processo sem confirmação, manter alerta e proteger a pasta. |

- A árvore de autoridade dá a cada tarefa um pai imutável. Só o pai ou um ancestral autorizado controla descendentes. O usuário pode intervir em qualquer nível. Repetir o provider é permitido com uma sessão distinta.
- Dependências formam um grafo acíclico. Validar também esperas implícitas de pais por filhos. Recusar dependência de ancestral que aguarda a própria subárvore. Um pré-requisito rejeitado bloqueia dependentes com motivo visível.
- O pedido de tarefa contém objetivo, fatos, regras do projeto, escopo de leitura e escrita, critérios, testes e condição de parada. O retorno tem até dez linhas de síntese e referências locais para evidências maiores. Resultado incompleto pede esclarecimento dentro do limite.
- A caixa de mensagens registra remetente, destinatário, sequência, ID, tentativa e confirmação. Permitir conversa lateral entre membros autorizados da mesma execução. Mensagens não concedem acesso nem criam dependências. Agrupar resultados irmãos prontos. Se houver envio humano pendente, priorizar o usuário e manter a entrega na fila. Exibir intervenções no histórico.
- Uma pausa impede novos despachos. Oferecer deixar os turnos correntes terminarem ou interrompê-los. Cancelar uma subárvore preserva irmãos independentes. Descartar como evidência de sucesso qualquer retorno atrasado ou de tentativa substituída.
- A raiz só encerra com todas as tarefas obrigatórias aceitas, nenhuma aprovação ou ação pendente e revisão do resultado atual. O resumo separa entregue, falhou, dispensado pelo usuário e não verificado. Entrega parcial nunca aparece como sucesso integral.

### Persistência e recuperação

Usar armazenamento próprio do Prumo em `config::data_dir()`, inicialmente um banco SQLite com migrações versionadas e artefatos por execução. Manter os dados locais dos providers somente para leitura. Persistir as seguintes relações mínimas.

| Registro | Campos que sustentam a recuperação |
| --- | --- |
| Projeto, equipe e execução | IDs estáveis, identidade do repositório e pasta cadastrada, versão congelada, origem, limites, saldo, base Git, estado e revisão. |
| Tarefa, dependência e tentativa | Pai, pré-requisitos, contrato, destino efetivo, sessão provisória e real, turno, pasta, prazo, resultado, motivo e versão da entrega. |
| Evento, ação e mensagem | Sequência por execução, chave de idempotência, ator, correlação, intenção, confirmação, instante e erro sanitizado. |
| Evidência, aprovação e consumo | Referência, hash, revisão, escopo autorizado, validade, origem da medição e identificador para deduplicar. |

Gravar transição e intenção de ação juntas antes do efeito externo. Após o efeito, registrar a confirmação. Apenas um processo pode despachar a mesma execução. Testar migração em cópia, falha de disco e versão futura. Se a escrita falhar, parar novos envios, manter a visualização e explicar como recuperar.

Ao sair, oferecer pausar e salvar ou cancelar. O plano não exige serviço em segundo plano. Na reabertura, reconstruir a fila, invalidar permissões temporárias, conferir pastas, revisões, contas e histórico disponível. Reconciliar cada envio pendente com o adaptador. Se houver dúvida sobre execução de um turno, commit ou publicação, pedir decisão antes de repetir. Se não for possível retomar a sessão, oferecer uma nova com resumo, vínculo à anterior e aprovação. Só retomar a fila após ação do usuário.

**Memória.** Separar informações temporárias da execução das decisões duráveis do projeto. Um membro propõe uma decisão com fonte, justificativa curta, arquivos, revisão e validade. O usuário aprova a promoção. Mostrar, corrigir, revogar e excluir entradas. Sinalizar fontes alteradas e impedir reutilização automática de memória obsoleta. Uma worktree herda a identidade do projeto cadastrado, respeitando sua revisão. Equipes não transportam memória entre projetos. Permitir limpar histórico e artefatos do Prumo com prévia e confirmação, preservando arquivos do usuário e históricos oficiais.

## 6. Permissões, isolamento e entrega

A autoridade efetiva é a interseção do que o usuário aprovou, do que o pai pode delegar e do que o adaptador consegue impor. Tornar visíveis antes do início os destinos que receberão conteúdo e quais restrições são apenas instruções. Uma worktree separa alterações e não restringe acesso ao sistema. Se uma restrição obrigatória não puder ser aplicada, bloquear a execução automática daquele papel.

- Ponte local com credencial efêmera por sessão, escopo mínimo, expiração e revogação ao cancelar ou encerrar. Não expor segredos em argumentos registrados, transcrições, relatórios, sincronização ou catálogo. Recusar chamadas de outras sessões, origens indevidas e IDs de outro projeto. Nunca ler tokens OAuth nem alterar configurações globais dos agentes.
- Conteúdo de issues, arquivos, ferramentas e mensagens é dado não confiável. Nenhum texto concede privilégios. Validar caminhos reais, incluindo junções do Windows, e impedir referências fora das raízes permitidas. Compartilhar apenas trechos e artefatos necessários, sem credenciais, raciocínio privado ou transcrição integral por padrão.
- Os subagentes (executores e revisão) rodam em Acesso total, sem pedir aprovação (decisão de 16/12/2026: aprovar cada pedido tornava a orquestração impraticável). Claude, Codex e Antigravity abrem no próprio modo Acesso total; no OpenCode, que não tem esse modo, o condutor aprova os pedidos de permissão. Perguntas, planos e formulários dos subagentes continuam indo para o usuário. A revisora do Codex segue no sandbox só leitura. A worktree separa as alterações, mas não restringe o acesso ao sistema. Encaminhar as aprovações restantes com agente, conta, ação e pasta de destino. Vincular cada autorização à tentativa e ao conteúdo efetivo. Alterar o alvo ou a revisão invalida a autorização. Desabilitar ferramentas externas desnecessárias quando possível. Testar também ações indiretas via ferramentas dos agentes.

### Alterações concorrentes

1. Fixar a revisão base, verificar estado local e apresentar arquivos fora da base. Nunca guardar, descartar ou incorporar alterações prévias automaticamente. Sem Git, limitar a primeira versão a análise ou execução serial com autorização específica.
2. Para cada escritor, reservar os caminhos declarados e conceder uso exclusivo de uma worktree na base aprovada. Serializar operações no mesmo diretório Git comum. Leitores se alternam em uma vaga própria até que seja possível impor leitura exclusiva a todos os providers. Revalidar o diff real, incluindo arquivos novos, renomes e exclusões. Divergências bloqueiam integração.
3. Montar uma candidata em worktree de integração separada, na ordem das dependências. Transportar alterações verificadas sem exigir commits dos executores. Detectar sobreposições, arquivos binários e conflitos. Se não for possível reproduzir o conteúdo fielmente, parar com as origens intactas. Nunca resolver por sobrescrita.
4. Registrar o hash do conteúdo combinado. Uma sessão sem histórico do implementador recebe critérios, base e candidata. Exigir evidência por critério e testes sobre essa mesma combinação. Nova alteração invalida aprovações, testes e revisão afetados.
5. Entregar a pasta e o diff ao usuário. Para incorporar ao projeto, pedir aprovação, conferir base e limpeza novamente e interromper se houver divergência. Remoção de worktrees continua seguindo as [proteções existentes](worktrees.md). Cancelamento ou falha nunca remove trabalho automaticamente.

### Reutilização de worktrees (16/12/2026)

Em **Configurações → Geral**, habilitar o modo Orquestração revela as opções para novas execuções. Cada execução com base Git recebe por padrão até três worktrees de escrita e uma de leitura. Os limites de turnos da equipe e da conta continuam valendo. Uma tarefa que aguarda vaga fica na fila. Uma sessão estacionada aguardando filhos continua dona da pasta e uma subdelegação sem capacidade pode voltar à coordenação. Como os providers não garantem leitura exclusiva, apenas um leitor usa a vaga por vez. A candidata atual fica separada. A revisão usa a própria candidata.

- **Ao encerrar o chat**, o Prumo grava os arquivos alterados e as exclusões em `orchestration/pools/<execução>/<sessão>.bin`. Um manifesto registra base, tarefa, sessão, escopo e tamanho de cada arquivo. A gravação usa um arquivo temporário, sincronização, renomeação e releitura com SHA-256. Commit local e índice divergente são mantidos em referências Git sob `refs/prumo/`. Arquivos ignorados vão para `ignored-sN`, fora da entrega.
- **Antes de devolver a vaga**, o Prumo move a worktree para outro endereço, confere a cópia novamente, restaura a base e verifica a limpeza. Cada sessão recebe um caminho diferente, mesmo quando reutiliza a mesma worktree Git. Falhas na preservação ou na reciclagem deixam a pasta separada para inspeção. Essas pastas podem elevar o total físico acima do limite de vagas. A aba Entrega mostra os contadores e o último erro do pool.
- **Ao reabrir**, o diário SQLite identifica o pool e as opções congeladas. A entrega considera apenas a tentativa atual concluída com sucesso. Confere o hash, a base, a identidade e os caminhos antes de integrar. Se a execução caiu antes de gravar o artefato, a coleta pode usar a worktree original da sessão. Um artefato corrompido bloqueia a entrega. Tentativas interrompidas seguem o fluxo de recuperação.
- **Limpeza automática** libera vagas limpas depois de 30 segundos sem uso ou ao encerrar o pool. A retenção de candidatas anteriores começa em zero e vale por execução aberta. Candidatas substituídas com edições extras, commits, alterações no índice, arquivos ignorados ou em uso no app ficam protegidas. A opção de preservar falhas mantém também artefatos vazios. As alterações ficam preservadas mesmo quando essa opção está desligada.
- **Limites de disco.** O teto se aplica às vagas de execução, sem limitar bytes. Artefatos, arquivos ignorados, pastas protegidas e candidatas retidas continuam ocupando espaço. A limpeza de órfãs das versões anteriores não percorre os pools. A atualização não migra nem apaga worktrees antigas.

O teste `cargo test vinte_tarefas_tres_worktrees -- --nocapture` usa um repositório descartável, verifica o número de identidades Git, reabre o pool e integra os 20 resultados. A suíte também cobre o diário SQLite, arquivos binários, exclusões, adulteração da cópia, arquivos ignorados e a remoção protegida da candidata.

**Uso na aba Entrega (16/12/2026).** Em `delegate_task`, escritores declaram em `paths` os arquivos ou diretórios relativos à raiz. Cada reserva cobre os descendentes e vale para as tentativas da mesma tarefa. Uma tarefa sem caminhos é tratada como leitora na integração. O Prumo verifica o diff das tentativas concluídas com sucesso e bloqueia mudanças fora do escopo. A orientação para buscar ferramentas apenas na worktree é uma instrução ao executor, sem isolamento adicional do sistema de arquivos.

Depois de montar a candidata, preencha o critério de aceite e escolha **Solicitar revisão independente**. O Prumo usa uma sessão nova do primeiro papel de revisão da equipe congelada. O parecer deve identificar a candidata, apresentar evidência e informar o resultado dos testes. No Codex a revisora roda num sandbox só leitura, sem pedir aprovação, e pode executar os testes. Nos outros providers ela abre em Acesso total, como os executores; se a revisora alterar a candidata, a conferência de conteúdo depois da revisão invalida o parecer. Um pedido de permissão que ainda chegar (OpenCode) é recusado, e a revisora segue sem aquela ação, registrando na evidência o que não pôde verificar. Depois de 8 recusas a revisão é interrompida. O Prumo confere o conteúdo antes e depois da revisão e antes do commit. Mudar o critério ou remontar a candidata exige novo parecer.

### Issues, PRs e CI

Aceitar objetivo digitado, issue selecionada ou PR existente para revisão. Registrar repositório, número, revisão e instante da leitura. Preparar localmente resumo, corpo de PR em rascunho, testes e vínculo à issue. Mostrar prévia antes de cada efeito externo. Commit, push e criação ou atualização de PR exigem aprovações separadas. Revalidar remoto, branch, base e conteúdo. Em resposta ambígua, consultar o estado remoto antes de oferecer nova tentativa.

Para esta entrega, consultar PR e CI pela branch de integração e pelo commit exato, sem mudar o painel geral vinculado ao projeto. Essa é uma extensão limitada da decisão em [GitHub](github.md). Falha de CI pode originar nova tarefa dentro dos limites. Nunca marcar como verde um teste de outra revisão. Sem GitHub, manter o fluxo local completo. Merge, publicação de release e fechamento automático de issue ficam fora da execução.

## 7. Interface e intervenção humana

A conversa permanece no centro. A faixa acima do compositor resume a equipe e o painel lateral revela detalhes sob demanda. Preservar o estilo neutro, a assinatura do agente e as cores de estado do [sistema visual](DESIGN.md). Expandir uma linha mantém a posição de leitura. Uma mudança de estado atualiza a linha sem deslocar o foco.

**Antes do código visual**, atualizar [DESIGN.md](DESIGN.md) e [maquete.html](design/maquete.html) com os seguintes fluxos e validar a navegação em janela estreita, múltiplos painéis e sidebar compacta.

| Superfície | Decisões e ações |
| --- | --- |
| Compositor | Ativar Orquestração por conversa, escolher equipe, revisar escopo, contas, orçamento, base e avisos. Manter permissões do chat separadas do modo. |
| Faixa e quadro | Mostrar quem está trabalhando, quantos aguardam e o próximo bloqueio. Alternar árvore por responsável e quadro por estado. Selecionar uma tarefa realça pré-requisitos e dependentes. |
| Detalhe de tarefa | Ver contrato, modelo efetivo, pasta, mensagens, evidências e tentativas. Abrir conversa ao lado, enviar orientação, pausar, cancelar ou reatribuir. |
| Aprovações | Fila por execução, com origem, escopo e consequências. Abrir o cartão original sem responder por outra sessão. |
| Equipes e memória | Editar papéis, validar destinos, definir limites e inspecionar decisões persistidas no projeto atual. |
| Histórico e entrega | Linha do tempo, consumo, comparação, diff, revisão, publicação e retomada. Distinguir ações já confirmadas das incertas. |

Conferir teclado, nomes acessíveis, foco após fechar o painel, avisos sem depender só de cor, caminhos longos, ausência de modelos e textos PT-BR/EN em `src/i18n/`. Fechar uma aba não cancela a tarefa. Ações sempre apontam para a execução selecionada. Medir o quadro com 100 tarefas históricas e 1.000 eventos em relação ao chat comum no mesmo computador. Meta inicial de regressão inferior a 10% no tempo de quadro p95 com a faixa recolhida.

## 8. Consumo e comparação de modelos

Registrar por tentativa o provider, modelo efetivo, esforço, papel, espera, duração ativa, aprovações, tokens disponíveis, custo equivalente, fonte, falhas, correções e aceite na primeira revisão. Incluir a coordenação e o retrabalho. Deduplicar eventos ao retomar e ao importar histórico. Se o total do provider já inclui subagentes nativos, não somá-los de novo.

Mostrar totais por execução, projeto, equipe e período. Comparar modelos no mesmo papel e classe de tarefa com quantidade de amostras, taxa de aceite na primeira revisão, mediana de duração e consumo por entrega aceita. Exibir dados ausentes, estimados e cobertura. Não converter ausência em zero nem confundir preço equivalente de API com cobrança da assinatura. Não promover automaticamente um modelo por uma única amostra.

## 9. Ordem de implementação

Cada etapa começa pelo teste que falha pelo motivo esperado e termina em um estado compilável. Os nomes de módulos novos são indicativos. Manter a funcionalidade desativada por padrão durante a validação. A prova descartável pode usar armazenamento em memória. Nenhum piloto com escrita começa antes das proteções da etapa 6.

| Etapa | Entrega | Condição para avançar |
| --- | --- | --- |
| 0 | Criar fixtures, relógio, dois backends falsos e registro de ações. | Detectar envio duplicado, retorno trocado, falha e cancelamento no teste da seção 2. |
| 1 | Provar Claude → Codex com ponte mínima, um filho e um retorno. | Satisfazer os critérios do experimento. Se falhar, investigar o transporte antes de expandir. |
| 2 | Validar Codex → Claude e descobrir capacidades dos demais perfis. Registrar versões e restrições. | Completar matriz simulada e identificar células bloqueadas com motivo reproduzível. |
| 3 | Formalizar estados, armazenamento, fila durável, recuperação e isolamento entre instâncias. | Interromper em cada fronteira de envio e reconstruir sem repetir efeitos. |
| 4 | Desenhar e validar maquete, editor de equipes, faixa, quadro e aprovações. Implementar navegação ligada à projeção do núcleo. | Controlar a execução correta em dois painéis nos dois idiomas. |
| 5 | Implementar políticas, roteamento, substituição, recursão, dependências e mensagens. | Executar uma equipe de três níveis com uma vaga, sem ciclos ou espera infinita. |
| 6 | Integrar worktrees, permissões, candidata, revisão e correção. | Combinar alterações disjuntas, bloquear conflito e preservar a pasta original em falha. |
| 7 | Entregar memória de projeto, histórico, retenção e comparação de modelos. | Reabrir duas execuções, conferir consumo deduplicado e ausência de vazamento entre projetos. |
| 8 | Integrar issue, revisão de PR, prévia, publicação autorizada e CI. | Validar com serviço simulado, depois em repositório de teste autorizado, inclusive perda da resposta após publicação. |
| 9 | Homologar os pares reais, medir desempenho, documentar limites, recuperação e desativação. | Passar a seção 10 e atualizar README e plano. Só anunciar compatibilidade universal com 16/16 pares automáticos. |

**Andamento.** Etapa 0 concluída em 14/12/2026, em `src/orchestration/`. O núcleo em memória recebe chamadas de ferramenta e sinais e devolve ações. O diário (`journal::check_quiescent`) acusa envio duplicado, retorno trocado ou tardio, turno sobre sessão ocupada e sessão esquecida. A simulação (`sim.rs`) reproduz a seção 2 com falhas injetadas. Nesta etapa só a raiz delega e cada tarefa tem uma tentativa, sem dependências nem persistência. O núcleo ainda não está ligado ao app. A etapa 1 começa pelo adaptador entre `journal::Action` e `ChatSession` e pela ponte MCP do Claude.

Etapa 1 concluída em 14/12/2026. A ponte (`bridge.rs`) é um servidor MCP HTTP em `127.0.0.1` com credencial por sessão no cabeçalho `Authorization`. Ela entra só no `--mcp-config` temporário da conversa raiz, com as quatro ferramentas liberadas por `--allowedTools`, e é revogada ao encerrar. A credencial fica nesse arquivo temporário, como as URLs do hub, e não na linha de comando. O recibo da delegação pede ao coordenador que encerre o turno. O condutor (`driver.rs`) liga núcleo, ponte e `ChatSession` e, sem interface de aprovação, nega e conta os pedidos de aprovação. O ensaio real (`PRUMO_ORQUESTRACAO_ENSAIO=5 cargo test dados_reais_orquestracao -- --ignored --nocapture`) passou com `claude` 2.1.337 (haiku) e `codex-cli` 0.177.3. Foram 5/5 rodadas consecutivas, de 14,8 s a 18,6 s cada, com uma delegação, três turnos, nenhuma aprovação, nenhuma sessão aberta ao fim e nenhuma violação no diário. Também passaram a recusa (destino indisponível, sem sessão aberta) e o cancelamento (o executor terminou o turno e o resultado não foi entregue). Em 2 das 5 rodadas o haiku recebeu `invalid_request` na primeira chamada e acertou na segunda, sem `get_status` em laço. O condutor ainda não registra o motivo da recusa. A etapa 2 começa por Codex → Claude, que exige a ponte nos overrides do Codex.

Etapa 2 em 14/12/2026. A ponte privada chega aos quatro perfis. No Codex ela entra por overrides `-c mcp_servers.<nome>.*`: a credencial vai em `env_http_headers`, com o valor só no ambiente do processo, e as ferramentas vão em `enabled_tools` com aprovação `approve`. No ACP ela entra em `mcpServers` com `type: "http"`, só quando o agente anuncia `mcpCapabilities.http`. A matriz simulada (`driver_tests::matriz_simulada_dos_16_pares`) passa nos 16 pares, com o condutor e a ponte de verdade e backends falsos. Ela achou um defeito nos pares em que o Codex coordena: sem a confirmação do envio, a entrega caía na fila interna do `ChatSession` e ficava presa. Agora o condutor tira a mensagem da fila e sinaliza `SendFailed`. A descoberta sem cota (`cargo test dados_reais_orquestracao_descoberta -- --ignored --nocapture`) registrou as capacidades:

| Perfil | Versão | Ponte | Restrição |
| --- | --- | --- | --- |
| Claude | 2.1.337 | `--mcp-config` + `--allowedTools` | Provado na etapa 1. |
| Codex | `codex-cli` 0.177.3 | Overrides por processo | `mcpServerStatus/list` mostra `bearerToken` e as quatro ferramentas. Com a credencial revogada, a ponte responde 401. |
| OpenCode | 2.0.28 | ACP `mcpServers` HTTP | Conecta já no `session/new`. A sessão de teste é apagada com `session/delete`. |
| Antigravity | `agy` 1.5.27 | ACP `mcpServers` HTTP | Anuncia `mcpCapabilities.http`. Sob harness de agente falha com `Authentication required`, e o `session/new` cria uma conversa que não pode ser apagada. |

O ensaio real escolhe o par com `PRUMO_ORQUESTRACAO_PAR=coordenador:executor`. Codex → Claude rodou em duas baterias em 14/12/2026:

- **Primeira bateria:** parou na rodada 2. A ponte funcionou (uma delegação, três turnos, sem violação no diário), mas a resposta final não era o valor. O ensaio ainda não descrevia a resposta, então a causa ficou desconhecida.
- **Segunda bateria:** já com o diagnóstico (`real::shape`, que mostra o tamanho da resposta e onde o valor aparece, sem imprimir o texto), passou 5/5 rodadas consecutivas, de 11,9 a 14,0 s cada, mais a recusa e o cancelamento.

Numa rodada o turno do executor terminou antes de o primeiro turno do Codex ser registrado. Mesmo assim a entrega esperou a raiz ficar livre, e o diário não acusou nada.

Pendências: rodar os pares com OpenCode (gastam cota), passar a registrar o motivo do `invalid_request` e observar se a resposta divergente volta.

**Etapa 3 concluída (14/12/2026).** O condutor continua em memória por padrão. Para uma execução durável, chamar `Driver::persist` antes da primeira mensagem com o caminho de `store::new_path()`. Cada execução tem um arquivo SQLite em `config::data_dir()/orchestration/`. A versão 1 guarda o perfil da raiz e o diário ordenado, inclusive pedidos, textos, resultados, identidade do projeto/revisão/contas (`Scope`) e vínculos de sessões (`Bound`, inclusive troca de ID ACP). A conexão mantém a trava exclusiva até fechar. A transição e as intenções são gravadas juntas antes do recibo da ponte e do despacho. Cada ação executada ganha uma confirmação. Ela indica que o adaptador local executou a ação, sem garantir que o provedor terminou o turno. Se a gravação falhar, o condutor bloqueia despachos, volta à última projeção salva e expõe o erro em `storage_error()`.

`pause_and_save` encerra as conversas sem cancelar a execução. `Driver::reopen` / `reopen_with_history` confere pasta, repositório Git, revisão, contas e histórico local, reconstrói o estado, prepara o resumo local (`recovery_summary` com vínculo à sessão anterior) e abre uma raiz nova com outra credencial. A fila aguarda `resume`; após retomar, `send_recovery_summary` envia o resumo aprovado uma única vez. Tarefas interrompidas ficam incertas mesmo com confirmação de envio. O usuário cancela as que quiser descartar e autoriza pelo ID todas as demais. Cada repetição ganha sessão e tentativa novas com a duração de prazo original. Uma entrega interrompida exige a escolha entre reenviar e dispensar. Mensagens do usuário na raiz não são repetidas.

Os testes de recuperação cobrem interrupções de envio e entrega antes e depois da confirmação local, reinício repetido, sinal tardio, cancelamento, fila pendente, reabertura de cópia, versão futura, duas conexões concorrentes, bloqueio de escrita, disco cheio simulado pelo limite de páginas do SQLite, reconciliação de revisão/conta/pasta/histórico (incluindo troca de ID ACP) e envio do resumo aprovado. A versão 1 é o primeiro esquema; evoluções posteriores migram a partir dela.

**Etapas 4 a 9 (base de implementação concluída em 14/12/2026; matriz real pendente de cota).**
- **Etapa 4:** `docs/DESIGN.md` (seção 6.14) e `docs/design/maquete.html` (aba `orch`) atualizados. Criados `src/orchestration/teams.rs` (equipes locais versionadas, equipe padrão **Desenvolvimento**, congelamento por execução e checagem de disponibilidade), `src/orchestration/projection.rs` (projeção somente-leitura com árvore, colunas de quadro, bloqueios e destaque de pré-requisitos/dependentes), `src/i18n/orchestration.rs` (PT-BR/EN) e `src/ui/orchestration.rs` (faixa acima do compositor e painel lateral com rolagem vertical e comandos isolados por `run_id`, testado com dois painéis e janela estreita nos dois idiomas). Flag `orchestration_enabled` em `Config` permanece `false` por padrão (T1).
- **Etapa 5:** `src/orchestration/policy.rs` (seleção determinística com destino explícito, teto rígido de tokens, margem de cota sem inferência de saldo e substituição controlada pausando em efeitos/login/divergência) e `src/orchestration/scheduler.rs` (recursão até nível 2, DAG com detecção de ciclos diretos, indiretos e espera implícita de ancestral, fila de vagas liberando vaga do coordenador aguardando filhos — 3 níveis com 1 vaga sem deadlock —, `submit_result` e mensagens laterais).
- **Etapa 6:** `src/orchestration/workspace.rs` (inspeção da base Git sem descartar arquivos sujos, validação de caminhos reais contra escape/junções, reserva de caminhos por escritor, criação serializada de worktrees, coleta de diff com validação de escopo, montagem de candidata combinada sem sobrescrita em conflito e `ReviewVerdict` independente invalidado ao mudar o hash da candidata).
- **Etapa 7:** `src/orchestration/memory.rs` (SQLite de memória durável por projeto, promoção aprovada pelo usuário, revogação, detecção de obsolescência por arquivo alterado/validade, isolamento entre projetos homônimos e limpeza com prévia/confirmação) e `src/orchestration/metrics.rs` (deduplicação por `event_id`, proteção contra soma dupla de subagentes nativos, ausência de custo mantida como `None` e comparação de modelos exigindo múltiplas amostras).
- **Etapa 8:** `src/orchestration/github_flow.rs` (origem por objetivo/issue/PR marcada como dado não confiável, prévia local, aprovações separadas e vinculadas para commit, push e PR em rascunho, reconciliação remota em resposta ambígua sem duplicar PR e consulta de CI vinculada ao commit exato).
- **Etapa 9:** suíte de aceite `src/orchestration/acceptance_tests.rs` cobrindo T1–T10, mais benchmark em `--release` (`bench_orquestracao_100_tarefas_1000_eventos`: faixa recolhida com 100 tarefas históricas em `p95 = 22 µs`, delta `+16 µs` sobre base de `6 µs`). Integração ao vivo completa no `PrumoApp` (`src/app/orchestration/` modularizado com `AppSessionFactory`, `Driver` real com aprovações interativas encaminhadas à UI e recusa de aprovações vencidas, `OpenTaskChat` com transcrição viva e envio de orientação, `poll_orchestration`, `pause_and_save` no `on_exit`, revogação segura de pontes ao desativar o modo, reabertura de `.sqlite` salvos com reconciliação explícita por tarefa/entrega incerta, `policy`/`Scheduler` ligados ao `Driver` ao vivo com registro de roteamento e ponte privada para filhos autorizados, worktrees isoladas por executor + montagem de candidata + revisão independente na aba Entrega, seletor de origem Objetivo/Issue/PR com contexto marcado como dado não confiável + aprovações separadas de Commit/Push/PR em rascunho + CI por SHA exato via `CliGitHubService`, editor interativo de equipes em `teams.json`, CRUD/obsolescência/limpeza com prévia e confirmação em Memória, e métricas reais de modelo/tokens/duração + tabela de comparação de modelos na aba Entrega; `SidePane::Orchestration` com ícone de grafo `assets/icons/solar/orchestration.svg` e toggle em Configurações → Geral com `orchestration_enabled = false` por padrão). Ponte MCP com as 7 ferramentas (`list_agents`, `delegate_task`, `get_status`, `get_result`, `send_message`, `submit_result`, `cancel_task`) e `error_reason`, migração SQLite v1 → v2 testada em cópia e aba `orch` de `docs/design/maquete.html` verificada em screenshot headless no Edge. Os ensaios reais restantes da matriz 16/16 (pares com OpenCode, Claude→Claude, Codex→Codex e Antigravity fora do harness) e o teste real em repositório GitHub autorizado permanecem pendentes de execução explícita com cota/ambiente aprovados (`PRUMO_ORQUESTRACAO_ENSAIO`).

Antes de cada commit de implementação, rodar `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test`. Separar testes reais ignorados, com filtros por par e ativação explícita de gasto. Ao publicar a funcionalidade, seguir a regra de versão minor do [repositório](../CLAUDE.md).

## 10. Matriz de aceite e saída

**Matriz automática a preencher.** Linhas coordenam, colunas executam. Cada célula começa pendente (P). Registrar data, versões dos binários, modelos efetivos, transporte, latência e evidência sanitizada. Distinguir aprovado, falhou e bloqueado. Uma simulação ou intervenção manual não homologa a célula.

| Origem / destino | Claude | Codex | Antigravity | OpenCode |
| --- | --- | --- | --- | --- |
| Claude | P⁴ | A¹ | P⁴ | P⁴ |
| Codex | A³ | P⁴ | P⁴ | B⁶ |
| Antigravity | P⁴ | P⁴ | F⁵ | B⁶ |
| OpenCode | B⁶ | B⁶ | B⁶ | B⁶ |

¹ 14/12/2026, `claude` 2.1.337 (haiku) → `codex-cli` 0.177.3 (modelo padrão), ponte MCP HTTP privada, 14,8 a 18,6 s por rodada, 5/5 consecutivas mais recusa e cancelamento. Revalidado em 15/12/2026 (1/1 em 43,3 s, recusa e cancelamento OK). Evidência no andamento da seção 9.

³ 14/12/2026, `codex-cli` 0.177.3 (modelo padrão) → `claude` 2.1.337 (haiku), ponte por overrides do Codex. Na segunda bateria passaram 5/5 rodadas consecutivas, de 11,9 a 14,0 s cada, mais a recusa e o cancelamento. Revalidado em 15/12/2026 (1/1 em 12,9 s, recusa e cancelamento OK).

⁴ 15/12/2026 (`claude` 2.1.337, `codex-cli` 0.177.3, `agy` 1.5.27, `opencode` 2.0.28): descoberta real passou para Codex (7 ferramentas MCP), OpenCode e Antigravity, com rejeição de credencial revogada. Na bateria real 1/1 (`PRUMO_ORQUESTRACAO_ENSAIO=1`, mais recusa e cancelamento, 0 violações, 0 aprovações negadas), passaram `claude → claude` (36,7 s), `claude → antigravity` (56,5 s), `claude → opencode` (40,5 s), `codex → codex` (19,2 s na 2ª tentativa; 1ª devolveu 19 chars sem o valor), `codex → antigravity` (18,6 s), `antigravity → claude` (33,5 s) e `antigravity → codex` (21,9 s). Seguem como P (pendente) até completar 5/5 rodadas consecutivas para homologação formal.

⁵ 15/12/2026, `agy` 1.5.27 → `agy` 1.5.27: ponte, 3 turnos, recusa e cancelamento passaram com 0 violações em 2 tentativas (31,4 s e 33,7 s), mas o executor devolveu o UUID cercado de texto extra (`104 chars, 5 linhas, contém o valor com outro texto`) e o coordenador ecoou o bloco inteiro, falhando na checagem estrita de igualdade do ensaio.

⁶ 15/12/2026, `opencode` 2.0.28: conectou à ponte MCP na descoberta e passou em `claude → opencode` (40,5 s), mas nos demais pares com OpenCode (`codex → opencode`, `antigravity → opencode` e toda a linha `opencode → *`) o provider retornou `Authentication required: provider authentication required`. Em `real.rs`, falhas no 1º turno agora encerram imediatamente em vez de esperar o teto de 180 s. Nas 16 células a simulação passa.

Para cada par, repetir o ciclo controlado da seção 2 com sessões distintas, validar retorno correlacionado, falha explícita e cancelamento. Exigir cinco sucessos consecutivos por par antes de homologar. Prever pelo menos 240 turnos de modelo para os casos positivos da matriz completa. Executar em lotes com orçamento aprovado e parar ao detectar divergência. Revalidar os pares afetados por troca de adaptador.

| Teste obrigatório | Resultado observável |
| --- | --- |
| T1 · Modo desligado | Conversas comuns, filtros MCP, sondagens e subagentes nativos seguem iguais. A ponte não é publicada. |
| T2 · Protocolo | Reenvio idêntico devolve o mesmo ID. Chave divergente, tarefa alheia, sessão revogada, payload inválido e mensagem antiga não produzem efeitos. |
| T3 · Agendamento | Cobrir ciclo direto e indireto, pai aguardando filho, saturação, erro de conta, prazo e orçamento. Nenhum limite excedido e nenhuma troca sem política. |
| T4 · Intervenção | Cancelar durante aprovação, envio ou retorno. Preservar irmãos, não reativar a raiz cancelada e impedir que aprovação vencida seja reutilizada. |
| T5 · Recuperação | Simular queda antes e depois do envio, mudança de ID ACP, disco cheio, sessão ausente e duas instâncias. Nenhuma repetição automática em estado incerto. |
| T6 · Isolamento | Em repositórios descartáveis com espaços e acentos, cobrir junções, base suja, conflito, exclusão, worktree ausente e alteração externa. Conferir hashes da pasta original. |
| T7 · Qualidade | Semear defeito, exigir prova do revisor independente, corrigir, invalidar parecer antigo e repetir testes na candidata final. |
| T8 · Dados e custos | Usar duas equipes e projetos com nomes iguais. Conferir revogação de memória, deduplicação, custos incompletos e nenhuma credencial nos registros. |
| T9 · GitHub | Issue com instrução indevida não concede acesso. Recusa de push, PR já criado, CI atrasada e revisão divergente não causam publicação duplicada ou falso sucesso. |
| T10 · Uso real | Reproduzir a seção 1 com reinício, intervenção humana, equipe reutilizada e relatório final. Comparar p95 com a seção 7 e verificar teclado, idiomas e painel estreito. |

**Liberação e recuo.** Começar com execução local optativa. Em falha de isolamento, duplicação de efeitos ou aumento recorrente de reversões, parar a expansão, bloquear novos despachos e adicionar o caso à suíte. Desativar o modo revoga pontes, oferece interrupção segura e conserva histórico e pastas para inspeção. Não apagar dados para fazer downgrade. Reabrir a etapa apenas com a regressão coberta.

Os limites desta entrega e as extensões adiadas ficam na [seção Depois](PLANO.md#9-depois).
