export type DriverStopState = "Running" | "ConfirmedStopped" | "Unknown";

export interface AttemptEvent {
  seq: number;
  ts_ms: number;
  kind: string;
  title: string;
  detail: string;
}

export type BotAvatarId =
  | "avatar-arch"
  | "avatar-codex"
  | "avatar-ui"
  | "avatar-ops"
  | "avatar-sec"
  | "avatar-mock"
  | "octopus-coral"
  | "jelly-violet"
  | "otter-sky"
  | "fox-amber"
  | "owl-emerald"
  | `custom:${string}`
  | `kit:${string}`;

export interface BotProfile {
  id: string;
  name: string;
  role: string;
  avatar: BotAvatarId;
  driver: DriverChoice;
  sandbox_tier: SandboxChoice;
  persona_prompt: string;
  enabled: boolean;
  builtin?: boolean;
  default_repo_path?: string | null;
  allowed_repo_paths?: string[];
  skills?: string[];
  model_override?: string;
  reasoning_effort?: "" | ReasoningEffort;
  soft_context_budget?: number | null;
  /** Built-in skills switched off for this Bot. Empty or missing means all are on. */
  disabled_builtin_skills?: string[];
}

export interface AttemptMeta {
  attempt_id: number;
  work_item_id: number;
  title: string;
  prompt: string;
  driver: string;
  sandbox_tier: string;
  workspace_id: number | null;
  workspace_path: string | null;
  session_id: string | null;
  turns_used: number;
  started_at_ms: number;
  updated_at_ms?: number | null;
  elapsed_ms: number;
  state_revision?: number | null;
  verify_program: string | null;
  verify_args: string[];
  bot_id?: string | null;
  bot_name?: string | null;
  bot_role?: string | null;
  bot_avatar?: BotAvatarId | null;
  reviewer_bot_id?: string | null;
  /** Lead that assigned this attempt. Absent for the lead itself. */
  parent_attempt_id?: number | null;
}

/** Wire form of the kernel's `WaitReason`: a name, or a name with the interruption it refers to. */
export type WaitReason = string | { Interrupted: number };

/** Why and in which condition an attempt was interrupted. */
export interface InterruptionFact {
  interruption_id: number;
  attempt_id: number;
  attempt_epoch: number;
  turn_id: number;
  observed: {
    exit_status: number | null;
    normalized_reason: string;
    retry_after_ms: number | null;
  };
  effects: {
    intent: number[];
    dispatching: number[];
    unknown: number[];
    committed: number[];
  };
  workspace: {
    workspace_id: number;
    generation: number;
    snapshot_ref: string;
    dirty: boolean;
  };
  session_ref: { harness: string; session_id: string } | null;
  budget_left: {
    turns: number;
    tokens: number;
    active_wall_ms: number;
    spawns: number;
    teammate_calls: number;
  };
  resume_count: number;
  not_before_ms: number;
}

export interface AttentionPayload {
  dedupe_key: string;
  reason: WaitReason;
  blocking: boolean;
  work_item_id?: number;
  attempt_id?: number;
  request_id?: number;
  summary: string;
  manifest_digest_hex?: string;
  protected_paths: string[];
}

export interface InboxItem {
  attention: AttentionPayload;
  resolved: boolean;
}

export interface WorkItemDiffView {
  work_item_id: number;
  title: string;
  state: string;
  trust: string;
  winner_attempt_id?: number;
}

export interface AttemptDiffView {
  attempt_id: number;
  work_item_id?: number;
  state: string;
  verify_outcome: string;
  pending_manifest?: unknown;
  pending_protected_paths: string[];
  base_oid?: string;
  candidate_oid?: string;
  changed_paths: string[];
  protected_paths: string[];
  diff_summary?: string;
}

export interface KanbanCard {
  work_item_id: number;
  title: string;
  trust: string;
  winner_attempt_id?: number;
}

export interface DagAttemptRef {
  attempt_id: number;
  parent_attempt_id?: number;
  state: string;
}

export interface DagNode {
  work_item_id: number;
  title: string;
  state: string;
  dependencies: number[];
  attempts: DagAttemptRef[];
}

export interface TimelineTransition {
  seq_id: number;
  timestamp_ms?: number;
  from: string;
  to: string;
  reason?: WaitReason | null;
}

export interface VerifyRecipePreset {
  id: string;
  label: string;
  program: string;
  args: string[];
}

export interface AttemptHandoffMeta {
  preflight?: string | null;
  heal_round: number;
  heal_max: number;
  review?: string | null;
  merged: boolean;
  reviewer_bot_name?: string | null;
  /** Why the result waits for the user: `checks`, `conflict` or `merge`. */
  blocked_by?: string | null;
  /** Teammate whose check did not pass, when nobody checked the result again after it. */
  failed_check_by?: string | null;
}

export type PermissionPresetId =
  | "ask"
  | "accept_edits"
  | "approve_for_me"
  | "full_access";

export interface PresetsResponse {
  global_default: PermissionPresetId;
  session_preset?: PermissionPresetId | null;
  effective_preset?: PermissionPresetId;
  policy_ceiling: {
    auto_continue: boolean;
    auto_complete_noncode: boolean;
    auto_merge: AutoMergeMode;
  };
  extra_writable_dirs: string[];
  integration_branch: string;
}

export interface UntrustedMemoryFile {
  rel_path: string;
  bytes: number;
  preview: string;
  missing_provenance: boolean;
  entry_count: number;
}

export interface IntegrationSyncStatus {
  integration_branch: string;
  main_branch: string;
  ahead_count: number;
  integration_oid: string;
  main_oid: string;
  summary_titles: string[];
  auto_merge_active: boolean;
}

export interface ViewsSnapshot {
  cursor: number;
  repo_path: string;
  repo_instance_id?: string;
  mount_generation?: number;
  default_target_ref: string;
  state_dir: string;
  workspaces_dir: string;
  installed_clis: string[];
  ready_api_providers?: string[];
  attempt_workspaces: Record<string, number>;
  attempt_revisions?: Record<string, number>;
  attempt_drivers: Record<string, DriverStopState>;
  attempt_logs: Record<string, string[]>;
  attempt_events?: Record<string, AttemptEvent[]>;
  attempt_meta?: Record<string, AttemptMeta>;
  attempt_handoffs?: Record<string, AttemptHandoffMeta>;
  active_reviews?: number[];
  verify_presets?: VerifyRecipePreset[];
  hidden_work_items?: number[];
  /** Open interruption of each interrupted attempt, keyed by attempt ID. */
  interruptions?: Record<string, InterruptionFact>;
  /** What the cards say about the results, by work item. */
  results?: Record<string, ResultMark>;
  inbox: {
    items: Record<string, InboxItem>;
  };
  diffs: {
    work_items: Record<string, WorkItemDiffView>;
    attempts: Record<string, AttemptDiffView>;
  };
  kanban: {
    columns: Record<string, KanbanCard[]>;
  };
  dag: {
    nodes: Record<string, DagNode>;
  };
  timeline: {
    lanes: Record<string, TimelineTransition[]>;
  };
}

