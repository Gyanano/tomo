import { getAvailableBots } from "./bots";
import type { TranslateFn } from "./i18n";
import type { FlowTone } from "./taskFlow";
import type {
  BlockerReason,
  BotProfile,
  PanoramaAttempt,
  PanoramaBotLoad,
  PanoramaBucket,
  PanoramaProducer,
  PanoramaResponse,
  PanoramaTask,
  PanoramaUsage,
  UserSettings,
} from "./types";

export type PanoramaBucketFilter = "all" | PanoramaBucket;
export type PanoramaGroupMode = "initiator" | "task";
export type PanoramaTimeRange = "all" | "24h" | "7d" | "30d";

export interface PanoramaFilterState {
  bucket: PanoramaBucketFilter;
  range: PanoramaTimeRange;
  botId: string;
  includeArchived: boolean;
  query: string;
}

export interface PanoramaCounts {
  all: number;
  needs_you: number;
  active: number;
  failed: number;
  done: number;
  turns: number;
  tokens_reported: number;
  is_estimated: boolean;
}

export interface PanoramaGroup {
  key: string;
  producer: PanoramaProducer;
  tasks: PanoramaTask[];
  counts: {
    all: number;
    needs_you: number;
    active: number;
    failed: number;
    done: number;
  };
}

export interface FixedTeamMember {
  bot: BotProfile;
  active: number;
  needs_you: number;
  failed: number;
  done: number;
  usage: PanoramaUsage;
  activeTasks: PanoramaTask[];
}

const TIME_RANGE_MS: Record<Exclude<PanoramaTimeRange, "all">, number> = {
  "24h": 24 * 60 * 60 * 1000,
  "7d": 7 * 24 * 60 * 60 * 1000,
  "30d": 30 * 24 * 60 * 60 * 1000,
};

const BUCKET_ORDER: Record<PanoramaBucket, number> = {
  needs_you: 0,
  active: 1,
  failed: 2,
  done: 3,
};

export function bucketTone(bucket: PanoramaBucket): FlowTone {
  switch (bucket) {
    case "needs_you":
      return "warn";
    case "active":
      return "info";
    case "failed":
      return "danger";
    case "done":
      return "ok";
  }
}

export function blockerBadgeVariant(
  blocker: BlockerReason,
): "warn" | "danger" | "neutral" | null {
  switch (blocker.kind) {
    case "none":
      return null;
    case "waiting_human":
      return "warn";
    case "interrupted":
    case "rate_limited":
    case "budget_exhausted":
      return "danger";
    case "waiting_upstream":
    case "waiting_slot":
    case "waiting_workers":
      return "neutral";
  }
}

export function latestTaskTimestamp(task: PanoramaTask): number {
  return task.updated_at_ms ?? task.created_at_ms ?? 0;
}

export function getPrimaryAttempt(task: PanoramaTask): PanoramaAttempt | null {
  if (task.attempts.length === 0) return null;
  const active = [...task.attempts]
    .reverse()
    .find((a) => /wait|run|exec|verif|integrat/i.test(a.state));
  return active ?? task.attempts[task.attempts.length - 1];
}

export function countTaskWorkers(task: PanoramaTask): number {
  return task.attempts.reduce((sum, a) => sum + a.workers.length, 0);
}

export function formatModelMeta(
  driver?: string | null,
  model?: string | null,
  reasoningEffort?: string | null,
): string {
  const head = model?.trim() || driver?.trim() || "";
  const effort = reasoningEffort?.trim() || "";
  if (head && effort) return `${head} · ${effort}`;
  return head || effort;
}

/** Id the kernel records for tasks started from the main chat (`BotId::superagent`). */
const SUPERAGENT_BOT_ID = "<superagent>";

export function producerKey(producer: PanoramaProducer): string {
  if (producer.kind === "human") return "human";
  if (producer.kind === "bot") return `bot:${producer.bot_id}`;
  return `external:${producer.source}`;
}

export function producerLabel(
  producer: PanoramaProducer,
  botMap: Map<string, BotProfile>,
  t: TranslateFn,
): string {
  if (producer.kind === "human") return t("panorama.producerHuman");
  if (producer.kind === "bot") {
    if (producer.bot_id === SUPERAGENT_BOT_ID) return t("chat.superagentTitle");
    const name = botMap.get(producer.bot_id)?.name ?? producer.bot_id;
    return t("panorama.producerBot", { name });
  }
  return t("panorama.producerExternal", { name: producer.source });
}

export function dispatchedByName(
  producer: PanoramaProducer,
  botMap: Map<string, BotProfile>,
): string | null {
  if (producer.kind !== "bot" || producer.bot_id === SUPERAGENT_BOT_ID) return null;
  return botMap.get(producer.bot_id)?.name ?? producer.bot_id;
}

