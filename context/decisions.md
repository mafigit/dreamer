# Decisions

## The folder decides: a mark names the dream

A session is read only when its folder or one above it is marked, and the mark names the dream.
Agents are started in a repository, so the folder is the natural unit, and "no mark, no reading"
is a privacy rule anyone can check (`dreamer mark`, `dreamer scan --all`).

Marks live in the config (`dreams.<name>.folders`) since 2026-11-27. At first they were only
`.dreamer.toml` files, but `init` then wrote one into every repository, each showing up as an
untracked file, for a fact the config holds just as well. A `.dreamer.toml` stays for what the
config cannot say (`skip`, `project`) and for a mark that should be committed; in the same folder
it wins over the config, otherwise the nearest mark wins.

An earlier design had scopes (work/private) assigned by rules, keyword regexes, per-account
defaults and an LLM guess, plus profiles that filtered by scope, project, path, provider, category
and age. It worked but nobody could predict it without reading a guide, and the LLM guess was
wrong often enough to need the rules anyway. All of it was removed on 2026-11-27 in favour of the
one rule above. What survived from it: `exclude_sources` per dream (an account that must never
reach a dream) and `skip`.

## Worktrees: fall back to the main checkout, remember removed folders

Agents work more and more in worktrees, often kept by the tool outside the repository and removed
after merging. Two gaps followed from looking everything up fresh: a worktree outside the marked
folder was never read, and removing a folder made its sessions lose their mark, so the
next dream dropped what was learned there. Now a linked worktree with no file of its own uses its
main checkout's (`project::main_repo` reads `.git` → `gitdir: <main>/.git/worktrees/...`, relative
paths included), and each digest stores the file and project last seen; once the folder is gone
those count. The live file still wins while the folder exists, so changing it keeps working.

## Zero configuration

The config file is optional. Accounts are found by convention (`~/.claude*/projects`,
`~/.codex*/sessions`, `$CLAUDE_CONFIG_DIR`, `$CODEX_HOME`) and named after their folder. Projects
are named after the Git repository a session ran in; a linked worktree resolves to its main
repository, which replaced configurable aliases. A session started above the repositories counts
as the subfolder its tools touched most, which replaced configurable workspace roots. Tunables
without a real use case (concurrency, timeouts, categories) are constants in `config.rs`.

## `dreamer init` suggests, the marks still decide

Setup by hand means knowing which folders matter and which account was used where; the machine
already knows both. `init` reads the same session list as everything else and proposes: one dream
per set of accounts (the login decides which accounts are one set; accounts without a login go by
the suffix of their name. The plain `~/.claude` is named after its login's domain when there are
other sets, never "work" or "personal": which account is for work is not something a folder name
or an email can tell, and a first version that guessed got it backwards), one mark per folder or
shared parent, the dream of the account used there most, and `exclude_sources` to keep the sets
apart. It adds no routing of its own: its whole output is config a user could have written. Folders are only grouped under a parent when all
of them would get the same dream; the home folder and `/tmp` are never suggested. When the input
ends before the questions do, it stops; only `--yes` accepts suggestions unasked.

## Rust, no async

A single static binary that is easy to install next to any agent. The work is a handful of
subprocess calls in parallel, so a small thread pool (`pool.rs`) is enough; no tokio.

## AGENTS.md as the entry point, topic files on demand

Most agents read `AGENTS.md` natively (Codex, Cursor, Gemini CLI); Claude Code reads `CLAUDE.md`,
so each dream has one that imports `@AGENTS.md`. The entry file stays short: how to use the
memory, the user's working preferences inlined (they apply to every task), and a topic table with
one-line summaries. Details live in `topics/<name>.md`, which an agent opens only for the project
at hand, so the always-loaded part stays small.

## Every bullet cites its sessions

`[provider:id8 date]` after each bullet lets an agent judge freshness and lets a human check a
claim against `sessions.md` and the transcript. Topic files carry YAML front matter (topic, kind,
updated, sessions) for tools.

