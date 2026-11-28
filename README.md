<p align="center"><img src="assets/icon.png" alt="dreamer icon: a crescent moon with sparkles above lines of text" width="128"></p>

# dreamer

Reads the transcripts of your coding agents (Claude Code, Codex), distills what they learned, and
writes it as versioned Markdown memory that any agent can read. It works like Claude Code's
memory, but for every provider and for all sessions at once.

You decide per folder what goes where: each marked folder belongs to a memory (a "dream"), and so
do the sessions started in it or below it. The marks live in the config (`dreamer mark work`
writes them). Sessions from unmarked folders are never read and never sent to the LLM.

**Why "dreamer"?** While you dream, you work through what you experienced during the day: most
of it fades, and what matters is kept. dreamer does that for your agents. Their sessions are the
day; a run of `dreamer dream` is the night that goes through them, keeps what is worth knowing,
and files it where it will be found again.

Status: early (0.x). The file formats may still change.

## Install

With [Homebrew](https://brew.sh) on macOS or Linux (builds from source, a few seconds):

```sh
brew tap mafigit/dreamer https://github.com/mafigit/dreamer
brew trust mafigit/dreamer        # Homebrew 4.6 and newer ask this for taps that are not official
brew install dreamer
```

With [mise](https://mise.jdx.dev) (downloads the binary for your platform):

```sh
mise use -g github:mafigit/dreamer
```

Or download an archive from the [releases](https://github.com/mafigit/dreamer/releases) (Linux
and macOS, x86_64 and arm64), or build from source with Rust 1.85 or newer:

```sh
cargo install --git https://github.com/mafigit/dreamer --tag v0.4.0
```

dreamer needs `git` and an LLM CLI that reads a prompt on stdin; the default is
[Claude Code](https://docs.claude.com/en/docs/claude-code)'s `claude -p`.

## Quick start

```sh
dreamer init                                   # guided setup, see below
dreamer dream                                  # digest new sessions, write ~/dreams/<dream>/
```

`dreamer init` asks a few questions and suggests the answers. It lists the agent accounts it
found, shows the folders your agents worked in, and proposes a dream for each. With several
accounts (say `~/.claude` and `~/.claude-private`) it tells them apart by their login, proposes
one dream for each, assigns folders by the account that was used there, and offers to keep them
apart.
Nothing is written before you confirm the plan. `dreamer init --yes` takes every suggestion.

Or do the same by hand:

```sh
cd ~/src/client-app && dreamer mark work       # sessions from here go into the dream "work"
cd ~/src/dotfiles   && dreamer mark private
dreamer link work                              # tell Claude Code and Codex to read it
```

Rather have agents ask for memory than load it? `dreamer link work --mcp` registers an MCP
server instead (`dreamer mcp`, read-only): the essentials arrive as its instructions, and tools
search all topics and their archives, read a project's memory and look up cited sessions. See
[the guide](docs/guide.md#9-getting-the-memory-to-agents).

Run `dreamer dream` again whenever you like (cron, a systemd timer); runs with nothing new do
nothing.

## Marking folders

`dreamer mark` adds the folder to the config:

```toml
[dreams.work]
folders = ["~/src/client-app", "~/jobs"]
```

For anything else, put a `.dreamer.toml` in the folder (`dreamer mark --skip`, `--project`, or
`--file` to write one you can commit):

```toml
dream = "work"           # or several: ["work", "everything"]. Without it: the dream "default"
project = "client-app"   # optional: project name, instead of the repository's name
skip = true              # optional: never read sessions from here (e.g. under an NDA)
```

- A mark covers its folder and every folder below it; the nearest mark wins, and in the same
  folder a `.dreamer.toml` wins over the config. `~/src` in the config covers all your
  repositories; one of them can still have its own mark or `skip`.
- If you start an agent above your repositories (say in `~/src`) and it works in `~/src/app`,
  the session counts as `~/src/app`.
- A repository's mark also covers its worktrees, also ones an agent tool keeps in a folder of its
  own. A committed `.dreamer.toml` holds on every machine.
- Any number of sessions can run in one repository at once; each is read on its own. Sessions
  still being written to wait for the next run.
- When a folder is removed (a merged worktree, a deleted scratch folder), its sessions keep the
  dream and project they last had there. Nothing learned in a worktree is lost with it.
- `dreamer mark` without arguments shows which mark applies in the current folder.

## What a dream looks like

```
~/dreams/                         git repo, one commit + tag <dream>/<YYYYMMDD-HHMMSS> per version
  work/
    AGENTS.md                     entry point: how to use it, "About the user", topic table
    CLAUDE.md                     @AGENTS.md, for Claude Code
    topics/user.md                how you want agents to work (also inlined in AGENTS.md)
    topics/<project>.md           one per project: Summary, Preferences, Decisions, Facts,
    topics/<category>.md          Procedures, Gotchas, Open threads; every bullet cites its sessions;
                                  at the end the recent activity
    topics/<name>.archive.md      entries that no longer fit, word for word
    sessions.md                   every session: date, ref, project, summary, transcript path
    manifest.json                 state for the next run
```

**What fades and what does not.** Knowledge stays sharp however old it is: a fact is either in
the topic file in full or, when a topic has more than 40 entries, in its archive in full. What
goes to the archive first are the entries that the fewest sessions confirmed, and of those the
oldest. Only the record of what was done fades: sessions of the last month are listed one by
one, earlier ones per month, and after half a year they are only counted.

![How dreamer remembers: knowledge is merged into a topic file that keeps 40 entries, the rest moves word for word to an archive; the record of what was done fades from every session to one line per month to a count](docs/memory.png)

Projects are named after the Git repository a session ran in. Every bullet ends with its sources,
like `[claude:a1b2c3d4 2026-01-15]`, so an agent can judge how fresh it is.

## Commands

```sh
dreamer init                      # guided setup (--yes takes every suggestion)
dreamer mark work                 # mark the current folder (--dir; --project, --skip, --file write a .dreamer.toml)
dreamer scan                      # sessions that will be read, with dream and project
dreamer scan --all                # also the ones in unmarked folders
dreamer dream                     # update all dreams; or: dreamer dream work
dreamer dream --dry-run           # what would change, no LLM calls
dreamer dream work --full         # rebuild from all digests
dreamer history work              # versions
dreamer diff work                 # what the last version changed (or: diff work ~2, diff work <tag>)
dreamer rollback work ~1          # restore the version before, as a new version
dreamer link work                 # point agents at a dream (--source, --file, --remove)
dreamer link work --mcp           # or serve it to them through MCP instead of importing files
dreamer mcp work                  # the MCP server itself (stdio); agents start it
dreamer publish                   # push dreams to their Git remotes
dreamer sources                   # the accounts dreamer found
dreamer filters                   # what is removed before anything reaches the LLM
```

## Optional config

`~/.config/dreamer/config.toml` is optional. All keys, with their defaults, are in
[config.example.toml](config.example.toml):

```toml
llm = ["codex", "exec", "--skip-git-repo-check", "-"]   # another LLM command

[redact]
off = ["jwt"]                                           # switch a built-in filter off
on = ["email", "phone"]                                 # switch an optional one on
patterns = ['\bCUST-\d{6}\b']                           # your own

[dreams.work]
remote = "ssh://git@git.example.org/me/dreams-work.git" # push this dream here after every run

[dreams.private]
exclude_sources = ["claude-work"]                       # never take sessions of this account
```

**Several subscriptions on one machine.** Accounts are found automatically: every `~/.claude*`
folder with `projects/` and every `~/.codex*` folder with `sessions/`, named after the folder
(`~/.claude-work` is `claude-work`). `dreamer sources` lists them; `exclude_sources` keeps one
out of a dream.

**Other machines.** Give a dream a `remote` and every version is pushed there, with the dream
folder as the repository root (one repository per dream, so a work machine never gets private
memory). There, dreamer is only needed for `link`:

```sh
git clone ssh://git@git.example.org/me/dreams-work.git ~/.dreams/work
git -C ~/.dreams/work pull -q --ff-only        # e.g. hourly from cron
dreamer link ~/.dreams/work                    # or: dreamer link ~/.dreams/work --mcp
```

## Privacy

- Unmarked folders and folders with `skip` are never read.
- Secrets are removed before a transcript goes to the LLM and before anything is written. Built-in
  filters cover the tokens of about 50 services (GitHub, AWS, OpenAI, Anthropic, Slack, Stripe,
  ...), private keys, JWTs, auth headers, passwords in URLs and in `password=...` assignments,
  and card numbers and IBANs with a valid checksum. Filters for email addresses, phone numbers
  and IP addresses are off until you switch them on. `dreamer filters` lists them all;
  `echo "text" | dreamer filters --test` shows what the LLM would get. Every filter can be
  switched off under `[redact]`, and you can add your own patterns.
- Transcripts go to the `llm` command and nowhere else. With the default, that is your Claude
  account.

More detail on each step: [docs/guide.md](docs/guide.md).

## Contributing

```sh
cargo test        # unit tests + end-to-end tests with a fake LLM (tests/fake-llm.sh)
cargo clippy --all-targets -- -D warnings && cargo fmt --check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). Design and decisions: [context/](context/README.md).
Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## License

Apache License 2.0, see [LICENSE](LICENSE).