export interface LiveDiffResponse {
  attempt_id: number;
  dirty: boolean;
  files: string[];
  diff: string;
}

export interface VerifyRecipeBody {
  program: string;
  args: string[];
}

export interface CreateTaskBody {
  title: string;
  prompt: string;
  driver?: string;
  drivers?: string[];
  bot_ids?: string[];
  best_of_n: number;
  sandbox_tier: string;
  depends_on?: number[];
  verify_recipe?: VerifyRecipeBody | null;
  external_source?: string;
}

export interface CreateTaskResponse {
  ok: boolean;
  status?: "running" | "blocked";
  work_item_id: number;
  attempt_ids: number[];
  target_ref: string;
  sandbox_tier: string;
}

export interface FollowUpResponse {
  ok: boolean;
  work_item_id?: number;
  attempt_id: number;
  turn_id: number | string;
  driver: string;
  reopened?: boolean;
  /** The Bot is busy; it gets the message with its next turn. */
  queued?: boolean;
}

export interface ReviewResponse {
  ok: boolean;
  attempt_id: number;
  reviewer_driver: string;
}

export interface VerifyMergeResponse {
  ok: boolean;
  attempt_id: number;
  outcome: string;
  backup_ref: string | null;
  detail?: string;
}

export type ApprovalTier = "Once" | "Session" | "Always";

export type RuleBots = "AllBots" | { One: string };

/** What a standing rule covers. Sent back to the kernel unchanged. */
export interface ActionPredicate {
  action_class: string[];
  exe_digest: number[] | null;
  argv_prefix: string[];
  argv_tail: "Exact" | "WorkspacePaths";
  cwd_rel: string;
  env_policy_digest: number[];
  path_scope: string[];
  tool_id: {
    server_digest: number[];
    tool_name: string;
    input_schema_digest: number[];
  } | null;
  target_pattern: string | null;
  entry_closure: { path: string; blob_oid: string }[];
}

/** One pending request, computed by the kernel when it was fetched. */
export interface ApprovalCardData {
  attempt_id: number;
  request_id: number;
  manifest_digest: string;
  scope_digest: string;
  bot_id: string;
  /** Written by the Bot. Unverified. */
  bot_note: string | null;
  risk: string;
  execution_trust: string;
  offered_tiers: ApprovalTier[];
  always_needs_presence: boolean;
  presence_available: boolean;
  session: { max_uses: number; lifetime_ms: number; taint_ack: boolean };
  action: {
    action_class: string;
    exe_path: string;
    argv: string[];
    cwd_rel: string;
    target_resource: string;
    affected_paths: string[];
  };
  predicate: ActionPredicate | null;
}

export interface StandingRule {
  rule_id: number;
  action_predicate: ActionPredicate;
  scope: { repo_instance_id: string; bots: RuleBots };
  created_at_ms: number;
  match_count: number;
}

export interface ScopedGrant {
  grant_id: number;
  scope: { work_item_id: number; root_attempt_id: number };
  action_class: string;
  target_pattern: string;
  remaining_uses: number;
  expires_at_ms: number;
  taint_ack: boolean;
}

export interface RuleProposal {
  request_id: number;
  attempt_id: number;
  bot_id: string;
  predicate_digest: string;
  /** `null` if the current policy no longer allows the rule. */
  predicate: ActionPredicate | null;
  needs_presence: boolean;
}

export interface RulesPageData {
  policy_revision: number;
  presence_available: boolean;
  max_rules: number;
  max_all_bots_rules: number;
  rules: StandingRule[];
  grants: ScopedGrant[];
  proposals: RuleProposal[];
  candidates: {
    request_id: number;
    bot_id: string;
    predicate: ActionPredicate;
  }[];
  policy?: PolicySwitches & {
    host_cap_bits: number;
    protected_branches?: string[];
    presence_available?: boolean;
  };
}

export type ArbiterCommandBody =
  | {
      kind: "Approve";
      attempt_id: number;
      request_id: number;
      manifest_digest: string;
      scope_digest: string;
      tier: ApprovalTier;
      max_uses?: number;
    }
  | {
      kind: "CreateStandingRule";
      expected_revision: number;
      predicate: ActionPredicate;
      bots: RuleBots;
      replaces?: number;
    }
  | {
      kind: "RevokeStandingRule";
      rule_id: number;
    }
  | {
      kind: "RevokeScopedGrant";
      grant_id: number;
    }
  | {
      kind: "ConfirmRuleProposal";
      request_id: number;
      predicate_digest: string;
    }
  | {
      kind: "RejectRuleProposal";
      request_id: number;
    }
  | {
      kind: "CommentAndReject";
      attempt_id: number;
      request_id: number;
      comment: string;
      fail_attempt: boolean;
    }
  | {
      kind: "Abort";
      attempt_id: number;
      reason: string;
    }
  | {
      kind: "ResumeInterrupted";
      attempt_id: number;
      interruption_id: number;
      attempt_epoch: number;
      instruction?: string | null;
    }
  | {
      kind: "AbandonInterrupted";
      attempt_id: number;
      interruption_id: number;
      attempt_epoch: number;
    }
  | {
      kind: "ReturnWorkspace";
      workspace_id: number;
      human_id: string;
    }
  | {
      kind: "TakeOverWorkspace";
      workspace_id: number;
    }
  | {
      kind: "AmendPolicy";
      expected_revision: number;
      cap_after_bits: number;
      summary: string;
      protected_paths?: string[];
      protected_branches?: string[];
      auto_continue?: boolean;
      auto_complete_noncode?: boolean;
      auto_merge?: AutoMergeMode;
    }
  | {
      kind: "AnswerQuestion";
      attempt_id: number;
      ask_id: number;
      choice: AnswerChoice;
    }
  | {
      kind: "CreateAutonomyGrant";
      bot_id: string;
      text: string;
    }
  | {
      kind: "RevokeAutonomyGrant";
      grant_id: number;
    }
  | {
      kind: "ConfirmAutonomyProposal";
      proposal_id: number;
      text_digest: string;
    }
  | {
      kind: "RejectAutonomyProposal";
      proposal_id: number;
    }
  | {
      kind: "ResolveMergeIntent";
      merge_operation_id: number;
      mark_committed: boolean;
      resolution: string;
    };

