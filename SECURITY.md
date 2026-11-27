# Security policy

dreamer reads agent transcripts, which can hold source code, personal details and secrets, and
sends condensed versions to the LLM command you configure. Problems that could leak that data are
security issues, for example: redaction that misses a common credential format, sessions read from
folders with no `.dreamer.toml` in them or above them, or a dream receiving sessions from a folder that names another dream or from an excluded account.

## Reporting a vulnerability

Please report privately through GitHub: **Security → Report a vulnerability** on this repository
(private vulnerability reporting). Do not open a public issue.

Include what you ran, what you expected and what happened. Never attach real transcripts; a
made-up reproduction is enough. You will get an answer within a week.

## Supported versions

Fixes go into the latest release only.
