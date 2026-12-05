[Português](CONTRIBUTING.md)

# Contributing to Prumo

For large changes, open an issue before writing code. Scope and architecture are in [docs/PLANO.md](docs/PLANO.md) and visual design in [docs/DESIGN.md](docs/DESIGN.md) (both in Portuguese).

## Setup

Windows with Rust (MSVC toolchain) and the provider CLIs you want to use (`claude`, `agy`, `codex`) installed and signed in.

```
cargo run --release
```

## Before opening a pull request

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Rules

- **Never read, copy or use the providers' OAuth tokens.** Quota data comes only from the official binaries.
- Open the providers' local data read-only.
- UI strings are written in Brazilian Portuguese, directly in the code. Identifiers are in English; comments, docs and commit messages in Portuguese.
- Issues and pull requests in English are welcome, including commit messages if you don't write Portuguese.
- Changes to `/usage` parsing need a real fixture in `tests/fixtures/usage/`, with personal data removed.
- Visual changes go into the mockup (`docs/design/maquete.html`) first.
- One commit per logical change, formatted as `type: description` (`feat`, `fix`, `docs`, `test`, `chore`).

By participating you agree to the [Code of Conduct](CODE_OF_CONDUCT.en.md). Contributions are distributed under the [MIT license](LICENSE).