export type AppView =
  | "chat"
  | "panorama"
  | "threads"
  | "inbox"
  | "board"
  | "dag"
  | "timeline";

export type BlockerReason =
  | { kind: "none" }
  | { kind: "waiting_upstream"; work_item_ids: number[] }
  | { kind: "waiting_slot" }
  | { kind: "waiting_human" }
  | { kind: "interrupted"; attempt_id: number; interruption_id: number }
  | { kind: "rate_limited" }
  | { kind: "budget_exhausted" }
  | { kind: "waiting_workers"; count: number };

export type PanoramaBucket = "needs_you" | "active" | "failed" | "done";

export type PanoramaProducer =
  | { kind: "human" }
  | { kind: "bot"; bot_id: string; plan_id: number }
  | { kind: "external"; source: string };

export interface PanoramaUsage {
  turns: number;
  tokens_reported: number;
  is_estimated: boolean;
}

export interface PanoramaWorker {
  attempt_id: number;
  parent_attempt_id: number;
  state: string;
  usage: PanoramaUsage;
  bot_id?: string | null;
  driver?: string | null;
  model?: string | null;
  reasoning_effort?: string | null;
}

export interface PanoramaAttempt {
  attempt_id: number;
  state: string;
  usage: PanoramaUsage;
  workers: PanoramaWorker[];
  bot_id?: string | null;
  driver?: string | null;
  model?: string | null;
  reasoning_effort?: string | null;
}

export interface PanoramaTask {
  work_item_id: number;
  title: string;
  state: string;
  bucket: PanoramaBucket;
  blocker: BlockerReason;
  producer: PanoramaProducer;
  usage: PanoramaUsage;
  attempts: PanoramaAttempt[];
  bot_id?: string | null;
  created_at_ms?: number | null;
  updated_at_ms?: number | null;
  archived?: boolean;
}

export interface PanoramaBotLoad {
  bot_id: string;
  name?: string | null;
  active: number;
  needs_you: number;
  failed: number;
  done: number;
  total_turns: number;
  tokens_reported: number;
  is_estimated: boolean;
}

export interface PanoramaResponse {
  cursor: number;
  tasks: PanoramaTask[];
  team: PanoramaBotLoad[];
  totals: {
    all: number;
    needs_you: number;
    active: number;
    failed: number;
    done: number;
    turns: number;
    tokens_reported: number;
    is_estimated: boolean;
  };
}

export type AnswerChoice =
  | { Option: string }
  | { FreeText: string };

export interface AskOption {
  id: string;
  label: string;
  effect?: string | null;
  future_tradeoff?: string | null;
}

export interface QuestionCardData {
  attempt_id: number;
  ask_id: number;
  question: string;
  options: AskOption[];
  recommended?: string | null;
  execution_trust?: string;
  tainted?: boolean;
  bot_id?: string | null;
  /** Command that runs outside the sandbox once the user approves it. */
  host_command?: string | null;
  answered?: boolean;
}

export interface AutonomyGrant {
  grant_id: number;
  bot_id: string;
  text: string;
  text_digest: string;
  issued_by: string;
  auth_method: string;
  command_id: number;
  policy_rev_at_issue: number;
  created_at_ms: number;
  revoked_at_ms: number | null;
}

export interface AutonomyProposal {
  proposal_id: number;
  bot_id: string;
  attempt_id?: number | null;
  text: string;
  text_digest: string;
  created_at_ms: number;
}

export type AutoMergeMode =
  | { kind: "Off" }
  | { kind: "On"; target_patterns: string[] };

export interface PolicySwitches {
  auto_continue: boolean;
  auto_complete_noncode: boolean;
  auto_merge: AutoMergeMode;
  protected_branches?: string[];
}

export interface PreferencesPageData {
  policy_revision: number;
  presence_available: boolean;
  max_grants: number;
  max_proposals_per_bot: number;
  max_text_chars: number;
  grants: AutonomyGrant[];
  proposals: AutonomyProposal[];
  projection_path?: string | null;
  switches?: PolicySwitches;
}

export type ChatRole = "user" | "superagent" | "bot";

export type DispatchMode =
  | "direct_reply"
  | "merge_followup"
  | "single_ticket"
  | "split_dag";

export type RouterEngine = "llm" | "rule";

export type DispatchAction =
  | "direct_reply"
  | "followup_attempt"
  | "create_work_item"
  | "create_project";

export type DispatchStepStatus = "pending" | "dispatched" | "failed";

export interface ChatCategory {
  id: string;
  name: string;
  order: number;
  collapsed: boolean;
}

export interface ChatGroup {
  id: string;
  name: string;
  description: string;
  member_bot_ids: string[];
  category_id: string | null;
  pinned: boolean;
  created_at_ms: number;
}

export interface DispatchStepRecord {
  step_index: number;
  bot_id: string;
  bot_name: string;
  driver: string;
  action: DispatchAction;
  title: string;
  prompt: string;
  depends_on_steps: number[];
  best_of_n?: number;
  candidate_drivers?: string[];
  candidate_attempt_ids?: number[];
  target_attempt_id: number | null;
  work_item_id: number | null;
  attempt_id: number | null;
  project_name?: string | null;
  created_project_path?: string | null;
  status: DispatchStepStatus;
  error: string | null;
}

export interface ComparisonOptionItem {
  label: string;
  attempt_id: number;
  summary: string;
  changed_files: string[];
  has_diff: boolean;
  elapsed_ms: number;
  revealed_driver?: string | null;
  revealed_bot_name?: string | null;
  candidate_revision?: number;
}

export interface OptionComparisonRecord {
  work_item_id: number;
  title: string;
  adopted_attempt_id?: number | null;
  merged_attempt_id?: number | null;
  repo_path?: string | null;
  superseded?: boolean;
  options: ComparisonOptionItem[];
}

export interface SharedContractSummary {
  id: string;
  title: string;
  bytes: number;
  updated_at_ms: number;
  work_item_ids: number[];
}

export interface SharedContractDetail extends SharedContractSummary {
  content: string;
  content_sha256?: string;
}

export interface DispatchPlanRecord {
  mode: DispatchMode;
  router_engine: RouterEngine;
  denoised_summary: string;
  rationale: string;
  fallback_reason?: string | null;
  steps: DispatchStepRecord[];
}

export interface ChatAttachmentRef {
  id: string;
  file: string;
  filename: string;
  mime_type: string;
  bytes: number;
  is_image: boolean;
  url: string;
}

