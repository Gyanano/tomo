import type {
  BotAvatarId,
  BotProfile,
  DriverChoice,
  UserSettings,
  ViewsSnapshot,
} from "./types";
import { getAttemptDriver, getAttemptMeta } from "./selectors";

export interface ResolvedBot {
  id: string;
  name: string;
  role: string;
  avatar: BotAvatarId;
  driver: DriverChoice;
}

export const BOT_AVATAR_OPTIONS: ReadonlyArray<{
  id: BotAvatarId;
  labelKey:
    | "bot.avatarOctopus"
    | "bot.avatarJelly"
    | "bot.avatarOtter"
    | "bot.avatarFox"
    | "bot.avatarOwl";
  swatch: string;
}> = [
  { id: "octopus-coral", labelKey: "bot.avatarOctopus", swatch: "#e07a6d" },
  { id: "jelly-violet", labelKey: "bot.avatarJelly", swatch: "#8e7cc3" },
  { id: "otter-sky", labelKey: "bot.avatarOtter", swatch: "#5aa0d6" },
  { id: "fox-amber", labelKey: "bot.avatarFox", swatch: "#d99b43" },
  { id: "owl-emerald", labelKey: "bot.avatarOwl", swatch: "#4aa683" },
];

export const DEFAULT_BOTS: BotProfile[] = [
  {
    id: "bot-arch",
    name: "阿克",
    role: "架构工程师",
    avatar: "otter-sky",
    driver: "claude",
    sandbox_tier: "native",
    persona_prompt:
      "Focus on clean architecture, invariants, and minimal diffs.",
    enabled: true,
    builtin: true,
  },
  {
    id: "bot-codex",
    name: "柯德",
    role: "全栈审查员",
    avatar: "octopus-coral",
    driver: "codex",
    sandbox_tier: "native",
    persona_prompt:
      "Pragmatic engineer focused on bugs, edge cases, and test coverage.",
    enabled: true,
    builtin: true,
  },
  {
    id: "bot-ui",
    name: "小艺",
    role: "界面工程师",
    avatar: "jelly-violet",
    driver: "claude",
    sandbox_tier: "native",
    persona_prompt:
      "Craft polished, accessible UI with crisp motion and clean tokens.",
    enabled: true,
    builtin: true,
  },
  {
    id: "bot-mock",
    name: "演练",
    role: "工程管家",
    avatar: "owl-emerald",
    driver: "mock",
    sandbox_tier: "native",
    persona_prompt: "Keep builds, scripts, and configs clean and reproducible.",
    enabled: true,
    builtin: true,
  },
];

const DEFAULT_BOT_MAP = new Map<string, BotProfile>(
  DEFAULT_BOTS.map((b) => [b.id, b]),
);

const VALID_AVATARS = new Set<BotAvatarId>([
  "octopus-coral",
  "jelly-violet",
  "otter-sky",
  "fox-amber",
  "owl-emerald",
]);

function safeAvatar(val?: string | null): BotAvatarId {
  if (val && VALID_AVATARS.has(val as BotAvatarId)) {
    return val as BotAvatarId;
  }
  return "octopus-coral";
}

function toResolved(b: BotProfile): ResolvedBot {
  return {
    id: b.id,
    name: b.name,
    role: b.role,
    avatar: safeAvatar(b.avatar),
    driver: b.driver,
  };
}

export function getAvailableBots(settings: UserSettings | null): BotProfile[] {
  if (settings?.bots && settings.bots.length > 0) {
    return settings.bots;
  }
  return DEFAULT_BOTS;
}

export function getEnabledBots(settings: UserSettings | null): BotProfile[] {
  return getAvailableBots(settings).filter((b) => b.enabled);
}

export function findBotById(
  settings: UserSettings | null,
  botId?: string | null,
): ResolvedBot | null {
  if (!botId) return null;
  const list = getAvailableBots(settings);
  const found = list.find((b) => b.id === botId) ?? DEFAULT_BOT_MAP.get(botId);
  return found ? toResolved(found) : null;
}

export function fallbackBotForDriver(
  settings: UserSettings | null,
  driver?: string | null,
): ResolvedBot {
  const d = (driver ?? "claude").toLowerCase();
  const list = getAvailableBots(settings);

  if (d === "codex") {
    const pick =
      list.find((b) => b.id === "bot-codex") ??
      list.find((b) => b.driver === "codex") ??
      DEFAULT_BOTS[1];
    return toResolved(pick);
  }
  if (d === "mock") {
    const pick =
      list.find((b) => b.id === "bot-mock") ??
      list.find((b) => b.driver === "mock") ??
      DEFAULT_BOTS[3];
    return toResolved(pick);
  }
  const pick =
    list.find((b) => b.id === "bot-arch") ??
    list.find((b) => b.driver === "claude") ??
    DEFAULT_BOTS[0];
  return toResolved(pick);
}

export function resolveBotForAttempt(
  views: ViewsSnapshot | null,
  settings: UserSettings | null,
  attemptId: number,
  fallbackDriver?: string,
): ResolvedBot {
  const meta = getAttemptMeta(views, attemptId);
  if (meta?.bot_id) {
    const matched = findBotById(settings, meta.bot_id);
    if (matched) return matched;
  }
  if (meta?.bot_name && meta.bot_name.trim()) {
    return {
      id: meta.bot_id || `inline-${attemptId}`,
      name: meta.bot_name.trim(),
      role: meta.bot_role?.trim() || "Agent",
      avatar: safeAvatar(meta.bot_avatar),
      driver: (meta.driver as DriverChoice) || "claude",
    };
  }
  const driver =
    fallbackDriver || meta?.driver || getAttemptDriver(views, attemptId);
  return fallbackBotForDriver(settings, driver);
}

export function resolveReviewerBot(
  views: ViewsSnapshot | null,
  settings: UserSettings | null,
  attemptId: number,
  primaryBot: ResolvedBot,
): ResolvedBot {
  const meta = getAttemptMeta(views, attemptId);
  if (meta?.reviewer_bot_id) {
    const matched = findBotById(settings, meta.reviewer_bot_id);
    if (matched) return matched;
  }
  const oppositeDriver = primaryBot.driver === "codex" ? "claude" : "codex";
  return fallbackBotForDriver(settings, oppositeDriver);
}

export function formatBotLabel(bot: ResolvedBot): string {
  const role = bot.role.trim();
  const name = bot.name.trim();
  if (role && name) return `${role}-${name}`;
  return name || role || "Agent";
}
