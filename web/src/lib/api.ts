import type {
  MailFinal,
  ConnectionsView,
  DevicesView,
  EngineLimit,
  EngineModel,
  LinearSyncView,
  ChatPlan,
  ContextReport,
  RunPage,
  MessengerKind,
  MessengerLink,
  MessengerLogin,
  ApiConnectionTestResult,
  ApiVendorId,
  ApprovalCardData,
  ArbiterCommandBody,
  RulesPageData,
  LogsTailResponse,
  TrackerIssuesResponse,
  TrackerProviderId,
  TrackerTestResult,
  BotMemoryResponse,
  BotWorkspaceFileContent,
  BotWorkspaceListing,
  BotWorkspaceSearchResult,
  ChatAttachmentRef,
  ChatStateResponse,
  CloseProjectBody,
  CreateScheduleBody,
  CreateTaskBody,
  CreateTaskResponse,
  DeleteScheduleResponse,
  FollowUpResponse,
  LiveDiffResponse,
  OpenProjectBody,
  PanoramaResponse,
  PreferencesPageData,
  ProjectsResponse,
  QuestionCardData,
  RedetectResponse,
  ReviewResponse,
  RunScheduleNowResponse,
  SaveSettingsResponse,
  ScheduleJobResponse,
  SchedulesResponse,
  SelectProjectBody,
  SendChatMessageBody,
  SettingsResponse,
  SkillsResponse,
  UnifiedInboxResponse,
  UpdateChatOrganizationBody,
  UpdateScheduleBody,
  FirstRun,
  BrokenPlugin,
  InstalledPlugin,
  SkillLook,
  Review,
  ReviewVerdict,
  TaskResult,
  UserSettings,
  VerifyMergeResponse,
  VerifyRecipeBody,
  ViewsSnapshot,
} from "./types";

let runtimeBaseUrl = "";
let runtimeToken: string | null = null;
let runtimeRepoPath: string | null = null;
let runtimeRepoInstanceId: string | null = null;
let runtimeMountGeneration: number | null = null;
const repoBindings = new Map<string, { instanceId: string; mountGen: number }>();

export function setApiRuntimeConfig(config: {
  baseUrl?: string | null;
  token?: string | null;
  repoPath?: string | null;
}): void {
  const rawBase = config.baseUrl?.trim() ?? "";
  runtimeBaseUrl = rawBase.replace(/\/+$/, "");
  if (config.token !== undefined) {
    runtimeToken =
      config.token && config.token.trim().length > 0
        ? config.token.trim()
        : null;
  }
  if (config.repoPath !== undefined) {
    const nextRepo =
      config.repoPath && config.repoPath.trim().length > 0
        ? config.repoPath.trim()
        : null;
    if (nextRepo !== runtimeRepoPath) {
      const cached = nextRepo ? repoBindings.get(nextRepo) : undefined;
      runtimeRepoInstanceId = cached?.instanceId ?? null;
      runtimeMountGeneration = cached?.mountGen ?? null;
    }
    runtimeRepoPath = nextRepo;
  }
}

function isRepoScopedMutation(url: string): boolean {
  // The main chats belong to no project; only what a Bot proposed for one does.
  if (
    url.startsWith("/api/v1/contracts/") ||
    url.startsWith("/api/v1/chat/action-proposals/")
  ) {
    return true;
  }
  if (!url.startsWith("/api/v1/arbiter/")) return false;
  return !(
    url.startsWith("/api/v1/arbiter/settings") ||
    url.startsWith("/api/v1/arbiter/providers/") ||
    url.startsWith("/api/v1/arbiter/trackers/") ||
    url.startsWith("/api/v1/arbiter/mcp/") ||
    url.startsWith("/api/v1/arbiter/logs/") ||
    url.startsWith("/api/v1/arbiter/avatars")
  );
}

function applyRepoBindingHeaders(
  headers: Record<string, string>,
  repoPath?: string | null,
): boolean {
  const effective = (repoPath != null ? repoPath : runtimeRepoPath)?.trim();
  const binding =
    (effective ? repoBindings.get(effective) : undefined) ??
    (repoPath == null && runtimeRepoInstanceId && runtimeMountGeneration !== null
      ? { instanceId: runtimeRepoInstanceId, mountGen: runtimeMountGeneration }
      : undefined);
  if (binding) {
    headers["X-Tomo-Repo-Instance"] = binding.instanceId;
    headers["X-Tomo-Mount-Gen"] = String(binding.mountGen);
    return true;
  }
  return false;
}

function applyRepoHeader(
  headers: Record<string, string>,
  repoPath?: string | null,
): void {
  const effective = repoPath !== undefined ? repoPath : runtimeRepoPath;
  if (effective && effective.trim().length > 0) {
    headers["X-TOMO-Repo"] = encodeURIComponent(effective.trim());
  }
}

function resolveToken(token?: string | null): string | null {
  return token !== undefined ? token : readArbiterToken();
}