export interface ChatMessage {
  id: number;
  channel_id: string;
  role: ChatRole;
  bot_id: string | null;
  author_name: string;
  content: string;
  created_at_ms: number;
  dispatch: DispatchPlanRecord | null;
  linked_work_item_ids: number[];
  linked_attempt_ids: number[];
  pending_confirmation: boolean;
  attachments?: ChatAttachmentRef[];
  comparison?: OptionComparisonRecord | null;
  source_message_id?: number;
  /** Set on slash command feedback cards. Such messages never enter a model prompt. */
  system_event?: ChatSystemEvent | null;
  /** Tasks that this message started, continued or reports on. */
  runs?: number[];
  /** Project whose old chat the message comes from. */
  project?: string;
  /** Set when the user wrote the message outside the app. */
  origin?: { via: MessengerKind; message_id: string };
  /** Set when the user wrote the message on another device. */
  device?: { id: string; name: string };
  /** It appears word by word while it is new. */
  typed?: boolean;
  cards?: ChatCard[];
}

/** What was chosen, by the ID of the block. */
export type CardPicks = Record<string, string[]>;

/** A card that a Bot shows below a message (`main_chat/cards.rs`). */
export interface ChatCard {
  v: number;
  title?: string;
  blocks: CardBlock[];
  /** The card in words, for what this version cannot draw. */
  text: string;
  answer?: { picks: CardPicks; message: number; at_ms: number };
}

export type CardBlock =
  | { kind: "text"; text: string }
  | {
      kind: "choices";
      id: string;
      title?: string;
      options: Array<{ label: string; note?: string; badge?: string; color?: string; disabled?: boolean }>;
      multi: boolean;
      other: boolean;
    }
  | { kind: "facts"; columns?: string[]; items: Array<{ label: string; values: string[] }> }
  | {
      kind: "steps";
      items: Array<{ label: string; state: "todo" | "running" | "done" | "blocked"; note?: string; task?: number }>;
    }
  | { kind: "bars"; max: number; unit?: string; items: Array<{ label: string; value: number }> };

/** Another device of the user that is paired with this one. */
export interface PairedDevice {
  id: string;
  /** A phone has no Bots and decides about tasks as the user does here. */
  kind?: "computer" | "phone";
  name: string;
  /** `macos`, `windows`, `linux`, `android` or `ios` */
  os: string;
  bots: Array<
    Pick<BotProfile, "id" | "name" | "role" | "avatar" | "driver" | "persona_prompt">
  >;
  state: "connecting" | "online" | "offline" | "unpaired";
  since_ms: number;
  paired_at_ms: number;
  route: "lan" | "tailscale" | "other" | null;
  /** How that device reaches this one, if it says so. */
  their_route?: "lan" | "tailscale" | "other" | null;
}

export interface DevicesView {
  /** Other devices can connect. */
  on: boolean;
  id: string;
  name: string;
  addresses: string[];
  code_until_ms: number | null;
  devices: PairedDevice[];
}

export type MessengerKind = "feishu" | "weixin";

/** Link of a Bot's main chat to a messenger. */
export interface MessengerLink {
  kind: MessengerKind;
  bot_id: string;
  linked_at_ms: number;
  /** Results of tasks that were started in the app go there too. */
  all_reports: boolean;
  state: "connecting" | "online" | "offline" | "login_expired" | "not_enabled";
  problem: "refused" | "needs_message" | null;
  unsent: number;
  app_id: string | null;
  /** Buttons on cards and groups work. A Feishu app from before lacks the rights. */
  buttons: boolean;
}

export type MessengerLoginStep =
  | "waiting"
  | "scanned"
  | "needs_code"
  | "wrong_code"
  | "connected"
  | "expired"
  | "denied"
  | "already_linked"
  | "lark_account"
  | "failed";

export interface MessengerLogin {
  id: string;
  step: MessengerLoginStep;
  /** The QR code as a `data:` address. */
  qr: string;
  url: string;
  expires_at_ms: number;
}

export type ContextResetCommand = "new" | "clear";

export type ChatSystemEvent =
  | {
      kind: "compact";
      compacted_count: number;
      tokens_before: number;
      tokens_after: number;
      summary: string;
    }
  | {
      kind: "context_reset";
      command: ContextResetCommand;
      previous_floor_id: number | null;
      previous_summary: string | null;
      previous_compacted_up_to_message_id: number | null;
      previous_compacted_count: number | null;
      restored: boolean;
    }
  | { kind: "context_restored"; restored_from_message_id: number }
  | { kind: "remembered"; bot_id: string; note: string }
  | {
      kind: "turn_failed";
      reason:
        | "rate_limited"
        | "auth_expired"
        | "start_failed"
        | "stopped"
        | "failed"
        | string;
      detail: string;
      message_ids: number[];
      /** Engine of the Bot at that time. */
      driver?: string;
    }
  | { kind: "plan_started"; title: string }
  | { kind: "engine_switched"; from: string; to: string; until_ms: number; exact: boolean }
  | { kind: "schedule_started"; name: string };

export type ActionProposalKind =
  | {
      type: "contract_update";
      contract_id: string;
      title: string;
      content: string;
      expected_sha256: string;
    }
  | {
      type: "request_review";
      attempt_id: number;
      reviewer_bot_id: string | null;
      reason: string;
    }
  | {
      type: "create_schedule";
      name: string;
      prompt: string;
      schedule_kind: ScheduleKind;
      bot_id: string | null;
    };

/** An action a Bot asked for. It takes effect only after the user confirms it. */
export interface ActionProposalRecord {
  id: string;
  channel_id: string;
  work_item_id?: number | null;
  attempt_id?: number | null;
  creator_bot_id?: string | null;
  kind: ActionProposalKind;
  summary: string;
  status: "pending" | "confirmed" | "dismissed";
  /** Why the last confirmation failed. The proposal stays pending in that case. */
  error?: string | null;
  created_at_ms: number;
  /** Project the proposal belongs to. */
  repo_path?: string;
}

export interface SpecialistSpec {
  name: string;
  role: string;
  instructions: string;
  skills: string[];
  materials: string[];
  requested_cap_bits: number;
  requested_tier: "LocalTrusted" | "NativeLightweight" | "ContainerOrRemote";
  allowed_repo_paths: string[];
  driver_override?: string | null;
}

export interface BotProposalRecord {
  id: string;
  specialist: SpecialistSpec;
  summary: string;
  confirmed: boolean;
  created_bot_id?: string | null;
  creator_bot_id?: string | null;
  created_at_ms: number;
  /** Project the proposal belongs to. */
  repo_path?: string;
}

/** What a source of skills brings along. */
export interface SkillContent {
  name: string;
  version: string;
  description: string;
  skills: Array<{ name: string; description: string }>;
  servers: Array<{
    name: string;
    /** Command or address. */
    runs: string;
    /** Environment variables that are not set. */
    needs: string[];
    /** It wants the user to sign in, which a connector of the same address does. */
    signs_in: boolean;
    /** The user agreed to it as it is now. No other is started. */
    approved: boolean;
  }>;
  /** Parts that have no effect in Tomo. */
  ignored: string[];
  /** Folder in which the user has to install packages first. */
  lacks_packages: string | null;
}

