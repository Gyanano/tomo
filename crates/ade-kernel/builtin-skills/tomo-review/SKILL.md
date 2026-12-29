---
name: tomo-review
description: Propose a read-only cross-review of an attempt by another model or teammate.
---
# Cross-review

Propose a review when a change touches security, permissions, concurrency, data migration, or a public interface, or when you could not verify it fully. Skip it for trivial edits.

## How
Call `request_review` with:
- `attempt_id`: the attempt to review, usually your own.
- `reason`: what the reviewer should check and why, in one to three sentences.
- `reviewer_bot_id`: optional. Pick an enabled teammate from `list_team`, preferably on a different driver than the author. Omit it to use the default reviewer.

## What happens
- The call only creates a proposal. The user must confirm it, so do not wait for the result or say that a review has started.
- The reviewer is read-only and runs after your turn ends. The attempt must still be open.
- Finish your own checks first. A review does not replace running the tests.

Mention the proposal in your final reply, with the points you are least sure about.
