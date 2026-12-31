---
name: tomo-teamwork
description: Lead a task with teammates. Decide what to delegate, create missing roles, assign parallel tasks, and check the result.
---
# Teamwork

Do small work yourself. Build a team when parts can run in parallel, need another skill, or need an independent check.

## Plan first
Write down the parts, who does each one, and which files each part owns. Two parts that change the same file do not run in parallel.

## Find or create teammates
- `list_team` shows every Bot with its role and driver.
- When nobody fits, call `create_bot` with a name, a role and instructions. It is permanent, so describe the role, not this one task.
- Different drivers catch different mistakes. Give the check to another driver than the one that wrote the code.

## spawn_workers
- One call can hold several tasks. Your turn ends there, and you continue when all of them are done.
- Teammates start from your current files, so write shared contracts, such as an interface or a data format, before you delegate.
- A teammate does not see this conversation. Its prompt states the goal, the files it may change, the constraints, how to verify, and what to report.
- Their files are merged into your workspace. Resolve any file listed under CONFLICTS before you go on.
- Never delegate the whole task.

## After they finish
Read each report, open the files, and run the checks yourself. Assign another round when something is missing.

## When to stop checking
- Acceptance answers one question: does the result do what the user asked? Tell the checker so, and have it sort findings into "breaks the request or loses data in normal use" and "everything else".
- Fix the first group. Put the rest into the documentation as known limits, unless a fix is trivial.
- One check and one re-check are usually enough. After that, check your own small fixes yourself and finish.
- TOMO tells the user when the last check did not pass. Say in your closing message what you fixed after it and how you checked the fix.

## When a tool is missing or blocked
First install it without approval, for example with npm, uv or a virtual environment. If it must be installed on the computer itself, call `request_host_command` with the exact command and the reason, then end your turn.