/** A source in the library, or a skill of another tool. */
export interface SkillUnit extends SkillContent {
  id: string;
  /** `library`, or the tool that it belongs to. */
  origin: string;
  source: string;
  path: string;
  /** All Bots have it. */
  global: boolean;
  bots: string[];
  /** Bots with a copy of their own. */
  copies: string[];
  /** Bots for which it kept something. */
  with_data: string[];
}

export interface SkillLook {
  skill: SkillContent | null;
  offers: SkillOffer[];
  installed: boolean;
  /** Nothing changed since it was added. */
  same: boolean;
  /** The user has not agreed to all of its programs yet. */
  asks: boolean;
  /** Whether this computer keeps programs in a sandbox. */
  sandbox: boolean;
}

/** A plugin of Tomo itself. */
export interface InstalledPlugin {
  id: string;
  name: string;
  description: string;
  version: string;
  /** It comes with Tomo. */
  builtin: boolean;
  panels: PluginPanel[];
  /** Names of the tools that it gives to Bots. */
  tools: string[];
  /** How many skills it gives to Bots. */
  skills: number;
  /** What its pages may ask for, such as `tasks:read`. */
  capabilities: string[];
  /** All that the user agrees to when they switch it on. */
  grants: string[];
  enabled: boolean;
  /** It wants more than the user agreed to, and is off until they do. */
  asks: boolean;
  sidebar: boolean;
  /** Bots that have it. Empty means all. */
  bots: string[];
}

export interface PluginPanel {
  id: string;
  title: string;
  icon: string;
  /** Name of a page that is part of the app itself. Empty for all others. */
  native: string;
}

/** A folder that Tomo cannot use as a plugin. */
export interface BrokenPlugin {
  id: string;
  problem: { code: "manifest" | "newer_tomo"; detail: string };
}

/** A service that the user signed in to, for the Bots. */
export interface Connection {
  id: string;
  name: string;
  url: string;
  enabled: boolean;
  /** Bots that may use it. Empty means all. */
  bots: string[];
  connected_at_ms: number;
  tools: number;
  access: "open" | "key" | "sign_in" | "mail";
  sign_in_again: boolean;
}

export type ConnectProblem =
  | "unreachable"
  | "no_registration"
  | "untrusted"
  | "denied"
  | "expired"
  | "refused"
  | "mail_refused"
  | "mail_rejected"
  | "mail_unsure";

/** A mail that a Bot wrote and that waits for the user. */
export type MailDraft = {
  id: number;
  /** Changes when the Bot writes it anew. */
  version: number;
  from: string;
  bot_id: string;
  to: string[];
  cc: string[];
  subject: string;
  body: string;
  files: Array<{ name: string; size: number }>;
} & ({ state: "waiting" | "sending" } | { state: "failed"; problem: ConnectProblem; words: string });

/** A mail as the user saw it when they sent it. */
export interface MailFinal {
  version: number;
  to: string[];
  cc: string[];
  subject: string;
  body: string;
}

export type SignInStep = { name: string; url: string } & (
  | { step: "asking" }
  | { step: "waiting"; page: string }
  | { step: "failed"; problem: ConnectProblem }
);

/** A service that Tomo offers to connect. */
export interface Service {
  id: string;
  name: string;
  url: string;
  group: "mail" | "bot_mail" | "work" | "code" | "host";
  /** An ordinary mailbox, which wants an address and a code. */
  mail?: { domains: string[] };
  /** It takes no new apps by itself, so the user makes a key there. */
  key?: boolean;
}

export interface ConnectionsView {
  services: Service[];
  connections: Connection[];
  sign_ins: Record<string, SignInStep>;
}

export interface SkillOffer {
  name: string;
  description: string;
  source: string;
  path: string;
}

export type ReviewVerdict = "pending" | "accepted" | "ignored" | "sent";

export interface ReviewSide {
  text: string;
  image: string | null;
}

export interface ReviewItem {
  title: string;
  reason: string;
  place: string;
  before: ReviewSide;
  after: ReviewSide;
  verdict: ReviewVerdict;
  task: number | null;
}

/** Suggestions that a Bot handed in together. */
export interface Review {
  id: number;
  title: string;
  bot_id: string;
  channel_id: string;
  repo_path: string | null;
  project: string | null;
  created_at_ms: number;
  items: ReviewItem[];
}

/** A review with something left to decide. */
export interface OpenReview {
  id: number;
  channel_id: string;
  bot_id: string;
  title: string;
  pending: number;
  /** Accepted, but not given to a Bot yet. */
  accepted: number;
}

/** A Bot that another one suggests to create. */
export interface BotDraft {
  id: number;
  channel_id: string;
  name: string;
  role: string;
  instructions: string;
  driver: string;
}

/** What a new installation finds on this computer. */
export interface FirstRun {
  /** Nobody has talked to the first Bot yet. */
  fresh: boolean;
  /** Engine of the first Bot. */
  engine: string;
  engines: Array<{
    id: string;
    /** `null` when the engine cannot tell. */
    signed_in: boolean | null;
  }>;
}

/** What a card says about the result of a task. */
export interface ResultMark {
  /** `null` without a check. */
  checked: boolean | null;
  files: number;
  /** Its work was taken out of the main branch again. */
  undone?: boolean;
}

/** How far taking the work of a task out of the main branch is. */
export interface ResultUndo {
  undone: boolean;
  running: boolean;
  why: "conflict" | "dirty" | "checks" | "gone" | "nothing" | "error" | null;
  detail: string;
  /** Why it was not pushed. */
  unpushed: string | null;
}

export type ResultFileKind =
  | "image"
  | "video"
  | "audio"
  | "html"
  | "markdown"
  | "table"
  | "text"
  | "other";

/** What a task left to look at. */
/** How a task goes on that improves something measurable. */
export interface RunProgress {
  name: string;
  unit: string;
  /** Whether a smaller value is better. */
  lower: boolean;
  target: number | null;
  first: number;
  best: number;
  tries: number;
  kept: number;
  /** Each measured value, and whether it was kept. */
  line: Array<[number, boolean]>;
}

export interface TaskGoal {
  name: string;
  command: string;
  unit: string;
  lower: boolean;
  target: number | null;
  best: number;
  locked: string[];
  /** The first one is the state before any change. */
  tries: Array<{ value: number | null; kept: boolean; note: string; at_ms: number }>;
}