export function buildBotMap(settings: UserSettings | null): Map<string, BotProfile> {
  return new Map(getAvailableBots(settings).map((bot) => [bot.id, bot]));
}

export function resolveTaskBot(
  task: PanoramaTask,
  primaryAttempt: PanoramaAttempt | null,
  botMap: Map<string, BotProfile>,
): { id: string | null; bot: BotProfile | null } {
  const id = primaryAttempt?.bot_id ?? task.bot_id ?? null;
  if (!id) return { id: null, bot: null };
  return { id, bot: botMap.get(id) ?? null };
}

export function scopeTasksByArchive(
  tasks: PanoramaTask[],
  includeArchived: boolean,
): PanoramaTask[] {
  return includeArchived ? tasks : tasks.filter((task) => !task.archived);
}

export function computeSummaryCounts(
  data: PanoramaResponse,
  includeArchived: boolean,
): PanoramaCounts {
  const hasFilteredArchived =
    !includeArchived && data.tasks.some((task) => Boolean(task.archived));

  if (!hasFilteredArchived) {
    return {
      all: data.totals.all,
      needs_you: data.totals.needs_you,
      active: data.totals.active,
      failed: data.totals.failed,
      done: data.totals.done,
      turns: data.totals.turns,
      tokens_reported: data.totals.tokens_reported,
      is_estimated: data.totals.is_estimated,
    };
  }

  const scoped = scopeTasksByArchive(data.tasks, false);
  let needs_you = 0;
  let active = 0;
  let failed = 0;
  let done = 0;
  let turns = 0;
  let tokens_reported = 0;
  let is_estimated = false;

  for (const task of scoped) {
    if (task.bucket === "needs_you") needs_you += 1;
    else if (task.bucket === "active") active += 1;
    else if (task.bucket === "failed") failed += 1;
    else done += 1;
    turns += task.usage.turns;
    tokens_reported += task.usage.tokens_reported;
    if (task.usage.is_estimated) is_estimated = true;
  }

  return {
    all: needs_you + active + failed + done,
    needs_you,
    active,
    failed,
    done,
    turns,
    tokens_reported,
    is_estimated,
  };
}

export function sortPanoramaTasks(tasks: PanoramaTask[]): PanoramaTask[] {
  return [...tasks].sort((a, b) => {
    const bucketDiff = BUCKET_ORDER[a.bucket] - BUCKET_ORDER[b.bucket];
    if (bucketDiff !== 0) return bucketDiff;
    const tsDiff = latestTaskTimestamp(b) - latestTaskTimestamp(a);
    if (tsDiff !== 0) return tsDiff;
    return b.work_item_id - a.work_item_id;
  });
}

export function filterPanoramaTasks(
  tasks: PanoramaTask[],
  filter: PanoramaFilterState,
  botMap: Map<string, BotProfile>,
  nowMs = Date.now(),
): PanoramaTask[] {
  const query = filter.query.trim().toLowerCase();
  const minTs =
    filter.range === "all" ? null : nowMs - TIME_RANGE_MS[filter.range];

  const matched = scopeTasksByArchive(tasks, filter.includeArchived).filter(
    (task) => {
      if (filter.bucket !== "all" && task.bucket !== filter.bucket) {
        return false;
      }

      if (minTs !== null) {
        const ts = latestTaskTimestamp(task);
        if (ts <= 0 || ts < minTs) return false;
      }

      if (filter.botId !== "all") {
        const matchesTaskBot = task.bot_id === filter.botId;
        const matchesAttemptBot = task.attempts.some(
          (a) => a.bot_id === filter.botId,
        );
        const matchesProducer =
          task.producer.kind === "bot" && task.producer.bot_id === filter.botId;
        if (!matchesTaskBot && !matchesAttemptBot && !matchesProducer) {
          return false;
        }
      }

      if (query) {
        const primary = getPrimaryAttempt(task);
        const taskBotName = task.bot_id ? botMap.get(task.bot_id)?.name ?? "" : "";
        const attemptBotNames = task.attempts
          .map((a) => (a.bot_id ? botMap.get(a.bot_id)?.name ?? a.bot_id : ""))
          .join(" ");
        const producerText =
          task.producer.kind === "bot"
            ? `${task.producer.bot_id} ${botMap.get(task.producer.bot_id)?.name ?? ""}`
            : task.producer.kind === "external"
              ? task.producer.source
              : "human";
        const haystack = [
          `#${task.work_item_id}`,
          String(task.work_item_id),
          task.title,
          task.bot_id ?? "",
          taskBotName,
          attemptBotNames,
          producerText,
          primary?.model ?? "",
          primary?.driver ?? "",
        ]
          .join(" ")
          .toLowerCase();
        if (!haystack.includes(query)) return false;
      }

      return true;
    },
  );

  return sortPanoramaTasks(matched);
}

