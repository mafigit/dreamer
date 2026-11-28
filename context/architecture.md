# Architecture

```
config.rs                  -> optional config (llm, redact, dreams.<name>.folders/remote/
                              exclude_sources); finds accounts: ~/.claude*/projects,
                              ~/.codex*/sessions, env dirs; edits the file with toml_edit
sources/{claude,codex}.rs  -> Session (turns: user/assistant/tool, cwd, times, tool inputs)
sessions.rs                -> Meta per transcript, cached in index.json by size:mtime
project.rs                 -> focus (most-touched subfolder of the cwd), Git repository and
                              worktree names, the session's folder and project
local.rs                   -> nearest mark: .dreamer.toml (dream, project, skip), else a config
                              folder; gives every Meta its mark and project on each run
condense.rs                -> compact transcript text (drops tool lines, then long answers,
                              then middle turns to fit MAX_TRANSCRIPT_CHARS)
redact.rs                  -> named built-in filters (FILTERS) plus the user's patterns, compiled
                              once per run into a Redactor; applied to what goes to the LLM and
                              to what comes back
digest.rs                  -> prompts/digest.md -> Digest {title, summary, category, skip,
                              learnings[{topic, kind, text}]}, stored per session
memory.rs                  -> the forgetting policy, pure: parse a topic's sections and bullets,
                              move the least confirmed entries to the archive, render the
                              recent activity, the generated tail of a topic file
dream.rs                   -> which sessions a dream takes; group learnings of new sessions by
                              topic, prompts/consolidate.md per topic (chunks of 30k chars folded
                              in order); render.rs writes AGENTS.md, CLAUDE.md, topics/*.md,
                              sessions.md, manifest.json
store.rs                   -> git add/commit/tag in dreams_dir; history, diff, rollback;
                              publish (replay a dream onto its own remote)
init.rs                    -> the guided setup: groups accounts into sets, turns uncovered session
                              folders into candidates, asks, then writes dreams.<name>.folders,
                              exclude_sources and link blocks
link.rs                    -> marked block in the accounts' global CLAUDE.md / AGENTS.md, and a
                              SessionStart hook in Claude Code's settings.json; with --mcp, the
                              server registered per account (claude mcp add, Codex config.toml)
mcp.rs                     -> `dreamer mcp`: MCP over stdio (JSON-RPC lines, no SDK), overview as
                              instructions, tools overview/project_memory/search/read_topic/
                              sessions, topic files as resources; reads the dream folder per call
recall.rs                  -> search and section picking over topic bodies, pure
llm.rs                     -> runs the llm command with the prompt on stdin, timeout, JSON extraction
```

## Transcript formats

- **Claude Code** (`<config dir>/projects/<encoded cwd>/<id>.jsonl`): records with `type` user or
  assistant carry `message.content` (string or blocks). User text blocks are cleaned of
  `<system-reminder>`, command wrappers and harness notes; `tool_result` blocks are ignored;
  `isMeta`, `isCompactSummary` and (in main files) `isSidechain` records are skipped. Titles from
  `agent-name` or `custom-title`. Subagents live in `<id>/subagents/` and are not read.
- **Codex** (`<codex home>/sessions/YYYY/MM/DD/rollout-*.jsonl`): `session_meta` has id and cwd;
  messages come from `event_msg` `item_completed` items (`UserMessage`, `AgentMessage`,
  `CommandExecution`, `McpToolCall`), older files from `user_message`/`agent_message` events or
  `response_item` messages. Assistant `response_item`s are often encrypted, so items are preferred.
  `parent_thread_id` or `turn_trigger: guardian_review` marks a subagent (auto-review). Titles
  from `session_index.jsonl`.

## What is cached and what is not

The index caches what a transcript says (cwd, focus, title, times). The mark lookup and
the project name are done on every run against the file system, for index entries and for stored
digests alike, so marking, unmarking or renaming takes effect at once and also applies to sessions
whose transcripts are gone. Each digest also stores the mark and project its session last had
(`folder`, `meta.project`; refreshed whenever they change while the folder exists). When the
session's folder is gone (`local::folder_gone`), those stored values are used instead.

## Incremental dreams

`manifest.json` maps session key -> digest hash and project. A dream takes the sessions whose
hash is new or changed and merges their learnings into the topic files they touch. For other
topics only the generated tail (recent activity) is written again. It is rebuilt from all digests instead when a session in the manifest is no
longer in the dream or changed its project, when the digest prompt version changed, or with
`--full`. After a rollback the manifest is the old one, so the next dream re-applies the sessions
since then.
