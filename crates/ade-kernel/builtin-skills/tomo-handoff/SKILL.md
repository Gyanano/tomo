---
name: tomo-handoff
description: Write the closing message of a task, and read shared contracts and sibling results.
---
# Handoff

Your closing message appears in the user's chat as the result of the task. TOMO also stores its start as the summary for later tasks.

## Closing message
Write in the user's language, for someone who did not watch you work:
1. What is done and how to use or see it.
2. What you checked, and what you did not check.
3. What is still open or needs the user, if anything.

Keep it short. Leave out file lists, interface lists and step logs unless the user needs them. Report failures as failures, and never claim a check that you did not run.

If your result goes to a lead instead, add the changed files, new interfaces, and the exact commands you ran.

## Before you start
- `read_contract` without arguments lists shared contracts. With `contract_id` it returns the content and `content_sha256`.
- `read_attempt_result` returns the state, changed files, and output excerpt of an attempt in the same task.

## Changing a contract
Call `propose_contract_update` with the full new content and the `content_sha256` you read as `expected_sha256` (empty string for a new contract). Nothing changes until the user confirms. If the contract changed meanwhile, read it again and propose again.