export function groupPanoramaTasks(
  tasks: PanoramaTask[],
  botMap: Map<string, BotProfile>,
): PanoramaGroup[] {
  const groups = new Map<string, PanoramaGroup>();

  for (const task of tasks) {
    const key = producerKey(task.producer);
    let group = groups.get(key);
    if (!group) {
      group = {
        key,
        producer: task.producer,
        tasks: [],
        counts: {
          all: 0,
          needs_you: 0,
          active: 0,
          failed: 0,
          done: 0,
        },
      };
      groups.set(key, group);
    }
    group.tasks.push(task);
    group.counts.all += 1;
    group.counts[task.bucket] += 1;
  }

  const producerRank = (producer: PanoramaProducer): number => {
    if (producer.kind === "human") return 0;
    if (producer.kind === "bot") return 1;
    return 2;
  };

  return Array.from(groups.values())
    .map((group) => ({ ...group, tasks: sortPanoramaTasks(group.tasks) }))
    .sort((a, b) => {
      const rankDiff = producerRank(a.producer) - producerRank(b.producer);
      if (rankDiff !== 0) return rankDiff;
      const urgentDiff = b.counts.needs_you - a.counts.needs_you;
      if (urgentDiff !== 0) return urgentDiff;
      const activeDiff = b.counts.active - a.counts.active;
      if (activeDiff !== 0) return activeDiff;
      const aName =
        a.producer.kind === "bot"
          ? botMap.get(a.producer.bot_id)?.name ?? a.producer.bot_id
          : a.producer.kind === "external"
            ? a.producer.source
            : "";
      const bName =
        b.producer.kind === "bot"
          ? botMap.get(b.producer.bot_id)?.name ?? b.producer.bot_id
          : b.producer.kind === "external"
            ? b.producer.source
            : "";
      return aName.localeCompare(bName);
    });
}

function taskBelongsToFixedBot(task: PanoramaTask, botId: string): boolean {
  if (task.bot_id === botId) return true;
  return task.attempts.some((attempt) => attempt.bot_id === botId);
}

/**
 * Builds the team roster strictly from fixed Bot profiles configured in `settings`.
 * Temporary workers (child attempts in `attempt.workers`) never appear in this roster.
 */
export function buildFixedTeamRoster(
  data: PanoramaResponse,
  settings: UserSettings | null,
  includeArchived: boolean,
): FixedTeamMember[] {
  const fixedBots = getAvailableBots(settings);
  const loadByBot = new Map<string, PanoramaBotLoad>(
    data.team.map((entry) => [entry.bot_id, entry]),
  );
  const scopedTasks = scopeTasksByArchive(data.tasks, includeArchived);
  const hasFilteredArchived =
    !includeArchived && data.tasks.some((task) => Boolean(task.archived));

  return fixedBots
    .map((bot) => {
      const assigned = sortPanoramaTasks(
        scopedTasks.filter((task) => taskBelongsToFixedBot(task, bot.id)),
      );
      const activeTasks = assigned.filter(
        (task) => task.bucket === "needs_you" || task.bucket === "active",
      );
      const backendLoad = !hasFilteredArchived ? loadByBot.get(bot.id) : undefined;

      if (backendLoad) {
        return {
          bot,
          active: backendLoad.active,
          needs_you: backendLoad.needs_you,
          failed: backendLoad.failed,
          done: backendLoad.done,
          usage: {
            turns: backendLoad.total_turns,
            tokens_reported: backendLoad.tokens_reported,
            is_estimated: backendLoad.is_estimated,
          },
          activeTasks,
        };
      }

      let active = 0;
      let needs_you = 0;
      let failed = 0;
      let done = 0;
      let turns = 0;
      let tokens_reported = 0;
      let is_estimated = false;

      for (const task of assigned) {
        if (task.bucket === "needs_you") needs_you += 1;
        else if (task.bucket === "active") active += 1;
        else if (task.bucket === "failed") failed += 1;
        else done += 1;
        turns += task.usage.turns;
        tokens_reported += task.usage.tokens_reported;
        if (task.usage.is_estimated) is_estimated = true;
      }

      return {
        bot,
        active,
        needs_you,
        failed,
        done,
        usage: {
          turns,
          tokens_reported,
          is_estimated,
        },
        activeTasks,
      };
    })
    .sort((a, b) => {
      const urgentDiff = b.needs_you - a.needs_you;
      if (urgentDiff !== 0) return urgentDiff;
      const activeDiff = b.active - a.active;
      if (activeDiff !== 0) return activeDiff;
      if (a.bot.enabled !== b.bot.enabled) return a.bot.enabled ? -1 : 1;
      return a.bot.name.localeCompare(b.bot.name);
    });
}
