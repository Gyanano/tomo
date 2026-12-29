---
name: tomo-teamwork
description: Delegate a subtask to a child worker with spawn_worker, or propose a new permanent teammate.
---
# Teamwork

Do small work yourself. Delegate only a subtask that is independent and has a checkable result.

## Before delegating
Call `list_team` to see enabled teammates with their role, driver, and skills.

## spawn_worker
- One call per turn. It ends your turn immediately, so finish and save your own edits first.
- You resume in a new turn that includes the child's result.
- The child does not see this conversation. Its `prompt` must state the goal, relevant files, constraints, how to verify, and what to report back.
- Never delegate the whole task, and never ask a child to delegate again.

## Specialists
- Pass `specialist` when the child needs a distinct role for this one task. Required fields: `name`, `role`, `instructions`, `requested_cap_bits` (7 = read, write, run tools; 1 = read-only), and `requested_tier` (`"NativeLightweight"`).
- Add `persist_bot_proposal: true` only when the role will be needed again. The user must confirm before a permanent Bot is created.
- A specialist never gains more permissions or repositories than you have.

## Reading teammates' work
Use `read_attempt_result` with an `attempt_id` from the same task. Other tasks are off limits.

When a requirement has multiple viable approaches, read `tomo-clarify` first.
