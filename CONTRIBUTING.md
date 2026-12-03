# Contributing to corewave-shell

Thanks for your interest! Contributions are welcome through Pull Requests.

## How it works

1. Fork the repository and create a branch from `main`
   (`feat/short-description`, `fix/short-description`).
2. Make your change, with tests.
3. Open a Pull Request and fill in the template.
4. **The maintainer reviews and approves every PR before it is merged.**
   Nothing is merged without that approval, so expect review comments and
   requests for changes.

For anything large (a new provider, a change to the config format, a new slash
command), please open an issue first so we can agree on the approach before you
invest time.

## Development setup

You need a stable Rust toolchain (1.88 or newer) and a C compiler (the TLS
stack builds `aws-lc`).

```bash
cargo build
cargo test
```

## Quality checks

Every PR must pass these locally; CI will run the same commands:

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Guidelines

- Keep PRs small and focused: one logical change each.
- Add or update tests for behavior changes. Do not make tests depend on real
  API keys or network access: provider tests use the in-process mock server and
  `FakeProvider` in `src/providers/testutil.rs`.
- The shell is built so it can be tested without a terminal: `shell::app::App`
  turns keys and events into state changes and `Effect`s and does no I/O, and
  `shell::ui` is checked against ratatui's `TestBackend`. New shell behavior
  goes in `App` with a test in `src/shell/tests.rs`, not in the event loop.
- Use [Conventional Commits](https://www.conventionalcommits.org/) for commit
  messages (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:`).
- Never commit secrets. API keys, tokens and personal `config.toml` files must
  stay out of the repository and out of test fixtures.
- Update `README.md` and `assets/config.default.toml` when you change
  user-visible behavior or the config schema.

## Security

Please do not report security vulnerabilities in public issues. Contact the
maintainer privately through the contact details on the repository profile.

## License

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE).
