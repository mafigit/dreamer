# How dreamer works

```
 agent sessions          only marked folders         one LLM call per      merged per dream       git commit + tag,
 (Claude Code, Codex) -> are read                 -> session: a digest  -> and topic           -> publish, link
```

## 0. Guided setup

`dreamer init` does steps 1 to 4 and 9 below for you and only writes after you confirm:

- **Accounts.** It lists what it found, with the login of each Claude Code account. The login
  decides what belongs together: folders signed in to the same account are one set, folders
  with different logins are different sets, whatever they are called. Accounts without a login
  (Codex, API keys) go by name: `codex-work` joins `claude-work`, plain `codex` joins plain
  `claude`. Each set gets one dream, named after the folder (`~/.claude-private` gives
  `private`). The plain `~/.claude` has no such name, so with several sets its dream is named
  after the login's domain (`sam@acme-corp.com` gives `acme-corp`, a mail provider gives
  `personal`). dreamer does not guess which account is for work: change any name when asked.
- **Folders.** It takes the folders of all sessions that no mark covers yet (a worktree counts
  as its repository, so marking that covers all its worktrees), suggests the parent when several folders share one (one mark for `~/src` instead of ten), and
  proposes the dream of the account that was used there most. Answer with Enter, another dream
  name, `n` to leave the folder unread, or `each` to decide per folder. Your home folder and
  `/tmp` are offered but never suggested, because a mark there covers too much. The marks go
  into the config as `dreams.<name>.folders`; init writes no `.dreamer.toml`.
- **Keeping sets apart.** With several sets it offers to write `exclude_sources`, so `work` never
  takes sessions of your personal accounts and the other way round.
- **Agents.** It offers to add the `dreamer link` block to the instructions of the accounts that
  belong to each dream.

Run it again any time: folders that are already marked are left alone.

## 1. Which sessions are read

A session is read when its folder, or any folder above it, is marked. A folder is marked by
`dreams.<name>.folders` in the config or by a `.dreamer.toml` in it. The nearest mark wins, and in
the same folder the file wins over the config; marks are not merged. Everything else is never
digested and never sent to the LLM. `dreamer scan --all` lists those sessions as `(unmarked)`.

A session's folder is the agent's working directory. One exception: a session started outside a
Git repository whose tools mostly worked in one subfolder counts as that subfolder. So an agent
started in `~/src` that worked in `~/src/app` uses the mark of `~/src/app` if there is one, and
that of `~/src` otherwise.

**Worktrees.** A linked Git worktree with no mark on it or above it uses the mark of its main
checkout, so worktrees that an agent tool keeps in a folder of its own are covered too. All worktrees of a repository are one project.

**Parallel sessions.** Each session is a transcript of its own, so any number can run in one
repository at the same time. A session written to in the last `settle_minutes` is still running
and waits for the next run.

**Removed folders.** dreamer looks the mark up again on every run, so changes take effect at once.
It also remembers, with each session's digest, the mark and project the session last had. When the
folder is gone (a worktree removed after merging, a deleted scratch folder), that is what counts,
so what was learned there stays in its dream.

Also left out: dreamer's own LLM runs, sessions without a user message, and subagent sessions.

## 2. Which dream a session goes into

The mark says so. In the config (`dreamer mark work` writes it):

```toml
[dreams.work]
folders = ["~/src", "~/jobs"]   # a folder listed under two dreams goes into both
```

Or in a `.dreamer.toml` in the folder, which can also say more:

```toml
dream = "work"                 # one dream
dream = ["work", "everything"] # or several
project = "shop"               # see below
skip = true                    # leave the folder out
```

A file without a `dream` line sends its sessions to the dream named `default`. A dream exists as
soon as a mark names it; names use letters, digits, `-` and `_`.

The only other thing that decides membership is `exclude_sources` in the config: a dream never
takes sessions of the accounts listed there.

There are no rules, keywords or guesses. To change where a folder's sessions go, change its mark.

## 3. Project names

Learnings are filed per project. The project of a session is, in this order:

1. `project` in its `.dreamer.toml`;
2. the name of the Git repository it ran in (a linked worktree has the name of its main
   repository, so all worktrees are one project);
3. outside a repository: the first folder below the marked one;
4. otherwise none, and its learnings go under a category (`software`, `household`, `health`, ...).

## 4. Accounts

Each agent account keeps its transcripts in its own config folder. dreamer finds every
`~/.claude*` folder with `projects/` and every `~/.codex*` folder with `sessions/`, plus
`$CLAUDE_CONFIG_DIR` and `$CODEX_HOME`, and names each after its folder: `~/.claude-work` is
`claude-work`. Other locations go under `[sources]` in the config. `dreamer sources` lists them
with their session counts and, for Claude Code, the login.

## 5. Digests

For each new or changed session dreamer condenses the transcript (messages and one line per tool
call), removes secrets, and asks the LLM for a digest: title, summary, category, and learnings.
Each learning has a topic (`user`, a project or a category), a kind (preference, decision, fact,
procedure, gotcha, open thread) and one or two sentences. Trivial sessions are skipped.

Digests are cached in `state_dir` and outlive the transcripts, so knowledge survives Claude
Code's transcript cleanup. The LLM is the `llm` command: prompt on stdin, answer on stdout.

