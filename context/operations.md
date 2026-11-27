# Operations

- **Build:** Rust 1.85 or newer plus a C linker (`cc`, e.g. `build-essential` on Debian).
  `cargo build --release`; tests need `git` and a POSIX shell.
- **Config:** optional, `~/.config/dreamer/config.toml` (or `--config`, `$DREAMER_CONFIG`). All
  keys: `config.example.toml`.
- **State:** `~/.local/state/dreamer/index.json` (safe to delete; rebuilt from transcripts) and
  `digests/` (deleting it costs one LLM call per session and loses sessions whose transcripts
  are gone).
- **Dreams:** `~/dreams`, a Git repo created on the first dream. Distribute per dream with
  `dreams.<name>.remote` and `dreamer publish`. Never push `~/dreams` itself: it holds every
  dream. Published repos hold personal details; keep them private.
- **Accounts:** `dreamer sources` lists the accounts found, with session counts and how many of
  those are covered by a `.dreamer.toml`.
- **Cost:** one LLM call per new or changed session (about 3 to 15 s with `claude -p` and
  Sonnet), plus one per touched topic per dream. Sessions active within `settle_minutes` wait.
- **Bad dream:** `dreamer diff <dream>`, then `dreamer rollback <dream> ~1`. To redo one
  session's digest, delete its file in `digests/`.
