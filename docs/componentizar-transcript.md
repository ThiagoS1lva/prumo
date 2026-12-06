# Plano: componentizar `src/ui/transcript.rs`

Objetivo: quebrar `src/ui/transcript.rs` (~2.270 linhas) em um módulo de diretório `src/ui/transcript/` com arquivos pequenos e de responsabilidade única, mantendo intacta a interface pública consumida pelo restante do app (`PrumoApp::conversation`, `PrumoApp::check_quote_selection`, `PrumoApp::quote_popover`, `TranscriptLayout` e `preserve_chat_line_breaks`).

## Estrutura alvo

```text
src/ui/transcript/
├── mod.rs          # Orquestração da conversa (conversation, conversation_header, conversation_body, drop_target) e helpers de layout (column, centered_loading)
├── layout.rs       # Virtualização, cache de alturas e segmentação (TranscriptLayout, Segment, segments, fingerprint, segment_fingerprint, is_action, items_ui)
├── items.rs        # Renderização dos itens históricos (item_ui, user_bubble_width, actions_ui, actions_summary, tool_ui, tool_row, paint_icon_at_header, summary_job, diff_ui, code_block, format_duration, truncate_line)
├── markdown.rs     # Pré-processamento de Markdown da conversa (preserve_chat_line_breaks, is_block_line, is_ordered_item)
├── live.rs         # Estado ao vivo da sessão (live_ui, working_indicator, dashed_rect)
├── empty_state.rs  # Tela inicial de nova conversa (NewChatStart, PrumoApp::new_chat_start, empty_new_chat)
├── quote.rs        # Seleção de texto e popover de citação (PrumoApp::check_quote_selection, PrumoApp::quote_popover)
└── jump_bottom.rs  # Botão flutuante "Ir para o fim" (JUMP_BOTTOM_THRESHOLD, ScrollJumpState, update_jump_state, jump_to_bottom_button)
```

## Ordem de execução

1. **Virar diretório sem alterar lógica:** mover `src/ui/transcript.rs` para `src/ui/transcript/mod.rs` e validar compilação e testes.
2. **Extrair módulos independentes:** mover `markdown.rs`, `jump_bottom.rs`, `live.rs` e `empty_state.rs` (com seus respectivos testes unitários).
3. **Extrair renderização e virtualização:** mover `items.rs` e `layout.rs` (mantendo `mod bench` e os testes de virtualização/seleção em `layout.rs`).
4. **Extrair citação:** mover `quote.rs`, deixando `mod.rs` enxuto apenas com cabeçalho, corpo da conversa e `drop_target`.
5. **Validação contínua:** rodar `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` ao final de cada passo.

## Pontos de atenção

- Preservar `UiBuilder::scope_id` em `items_ui` e o controle de `virtualize` ligado ao `LabelSelectionState` para não quebrar a seleção de texto nem o fluxo de citação (`selecao_de_texto_funciona_com_itens_pulados`).
- Não introduzir clones de `Item` nem consultas ao disco dentro do laço por quadro em `layout.rs` / `items.rs`.
- Manter os campos que alteram a altura de um `Item` incluídos em `fingerprint`.