## 6. What is removed

Before a transcript goes to the LLM, and again before anything is written to a dream, text runs
through the filters that `dreamer filters` lists. A match becomes `[REDACTED]`; what is around it
stays (`password=[REDACTED]`).

- **Service tokens** are found by their documented format (`ghp_...`, `sk-ant-...`, `AKIA...`),
  so they rarely hit anything else.
- **Generic secrets**: JWTs, `Authorization` headers, passwords in URLs and `curl -u`, and values
  assigned to names like `password`, `secret`, `token` or `api_key`. Values that are clearly not
  secrets are kept: placeholders, type names, variable references such as `${TOKEN}` or
  `os.environ[...]`, function calls. This one errs on the side of removing too much; it also
  takes the names of Kubernetes secrets, for example.
- **Card numbers and IBANs** only when their checksum is valid, so timestamps and ids stay.
- **Off by default**: `email`, `phone`, `ip-address`.

```toml
[redact]
off = ["assignment"]         # a filter name, a group ("secrets", "personal") or "all"
on = ["email"]
patterns = ['\bCUST-\d{6}\b'] # your own; the whole match is removed
```

`echo "some text" | dreamer filters --test` prints the text as the LLM would get it.

## 7. What is kept, what is archived, what fades

![How dreamer remembers](memory.png)

Two kinds of content are treated differently.

**Knowledge** (preferences, decisions, facts, procedures, gotchas) does not get vaguer with age.
A blurred fact helps nobody, and the gotcha you hit once a year is exactly the one worth keeping.
The LLM is told to remove an entry only when a newer one shows it is no longer true, and to add a
session to an existing entry when it says the same thing again. So the sources at the end of an
entry show how often it was confirmed.

A topic file keeps 40 entries (30 for `user`, which every agent loads). When there are more,
dreamer itself, not the LLM, moves the surplus word for word into `topics/<topic>.archive.md`:
first the entries with the fewest sources, among those the ones whose newest source is oldest.
The topic file says how many are there. An entry that a later session confirms again is back
in the topic file and leaves the archive.

**Activity** (what was done) does fade. Each topic file ends with a list made from the session
summaries: every session of the last 30 days, then one line per month up to half a year, then
only a count. "Today" is the date of the dream's newest session, not the clock, so the list
changes when there is news and not because time passed.

Nothing is deleted by any of this: digests keep every learning, and every version of a dream is
in Git.

## 8. Dreams and versions

`dreamer dream` then merges the learnings of new sessions into each topic's file (newer wins,
duplicates merged, finished open threads dropped), writes `AGENTS.md`, `CLAUDE.md`, `sessions.md`
and `manifest.json`, commits the dream's folder and tags it `<dream>/<time>`.

Runs only add. A dream is rebuilt from all its digests when you pass `--full`, when it lost a
session (a folder was skipped, unmarked or moved to another dream; an account was excluded) or
when a project was renamed. A dream left without sessions is emptied as a new version. If a topic
fails, nothing is written.

```sh
dreamer history work        # versions
dreamer diff work           # what the last version changed
dreamer rollback work ~1    # restore the version before, as a new version
```

A rollback also restores the dream's state, so the next run applies the sessions since then again.

## 9. Getting the memory to agents

`dreamer link work` adds a marked block to each account's global instructions:
`<claude dir>/CLAUDE.md` imports the dream's `AGENTS.md` (in context in every session), and
`<codex home>/AGENTS.md` tells Codex to read it first. For Claude Code it also adds a
`SessionStart` hook to `<claude dir>/settings.json` that loads the topic file of the repository a
session starts in, so project memory is in context without the agent having to read it. `--source` limits it to one account,
`--file` targets another agent's instructions file, `--remove` takes the block out. Link private
memory only into accounts that should see it.

**Or through MCP.** `dreamer link work --mcp` serves the dream through `dreamer mcp` instead of
importing its files. The block then only names the server; the server's instructions carry what
`AGENTS.md` would (how to use it, about the user, the topic table), and five read-only tools
give the rest on demand:

| Tool | What it returns |
|---|---|
| `overview` | The same as the instructions, for clients that do not show them |
| `project_memory` | The topic of the current folder's project (or a named one), whole or some sections |
| `search` | The entries matching some words, across all topics and their archives, best first |
| `read_topic` | One topic or its archive, whole or some sections |
| `sessions` | A cited session (`claude:a1b2c3d4`): summary, topics citing it, transcript; or a list |

The gain over files is mostly `search`: the archive and other projects' knowledge are reachable
without the agent knowing which file to open. Topic files are also MCP resources
(`dreamer://<dream>/topics/<topic>.md`). The server reads the dream folder on every call, so a new
version is seen at once; it needs no config, state or LLM, so it also serves a clone. Claude Code
gets the server through `claude mcp add --scope user` (so `claude` must be on the PATH; otherwise
dreamer prints the command), Codex as `[mcp_servers.dreamer-<dream>]` in its `config.toml`. The
`SessionStart` hook stays. Running `dreamer link work` without `--mcp` goes back to the import and
takes the server out again.

For other machines, set `dreams.<name>.remote`: every version is pushed there with the dream's
folder as the repository root, one commit and tag per version. Clone it, pull regularly, and run
`dreamer link <folder>` once.