export interface TaskResult {
  goal?: TaskGoal | null;
  title: string;
  /** Its number in the chats. */
  run: number | null;
  words: string;
  check: { command: string; ok: boolean; output: string; at_ms: number } | null;
  files: Array<{
    name: string;
    size: number;
    /** `false` while it is on another device. */
    here: boolean;
    kind: ResultFileKind;
    preview: boolean;
  }>;
  changed: Array<{ path: string; change: "added" | "changed" | "deleted"; kind: ResultFileKind }>;
  diff: string;
  diff_cut: boolean;
  /** `null` when nothing in the main branch could be taken out. */
  undo: ResultUndo | null;
}

export type RunStatus = "working" | "needs_you" | "done" | "failed" | "stopped";

/** A task in some project that a main chat started. */
export interface ChatRun {
  id: number;
  /** Name of the other device on which the task runs. */
  device?: string;
  /** Who on which device gave this task. */
  ordered_by?: string;
  /** Files that the task handed over. The path is empty while a file is on another device. */
  files?: Array<{ name: string; size: number; path: string }>;
  /** How its checks went. `null` without any. */
  checked?: boolean | null;
  /** The user took its changes out of the main branch again. */
  undone?: boolean;
  /** `null` when nothing was to be pushed, empty when it worked, else why it did not. */
  push?: string | null;
  progress?: RunProgress;
  channel_id: string;
  /** Bot that reports about the task. */
  bot_id: string;
  /** Bot that leads the task. */
  lead_bot_id: string;
  repo_path: string;
  project: string;
  title: string;
  work_item_id: number;
  attempt_id: number;
  created_at_ms: number;
  /** When its status last changed. */
  updated_at_ms: number;
  status: RunStatus;
  /** Set with `needs_you`. */
  reason:
    | "question"
    | "checks"
    | "conflict"
    | "merge"
    | "untrusted"
    | "interrupted"
    | "review"
    | string
    | null;
  merged: boolean;
  ticket?: ChatTicket | null;
  /** `null` when it is not known any more. */
  changed_files: number | null;
  failed_check_by: string | null;
  team: Array<{
    attempt_id: number;
    bot_id: string | null;
    title: string;
    state: string;
  }>;
}

/** The turn a Bot runs in a chat right now. */
export interface ChatLiveTurn {
  bot_id: string;
  started_at_ms: number;
  activity: string;
}

export interface ChatStateResponse {
  chat_categories: ChatCategory[];
  chat_groups: ChatGroup[];
  bot_category_map: Record<string, string>;
  pinned_channel_ids: string[];
  messages: Record<string, ChatMessage[]>;
  channel_budgets?: Record<string, ContextBudgetSnapshot>;
  bot_drafts?: BotDraft[];
  mail_drafts?: MailDraft[];
  reviews?: OpenReview[];
  /** How much waits for the user in each plugin. */
  waiting?: Record<string, number>;
  bot_proposals?: BotProposalRecord[];
  /** Last message ID excluded from each channel's context by `/new` or `/clear`. */
  channel_context_floor?: Record<string, number>;
  action_proposals?: ActionProposalRecord[];
  live: Record<string, ChatLiveTurn>;
  /** Messages that wait for the running turn to end. */
  queued: Record<string, number[]>;
  /** Open tasks, and the ones that messages show. `findRuns` gets the others. */
  runs: Record<string, ChatRun>;
  plans: Record<string, ChatPlan>;
}

/** A task that nobody started yet. */
export interface ChatPlan {
  id: number;
  channel_id: string;
  bot_id: string;
  title: string;
  note: string;
  repo_path: string | null;
  project: string | null;
  created_at_ms: number;
  ticket?: ChatTicket | null;
  /** It came from Linear. */
  imported?: boolean;
}

/** Linear ticket of a task or plan. */
export interface ChatTicket {
  id: string;
  /** Empty until Linear has the ticket. */
  key: string;
  url: string;
}

export interface LinearSyncProject {
  repo_path: string;
  /** Name of the project in Tomo. */
  project: string;
  synced: boolean;
  team: string | null;
  /** Name in brackets before the titles of its tickets. */
  name: string;
}

export interface LinearSyncView {
  connected: boolean;
  state: "off" | "ok" | "offline" | "login";
  synced_at_ms: number;
  teams: Array<{ key: string; name: string }>;
  /** Label of every enabled Bot, such as `bot:Ann`. */
  labels: string[];
  projects: LinearSyncProject[];
}

export interface RunPage {
  runs: ChatRun[];
  total: number;
  projects: string[];
}

export interface SendChatMessageBody {
  content?: string;
  attachments?: ChatAttachmentRef[];
  /** Answers a card. */
  card?: { message: number; card: number; picks: CardPicks };
}

export interface UpdateChatOrganizationBody {
  chat_categories?: ChatCategory[];
  chat_groups?: ChatGroup[];
  bot_category_map?: Record<string, string>;
  bot_order?: string[];
  pinned_channel_ids?: string[];
}
export type WsStatus = "connected" | "reconnecting" | "offline";
export type ThemeMode = "dark" | "light" | "system";
export type ResolvedTheme = "dark" | "light";
export type ApiVendorId = "openai" | "anthropic" | "gemini" | "deepseek";
export type ReasoningEffort = "off" | "low" | "medium" | "high" | "xhigh";
export type DirectApiDriverId =
  | "openai_api"
  | "anthropic_api"
  | "gemini_api"
  | "deepseek_api";

export const API_KEY_CLEAR_SENTINEL = "__TOMO_CLEAR_KEY__";

export interface ApiProviderConfig {
  enabled: boolean;
  api_key: string;
  base_url: string;
  model: string;
  reasoning_effort: ReasoningEffort;
}

export interface ApiProvidersSettings {
  openai: ApiProviderConfig;
  anthropic: ApiProviderConfig;
  gemini: ApiProviderConfig;
  deepseek: ApiProviderConfig;
}

export interface ApiProviderStatus {
  display_name: string;
  call_voices?: string[];
  enabled: boolean;
  configured: boolean;
  ready: boolean;
  source: string;
  key_hint: string;
  env_var: string;
  default_base_url: string;
  default_model: string;
}

export interface ApiConnectionTestResult {
  ok: boolean;
  latency_ms: number;
  message: string;
  model: string;
}

/** A model as its engine names it. */
export interface EngineModel {
  id: string;
  name: string;
  /** Levels of thinking it takes. Empty when the engine does not say. */
  efforts: ReasoningEffort[];
  is_default: boolean;
}

export interface EngineDefault {
  model: string;
  reasoning_effort: "" | ReasoningEffort;
}

/** An engine of `crates/ade-harness/engines.json`. */
export type AcpDriverId = string & { readonly acp?: never };

