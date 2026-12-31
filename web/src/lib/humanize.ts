import type { TranslateFn } from "./i18n";
import type { AttentionClass } from "./selectors";
import { waitReasonName } from "./selectors";
import type {
  BlockerReason,
  PanoramaUsage,
  ScheduleKind,
  WaitReason,
} from "./types";

export const ACTIVITY_READ_STORAGE_KEY = "tomo.activity.read";

export function readActivityReadKeys(): Set<string> {
  try {
    const raw = window.localStorage.getItem(ACTIVITY_READ_STORAGE_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return new Set(parsed.filter((x): x is string => typeof x === "string"));
    }
  } catch {
    // Ignore storage errors.
  }
  return new Set();
}

export function writeActivityReadKeys(keys: Set<string>): void {
  try {
    const trimmed = Array.from(keys).slice(-500);
    window.localStorage.setItem(
      ACTIVITY_READ_STORAGE_KEY,
      JSON.stringify(trimmed),
    );
  } catch {
    // Ignore storage errors.
  }
}

export function formatRelativeTime(tsMs: number, t: TranslateFn): string {
  if (!Number.isFinite(tsMs) || tsMs <= 0) return "";
  const diffMs = Math.max(0, Date.now() - tsMs);
  const mins = Math.floor(diffMs / 60000);
  if (mins < 1) return t("time.justNow");
  if (mins < 60) return t("time.minutesAgo", { n: mins });
  const hours = Math.floor(mins / 60);
  if (hours < 24) return t("time.hoursAgo", { n: hours });
  const days = Math.floor(hours / 24);
  return t("time.daysAgo", { n: days });
}

const WEEKDAY_KEYS = [
  "schedule.weekday0",
  "schedule.weekday1",
  "schedule.weekday2",
  "schedule.weekday3",
  "schedule.weekday4",
  "schedule.weekday5",
  "schedule.weekday6",
] as const;

export function formatWeekday(t: TranslateFn, day: number): string {
  return t(WEEKDAY_KEYS[Math.max(0, Math.min(6, day))]);
}

