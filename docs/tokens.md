# Uso de tokens (visualizador)

Modal "Uso de tokens" com gráficos de consumo por hora, dia, projeto, modelo e provider. Escopo "C" aprovado: unificado (Claude, Codex e Antigravity), com custo equivalente em US$, heatmap, ranking de conversas, projeção de cota, comparação de períodos e exportação CSV.

## Fontes de dados (sondadas em 06/12/2026, só leitura)

| Provider | Fonte | Granularidade | Observação |
|---|---|---|---|
| Claude | `~/.claude/projects/**/*.jsonl` (`message.usage`) | por resposta, com `timestamp`, modelo e `cwd` | Deduplicar por `requestId`; subagentes somam na sessão-mãe. Já lido por `claude_sessions.rs`. |
| Codex | `~/.codex/sessions/AAAA/MM/DD/rollout-*.jsonl`, evento `token_count` (`last_token_usage`) | por turno, com timestamp | Eventos com `info: null` existem (só cota): ignorar. Custo equivalente em API por `sources/codex_cost.rs` (tabela fixa, conferida em 06/12/2026, sem a tarifa de contexto longo acima de 272K); modelo sem preço (ex.: `codex-auto-review`) fica só nos tokens e é contado em `Sum::unpriced`, com nota no rodapé do modal. |
| Antigravity | `~/.gemini/*/conversations/<id>.db` (`gen_metadata` e `steps.metadata`) | por geração, com modelo e timestamp | Contadores locais de entrada nova, cache lido e saída com raciocínio. Custos equivalentes pela tarifa Standard de texto do Gemini API. Modelos sem tarifa ficam só nos tokens. |

Nunca ler `auth.json`, `.credentials.json` ou tokens OAuth.

## Contrato

- **Objetivo:** ver quanto, quando, em qual projeto e em qual modelo os tokens foram gastos, em hora e dia (fuso local), para todos os providers.
- **Limites:** só leitura dos dados dos providers; arquivos `.rs` em `src/` com até 800 linhas; strings em PT-BR; nada pesado na thread da UI (leitura e agregação em thread própria); sem dependência nova (gráficos desenhados com o `painter`); visual segue o `DESIGN.md` e a maquete.
- **Pronto significa:**
  - soma de tokens e US$ por dia bate com o `cost-state` nas amostras reais;
  - resposta repetida no JSONL (mesmo `requestId`) conta uma vez;
  - "por hora" e "por dia" usam a hora local (teste de fronteira de dia);
  - o modal abre sem travar a UI com meses de histórico (benchmark `dados_reais` com teto de tempo);
  - O Antigravity usa contadores do banco. Gerações com formato incompatível ficam sem dados.
- **Como verificar:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`; testes do agregador; teste `dados_reais` ignorado que mede o tempo de indexação.

## Fatias (cada uma é um commit que deixa o repo verde)

1. `docs: plano do visualizador de uso de tokens` (este arquivo).
2. `feat(usage): eventos de uso do Claude com tokens, modelo, sessão e projeto` — `CostEvent` vira `UsageEvent`.
3. `feat(usage): agregador por hora e dia (fuso local) com filtros` — módulo puro, só testes.
4. `feat(usage): eventos de tokens do Codex` — parser dos rollouts com fixture anonimizada.
5. `feat(ui): modal de uso de tokens com gráfico de barras` — seção no `DESIGN.md` e maquete antes; entrada do modal ainda a definir.
6. `feat(ui): heatmap hora × dia da semana e ranking de conversas`.
7. `feat(usage): projeção de fim de cota, comparação de períodos e CSV`.
8. Se o benchmark pedir: índice incremental em disco.

## Estado

- Fatias 1 a 5 prontas (dados, agregador, Codex, modal com gráfico, cartões e filtros). O modal abre pelo botão **Uso** do bloco de cotas da sidebar (seção 6.8 do `DESIGN.md`).
- Fatia 6 pronta: mapa de calor, quebra por projeto/modelo/agente e ranking de conversas.
- Fatia 7 pronta: projeção da cota semanal (`pace::project`), dia mais pesado e exportação CSV. A comparação entre períodos ficou como a variação nos cartões de total; a sobreposição do período anterior ao gráfico (botão "Período anterior", linha tracejada) entrou em 12/12/2026.
- A projeção também cobre o Antigravity: uma linha por grupo de cota (ex.: "Gemini · Semanal"), com o dia mais pesado quando há tokens para aquele grupo.
- O [preço de referência do Gemini](https://ai.google.dev/gemini-api/docs/pricing) inclui raciocínio na saída e cobre a leitura do cache. O custo usa a tarifa de texto, com aliases explícitos para variantes internas de Flash, Neon e Hydrogen. Armazenamento do cache e chamadas de ferramentas ficam fora do cálculo.
- Fatia 8 (índice em disco): dispensada; o cálculo roda em cache por minuto sobre ~8 mil eventos.

## Medições

- 06/12/2026: leitura completa do Claude (95 sessões, 6.193 respostas) em 1,8 s no build debug. O índice em disco (fatia 8) só entra se o agregador ou o Codex mudarem esse quadro.
- 06/12/2026: Codex, 1.674 turnos em 0,3 s. A soma de `last_token_usage` difere em 0,9% da soma dos totais finais por arquivo, só por um arquivo de conversa bifurcada (total herdado no 1º evento). Somar `last_token_usage` é o correto.

## Em aberto

- Onde abre o modal (candidatos: botão no bloco de cotas da sidebar, item no menu da barra de título, atalho). Decidir antes da fatia 5.
