# dreamer

Distills agent transcripts of all providers into versioned Markdown memory ("dreams"). Started
2026-11-27. This folder is the design record for contributors: start here.

- **Why:** each agent keeps its own memory, if any, and only for its own sessions. dreamer reads
  the transcripts on the machine and writes memory that any agent can read through `AGENTS.md`.
- **One rule decides everything:** the nearest mark on a folder (or above it) names the dream its
  sessions go into. A mark is `dreams.<name>.folders` in the config or a `.dreamer.toml` in the
  folder. No mark, no reading. There is no other routing.
- **How:** three stages. Index (parse transcripts, cache metadata), digest (one LLM call per
  session, cached), dream (merge the learnings of new sessions per topic, write Markdown, commit
  and tag in the dreams Git repo).
- **State:** `~/.local/state/dreamer/` holds `index.json` and `digests/`. Digests outlive the
  transcripts (Claude Code deletes old ones), so dreams keep that knowledge.
- **Output:** `~/dreams/<dream>/` in a Git repo; one tag per version; rollbacks are new commits.

More: [architecture](architecture.md), [decisions](decisions.md), [operations](operations.md).
User-facing explanation: [docs/guide.md](../docs/guide.md).