## Versioning with Git tags, rollback as a new commit

Each version of a dream is one commit plus a tag `<dream>/<time>`. Rollback restores the dream's
folder from the tag and commits it, so history is never rewritten and a rollback can itself be
undone. Tags sort by name, which is the time.

## Knowledge is archived, not blurred; only activity fades

The idea was "less detail the older it is, like a brain". It fits half of the content. What was
done (episodes) may fade. What was learned may not: a preference or a port number is as true in
a year, a vague fact is useless, and fading by age loses exactly the rare gotcha a memory is
for. The real problem was the old 80-line cap, under which the LLM dropped entries without any
rule.

So: no cap in the prompt; the LLM removes only what is no longer true and adds sources to
entries that are confirmed again. dreamer then moves what exceeds 40 entries (30 for `user`)
word for word to `<topic>.archive.md`, ranked by confirmations (number of sources) and then by
the date of the newest source. That is done in code, so it is exact, testable and costs no LLM
call. The activity list is rendered from session summaries (30 days in detail, monthly to 180
days, then a count) relative to the dream's newest session, so output never changes just because
a day passed. Both live below a marker line in the topic file and are never fed back to the LLM
as knowledge.

Not done: confirmations are capped at the three sources a bullet keeps, which is enough to rank;
the archive itself never shrinks except through entries that return to the main file.

## Digests are the durable store

Claude Code deletes old transcripts. Digests in the state dir keep their session metadata, so
rebuilds still see sessions whose transcripts are gone. Each digest stores the prompt version it
was made with and is redone when `PROMPT_VERSION` is newer.

## The "user" topic is about working style only

Learnings go to `user` only when they are about how the user wants agents to work or who the user
is. Product and hobby preferences go to their project or category (an early run put shopping
preferences into `AGENTS.md`). Sessions without a project file their learnings under the
session's category, never under a "general" topic.

## Redaction: named built-in filters, each switchable