export function formatScheduleKind(t: TranslateFn, kind: ScheduleKind): string {
  if (kind.kind === "interval_minutes") {
    return t("schedule.intervalLabel", { minutes: kind.every_minutes });
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  const time = `${pad(kind.hour)}:${pad(kind.minute)}`;
  return kind.kind === "weekly"
    ? t("schedule.weeklyAt", { day: formatWeekday(t, kind.weekday), time })
    : t("schedule.dailyAt", { time });
}

export function humanizeAttemptSummary(
  t: TranslateFn,
  params: {
    state: string;
    driverState: string;
    verifyOutcome: string;
    isReviewing: boolean;
    hasReviewEvent: boolean;
    reviewerName?: string;
    needsAttention?: boolean;
  },
): {
  text: string;
  category: "decision" | "working" | "issue" | "done";
} {
  const s = params.state.toLowerCase();
  const ds = params.driverState.toLowerCase();
  const v = params.verifyOutcome.toLowerCase();

  if (params.isReviewing) {
    return {
      text: t("human.reviewingNow", {
        name: params.reviewerName || "Reviewer",
      }),
      category: "working",
    };
  }

  // Final states win over leftover attention items and earlier verify outcomes.
  if (s.includes("integrated")) {
    return { text: t("human.mergedDone"), category: "done" };
  }

  if (s.includes("cancel") || s.includes("abort") || ds === "confirmedstopped" && s.includes("stop")) {
    return { text: t("human.stoppedCleanly"), category: "issue" };
  }

  // A live driver or verify run makes the recorded outcome stale, so skip it then.
  const isLive =
    ds === "running" ||
    s.includes("running") ||
    s.includes("executing") ||
    s.includes("verifying");

  // Pending human decisions stay in "decision" even when the last verify failed,
  // so `清理已完成` never sweeps away tasks still waiting on human action.
  if (params.needsAttention || s.includes("waiting")) {
    if (!isLive && (v.includes("fail") || s.includes("fail"))) {
      return { text: t("human.failedRetry"), category: "decision" };
    }
    if (
      !isLive &&
      (v.includes("flaky") ||
        v.includes("infra") ||
        s.includes("flaky") ||
        s.includes("infra"))
    ) {
      return { text: t("human.envIssue"), category: "decision" };
    }
    return { text: t("human.needsDecision"), category: "decision" };
  }

  if (!isLive) {
    if (
      v.includes("flaky") ||
      v.includes("infra") ||
      s.includes("flaky") ||
      s.includes("infra")
    ) {
      return { text: t("human.envIssue"), category: "issue" };
    }

    if (s.includes("budget")) {
      return { text: t("human.budgetStopped"), category: "issue" };
    }

    if (s.includes("fail") || v.includes("fail") || s.includes("reject")) {
      return { text: t("human.failedRetry"), category: "issue" };
    }

    if (v.includes("invalidated")) {
      return { text: t("human.verifyInvalidated"), category: "issue" };
    }
  }

  if (isLive) {
    return { text: t("human.workingParallel"), category: "working" };
  }

  if (params.hasReviewEvent && !s.includes("integrated")) {
    return {
      text: t("human.reviewDone", {
        name: params.reviewerName || "Reviewer",
      }),
      category: "decision",
    };
  }

  if (
    s.includes("candidate") ||
    s.includes("readytomerge") ||
    s.includes("succeed") ||
    v.includes("pass")
  ) {
    return { text: t("human.readyForMerge"), category: "decision" };
  }

  if (s.includes("block")) {
    return { text: t("human.waitingUpstream"), category: "working" };
  }

  if (s.includes("runnable") || s.includes("queue") || s.includes("ready")) {
    return { text: t("human.queuedReady"), category: "working" };
  }

  return { text: t("human.defaultUpdate"), category: "working" };
}

/** Resumes without progress after which only a human can resume. */
export const MAX_AUTOMATIC_RESUMES = 3;

export function humanizeInterruptionReason(
  t: TranslateFn,
  reason: string,
): string {
  switch (normalizeEnumKey(reason)) {
    case "ratelimited":
      return t("interruption.reasonRateLimited");
    case "cooldownexhausted":
      return t("interruption.reasonCooldown");
    case "driverstartfailed":
      return t("interruption.reasonStartFailed");
    case "driverexited":
      return t("interruption.reasonExited");
    case "turntimedout":
      return t("interruption.reasonTimedOut");
    case "authexpired":
      return t("human.authExpired");
    case "hostrestarted":
      return t("interruption.reasonHostRestarted");
    default:
      return t("interruption.reasonOther");
  }
}

export function humanizeAttentionReason(
  t: TranslateFn,
  reason: WaitReason,
  attentionClass?: AttentionClass,
): string {
  if (attentionClass === "review") return t("human.attentionReviewReady");
  if (attentionClass === "result") return t("human.attentionResult");
  if (attentionClass === "question") return t("human.clarification");
  const key = normalizeEnumKey(waitReasonName(reason));
  switch (key) {
    case "interrupted":
      return t("human.interrupted");
    case "approval":
      // The kernel also uses `Approval` for items that ask for no permission.
      return attentionClass === "incident"
        ? t("human.needsDecision")
        : t("human.attentionApproval");
    case "clarification":
      return t("human.clarification");
    case "dependencyfailure":
      return t("human.waitingUpstream");
    case "budgetexhausted":
      return t("human.budgetStopped");
    case "ratelimitexhausted":
      return t("human.rateLimit");
    case "mergeconflict":
      return t("human.mergeConflict");
    case "reverifyexhausted":
      return t("human.reverifyExhausted");
    case "externalspecdrift":
      return t("human.externalSpecDrift");
    case "recoveryunknown":
      return t("human.recoveryUnknown");
    case "flakyorinfra":
      return t("human.envIssue");
    case "authexpired":
      return t("human.authExpired");
    default:
      return t("human.needsDecision");
  }
}

export function humanizeActionClass(t: TranslateFn, name: string): string {
  switch (normalizeEnumKey(name)) {
    case "workspacefilewrite":
    case "k1a":
      return t("approval.classFileWrite");
    case "workspaceshell":
    case "k1b":
      return t("approval.classShell");
    case "hostedmcptool":
    case "k1c":
      return t("approval.classTool");
    case "baselineverifycommand":
    case "k2":
      return t("approval.classVerify");
    case "proposal":
    case "k3":
      return t("approval.classProposal");
    case "ticketwriteback":
      return t("approval.classTicket");
    case "nonprotectedbranchpush":
      return t("approval.classPush");
    case "k4":
      return t("approval.classWriteback");
    case "networkegress":
    case "k5":
      return t("approval.classNetwork");
    case "dependencyinstall":
      return t("approval.classInstall");
    case "protectedpathwrite":
      return t("approval.classProtectedPath");
    case "protectedbranchpush":
      return t("approval.classProtectedBranch");
    case "destructivedelete":
      return t("approval.classDelete");
    default:
      return t("approval.classOther");
  }
}

export function humanizeRisk(t: TranslateFn, risk: string): string {
  switch (normalizeEnumKey(risk)) {
    case "low":
      return t("approval.riskLow");
    case "medium":
      return t("approval.riskMedium");
    case "high":
      return t("approval.riskHigh");
    default:
      return t("approval.riskCritical");
  }
}

/** Text for the refusals of an approval or rule command that a human can act on. */
export function humanizeAuthorizationError(t: TranslateFn, err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  if (/^(StaleCard|TierNotOffered)/.test(text)) return t("approval.errorStale");
  if (text.startsWith("PresenceUnavailable")) {
    return t("approval.presenceUnavailable");
  }
  if (/Presence(Denied|Rejected)/.test(text)) return t("approval.errorPresence");
  return text;
}

function normalizeEnumKey(raw: string): string {
  return raw.trim().toLowerCase().replace(/[\s_-]+/g, "");
}

export function humanizeTimelineState(
  t: TranslateFn,
  rawState: string,
): string {
  switch (normalizeEnumKey(rawState)) {
    // WorkState (8)
    case "blocked":
      return t("state.blocked");
    case "runnable":
    case "queued":
      return t("state.runnable");
    case "running":
    case "executing":
      return t("state.running");
    case "waitinghuman":
      return t("state.waitingHuman");
    case "integrationpending":
      return t("state.integrationPending");
    case "succeeded":
    case "passed":
      return t("state.succeeded");
    case "failed":
      return t("state.failed");
    case "cancelled":
    case "canceled":
      return t("state.cancelled");
    // AttemptState (additional)
    case "waitingchildren":
      return t("state.waitingChildren");
    case "cooldown":
      return t("state.cooldown");
    case "verifying":
      return t("state.verifying");
    case "readytomerge":
    case "candidateready":
      return t("state.candidateReady");
    case "integrating":
      return t("state.integrating");
    case "cancelling":
    case "canceling":
      return t("state.cancelling");
    case "recovering":
      return t("state.recovering");
    case "integrated":
      return t("state.integrated");
    case "returned":
      return t("state.returned");
    // WaitReason if ever passed as state
    case "mergeconflict":
      return t("state.mergeConflict");
    case "budgetexhausted":
      return t("human.budgetStopped");
    case "flakyorinfra":
      return t("state.flaky");
    case "confirmedstopped":
      return t("state.confirmedStopped");
    default:
      return t("state.unknown");
  }
}

export function humanizeTimelineReason(
  t: TranslateFn,
  reason: WaitReason,
): string {
  switch (normalizeEnumKey(waitReasonName(reason))) {
    case "":
      return "";
    case "interrupted":
      return t("human.interrupted");
    case "approval":
      return t("human.attentionApproval");
    case "clarification":
      return t("human.clarification");
    case "dependencyfailure":
      return t("human.waitingUpstream");
    case "budgetexhausted":
      return t("human.budgetStopped");
    case "ratelimitexhausted":
      return t("human.rateLimit");
    case "mergeconflict":
      return t("human.mergeConflict");
    case "reverifyexhausted":
      return t("human.reverifyExhausted");
    case "externalspecdrift":
      return t("human.externalSpecDrift");
    case "recoveryunknown":
      return t("human.recoveryUnknown");
    case "flakyorinfra":
      return t("human.envIssue");
    case "authexpired":
      return t("human.authExpired");
    case "cancelling":
    case "canceling":
      return t("state.cancelling");
    case "cancelled":
    case "canceled":
      return t("human.stoppedCleanly");
    case "integrating":
      return t("state.integrating");
    case "integrated":
      return t("human.mergedDone");
    case "readytomerge":
      return t("state.candidateReady");
    case "waitingchildren":
      return t("state.waitingChildren");
    case "cooldown":
      return t("state.cooldown");
    case "recovering":
      return t("state.recovering");
    case "failed":
    case "rejected":
      return t("human.failedRetry");
    default:
      return waitReasonName(reason);
  }
}

export function humanizeBlocker(t: TranslateFn, blocker: BlockerReason): string {
  switch (blocker.kind) {
    case "none":
      return "";
    case "waiting_upstream":
      return t("panorama.blockedUpstream", {
        ids: blocker.work_item_ids.map((id) => `#${id}`).join(", "),
      });
    case "waiting_slot":
      return t("panorama.blockedSlot");
    case "waiting_human":
      return t("panorama.blockedHuman");
    case "interrupted":
      return t("panorama.blockedInterrupted");
    case "rate_limited":
      return t("panorama.blockedRateLimited");
    case "budget_exhausted":
      return t("panorama.blockedBudget");
    case "waiting_workers":
      return t("panorama.blockedWorkers", { count: blocker.count });
  }
}

export function formatUsageTokens(
  t: TranslateFn,
  usage: PanoramaUsage,
  locale?: string,
): string {
  const formatted = new Intl.NumberFormat(locale).format(usage.tokens_reported);
  return usage.is_estimated
    ? t("panorama.tokensAtLeast", { n: formatted })
    : t("panorama.tokens", { n: formatted });
}

/** Name of a project, with its parent folder when another one has the same name. */
export function projectLabel(
  project: { name: string; repo_path: string },
  all: ReadonlyArray<{ name: string; repo_path: string }>,
): string {
  const shared = all.some((p) => p.name === project.name && p.repo_path !== project.repo_path);
  const parent = project.repo_path.split(/[\\/]/).filter(Boolean).at(-2);
  return shared && parent ? `${parent}/${project.name}` : project.name;
}

/** Clock time today, otherwise with the date. */
export function formatMoment(atMs: number): string {
  const at = new Date(atMs);
  const today = at.toDateString() === new Date().toDateString();
  const time = { hour: "2-digit", minute: "2-digit" } as const;
  return today
    ? at.toLocaleTimeString([], time)
    : at.toLocaleString([], { month: "short", day: "numeric", ...time });
}