export function resolveApiUrl(path: string): string {
  if (!runtimeBaseUrl) return path;
  if (/^https?:\/\//i.test(path)) return path;
  return `${runtimeBaseUrl}${path.startsWith("/") ? path : `/${path}`}`;
}

export function readArbiterToken(): string | null {
  if (runtimeToken) return runtimeToken;
  try {
    const hash = window.location.hash.startsWith("#")
      ? window.location.hash.slice(1)
      : window.location.hash;
    const token = new URLSearchParams(hash).get("token");
    if (token && token.trim().length > 0) {
      return token.trim();
    }
  } catch {
    return null;
  }
  return null;
}

export class ApiError extends Error {
  status: number;
  body: string;

  constructor(status: number, body: string) {
    super(body || `HTTP ${status}`);
    this.name = "ApiError";
    this.status = status;
    this.body = body;
  }
}

async function parseError(res: Response): Promise<string> {
  const text = await res.text().catch(() => "");
  if (!text) return `Request failed with HTTP ${res.status}`;
  try {
    const parsed = JSON.parse(text) as Record<string, unknown>;
    if (typeof parsed.error === "string" && parsed.error.trim()) {
      return parsed.error;
    }
    if (typeof parsed.message === "string" && parsed.message.trim()) {
      return parsed.message;
    }
  } catch {
    // Plain text error body.
  }
  return text;
}

async function getJson<T>(
  url: string,
  signal?: AbortSignal,
  token?: string | null,
  repoPath?: string | null,
): Promise<T> {
  const headers: Record<string, string> = { Accept: "application/json" };
  const authToken = resolveToken(token);
  if (authToken) {
    headers["X-ADE-Arbiter-Token"] = authToken;
  }
  applyRepoHeader(headers, repoPath);
  const res = await fetch(resolveApiUrl(url), {
    method: "GET",
    headers,
    cache: "no-store",
    signal,
  });
  if (!res.ok) {
    throw new ApiError(res.status, await parseError(res));
  }
  return (await res.json()) as T;
}

async function sendJson<T>(
  method: "POST" | "PUT" | "DELETE",
  url: string,
  token: string | null,
  body?: unknown,
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<T> {
  const headers: Record<string, string> = {
    Accept: "application/json",
  };
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
  }
  const authToken = resolveToken(token);
  if (authToken) {
    headers["X-ADE-Arbiter-Token"] = authToken;
  }
  applyRepoHeader(headers, repoPath);
  if (isRepoScopedMutation(url)) {
    const attached = applyRepoBindingHeaders(headers, repoPath);
    if (!attached && authToken) {
      try {
        await fetchViews(signal, repoPath ?? undefined);
      } catch {
        // Let the server return its explicit 409/auth error if binding cannot be fetched.
      }
      applyRepoBindingHeaders(headers, repoPath);
    }
  }
  const res = await fetch(resolveApiUrl(url), {
    method,
    headers,
    body: body !== undefined ? JSON.stringify(body) : undefined,
    signal,
  });
  if (!res.ok) {
    throw new ApiError(res.status, await parseError(res));
  }
  const text = await res.text();
  if (!text) {
    return {} as T;
  }
  try {
    return JSON.parse(text) as T;
  } catch {
    return { ok: true } as T;
  }
}

function postJson<T>(
  url: string,
  token: string | null,
  body: unknown,
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<T> {
  return sendJson<T>("POST", url, token, body, repoPath, signal);
}

function putJson<T>(
  url: string,
  token: string | null,
  body: unknown,
  repoPath?: string | null,
): Promise<T> {
  return sendJson<T>("PUT", url, token, body, repoPath);
}

function deleteJson<T>(
  url: string,
  token: string | null,
  repoPath?: string | null,
): Promise<T> {
  return sendJson<T>("DELETE", url, token, undefined, repoPath);
}

export async function fetchViews(
  signal?: AbortSignal,
  repoPath?: string | null,
): Promise<ViewsSnapshot> {
  const headers: Record<string, string> = { Accept: "application/json" };
  applyRepoHeader(headers, repoPath);
  const res = await fetch(resolveApiUrl("/api/v1/query/views"), {
    method: "GET",
    headers,
    signal,
  });
  if (!res.ok) {
    throw new ApiError(res.status, await parseError(res));
  }
  const snap = (await res.json()) as ViewsSnapshot;
  if (snap.repo_instance_id && typeof snap.mount_generation === "number") {
    const key = (repoPath ?? snap.repo_path)?.trim();
    if (key) {
      repoBindings.set(key, {
        instanceId: snap.repo_instance_id,
        mountGen: snap.mount_generation,
      });
    }
    if (!runtimeRepoPath || snap.repo_path === runtimeRepoPath) {
      runtimeRepoInstanceId = snap.repo_instance_id;
      runtimeMountGeneration = snap.mount_generation;
    }
  }
  return snap;
}

export function confirmBotProposal(
  token: string | null,
  proposalId: string,
  repoPath?: string | null,
): Promise<{ ok: boolean; proposal_id: string; bot_id?: string }> {
  return postJson(
    `/api/v1/arbiter/bots/proposals/${encodeURIComponent(proposalId)}/confirm`,
    token,
    {},
    repoPath,
  );
}

export async function fetchSettings(
  token?: string | null,
  signal?: AbortSignal,
): Promise<SettingsResponse> {
  if (token) {
    try {
      return await getJson<SettingsResponse>(
        "/api/v1/arbiter/settings",
        signal,
        token,
      );
    } catch (err) {
      // Fall back to redacted public settings if token is rejected or endpoint unavailable.
      if (err instanceof ApiError && (err.status === 401 || err.status === 403 || err.status === 404)) {
        return getJson<SettingsResponse>("/api/v1/query/settings", signal);
      }
      throw err;
    }
  }
  return getJson<SettingsResponse>("/api/v1/query/settings", signal);
}

export function saveSettings(
  token: string | null,
  settings: UserSettings,
): Promise<SaveSettingsResponse> {
  return putJson<SaveSettingsResponse>(
    "/api/v1/arbiter/settings",
    token,
    settings,
  );
}

export function redetectSettings(
  token: string | null,
): Promise<RedetectResponse> {
  return postJson<RedetectResponse>(
    "/api/v1/arbiter/settings/redetect",
    token,
    {},
  );
}

export function testApiProvider(
  token: string | null,
  body: {
    vendor: ApiVendorId;
    api_key?: string;
    base_url?: string;
    model?: string;
    reasoning_effort?: string;
  },
): Promise<ApiConnectionTestResult> {
  return postJson<ApiConnectionTestResult>(
    "/api/v1/arbiter/providers/test",
    token,
    body,
  );
}

export function fetchTrackerIssues(
  token: string | null,
  params: { provider: TrackerProviderId; query?: string; state?: string },
): Promise<TrackerIssuesResponse> {
  const qs = new URLSearchParams({ provider: params.provider });
  if (params.query) qs.set("query", params.query);
  if (params.state) qs.set("state", params.state);
  return getJson<TrackerIssuesResponse>(
    `/api/v1/arbiter/trackers/issues?${qs.toString()}`,
    undefined,
    token ?? undefined,
  );
}

export function testTrackerProvider(
  token: string | null,
  body: { provider: TrackerProviderId; api_key?: string; team_or_repo?: string },
): Promise<TrackerTestResult> {
  return postJson<TrackerTestResult>(
    "/api/v1/arbiter/trackers/test",
    token,
    body,
  );
}

export function fetchLogsTail(
  token: string | null,
  lines = 200,
): Promise<LogsTailResponse> {
  return getJson<LogsTailResponse>(
    `/api/v1/arbiter/logs/tail?lines=${lines}`,
    undefined,
    token ?? undefined,
  );
}

export function openLogsDir(
  token: string | null,
): Promise<{ ok: boolean; logs_dir: string }> {
  return postJson<{ ok: boolean; logs_dir: string }>(
    "/api/v1/arbiter/logs/open",
    token,
    {},
  );
}

/** Writes the logs into one file in the folder for downloads and shows it there. */
export function exportLogs(token: string | null): Promise<{ path: string }> {
  return postJson<{ path: string }>("/api/v1/arbiter/logs/export", token, {});
}

export function fetchLiveDiff(
  attemptId: number,
  signal?: AbortSignal,
): Promise<LiveDiffResponse> {
  return getJson<LiveDiffResponse>(
    `/api/v1/query/attempts/${attemptId}/live-diff`,
    signal,
  );
}

export function createTask(
  token: string | null,
  body: CreateTaskBody,
): Promise<CreateTaskResponse> {
  return postJson<CreateTaskResponse>("/api/v1/arbiter/tasks", token, body);
}

export function sendFollowUp(
  token: string | null,
  attemptId: number,
  body: { prompt: string; driver?: string },
  signal?: AbortSignal,
): Promise<FollowUpResponse> {
  return postJson<FollowUpResponse>(
    `/api/v1/arbiter/attempts/${attemptId}/followup`,
    token,
    body,
    undefined,
    signal,
  );
}

export function requestReview(
  token: string | null,
  attemptId: number,
  reviewerDriver?: string,
  reviewerBotId?: string,
): Promise<ReviewResponse> {
  const payload: Record<string, string> = {};
  if (reviewerDriver) payload.reviewer_driver = reviewerDriver;
  if (reviewerBotId) payload.reviewer_bot_id = reviewerBotId;
  return postJson<ReviewResponse>(
    `/api/v1/arbiter/attempts/${attemptId}/review`,
    token,
    payload,
  );
}

export function verifyAndMerge(
  token: string | null,
  attemptId: number,
  opts?: {
    sandbox_tier?: string;
    verify_recipe?: VerifyRecipeBody;
    expected_revision?: number;
  },
  repoPath?: string | null,
): Promise<VerifyMergeResponse> {
  return postJson<VerifyMergeResponse>(
    `/api/v1/arbiter/attempts/${attemptId}/verify-merge`,
    token,
    opts ?? {},
    repoPath,
  );
}

export function sendCommand(
  token: string | null,
  body: ArbiterCommandBody,
  repoPath?: string | null,
): Promise<Record<string, unknown>> {
  return postJson<Record<string, unknown>>(
    "/api/v1/arbiter/command",
    token,
    body,
    repoPath,
  );
}

export function getApprovalCard(
  token: string | null,
  attemptId: number,
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<ApprovalCardData> {
  return getJson<ApprovalCardData>(
    `/api/v1/arbiter/attempts/${attemptId}/approval-card`,
    signal,
    token,
    repoPath,
  );
}

export function getRulesPage(
  token: string | null,
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<RulesPageData> {
  return getJson<RulesPageData>("/api/v1/arbiter/rules", signal, token, repoPath);
}

export function getPanorama(
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<PanoramaResponse> {
  return getJson<PanoramaResponse>(
    "/api/v1/query/panorama",
    signal,
    undefined,
    repoPath,
  );
}

export function getQuestionCard(
  token: string | null,
  attemptId: number,
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<QuestionCardData> {
  return getJson<QuestionCardData>(
    `/api/v1/arbiter/attempts/${attemptId}/question`,
    signal,
    token,
    repoPath,
  );
}

export function getPreferences(
  token: string | null,
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<PreferencesPageData> {
  return getJson<PreferencesPageData>(
    "/api/v1/arbiter/preferences",
    signal,
    token,
    repoPath,
  );
}

export function openEditor(
  token: string | null,
  workspaceId: number,
  mode: "read_only" | "take_over",
): Promise<Record<string, unknown>> {
  return postJson<Record<string, unknown>>(
    "/api/v1/arbiter/open-editor",
    token,
    { workspace_id: workspaceId, mode },
  );
}

export function getChatState(
  token?: string | null,
  signal?: AbortSignal,
): Promise<ChatStateResponse> {
  return getJson<ChatStateResponse>("/api/v1/chat/state", signal, token);
}

/** Hands a message to the chat. The Bot answers later; its turn shows up in the chat state. */
export function sendChatMessage(
  token: string | null,
  channelId: string,
  body: SendChatMessageBody,
): Promise<{ ok: boolean }> {
  return postJson(
    `/api/v1/chat/channels/${encodeURIComponent(channelId)}/messages`,
    token,
    body,
    null,
  );
}

/** Stops the turn that runs in a chat. */
export function stopChatTurn(
  token: string | null,
  channelId: string,
): Promise<{ ok: boolean; cancelled: boolean }> {
  return postJson(
    `/api/v1/chat/channels/${encodeURIComponent(channelId)}/messages/cancel`,
    token,
    {},
    null,
  );
}

/** Lets the Bot answer the messages again whose turn failed or was stopped. */
export function retryChatTurn(
  token: string | null,
  channelId: string,
): Promise<{ ok: boolean }> {
  return postJson(
    `/api/v1/chat/channels/${encodeURIComponent(channelId)}/retry`,
    token,
    {},
    null,
  );
}

/** Where and how a picture for an avatar is sent. */
export function avatarUploadTarget(token: string, type: string): { url: string; headers: Record<string, string> } {
  return {
    url: resolveApiUrl("/api/v1/arbiter/avatars"),
    headers: { "Content-Type": type || "application/octet-stream", "x-ade-arbiter-token": token },
  };
}

export function updateChatOrganization(
  token: string | null,
  body: UpdateChatOrganizationBody,
): Promise<{ ok: boolean }> {
  return putJson<{ ok: boolean }>("/api/v1/chat/organization", token, body);
}

export function fetchProjects(
  signal?: AbortSignal,
  token?: string | null,
): Promise<ProjectsResponse> {
  return getJson<ProjectsResponse>("/api/v1/projects", signal, token, null);
}

export function openProject(
  token: string | null,
  body: OpenProjectBody,
): Promise<Record<string, unknown>> {
  return postJson<Record<string, unknown>>(
    "/api/v1/projects/open",
    token,
    body,
    null,
  );
}

export function selectProject(
  token: string | null,
  body: SelectProjectBody,
): Promise<Record<string, unknown>> {
  return postJson<Record<string, unknown>>(
    "/api/v1/projects/select",
    token,
    body,
    null,
  );
}

export function closeProject(
  token: string | null,
  body: CloseProjectBody,
): Promise<Record<string, unknown>> {
  return postJson<Record<string, unknown>>(
    "/api/v1/projects/close",
    token,
    body,
    null,
  );
}

export function fetchUnifiedInbox(
  signal?: AbortSignal,
  token?: string | null,
): Promise<UnifiedInboxResponse> {
  return getJson<UnifiedInboxResponse>(
    "/api/v1/query/inbox/unified",
    signal,
    token,
    null,
  );
}

export function fetchSchedules(
  signal?: AbortSignal,
  token?: string | null,
): Promise<SchedulesResponse> {
  return getJson<SchedulesResponse>("/api/v1/schedules", signal, token, null);
}

export function createSchedule(
  token: string | null,
  body: CreateScheduleBody,
): Promise<ScheduleJobResponse> {
  return postJson<ScheduleJobResponse>("/api/v1/schedules", token, body, null);
}

export function updateSchedule(
  token: string | null,
  id: string,
  body: UpdateScheduleBody,
): Promise<ScheduleJobResponse> {
  return putJson<ScheduleJobResponse>(
    `/api/v1/schedules/${encodeURIComponent(id)}`,
    token,
    body,
    null,
  );
}

export function deleteSchedule(
  token: string | null,
  id: string,
): Promise<DeleteScheduleResponse> {
  return deleteJson<DeleteScheduleResponse>(
    `/api/v1/schedules/${encodeURIComponent(id)}`,
    token,
    null,
  );
}

export function runScheduleNow(
  token: string | null,
  id: string,
): Promise<RunScheduleNowResponse> {
  return postJson<RunScheduleNowResponse>(
    `/api/v1/schedules/${encodeURIComponent(id)}/run-now`,
    token,
    {},
    null,
  );
}

export function fetchBotMemory(
  botId: string,
  token?: string | null,
  signal?: AbortSignal,
): Promise<BotMemoryResponse> {
  return getJson<BotMemoryResponse>(
    `/api/v1/bots/${encodeURIComponent(botId)}/memory`,
    signal,
    token,
    null,
  );
}

export function saveBotMemory(
  token: string | null,
  botId: string,
  content: string,
): Promise<BotMemoryResponse> {
  return putJson<BotMemoryResponse>(
    `/api/v1/bots/${encodeURIComponent(botId)}/memory`,
    token,
    { content },
    null,
  );
}

/** Appends a note to the Bot's MEMORY.md. `channelId` also posts a `remembered` card there. */
export function appendBotMemory(
  botId: string,
  note: string,
  token: string | null,
  channelId?: string,
): Promise<BotMemoryResponse> {
  return postJson<BotMemoryResponse>(
    `/api/v1/bots/${encodeURIComponent(botId)}/memory/append`,
    token,
    { note, channel_id: channelId },
    null,
  );
}

export function listSkills(
  signal?: AbortSignal,
  token?: string | null,
  botId?: string | null,
): Promise<SkillsResponse> {
  const query =
    botId && botId.trim().length > 0
      ? `?bot_id=${encodeURIComponent(botId.trim())}`
      : "";
  return getJson<SkillsResponse>(`/api/v1/skills${query}`, signal, token, null);
}

export function fetchBotWorkspace(
  botId: string,
  token?: string | null,
  signal?: AbortSignal,
): Promise<BotWorkspaceListing> {
  return getJson<BotWorkspaceListing>(
    `/api/v1/bots/${encodeURIComponent(botId)}/workspace`,
    signal,
    token,
    null,
  );
}

export function fetchBotWorkspaceFile(
  botId: string,
  path: string,
  token?: string | null,
  signal?: AbortSignal,
): Promise<BotWorkspaceFileContent> {
  return getJson<BotWorkspaceFileContent>(
    `/api/v1/bots/${encodeURIComponent(botId)}/workspace/file?path=${encodeURIComponent(path)}`,
    signal,
    token,
    null,
  );
}

export function saveBotWorkspaceFile(
  token: string | null,
  botId: string,
  path: string,
  content: string,
): Promise<BotWorkspaceFileContent> {
  return putJson<BotWorkspaceFileContent>(
    `/api/v1/bots/${encodeURIComponent(botId)}/workspace/file`,
    token,
    { path, content },
    null,
  );
}

export function deleteBotWorkspaceFile(
  token: string | null,
  botId: string,
  path: string,
): Promise<{ deleted: string }> {
  return deleteJson<{ deleted: string }>(
    `/api/v1/bots/${encodeURIComponent(botId)}/workspace/file?path=${encodeURIComponent(path)}`,
    token,
    null,
  );
}

export function searchBotWorkspace(
  botId: string,
  query: string,
  token?: string | null,
  signal?: AbortSignal,
): Promise<BotWorkspaceSearchResult> {
  return getJson<BotWorkspaceSearchResult>(
    `/api/v1/bots/${encodeURIComponent(botId)}/workspace/search?q=${encodeURIComponent(query)}`,
    signal,
    token,
    null,
  );
}

export function openBotWorkspaceDir(
  token: string | null,
  botId: string,
): Promise<{ ok: boolean; path: string }> {
  return postJson<{ ok: boolean; path: string }>(
    `/api/v1/bots/${encodeURIComponent(botId)}/workspace/open`,
    token,
    {},
    null,
  );
}

export async function uploadChatAttachment(
  token: string | null,
  file: File,
  repoPath?: string | null,
): Promise<ChatAttachmentRef> {
  const headers: Record<string, string> = {
    "Content-Type": file.type || "application/octet-stream",
    "X-TOMO-Filename": encodeURIComponent(file.name || "attachment"),
  };
  const authToken = resolveToken(token);
  if (authToken) {
    headers["X-ADE-Arbiter-Token"] = authToken;
  }
  applyRepoHeader(headers, repoPath);
  const res = await fetch(resolveApiUrl("/api/v1/chat/attachments"), {
    method: "POST",
    headers,
    body: await file.arrayBuffer(),
  });
  if (!res.ok) {
    throw new ApiError(res.status, await parseError(res));
  }
  return (await res.json()) as ChatAttachmentRef;
}

export function chatAttachmentUrl(file: string): string {
  return resolveApiUrl(`/api/v1/chat/attachments/${encodeURIComponent(file)}`);
}

export async function fetchChatAttachmentBlob(
  url: string,
  token?: string | null,
  repoPath?: string | null,
  signal?: AbortSignal,
): Promise<Blob> {
  const headers: Record<string, string> = {};
  const authToken = resolveToken(token);
  if (authToken) {
    headers["X-ADE-Arbiter-Token"] = authToken;
  }
  applyRepoHeader(headers, repoPath);
  const res = await fetch(resolveApiUrl(url), {
    method: "GET",
    headers,
    cache: "no-store",
    signal,
  });
  if (!res.ok) {
    throw new ApiError(res.status, await parseError(res));
  }
  return res.blob();
}

export function wsReadonlyUrl(repoPath?: string | null): string {
  const effective = repoPath !== undefined ? repoPath : runtimeRepoPath;
  const query =
    effective && effective.trim().length > 0
      ? `?repo=${encodeURIComponent(effective.trim())}`
      : "";
  return socketUrl(`/ws/readonly${query}`);
}

export function callUrl(bot: string) {
  return socketUrl(`/api/v1/voice/call?bot=${encodeURIComponent(bot)}`);
}

function socketUrl(path: string) {
  const url = new URL(resolveApiUrl(path), window.location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  return url.href;
}

export function testMcpServer(
  token: string | null,
  body: {
    id: string;
    name: string;
    transport: import("./types").McpTransport;
    command: string;
    args: string[];
    url: string;
    env: Record<string, string>;
  },
): Promise<import("./types").McpProbeResult> {
  return postJson<import("./types").McpProbeResult>(
    "/api/v1/arbiter/mcp/test",
    token,
    body,
    null,
  );
}

export function compactChatChannel(
  token: string | null,
  channelId: string,
  force = true,
): Promise<import("./types").CompactChannelResponse> {
  return postJson<import("./types").CompactChannelResponse>(
    "/api/v1/chat/compact",
    token,
    { channel_id: channelId, force },
    null,
  );
}

/** Clears the channel's context without a summary. Messages stay in the history. */
export function resetChatChannel(
  token: string | null,
  channelId: string,
  command: import("./types").ContextResetCommand,
): Promise<import("./types").ResetChatResponse> {
  return postJson<import("./types").ResetChatResponse>(
    "/api/v1/chat/reset",
    token,
    { channel_id: channelId, command },
    null,
  );
}

export function restoreChatContext(
  token: string | null,
  channelId: string,
  messageId: number,
): Promise<import("./types").RestoreChatContextResponse> {
  return postJson<import("./types").RestoreChatContextResponse>(
    "/api/v1/chat/restore-context",
    token,
    { channel_id: channelId, message_id: messageId },
    null,
  );
}

export function confirmActionProposal(
  token: string | null,
  proposalId: string,
  repoPath?: string | null,
): Promise<import("./types").ActionProposalResponse> {
  return postJson<import("./types").ActionProposalResponse>(
    `/api/v1/chat/action-proposals/${encodeURIComponent(proposalId)}/confirm`,
    token,
    undefined,
    repoPath,
  );
}

export function dismissActionProposal(
  token: string | null,
  proposalId: string,
  repoPath?: string | null,
): Promise<import("./types").ActionProposalResponse> {
  return postJson<import("./types").ActionProposalResponse>(
    `/api/v1/chat/action-proposals/${encodeURIComponent(proposalId)}/dismiss`,
    token,
    undefined,
    repoPath,
  );
}

export function searchGlobal(
  q: string,
  token?: string | null,
  opts?: { kind?: string; botId?: string; limit?: number; signal?: AbortSignal },
): Promise<import("./types").GlobalSearchResponse> {
  const params = new URLSearchParams();
  params.set("q", q);
  if (opts?.kind) params.set("kind", opts.kind);
  if (opts?.botId) params.set("bot_id", opts.botId);
  if (typeof opts?.limit === "number") params.set("limit", String(opts.limit));
  return getJson<import("./types").GlobalSearchResponse>(
    `/api/v1/search?${params.toString()}`,
    opts?.signal,
    token,
    null,
  );
}

export function openSettingsDir(
  token: string | null,
): Promise<{ ok: boolean; dir: string }> {
  return postJson<{ ok: boolean; dir: string }>(
    "/api/v1/arbiter/settings/open-dir",
    token,
    {},
    null,
  );
}

export function gcWorkItemWorkspaces(
  token: string | null,
  workItemId: number,
  repoPath: string | null,
): Promise<{ ok: boolean; reclaimed: number; skipped: string[] }> {
  return postJson<{ ok: boolean; reclaimed: number; skipped: string[] }>(
    `/api/v1/arbiter/work-items/${workItemId}/gc`,
    token,
    {},
    repoPath,
  );
}

export function deleteWorkItemRecord(
  token: string | null,
  workItemId: number,
  repoPath: string | null,
): Promise<{
  ok: boolean;
  work_item_id: number;
  reclaimed: number;
  skipped: string[];
}> {
  return deleteJson<{
    ok: boolean;
    work_item_id: number;
    reclaimed: number;
    skipped: string[];
  }>(`/api/v1/arbiter/work-items/${workItemId}`, token, repoPath);
}

export function createProject(
  token: string | null,
  name: string,
  setActive = true,
): Promise<{
  ok: boolean;
  name: string;
  repo_path: string;
  active_repo_path: string;
  projects: import("./types").ProjectSummary[];
}> {
  return postJson(
    "/api/v1/projects/create",
    token,
    { name, set_active: setActive },
    null,
  );
}

export function adoptWorkItemOption(
  token: string | null,
  workItemId: number,
  attemptId: number,
  repoPath: string,
  reclaimWinnerWorkspace = false,
  opts?: {
    expectedRevision?: number;
    expectedRepoPath?: string;
    comparisonMessageId?: number;
  },
): Promise<{
  ok: boolean;
  work_item_id: number;
  adopted_attempt_id: number;
  reclaimed_siblings: number;
  retained_for_merge?: boolean;
  contract_path?: string | null;
  revealed_bot_name?: string | null;
  revealed_driver: string;
}> {
  return postJson(
    `/api/v1/arbiter/work-items/${workItemId}/adopt`,
    token,
    {
      attempt_id: attemptId,
      reclaim_winner_workspace: reclaimWinnerWorkspace,
      expected_revision: opts?.expectedRevision,
      expected_repo_path: opts?.expectedRepoPath ?? repoPath,
      comparison_message_id: opts?.comparisonMessageId,
    },
    repoPath,
  );
}

export function listSharedContracts(
  token: string | null,
  repoPath: string | null,
): Promise<{ contracts: import("./types").SharedContractSummary[] }> {
  return getJson(
    "/api/v1/contracts",
    undefined,
    token,
    repoPath,
  );
}

export function getSharedContract(
  token: string | null,
  contractId: string,
  repoPath: string | null,
): Promise<import("./types").SharedContractDetail> {
  return getJson(
    `/api/v1/contracts/${encodeURIComponent(contractId)}`,
    undefined,
    token,
    repoPath,
  );
}

export function saveSharedContract(
  token: string | null,
  contractId: string,
  content: string,
  repoPath: string | null,
  expectedSha256?: string | null,
): Promise<import("./types").SharedContractDetail> {
  return putJson(
    `/api/v1/contracts/${encodeURIComponent(contractId)}`,
    token,
    {
      content,
      expected_sha256: expectedSha256 ?? undefined,
    },
    repoPath,
  );
}

export function getIntegrationSyncStatus(
  token: string | null,
  repoPath: string | null,
): Promise<import("./types").IntegrationSyncStatus> {
  return getJson("/api/v1/integration/sync-status", undefined, token, repoPath);
}

export function syncIntegrationToMain(
  token: string | null,
  repoPath: string | null,
  expected?: { expected_integration_oid?: string; expected_main_oid?: string },
): Promise<{
  ok: boolean;
  already_synced?: boolean;
  work_item_id?: number;
  attempt_id?: number;
  previous_main_oid: string;
  new_main_oid: string;
  outcome?: string;
  detail?: string;
}> {
  return postJson(
    "/api/v1/integration/sync-main",
    token,
    expected ?? {},
    repoPath,
  );
}

export function getPermissionPresets(
  token: string | null,
  repoPath: string | null,
  sessionKey?: string | null,
): Promise<import("./types").PresetsResponse> {
  const path = sessionKey
    ? `/api/v1/arbiter/presets?session_key=${encodeURIComponent(sessionKey)}`
    : "/api/v1/arbiter/presets";
  return getJson(path, undefined, token, repoPath);
}

export function updatePermissionPreset(
  token: string | null,
  repoPath: string | null,
  body: {
    scope: "global" | "session";
    preset: import("./types").PermissionPresetId;
    session_key?: string | null;
    apply_policy_ceiling?: boolean;
  },
): Promise<{ ok: boolean; scope: string; preset: string }> {
  return putJson("/api/v1/arbiter/presets", token, body, repoPath);
}

export function addExtraWritableDir(
  token: string | null,
  repoPath: string | null,
  path: string,
): Promise<{ ok: boolean; added: string; extra_writable_dirs: string[] }> {
  return postJson("/api/v1/arbiter/writable-dirs", token, { path }, repoPath);
}

export function removeExtraWritableDir(
  token: string | null,
  repoPath: string | null,
  path: string,
): Promise<{ ok: boolean; extra_writable_dirs: string[] }> {
  return deleteJsonWithBody(
    "/api/v1/arbiter/writable-dirs",
    token,
    { path },
    repoPath,
  );
}

export function listUntrustedMemories(
  token: string | null,
  repoPath: string | null,
  botId: string,
): Promise<{
  ok: boolean;
  bot_id: string;
  files: import("./types").UntrustedMemoryFile[];
}> {
  return getJson(
    `/api/v1/arbiter/bots/${encodeURIComponent(botId)}/untrusted-memories`,
    undefined,
    token,
    repoPath,
  );
}

export function deleteUntrustedMemories(
  token: string | null,
  repoPath: string | null,
  botId: string,
  relPaths: string[],
): Promise<{ ok: boolean; bot_id: string; deleted: number }> {
  return deleteJsonWithBody(
    `/api/v1/arbiter/bots/${encodeURIComponent(botId)}/untrusted-memories`,
    token,
    { rel_paths: relPaths },
    repoPath,
  );
}

async function deleteJsonWithBody<T>(
  path: string,
  token: string | null,
  body: unknown,
  repoPath: string | null,
): Promise<T> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
  };
  if (token) headers["X-ADE-Arbiter-Token"] = token;
  if (repoPath) headers["X-TOMO-Repo"] = repoPath;
  const res = await fetch(resolveApiUrl(path), {
    method: "DELETE",
    headers,
    body: JSON.stringify(body),
  });
  if (!res.ok) {
    const text = await res.text();
    throw new ApiError(res.status, text || res.statusText);
  }
  return (await res.json()) as T;
}

function messengerPath(kind: MessengerKind, botId: string): string {
  return `/api/v1/messengers/${kind}/${encodeURIComponent(botId)}`;
}

export function fetchMessengerLinks(
  token: string | null,
): Promise<{ links: MessengerLink[] }> {
  return getJson("/api/v1/messengers", undefined, token, null);
}

export function setMessengerReports(
  token: string | null,
  link: MessengerLink,
  allReports: boolean,
): Promise<{ links: MessengerLink[] }> {
  const body = { all_reports: allReports };
  return putJson(messengerPath(link.kind, link.bot_id), token, body, null);
}

export function removeMessengerLink(
  token: string | null,
  link: MessengerLink,
): Promise<{ links: MessengerLink[] }> {
  return deleteJson(messengerPath(link.kind, link.bot_id), token, null);
}

export function startMessengerLogin(
  token: string | null,
  kind: MessengerKind,
  botId: string,
): Promise<MessengerLogin> {
  return postJson(`${messengerPath(kind, botId)}/login`, token, {}, null);
}

export function fetchMessengerLogin(
  token: string | null,
  kind: MessengerKind,
  botId: string,
): Promise<MessengerLogin> {
  return getJson(`${messengerPath(kind, botId)}/login`, undefined, token, null);
}

export function sendMessengerCode(
  token: string | null,
  kind: MessengerKind,
  botId: string,
  code: string,
): Promise<MessengerLogin> {
  return postJson(`${messengerPath(kind, botId)}/login/code`, token, { code }, null);
}

export function cancelMessengerLogin(
  token: string | null,
  kind: MessengerKind,
  botId: string,
): Promise<{ ok: boolean }> {
  return deleteJson(`${messengerPath(kind, botId)}/login`, token, null);
}

export function fetchChannelContext(
  token: string | null,
  channelId: string,
  signal?: AbortSignal,
): Promise<ContextReport> {
  const url = `/api/v1/chat/channels/${encodeURIComponent(channelId)}/context`;
  return getJson(url, signal, token, null);
}

/** Finds tasks that are over, the latest first. */
export function findRuns(
  token: string | null,
  wanted: { channel: string; q: string; project?: string; offset: number; limit: number },
  signal?: AbortSignal,
): Promise<RunPage> {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(wanted)) {
    if (value !== undefined && value !== "") query.set(key, String(value));
  }
  return getJson(`/api/v1/chat/runs?${query}`, signal, token, null);
}

export interface PlanBody {
  title: string;
  note: string;
  repo_path: string | null;
}

export function createPlan(
  token: string | null,
  body: PlanBody & { channel_id: string },
): Promise<{ plan: ChatPlan }> {
  return postJson("/api/v1/chat/plans", token, body, null);
}

export function updatePlan(
  token: string | null,
  id: number,
  body: PlanBody,
): Promise<{ plan: ChatPlan }> {
  return putJson(`/api/v1/chat/plans/${id}`, token, body, null);
}

export function deletePlan(token: string | null, id: number): Promise<{ ok: boolean }> {
  return deleteJson(`/api/v1/chat/plans/${id}`, token, null);
}

export function startPlan(token: string | null, id: number): Promise<{ ok: boolean }> {
  return postJson(`/api/v1/chat/plans/${id}/start`, token, {}, null);
}

export function fetchLinearSync(token: string | null): Promise<LinearSyncView> {
  return getJson("/api/v1/linear", undefined, token, null);
}

/** `team: null` turns the sync of a project off. */
export function setLinearSync(
  token: string | null,
  body: { repo_path: string; team: string | null; name: string },
): Promise<LinearSyncView> {
  return putJson("/api/v1/linear", token, body, null);
}

/** Lists of models that the kernel has already. */
export function fetchKnownModels(
  token: string | null,
): Promise<{ engines: Record<string, EngineModel[]> }> {
  return getJson("/api/v1/models", undefined, token, null);
}

/** Asks an engine for its models. After a failure the older list comes with the error. */
export function fetchEngineModels(
  token: string | null,
  driver: string,
  refresh: boolean,
): Promise<{ models: EngineModel[]; at_ms: number | null; error?: string }> {
  const path = `/api/v1/models/${encodeURIComponent(driver)}`;
  return getJson(refresh ? `${path}?refresh=true` : path, undefined, token, null);
}

export function fetchEngineLimits(token: string | null): Promise<{ limits: EngineLimit[] }> {
  return getJson("/api/v1/limits", undefined, token, null);
}

/** Lets Tomo use an engine again before the time it noted. */
export function clearEngineLimit(
  token: string | null,
  driver: string,
): Promise<{ limits: EngineLimit[] }> {
  return deleteJson(`/api/v1/limits/${encodeURIComponent(driver)}`, token, null);
}

export function fetchDevices(token: string | null): Promise<DevicesView> {
  return getJson("/api/v1/devices", undefined, token, null);
}

export function changeDevices(
  token: string | null,
  change: { on?: boolean; name?: string },
): Promise<DevicesView> {
  return putJson("/api/v1/devices", token, change, null);
}

/** Makes a code that pairs one other device within ten minutes. */
/** Makes a pairing code. One for a phone comes with its picture. */
export function inviteDevice(
  token: string | null,
  phone = false,
): Promise<{ code: string; qr?: string | null; until_ms: number }> {
  return postJson("/api/v1/devices/code", token, { phone }, null);
}

export function joinDevice(
  token: string | null,
  code: string,
): Promise<{ id: string; devices: DevicesView }> {
  return postJson("/api/v1/devices/join", token, { code }, null);
}

export function forgetDevice(token: string | null, id: string): Promise<DevicesView> {
  return deleteJson(`/api/v1/devices/${encodeURIComponent(id)}`, token, null);
}

/** Addresses of the open projects that have a remote, by folder. */
export function fetchRemotes(token: string | null): Promise<Record<string, string>> {
  return getJson("/api/v1/projects/remotes", undefined, token, null);
}

/** Opens a file that a task handed over, or fetches it from the device where it is. */
export function runFileAction(
  token: string | null,
  runId: number,
  index: number,
  action: "open" | "reveal" | "fetch",
): Promise<{ path: string }> {
  return postJson(`/api/v1/chat/runs/${runId}/files/${index}`, token, { action }, null);
}

/** A task by its number in the chats, or by its number in a project. */
interface ResultOf {
  run?: number;
  repo?: string;
  item?: number;
}

function resultQuery(of: ResultOf): URLSearchParams {
  const query = new URLSearchParams();
  if (of.run !== undefined) query.set("run", String(of.run));
  else {
    query.set("repo", of.repo ?? "");
    query.set("item", String(of.item ?? ""));
  }
  return query;
}

export function fetchResult(
  token: string | null,
  of: ResultOf,
  signal?: AbortSignal,
): Promise<TaskResult> {
  return getJson(`/api/v1/results?${resultQuery(of)}`, signal, token, null);
}

async function getBytes(
  url: string,
  token: string | null,
  signal?: AbortSignal,
): Promise<{ bytes: ArrayBuffer; type: string }> {
  const headers: Record<string, string> = {};
  const authToken = resolveToken(token);
  if (authToken) headers["X-ADE-Arbiter-Token"] = authToken;
  const res = await fetch(resolveApiUrl(url), { headers, cache: "no-store", signal });
  if (!res.ok) throw new ApiError(res.status, await parseError(res));
  return { bytes: await res.arrayBuffer(), type: res.headers.get("content-type") ?? "" };
}

export async function fetchResultContent(
  token: string | null,
  of: ResultOf,
  which: { file: number } | { path: string } | { try: number },
  signal?: AbortSignal,
): Promise<{ bytes: ArrayBuffer; type: string }> {
  const query = resultQuery(of);
  if ("file" in which) query.set("file", String(which.file));
  else if ("try" in which) query.set("try", String(which.try));
  else query.set("path", which.path);
  return getBytes(`/api/v1/results/content?${query}`, token, signal);
}

/** Opens a page or a film of a result at an address of its own, to show it here. */
export function previewResult(
  token: string | null,
  of: ResultOf,
  which: { file: number } | { path: string },
): Promise<{ url?: string; needs_build?: boolean }> {
  const { run, repo, item } = of;
  return postJson("/api/v1/results/preview", token, { ...(run !== undefined ? { run } : { repo, item }), ...which }, null);
}

/** Opens a file of a result with the program for its type, or shows it in its folder. */
export function openResultFile(
  token: string | null,
  of: ResultOf,
  which: { file: number } | { path: string },
  reveal: boolean,
): Promise<{ path: string }> {
  const { run, repo, item } = of;
  const target = run !== undefined ? { run } : { repo, item };
  return postJson("/api/v1/results", token, { ...target, ...which, reveal }, null);
}

/** Starts to take the work of a task out of the main branch, or to bring it back. */
export function undoResult(
  token: string | null,
  of: ResultOf,
  options: { redo?: boolean; force?: boolean },
): Promise<{ ok: boolean }> {
  const { run, repo, item } = of;
  const target = run !== undefined ? { run } : { repo, item };
  return postJson("/api/v1/results/undo", token, { ...target, ...options }, null);
}

export function fetchFirstRun(token: string | null): Promise<FirstRun> {
  return getJson("/api/v1/first-run", undefined, token, null);
}

/** Lets the first Bot greet the user. Nothing happens when they know each other already. */
export function beginFirstRun(token: string | null, language: string): Promise<{ begun: boolean }> {
  return postJson("/api/v1/first-run", token, { language }, null);
}

/** Sets the engine of the first Bot, which then goes on with the introduction. */
export function chooseFirstEngine(
  token: string | null,
  driver: string,
  language: string,
): Promise<{ ok: boolean }> {
  return postJson("/api/v1/first-run/engine", token, { driver, language }, null);
}

export function dropBotDraft(token: string | null, id: number): Promise<{ ok: boolean }> {
  return deleteJson(`/api/v1/chat/bot-drafts/${id}`, token, null);
}

export function fetchPlugins(token: string | null): Promise<{ plugins: (InstalledPlugin | BrokenPlugin)[] }> {
  return getJson("/api/v1/plugins", undefined, token, null);
}

export function changePlugin(
  token: string | null,
  id: string,
  change: { enabled?: boolean; sidebar?: boolean; bots?: string[]; approve?: string[] },
): Promise<{ ok: boolean }> {
  return putJson(`/api/v1/plugins/${encodeURIComponent(id)}`, token, change, null);
}

/** Opens a page of a plugin on a port of its own. */
export function openPluginPage(token: string | null, id: string, panel: string): Promise<{ url: string; methods: string[] }> {
  return postJson(`/api/v1/plugins/${encodeURIComponent(id)}/page`, token, { panel }, null);
}

/** Passes on what a page of a plugin asks for. The kernel decides whether it gets it. */
export function callPlugin(token: string | null, id: string, method: string, params: unknown): Promise<{ result: unknown }> {
  return postJson(`/api/v1/plugins/${encodeURIComponent(id)}/call`, token, { method, params }, null);
}

interface SkillSource {
  source: string;
  path: string;
}

/** Shows what a folder or a Git address would bring along. It installs nothing. */
export function lookAtSkill(
  token: string | null,
  { source, path }: SkillSource,
  fresh = false,
): Promise<SkillLook> {
  return postJson("/api/v1/skills/look", token, { source, path, fresh }, null);
}

/** Puts a source into the library, or a newer version of it, and gives it to a Bot. */
export function installSkill(
  token: string | null,
  { source, path }: SkillSource,
  bot?: string,
): Promise<{ id: string }> {
  return postJson("/api/v1/skills/install", token, { source, path, bot }, null);
}

const skillUri = (id: string) => `/api/v1/skills/${encodeURIComponent(id)}`;

export function changeSkill(
  token: string | null,
  id: string,
  change: { global?: boolean; approve?: boolean },
): Promise<{ ok: boolean }> {
  return putJson(skillUri(id), token, change, null);
}

export function removeSkill(token: string | null, id: string, data: boolean): Promise<{ ok: boolean }> {
  return deleteJson(`${skillUri(id)}?data=${data}`, token, null);
}

/** Opens the folder of a skill, or of what it kept for a Bot. */
export function openSkillFolder(token: string | null, id: string, bot?: string): Promise<{ ok: boolean }> {
  return postJson(`${skillUri(id)}/open`, token, { bot }, null);
}

export type SkillSwitch = "on" | "off" | "copy" | "original" | "library";

export function switchSkill(
  token: string | null,
  bot: string,
  id: string,
  to: SkillSwitch,
): Promise<{ id: string }> {
  return putJson(`/api/v1/bots/${encodeURIComponent(bot)}/skills/${encodeURIComponent(id)}`, token, { to }, null);
}

export function fetchConnections(token: string | null): Promise<ConnectionsView> {
  return getJson("/api/v1/connections", undefined, token, null);
}

/** Connects a service. Without a key the user signs in to it in the browser. */
export function startConnection(
  token: string | null,
  service: { name: string; url: string; key?: string },
): Promise<ConnectionsView> {
  return postJson("/api/v1/connections", token, service, null);
}

/** Connects a mailbox. Servers are needed only if they have unusual names. */
export function startMailbox(
  token: string | null,
  mailbox: { address: string; secret: string; imap?: string; smtp?: string },
): Promise<ConnectionsView> {
  return postJson("/api/v1/mailboxes", token, mailbox, null);
}

export function sendMailDraft(token: string | null, id: number, last: MailFinal): Promise<{ ok: boolean }> {
  return postJson(`/api/v1/mail-drafts/${id}/send`, token, last, null);
}

export function dropMailDraft(token: string | null, id: number): Promise<{ ok: boolean }> {
  return deleteJson(`/api/v1/mail-drafts/${id}`, token, null);
}

export function changeConnection(
  token: string | null,
  id: string,
  change: { enabled?: boolean; bots?: string[] },
): Promise<ConnectionsView> {
  return putJson(`/api/v1/connections/${encodeURIComponent(id)}`, token, change, null);
}

export function removeConnection(token: string | null, id: string): Promise<ConnectionsView> {
  return deleteJson(`/api/v1/connections/${encodeURIComponent(id)}`, token, null);
}

export function reopenSignIn(token: string | null, id: string): Promise<ConnectionsView> {
  return postJson(`/api/v1/connections/${encodeURIComponent(id)}/sign-in`, token, {}, null);
}

export function giveUpSignIn(token: string | null, id: string): Promise<ConnectionsView> {
  return deleteJson(`/api/v1/connections/${encodeURIComponent(id)}/sign-in`, token, null);
}

export function fetchReviews(token: string | null): Promise<{ reviews: Review[] }> {
  return getJson("/api/v1/reviews", undefined, token, null);
}

export function fetchReviewPicture(
  token: string | null,
  id: number,
  item: number,
  side: "before" | "after",
): Promise<{ bytes: ArrayBuffer; type: string }> {
  return getBytes(`/api/v1/reviews/${id}/picture?item=${item}&side=${side}`, token);
}

export function decideReviewItem(
  token: string | null,
  id: number,
  item: number,
  verdict: ReviewVerdict,
): Promise<{ ok: boolean }> {
  return putJson(`/api/v1/reviews/${id}`, token, { item, verdict }, null);
}

/** Makes one task of all accepted suggestions, and starts it if asked to. */
export function sendReview(
  token: string | null,
  id: number,
  start: boolean,
  title: string,
): Promise<{ task: number; started: boolean }> {
  return postJson(`/api/v1/reviews/${id}/send`, token, { start, title }, null);
}

export function deleteReview(token: string | null, id: number): Promise<{ ok: boolean }> {
  return deleteJson(`/api/v1/reviews/${id}`, token, null);
}

const speechPath = "/api/v1/voice/speech";

export const desktopSpeech = {
  sentences: (text: string, signal: AbortSignal) =>
    postJson<string[]>(speechPath, readArbiterToken(), { text, split: true }, null, signal),
  async audio(text: string, signal: AbortSignal) {
    const response = await fetch(resolveApiUrl(speechPath), {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-ADE-Arbiter-Token": readArbiterToken() ?? "" },
      body: JSON.stringify({ text }),
      signal,
    });
    if (!response.ok) throw new Error("speech");
    return response.arrayBuffer();
  },
};

export async function testCallVoice(voice: string, apiKey: string, chinese: boolean, signal: AbortSignal) {
  const response = await fetch(resolveApiUrl("/api/v1/voice/test"), {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-ADE-Arbiter-Token": readArbiterToken() ?? "" },
    body: JSON.stringify({ voice, api_key: apiKey, chinese }),
    signal,
  }).catch(() => { throw new Error("network"); });
  if (!response.ok) throw new Error(await response.text());
  return response.arrayBuffer();
}

export interface VoiceModel {
  auto_local: boolean;
  ready: boolean;
  running: boolean;
  failed: boolean;
  bytes: number;
  total: number;
}

const modelPath = "/api/v1/voice/model";
export function voiceModel(action: "status" | "download" | "cancel" = "status") {
  const token = readArbiterToken();
  if (action === "download") return postJson<VoiceModel>(modelPath, token, {}, null);
  if (action === "cancel") return deleteJson<VoiceModel>(modelPath, token, null);
  return getJson<VoiceModel>(modelPath, undefined, token, null);
}