Transcripts are full of credentials, so removing them cannot depend on the user writing regexes.
`redact.rs` ships filters in three styles, following what secret scanners do: vendor token
formats with fixed prefixes (taken from gitleaks' default rules; precise, so always worth having),
keyword-based ones for generic secrets (`password=...`, auth headers; these over-match on purpose
and skip only obvious non-secrets), and checksum-confirmed numbers (cards with Luhn, IBANs with
mod 97, as Presidio does) so ids and timestamps survive. Entropy thresholds, which gitleaks and
detect-secrets use to cut noise, were left out: a weak password has low entropy and is exactly
what must go. Live verification (TruffleHog) is out of the question, it would send the secret
somewhere. Filters have names and groups so one noisy filter can be switched off without losing
the rest; email, phone and IP filters are off by default because memory is often more useful with
them. Built-in patterns are compiled ASCII-only where possible: Unicode `\w` made start-up 30
times slower.

## The LLM is a command, not an API client

`llm` reads the prompt on stdin. That keeps dreamer provider-agnostic, uses the CLI login the
user already has, and makes tests trivial (`tests/fake-llm.sh`). The default runs `claude -p`
with Sonnet, `--tools ""`, `--no-session-persistence` and `--strict-mcp-config`, in
`<state_dir>/llm`; sessions from there are never read back.

## Distribution: one Git remote per dream

Dreams exist to keep things apart, so distribution must too: one repository with all dreams would
put private memory on every work machine. `dreamer publish` replays the dream's commits onto a
separate history whose root is the dream folder (`git commit-tree`, no subtree dependency), tags
them, and pushes to `dreams.<name>.remote`. A `Dream-Commit:` trailer in each published commit
records its source, and `refs/dreamer/published/<dream>` marks the last one, so publishing is
incremental. Consumers only need `git clone` and `git pull`.

## `dreamer link` wires agents up

Agents only find a dream when their global instructions mention it. `dreamer link` writes a block
between `<!-- dreamer:<dream> begin/end -->` markers into `<claude config dir>/CLAUDE.md` (an `@`
import, always in context) and `<codex home>/AGENTS.md` (a "read this first" note; Codex has no
imports), per account so each subscription gets only the dreams meant for it. The block is
replaced in place on re-runs and removable.

For Claude Code it also adds a `SessionStart` hook to `<claude config dir>/settings.json` that
prints `topics/<project>.md` of the repository the session starts in. The index alone left reading
the topic to the agent, which skipped it. The hook is plain sh and git (no dreamer binary needed on
machines that only clone a dream), names the project like dreamer does (main checkout folder,
slugged) and is found again by its trailing `# dreamer:<dream>` comment, since JSON has no
markers. serde_json's `preserve_order` keeps the user's key order.

## MCP as a second way in, next to the files

Importing `AGENTS.md` loads the same text into every session, and an agent only reaches the
archives and other projects' topics if it decides to open the right file. `dreamer link --mcp`
serves the dream through `dreamer mcp` instead: what every task needs (how to use it, the user,
the topic table) goes into the server's instructions, which clients put in context, and the rest
comes through five read-only tools. `search` is the reason to have it: entries are matched one by
one across all topics and archives, by plain word scoring (whole words over parts, then
confirmations, then dates, archive after the topic file). No embeddings, so it stays one static
binary.

- **No SDK.** The Rust MCP SDK needs tokio; stdio MCP is JSON-RPC, one message per line, which is
  a small loop over serde_json. That keeps "Rust, no async".
- **Read-only, no write tool.** Memory comes from transcripts; a `remember` tool would be a second
  write path that the next dream overwrites. Corrections still go through the conversation.
- **Reads the folder per call, needs nothing else.** A clone of a published dream serves as well
  as `~/dreams`, and a new version or `git pull` is seen at once.
- **One server per dream** (`dreamer-<dream>`), like one block per dream.
- **Resources are the manifest's topics only.** A URI names a topic, never a path, so nothing
  outside `topics/` (and no stray file in it) can be read through the server.
- **The project comes from the server's working folder**, named like sessions are
  (`.dreamer.toml` project, else the repository, worktrees as their main checkout). Agents start
  stdio servers in the session's folder; tools take `project` for anything else.
- **Claude Code is registered through `claude mcp add`**, not by editing `.claude.json`: running
  sessions rewrite that file. The plain `~/.claude` keeps its servers in `~/.claude.json`, so the
  call runs without `CLAUDE_CONFIG_DIR` there and with it for any other account. Codex's
  `config.toml` is the user's own file and is edited with toml_edit.
- **The SessionStart hook stays** in MCP mode. Agents skipped reading the topic when nothing put it
  in context; they would skip a `project_memory` call for the same reason.
- **One mode at a time.** Linking without `--mcp` takes the registration out, so a dream is never
  imported and served at once.

## Install paths: release binaries, mise, a Homebrew formula in this repository

A tag builds static binaries in CI (musl on Linux, so one file runs on any distribution) and
attaches them to the GitHub Release with the binary at the archive root, which is what mise's
`github:` backend and similar installers expect. Homebrew uses `Formula/dreamer.rb` in this
repository (`brew tap mafigit/dreamer <url>`), which builds the tagged source: no second
repository to keep in sync and no bottles to host. The release is created by the workflow with
the repository's own token and the `gh` CLI, so no third-party release action has write access.

## Public release

Apache-2.0, SECURITY.md through GitHub private vulnerability reporting, CI on Linux and macOS
plus a build on the minimum Rust version (1.85), workflow actions pinned to commit hashes with
`permissions: {}` (checked with actionlint and zizmor), Renovate with digest pinning and a 7-day
minimum release age, `#![forbid(unsafe_code)]`. Fixtures are made up and use neutral names.
