# Notes for contributors and coding agents

- Read `README.md`, `ROADMAP.md` and `docs/install.md` first.
- Language: code comments, documentation, commit messages — English. Russian versions of docs live in `docs/ru/` (same path as the original); update them when you change the English text, or mark them as outdated.
- The default application language is English. User-facing texts go into the catalogs `crates/rustmad-core/locales/*.toml` (and `crates/rustmad-install/locales/`), never as literals in code.
- Before a commit:
  ```sh
  cargo fmt --all
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  sh installer/tests/run.sh
  ```
- Write the failing test first, then the code.
- No secrets, tokens, private hostnames or home-network addresses in the repository. Examples use `localhost`, `10.10.0.x` or `<placeholders>`.
- Every write action of the AI assistant goes through a pending action that a human confirms (see `docs/security-tls.md`); keep it that way.