export type DriverChoice =
  | "claude"
  | "codex"
  | "agy"
  | "opencode"
  | "pi"
  | "dsh"
  | AcpDriverId
  | DirectApiDriverId
  | "compare"
  | "mock";
export type ReviewDriverChoice =
  | "auto"
  | "claude"
  | "codex"
  | "agy"
  | "opencode"
  | "pi"
  | "dsh"
  | AcpDriverId
  | DirectApiDriverId
  | "mock";
export type SandboxChoice = "native" | "local";
export type LocaleCode = "en" | "zh-CN";
export type LanguageSetting = "auto" | LocaleCode;
export type WorkflowMode = "single" | "compare" | "fullstack_dag";

export interface WorkflowPreset {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  builtin: boolean;
  mode: WorkflowMode;
  driver: DriverChoice;
  prompt_prefix: string;
  second_stage_title: string;
  second_stage_prompt_prefix: string;
  verify_program: string;
  verify_args: string[];
}

export interface DetectedEditor {
  id: string;
  label: string;
  command: string;
  available: boolean;
}

export interface KernelLocks {
  untrusted_min_sandbox: string;
  zero_verify_merge_forbidden: boolean;
  offline_verify_no_proxy: boolean;
}

export interface DiscoveredSkill {
  name: string;
  description: string;
  /** `builtin`, `bot` for those that the Bot wrote, `library`, or another tool. */
  source: string;
  /** Whether the Bot that was asked about has it. */
  enabled: boolean;
}

export interface SkillsResponse {
  skills: DiscoveredSkill[];
  library: SkillUnit[];
  in_claude_code: SkillOffer[];
  /** The plugins of version 0.1.1 could not be moved. */
  old_plugins_stuck: boolean;
}

export interface ProjectSummary {
  repo_id: number;
  repo_path: string;
  name: string;
  default_branch: string;
  active: boolean;
  running_workers: number;
  waiting_human_count: number;
  work_item_count: number;
}

export interface ProjectsResponse {
  active_repo_path: string;
  projects: ProjectSummary[];
}

export interface OpenProjectBody {
  repo_path: string;
  auto_init?: boolean;
  set_active?: boolean;
}

export interface SelectProjectBody {
  repo_path: string;
}

export interface CloseProjectBody {
  repo_path: string;
  force?: boolean;
}

export interface UnifiedInboxItem {
  repo_id: number;
  repo_path: string;
  repo_name: string;
  attempt_id: number;
  work_item_id: number;
  title: string;
  bot_id?: string | null;
  reason: string;
  summary: string;
  updated_at_ms: number;
}

export interface UnifiedInboxResponse {
  total_waiting: number;
  items: UnifiedInboxItem[];
}

export type ScheduleKind =
  | { kind: "daily"; hour: number; minute: number }
  | { kind: "weekly"; weekday: number; hour: number; minute: number }
  | { kind: "interval_minutes"; every_minutes: number };

export interface ScheduledJob {
  id: string;
  name: string;
  enabled: boolean;
  prompt: string;
  bot_id: string | null;
  repo_path: string | null;
  schedule_kind: ScheduleKind;
  last_run_at_ms: number | null;
  last_run_status: string | null;
  last_run_summary: string | null;
  last_work_item_id: number | null;
  last_repo_path?: string | null;
  next_run_at_ms: number | null;
  created_at_ms: number;
}

export interface SchedulesResponse {
  jobs: ScheduledJob[];
}

export interface CreateScheduleBody {
  name: string;
  prompt: string;
  bot_id?: string | null;
  repo_path?: string | null;
  enabled?: boolean;
  schedule_kind: ScheduleKind;
}

export interface UpdateScheduleBody {
  name?: string;
  prompt?: string;
  bot_id?: string | null;
  repo_path?: string | null;
  enabled?: boolean;
  schedule_kind?: ScheduleKind;
}

export interface ScheduleJobResponse {
  job: ScheduledJob;
}

export interface DeleteScheduleResponse {
  deleted: string;
}

export interface RunScheduleNowResponse {
  job: ScheduledJob;
  work_item_id?: number | null;
  message_id?: number | null;
  status: string;
}

export interface BotMemoryResponse {
  bot_id: string;
  content: string;
  updated_at_ms: number;
  bytes: number;
}

export type BotWorkspaceCategory = "core" | "memory" | "artifacts" | "skills";

export interface BotWorkspaceFileEntry {
  rel_path: string;
  category: BotWorkspaceCategory;
  name: string;
  bytes: number;
  updated_at_ms: number;
  is_image: boolean;
  is_text: boolean;
}

export interface BotWorkspaceListing {
  bot_id: string;
  root_path: string;
  files: BotWorkspaceFileEntry[];
}

export interface BotWorkspaceFileContent {
  bot_id: string;
  rel_path: string;
  category: BotWorkspaceCategory;
  name: string;
  bytes: number;
  updated_at_ms: number;
  is_image: boolean;
  is_text: boolean;
  content?: string | null;
  data_url?: string | null;
}

export interface BotWorkspaceSearchHit {
  rel_path: string;
  category: BotWorkspaceCategory;
  line: number;
  snippet: string;
}

export interface BotWorkspaceSearchResult {
  bot_id: string;
  query: string;
  hits: BotWorkspaceSearchHit[];
}

export type TrackerProviderId = "linear" | "github";

export interface LinearTrackerConfig {
  enabled: boolean;
  api_key: string;
  team_key: string;
  team_keys?: string[];
}

export interface GitHubTrackerConfig {
  enabled: boolean;
  token: string;
  default_repo: string;
  repos?: string[];
}

export interface TrackerScopeOption {
  id: string;
  label: string;
  detail?: string;
}

export interface TrackerIntegrationsSettings {
  linear: LinearTrackerConfig;
  github: GitHubTrackerConfig;
}

export interface TrackerStatus {
  enabled: boolean;
  configured: boolean;
  ready: boolean;
  source: string;
  key_hint: string;
  env_var: string;
}

export interface ExternalIssue {
  provider: TrackerProviderId;
  id: string;
  key: string;
  title: string;
  description: string;
  state: string;
  state_type: string;
  priority: number;
  assignee?: string | null;
  labels: string[];
  url: string;
  team_or_repo: string;
  updated_at: string;
}

export interface TrackerIssuesResponse {
  provider: TrackerProviderId;
  issues: ExternalIssue[];
}

export interface TrackerTestResult {
  ok: boolean;
  latency_ms: number;
  message: string;
  count: number;
  scopes?: TrackerScopeOption[];
}

export interface LogsTailResponse {
  logs_dir: string;
  lines: string[];
}

export type McpTransport = "stdio" | "http";

export interface McpServerEntry {
  id: string;
  name: string;
  transport: McpTransport;
  enabled: boolean;
  command: string;
  args: string[];
  url: string;
  env: Record<string, string>;
  allowed_bots: string[];
}

