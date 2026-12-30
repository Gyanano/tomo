#!/usr/bin/env bash
# Checks TOMO runs before it merges a task of this repository. It works inside the TOMO sandbox:
# tests that start a sandbox or bind to the host themselves cannot run there and are skipped.
# `cargo test --workspace --all-features` in a normal shell runs all of them.
set -euo pipefail
cd "$(dirname "$0")/.."

[ -d web/node_modules ] || pnpm --dir web install --frozen-lockfile
pnpm --dir web run lint:shadcn
pnpm --dir web run lint:i18n
pnpm --dir web run typecheck
pnpm --dir web run build

SKIPS=(
  arbiter_tasks_views_and_verify_merge_keep_target_repo_clean
  baseline_rerun_does_not_mask_distinct_candidate_regression_as_flaky
  baseline_rerun_on_failure_classifies_preexisting_failure_as_flaky
  chat_attachment_filename_validation_and_excerpt_truncation
  custom_avatar_upload_enforces_auth_magic_bytes_size_and_roundtrips
  f04_protected_path_code_candidate_raises_manifest_approval_and_merges_after_approve
  failed_verify_leaves_no_zombie_and_allows_abort_followup_and_gc
  github_connector_enforces_stdin_only_auth_and_idempotent_writeback
  human_verify_recipe_is_validated_and_never_weakens_the_frozen_gate
  infra_verify_failure_keeps_unchanged_candidate_adoptable
  live_claude_shim_captures_session_writes_file_and_resumes
  live_codex_shim_nesting_flag_and_session_capture
  macos_seatbelt_enforces_all_5_isolation_boundaries
  macos_seatbelt_read_only_cwd_physically_blocks_writes
  memory_of_tainted_attempts_is_not_laundered
  parallel_drivers_and_dag_auto_dispatch
  phase1_five_ticket_end_to_end_closed_loop_and_live_trace_validation
  phase2_six_work_item_parallel_collab_and_live_trace_validation
  r24_specialist_tier_reaches_the_real_child_process
  readonly_websocket_streams_monotonic_cursor_deltas
  reserved_wall_clock_ends_the_process_and_unreported_tokens_cost_the_reservation
  round2_regression_protected_approval_binding_restart_recovery_and_git_config_guard
  run_preflight_gate_fetches_attempt_branch_and_reports_pass_and_heal
  seatbelt_keeps_git_metadata_and_bot_homes_read_only
  state_dir_denied_read_and_write_in_seatbelt
  superagent_auto_binds_node_test_recipe_and_kanban_tracks_waiting_human
)
args=()
for name in "${SKIPS[@]}"; do args+=(--skip "$name"); done
cargo test --workspace --all-features -- "${args[@]}"
