[English](CONTRIBUTING.en.md)

# Como contribuir com o Prumo

Para mudanças grandes, abra uma issue antes de escrever o código. O escopo e a arquitetura estão em [docs/PLANO.md](docs/PLANO.md) e o visual em [docs/DESIGN.md](docs/DESIGN.md).

## Ambiente

Windows com Rust (toolchain MSVC) e os CLIs dos providers que quiser usar (`claude`, `agy`, `codex`) instalados e logados.

```
cargo run --release
```

## Antes de abrir o pull request

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Regras

- **Nunca leia, copie ou use tokens OAuth** dos providers. Dados de cota vêm só dos binários oficiais.
- Abra os dados locais dos providers somente para leitura.
- Textos da interface em português do Brasil, direto no código. Identificadores em inglês; comentários, documentação e commits em português.
- Mudança no parsing de `/usage` vem com uma fixture real em `tests/fixtures/usage/`, sem dados pessoais.
- Mudança visual entra primeiro na maquete (`docs/design/maquete.html`).
- Um commit por mudança lógica, no formato `tipo: descrição` (`feat`, `fix`, `docs`, `test`, `chore`).

Se você não escreve em português, issues e pull requests em inglês são bem-vindos.

Ao participar, você concorda com o [Código de Conduta](CODE_OF_CONDUCT.md). Contribuições são distribuídas sob a [licença MIT](LICENSE).
