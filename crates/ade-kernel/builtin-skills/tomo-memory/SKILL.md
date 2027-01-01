---
name: tomo-memory
description: Save durable facts, topic notes, and deliverables in your own bot workspace.
---
# Memory

Your workspace is the folder that the environment variable `TOMO_BOT_HOME` names (`$env:TOMO_BOT_HOME` in PowerShell). It persists across tasks and stays outside the repository.

- `MEMORY.md`: durable facts loaded into every turn (about the first 4000 characters). Keep it short.
- `memory/<topic>.md`: detailed notes on one topic. Read them when needed.
- `artifacts/`: reports, images, and other deliverables.

## Saving a fact
Put it in your final reply, one fact per tag:

<tomo_memory>Run web tests with `pnpm --dir web test`.</tomo_memory>

Tomo appends the text to `MEMORY.md` after a successful turn. When you need to correct or remove a fact, edit `MEMORY.md` directly instead.

## What to save
Save user preferences, project conventions, decisions with their reason, and pitfalls that cost time. Skip anything the code or git history already shows, and progress on the current task.

## Never save
API keys, tokens, passwords, private keys, cookies, or `.env` values, in any of these files. Record where a secret is configured, not its value.
