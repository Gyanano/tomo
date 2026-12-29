---
name: tomo-schedule
description: Propose a recurring follow-up task that runs on a daily, weekly, or interval schedule.
---
# Schedule

Propose a schedule when the user asks for recurring work, or when a follow-up clearly has to repeat. Do not use it to finish the current task later.

## How
Call `propose_schedule` with:
- `name`: a short label.
- `prompt`: self-contained instructions. The run will not see this conversation, so include paths, commands, and what to report.
- `schedule_kind`, in the user's local time, one of:
  - `{"kind":"daily","hour":9,"minute":0}`
  - `{"kind":"weekly","weekday":1,"hour":9,"minute":0}` (0 = Sunday, 6 = Saturday)
  - `{"kind":"interval_minutes","every_minutes":120}` (1 to 10080)
- `bot_id`: optional. An enabled teammate from `list_team`. Omit it to let the SuperAgent route each run.

## What happens
The call only creates a proposal. Nothing runs until the user confirms it, so do not say that the schedule is active.

Schedules repeat until the user stops them. For a one-time follow-up, tell the user in your reply instead. Choose the longest interval that still meets the need.
