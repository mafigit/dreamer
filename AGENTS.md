# AGENTS.md

Rust CLI (edition 2024, no async). `cargo test` runs unit tests and `tests/end_to_end.rs`, which
drives the binary against `tests/fixtures/` with `tests/fake-llm.sh` as the LLM. Run
`cargo test`, `cargo clippy --all-targets` and `cargo fmt --check` before committing.

- Keep parsing, project naming, condensing, redaction, rendering and search pure and unit-tested; I/O
  lives in `sessions.rs`, `digest.rs`, `dream.rs`, `store.rs`, `llm.rs` and `mcp.rs`.
- A new transcript format is a new file in `src/sources/` that returns a `Session`, plus a fixture
  and a test.
- Changing `prompts/digest.md` in a way that should redo digests: bump `PROMPT_VERSION`.
- Never print or commit real transcript content in fixtures; fixtures are made up.

## Context folder

`context/` holds the durable knowledge about this repository (start with `context/README.md`).

- Read `context/README.md` before larger changes.
- Keep it current: when you change behaviour, architecture, build, deploy or operating steps, or learn
  something a future reader needs, update the matching file in `context/` in the same change.
- Record decisions with their reason in `context/decisions.md`.
- Plain Markdown, no secrets (say where a secret lives, never its value).
