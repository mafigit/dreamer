# Operations

- **Build:** Rust 1.85 or newer plus a C linker (`cc`, e.g. `build-essential` on Debian).
  `cargo build --release`; tests need `git` and a POSIX shell.
- **Release:** bump `version` in `Cargo.toml` (and `Cargo.lock`), push, wait for CI, then
  `git tag -a vX.Y.Z -m "dreamer X.Y.Z" && git push origin vX.Y.Z`. The Release workflow checks
  that tag and version agree, creates the GitHub Release and attaches static binaries (Linux musl
  and macOS, x86_64 and arm64). Afterwards update `Formula/dreamer.rb` (`url` and `sha256` of the
  tag's source archive) and the tag in the README's `cargo install` line.
  A tag pushed again (moved with `--force`) keeps its release and gets its archives rebuilt and
  replaced; the source archive changes too, so update the Formula's `sha256` again.
- **Config:** optional, `~/.config/dreamer/config.toml` (or `--config`, `$DREAMER_CONFIG`). All
  keys: `config.example.toml`.
- **State:** `~/.local/state/dreamer/index.json` (safe to delete; rebuilt from transcripts) and
  `digests/` (deleting it costs one LLM call per session and loses sessions whose transcripts
  are gone).
- **Dreams:** `~/dreams`, a Git repo created on the first dream. Distribute per dream with
  `dreams.<name>.remote` and `dreamer publish`. Never push `~/dreams` itself: it holds every
  dream. Published repos hold personal details; keep them private.
- **Accounts:** `dreamer sources` lists the accounts found, with session counts and how many of
  those are covered by a mark.
- **Cost:** one LLM call per new or changed session (about 3 to 15 s with `claude -p` and
  Sonnet), plus one per touched topic per dream. Sessions active within `settle_minutes` wait.
- **Bad dream:** `dreamer diff <dream>`, then `dreamer rollback <dream> ~1`. To redo one
  session's digest, delete its file in `digests/`.
