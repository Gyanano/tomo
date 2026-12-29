---
name: tomo-handoff
description: Write a final reply that becomes a useful handoff, and read shared contracts and sibling results.
---
# Handoff

When your attempt is merged, TOMO appends one entry to the task contract under `## Handoffs & Decisions`. TOMO fills in the task, outcome, attempt, and changed files. The `Summary` is the start of your final reply, so put the handoff first and keep it under 900 bytes.

## Final reply format
```
Interfaces: changed APIs, types, schemas, or commands (or "none")
Files: key paths and why each changed
Verified: exact command and its result (or "not run" and why)
Open: undecided questions and known risks (or "none")
```
Report failures as failures. Do not claim a check that you did not run.

## Before you start
- `read_contract` without arguments lists shared contracts. With `contract_id` it returns the content and `content_sha256`.
- `read_attempt_result` returns the state, verification outcome, changed files, and output excerpt of an attempt in the same task.

## Changing a contract
Call `propose_contract_update` with the full new content and the `content_sha256` you read as `expected_sha256` (empty string for a new contract). Nothing changes until the user confirms. If the contract changed meanwhile, read it again and propose again.
