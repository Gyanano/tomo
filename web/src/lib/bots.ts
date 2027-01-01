import { ACP_ENGINES } from "./engines";
import type {
  ApiVendorId,
  BotAvatarId,
  BotProfile,
  DirectApiDriverId,
  DriverChoice,
  UserSettings,
  ViewsSnapshot,
} from "./types";
import type { TranslateFn } from "./i18n";
import { getAttemptDriver, getAttemptMeta } from "./selectors";
import { isValidAvatarKitId } from "./avatar-kit";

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
    | "bot.avatarArch"
    | "bot.avatarCodex"
    | "bot.avatarUi"
    | "bot.avatarOps"
    | "bot.avatarSec"
    | "bot.avatarMock";
  swatch: string;
}> = [
  { id: "avatar-arch", labelKey: "bot.avatarArch", swatch: "#e07a6d" },
  { id: "avatar-codex", labelKey: "bot.avatarCodex", swatch: "#6ea8fe" },
  { id: "avatar-ui", labelKey: "bot.avatarUi", swatch: "#4fb08b" },
  { id: "avatar-ops", labelKey: "bot.avatarOps", swatch: "#e5a646" },
  { id: "avatar-sec", labelKey: "bot.avatarSec", swatch: "#9f8ae6" },
  { id: "avatar-mock", labelKey: "bot.avatarMock", swatch: "#d4d4d8" },
];

export const CLI_PROVIDER_IDS: ReadonlyArray<DriverChoice> = [
  "claude",
  "codex",
  "agy",
  "opencode",
  "pi",
  "dsh",
  ...ACP_ENGINES.map((e) => e.id),
];

export const API_PROVIDER_IDS: ReadonlyArray<DirectApiDriverId> = [
  "openai_api",
  "anthropic_api",
  "gemini_api",
  "deepseek_api",
];

export const REAL_PROVIDER_PRIORITY: ReadonlyArray<DriverChoice> = [
  ...CLI_PROVIDER_IDS,
  ...API_PROVIDER_IDS,
];

export function isDirectApiDriver(
  driver: string | null | undefined,
): driver is DirectApiDriverId {
  return (
    driver === "openai_api" ||
    driver === "anthropic_api" ||
    driver === "gemini_api" ||
    driver === "deepseek_api"
  );
}

export function directApiDriverToVendor(
  driver: DirectApiDriverId,
): ApiVendorId {
  if (driver === "openai_api") return "openai";
  if (driver === "anthropic_api") return "anthropic";
  if (driver === "gemini_api") return "gemini";
  return "deepseek";
}

export function getInstalledRealProviders(
  installedClis: readonly string[],
  readyApiProviders: readonly string[] = [],
): DriverChoice[] {
  const readySet = new Set([
    ...installedClis.map((c) => c.trim().toLowerCase()),
    ...readyApiProviders.map((c) => c.trim().toLowerCase()),
  ]);
  return REAL_PROVIDER_PRIORITY.filter((p) => readySet.has(p));
}

export function pickPreferredProvider(
  installedClis: readonly string[],
  readyApiProviders: readonly string[] = [],
): DriverChoice | null {
  return getInstalledRealProviders(installedClis, readyApiProviders)[0] ?? null;
}

export function isBotProviderAvailable(
  driver: string | null | undefined,
  installedClis: readonly string[],
  readyApiProviders: readonly string[] = [],
): boolean {
  if (!driver || driver === "mock") return false;
  return getInstalledRealProviders(installedClis, readyApiProviders).includes(
    driver as DriverChoice,
  );
}

/** The only Bot of a new installation. */
export const FIRST_BOT_ID = "bot-tomo";

/** Shown until the settings have arrived. */
export const FIRST_BOTS: BotProfile[] = [
  {
    id: FIRST_BOT_ID,
    name: "TOMO",
    role: "",
    avatar: "kit:chalk:none:none:none:none",
    driver: "claude",
    sandbox_tier: "native",
    persona_prompt: "",
    enabled: true,
    builtin: true,
  },
];

/** Bots that older versions brought along. Old tasks still name them. */
const OLD_BOTS: BotProfile[] = [
  {
    id: "bot-arch",
    name: "阿克",
    role: "架构工程师",
    avatar: "avatar-arch",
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
    avatar: "avatar-codex",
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
    avatar: "avatar-ui",
    driver: "claude",
    sandbox_tier: "native",
    persona_prompt:
      "Craft polished, accessible UI with crisp motion and clean tokens.",
    enabled: true,
    builtin: true,
  },
];

const DEFAULT_BOT_MAP = new Map<string, BotProfile>(
  [...FIRST_BOTS, ...OLD_BOTS].map((b) => [b.id, b]),
);

const VALID_AVATARS = new Set<string>([
  "avatar-arch",
  "avatar-codex",
  "avatar-ui",
  "avatar-ops",
  "avatar-sec",
  "avatar-mock",
  "octopus-coral",
  "jelly-violet",
  "otter-sky",
  "fox-amber",
  "owl-emerald",
]);

function safeAvatar(val?: string | null): BotAvatarId {
  const raw = (val ?? "").trim();
  if (raw && VALID_AVATARS.has(raw)) {
    return raw as BotAvatarId;
  }
  if (isValidAvatarKitId(raw)) {
    return raw as BotAvatarId;
  }
  if (raw.startsWith("custom:")) {
    const file = raw.slice("custom:".length);
    if (/^[a-f0-9]{16,32}\.(png|jpg|webp)$/.test(file)) {
      return raw as BotAvatarId;
    }
  }
  return "avatar-arch";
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
  if (settings && Array.isArray(settings.bots)) {
    return settings.bots;
  }
  return FIRST_BOTS;
}

/** `DiscoveredSkill.source` of the skills that ship with TOMO. */
export const BUILTIN_SKILL_SOURCE = "builtin";

/** User skills are opt-in per Bot. Built-in skills are on unless the Bot disables them. */
export function isBotSkillEnabled(
  bot: BotProfile,
  skillName: string,
  builtin: boolean,
): boolean {
  return builtin
    ? !(bot.disabled_builtin_skills ?? []).includes(skillName)
    : (bot.skills ?? []).includes(skillName);
}

export function withBotSkill(
  bot: BotProfile,
  skillName: string,
  enabled: boolean,
  builtin: boolean,
): BotProfile {
  const list = new Set(builtin ? bot.disabled_builtin_skills : bot.skills);
  if (enabled === builtin) list.delete(skillName);
  else list.add(skillName);
  // Sorted so that switching a skill off and on again leaves no unsaved change.
  return builtin
    ? { ...bot, disabled_builtin_skills: Array.from(list).sort() }
    : { ...bot, skills: Array.from(list) };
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

/** The kernel uses `<unassigned>` for attempts that run without a configured Bot. */
export function botDisplayName(
  t: TranslateFn,
  settings: UserSettings | null,
  botId: string,
): string {
  if (botId.startsWith("<")) return t("rules.noBot");
  return findBotById(settings, botId)?.name ?? botId;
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
      list[0] ??
      OLD_BOTS[1];
    return toResolved(pick);
  }
  if (d === "mock") {
    const pick = list.find((b) => b.driver === "mock");
    if (pick) return toResolved(pick);
    // The built-in mock bot is retired, but older attempts still reference its driver.
    return {
      id: "retired-mock",
      name: "Mock",
      role: "Agent",
      avatar: "avatar-mock",
      driver: "mock",
    };
  }
  const pick =
    list.find((b) => b.id === "bot-arch") ??
    list.find((b) => b.driver === "claude") ??
    list[0] ??
    FIRST_BOTS[0];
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