export interface McpToolInfo {
  name: string;
  description: string;
  input_schema: Record<string, unknown>;
}

export interface McpProbeResult {
  ok: boolean;
  latency_ms: number;
  tools: McpToolInfo[];
  message: string;
}

export interface ContextBudgetSnapshot {
  channel_id: string;
  estimated_tokens: number;
  context_window: number;
  usage_ratio: number;
  message_count: number;
  compacted_count: number;
  has_summary: boolean;
  summary_updated_at_ms?: number | null;
  total_input_tokens: number;
  total_output_tokens: number;
  auto_compact_threshold: number;
  model_name?: string;
  soft_context_budget?: number | null;
  /** The harness reported the size. Otherwise it is estimated. */
  measured?: boolean;
}

export type ContextRowId =
  | "my_words"
  | "replies"
  | "other_messages"
  | "tomo"
  | "system_prompt"
  | "system_tools"
  | "skills"
  | "mcp"
  | "memory_files"
  | "agents"
  | "engine"
  | "reserved"
  | "on_demand";

export interface ContextPart {
  name: string;
  tokens: number;
}

/** What fills the context of a chat. */
export interface ContextReport {
  measured: boolean;
  /** The harness itself split up what it put in. */
  detailed: boolean;
  used: number;
  window: number;
  rows: Array<{ id: ContextRowId; tokens: number }>;
  skills: ContextPart[];
  mcp: ContextPart[];
  files: ContextPart[];
}

export interface CompactChannelResponse {
  ok: boolean;
  compacted: boolean;
  /** Messages folded into the summary by this call. */
  compacted_now: number;
  tokens_before: number;
  tokens_after: number;
  summary: string | null;
  budget: ContextBudgetSnapshot;
  chat_state: ChatStateResponse;
}

export interface ResetChatResponse {
  ok: boolean;
  reset_message: ChatMessage;
  chat_state: ChatStateResponse;
}

export interface RestoreChatContextResponse {
  ok: boolean;
  restored_message: ChatMessage;
  chat_state: ChatStateResponse;
}

export interface ActionProposalResponse {
  ok: boolean;
  proposal: ActionProposalRecord | null;
}

export interface GlobalSearchHit {
  doc_id: string;
  kind: "bot_file" | "chat_message" | "work_item" | string;
  bot_id?: string | null;
  channel_id?: string | null;
  work_item_id?: number | null;
  title: string;
  snippet: string;
  source_path?: string | null;
  score: number;
  updated_at_ms: number;
}

export interface GlobalSearchResponse {
  query: string;
  hits: GlobalSearchHit[];
  indexed_docs: number;
}

export interface UserSettings {
  language: LanguageSetting;
  reading_voice?: "default" | "male" | "system";
  call_provider?: ApiVendorId;
  call_voice?: string;
  call_recognition?: "auto" | "local" | "cloud";
  auto_read?: boolean;
  theme: ThemeMode;
  editor: string;
  auto_open_diff: boolean;
  default_driver: DriverChoice;
  default_review_driver: ReviewDriverChoice;
  default_sandbox_tier: SandboxChoice;
  max_concurrency: number;
  claude_bin: string;
  codex_bin: string;
  agy_bin?: string;
  opencode_bin?: string;
  pi_bin?: string;
  dsh_bin?: string;
  /** Programs of the engines in `engines.json`, where the user set one. */
  engine_bins?: Record<string, string>;
  /** Model and thinking of an engine for Bots that choose none. */
  engine_defaults?: Record<string, EngineDefault>;
  /** Folders of the projects that are pushed to `origin` after a merge. */
  push_projects?: string[];
  claude_keep_user_mcp: boolean;
  codex_keep_user_mcp: boolean;
  agy_keep_user_mcp?: boolean;
  opencode_keep_user_mcp?: boolean;
  pi_keep_user_mcp?: boolean;
  mcp_servers?: McpServerEntry[];
  auto_compact_enabled?: boolean;
  context_compaction_threshold?: number;
  ui_scale?: 90 | 100 | 110 | 125;
  default_projects_root?: string;
  api_providers?: ApiProvidersSettings;
  trackers?: TrackerIntegrationsSettings;
  auto_system_proxy: boolean;
  http_proxy: string;
  https_proxy: string;
  all_proxy: string;
  no_proxy: string;
  default_verify_program: string;
  default_verify_args: string[];
  workflows: WorkflowPreset[];
  bots?: BotProfile[];
  chat_categories?: ChatCategory[];
  chat_groups?: ChatGroup[];
  bot_category_map?: Record<string, string>;
  pinned_channel_ids?: string[];
  automation?: AutomationSettings;
  fallback?: FallbackSettings;
}

/** Engines that stand in while the engine of a Bot has no quota left, in this order. */
export interface FallbackSettings {
  enabled: boolean;
  chain: Array<{ driver: string; model: string; reasoning_effort: "" | ReasoningEffort }>;
  /** Bot on another device, as `bot@device`, for tasks that no engine here can go on with. */
  far?: string;
}

/** An engine whose quota is used up. */
export interface EngineLimit {
  driver: string;
  until_ms: number;
  /** The engine said when. Otherwise the time is a guess. */
  exact: boolean;
  words: string;
}

/** Mirrors `AutomationSettings` in `crates/ade-kernel/src/settings.rs`. */
export interface AutomationSettings {
  turn_idle_timeout_mins: number;
  turn_max_hours: number;
  preflight: boolean;
  auto_merge: boolean;
}

export const DEFAULT_AUTOMATION: AutomationSettings = {
  turn_idle_timeout_mins: 30,
  turn_max_hours: 8,
  preflight: false,
  auto_merge: true,
};

export interface SettingsResponse {
  settings: UserSettings;
  settings_path: string;
  installed_clis: string[];
  installed_cli_paths?: Record<string, string>;
  ready_api_providers?: string[];
  api_provider_status?: Record<string, ApiProviderStatus>;
  tracker_status?: Record<string, TrackerStatus>;
  effective_cli_proxy?: string;
  effective_api_proxy?: string;
  detected_editors: DetectedEditor[];
  kernel_locks: KernelLocks;
}

export interface SaveSettingsResponse {
  ok: boolean;
  settings: UserSettings;
  ready_api_providers?: string[];
  api_provider_status?: Record<string, ApiProviderStatus>;
  tracker_status?: Record<string, TrackerStatus>;
  effective_cli_proxy?: string;
  effective_api_proxy?: string;
}

export interface RedetectResponse {
  ok: boolean;
  installed_clis: string[];
  installed_cli_paths?: Record<string, string>;
  detected_editors: DetectedEditor[];
}
