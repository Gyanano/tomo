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
  | `custom:${string}`;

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
  verify_program: string | null;
  verify_args: string[];
  bot_id?: string | null;
  bot_name?: string | null;
  bot_role?: string | null;
  bot_avatar?: BotAvatarId | null;
  reviewer_bot_id?: string | null;
}

export interface AttentionPayload {
  dedupe_key: string;
  reason: string;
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
  from: string;
  to: string;
  reason?: string;
}

export interface ViewsSnapshot {
  cursor: number;
  repo_path: string;
  default_target_ref: string;
  state_dir: string;
  workspaces_dir: string;
  installed_clis: string[];
  attempt_workspaces: Record<string, number>;
  attempt_drivers: Record<string, DriverStopState>;
  attempt_logs: Record<string, string[]>;
  attempt_events?: Record<string, AttemptEvent[]>;
  attempt_meta?: Record<string, AttemptMeta>;
  active_reviews?: number[];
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
  auto_review?: boolean;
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
  attempt_id: number;
  turn_id: number | string;
  driver: string;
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
  backup_ref?: string | null;
}

export type ArbiterCommandBody =
  | {
      kind: "ApproveOneShot";
      attempt_id?: number;
      request_id?: number;
      manifest_digest_hex?: string;
      dedupe_key?: string;
    }
  | {
      kind: "CommentAndReject";
      attempt_id?: number;
      request_id?: number;
      comment: string;
      dedupe_key?: string;
    }
  | {
      kind: "Abort";
      attempt_id: number;
    }
  | {
      kind: "ReturnWorkspace";
      workspace_id: number;
    }
  | {
      kind: "TakeOverWorkspace";
      workspace_id: number;
    };

export type AppView =
  | "chat"
  | "threads"
  | "inbox"
  | "board"
  | "dag"
  | "timeline";

export type SuperAgentRouterMode = "auto" | "rule_only";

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
  | "create_work_item";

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
  target_attempt_id: number | null;
  work_item_id: number | null;
  attempt_id: number | null;
  status: DispatchStepStatus;
  error: string | null;
}

export interface DispatchPlanRecord {
  mode: DispatchMode;
  router_engine: RouterEngine;
  denoised_summary: string;
  rationale: string;
  fallback_reason?: string | null;
  steps: DispatchStepRecord[];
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
}

export interface ChatStateResponse {
  superagent_router_mode: SuperAgentRouterMode;
  superagent_auto_dispatch: boolean;
  chat_categories: ChatCategory[];
  chat_groups: ChatGroup[];
  bot_category_map: Record<string, string>;
  pinned_channel_ids: string[];
  messages: Record<string, ChatMessage[]>;
}

export interface SendChatMessageBody {
  content: string;
  router_mode?: SuperAgentRouterMode;
  auto_dispatch?: boolean;
  force_mock?: boolean;
}

export interface SendChatMessageResponse {
  ok: boolean;
  user_message: ChatMessage;
  reply_messages: ChatMessage[];
}

export interface ConfirmChatResponse {
  ok: boolean;
  message: ChatMessage;
  reply_messages: ChatMessage[];
}

export interface UpdateChatOrganizationBody {
  chat_categories?: ChatCategory[];
  chat_groups?: ChatGroup[];
  bot_category_map?: Record<string, string>;
  bot_order?: string[];
  pinned_channel_ids?: string[];
  superagent_router_mode?: SuperAgentRouterMode;
  superagent_auto_dispatch?: boolean;
}
export type WsStatus = "connected" | "reconnecting" | "offline";
export type ThemeMode = "dark" | "light" | "system";
export type ResolvedTheme = "dark" | "light";
export type DriverChoice =
  | "claude"
  | "codex"
  | "gemini"
  | "opencode"
  | "pi"
  | "cursor"
  | "compare"
  | "mock";
export type ReviewDriverChoice =
  | "auto"
  | "claude"
  | "codex"
  | "gemini"
  | "opencode"
  | "pi"
  | "cursor"
  | "mock";
export type SandboxChoice = "native" | "local";
export type LocaleCode =
  | "en"
  | "zh-CN"
  | "zh-TW"
  | "ja"
  | "ko"
  | "es"
  | "fr"
  | "de";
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
  auto_review: boolean;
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

export interface UserSettings {
  language: LanguageSetting;
  theme: ThemeMode;
  editor: string;
  auto_open_diff: boolean;
  default_driver: DriverChoice;
  default_review_driver: ReviewDriverChoice;
  default_sandbox_tier: SandboxChoice;
  max_concurrency: number;
  claude_bin: string;
  codex_bin: string;
  gemini_bin?: string;
  opencode_bin?: string;
  pi_bin?: string;
  cursor_bin?: string;
  claude_keep_user_mcp: boolean;
  codex_keep_user_mcp: boolean;
  gemini_keep_user_mcp?: boolean;
  opencode_keep_user_mcp?: boolean;
  pi_keep_user_mcp?: boolean;
  cursor_keep_user_mcp?: boolean;
  auto_system_proxy: boolean;
  http_proxy: string;
  https_proxy: string;
  all_proxy: string;
  no_proxy: string;
  default_verify_program: string;
  default_verify_args: string[];
  workflows: WorkflowPreset[];
  bots?: BotProfile[];
  superagent_router_mode?: SuperAgentRouterMode;
  superagent_auto_dispatch?: boolean;
  chat_categories?: ChatCategory[];
  chat_groups?: ChatGroup[];
  bot_category_map?: Record<string, string>;
  pinned_channel_ids?: string[];
}

export interface SettingsResponse {
  settings: UserSettings;
  settings_path: string;
  installed_clis: string[];
  detected_editors: DetectedEditor[];
  kernel_locks: KernelLocks;
}

export interface SaveSettingsResponse {
  ok: boolean;
  settings: UserSettings;
}

export interface RedetectResponse {
  ok: boolean;
  installed_clis: string[];
  detected_editors: DetectedEditor[];
}
