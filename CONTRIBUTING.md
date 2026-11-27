# Contributing

Thanks for helping. Bug reports, transcript formats of other agents and fixes are all welcome.

## Before you start

- Open an issue for larger changes so we can agree on the approach first.
- Read [`context/README.md`](context/README.md): it explains the design and records the decisions
  behind it ([`context/decisions.md`](context/decisions.md)).

## Development

```sh
cargo test                        # unit tests and tests/end_to_end.rs (uses tests/fake-llm.sh, no real LLM)
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

Requirements: Rust 1.85 or newer, a C linker, `git` and a POSIX shell.

- Keep parsing, project naming, condensing, redaction and rendering pure and unit-tested; I/O lives in
  `sessions.rs`, `digest.rs`, `dream.rs`, `store.rs`, `link.rs` and `llm.rs`.
- A new transcript format is a new file in `src/sources/` that returns a `Session`, plus a fixture
  in `tests/fixtures/` and a test.
- Fixtures are made up. Never commit real transcripts: they contain other people's code, names
  and secrets.
- When you change behaviour or design, update the matching file in `context/` in the same pull
  request.

## Pull requests

- One topic per pull request, with tests for new behaviour.
- CI runs format, lint and tests on Linux and macOS, and a build on the minimum Rust version.

By contributing you agree that your contribution is licensed under the Apache License 2.0, like
the rest of the project.
