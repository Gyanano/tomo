import { deviceOfChannel } from "./devices";
import type { TranslateFn, TranslationKey } from "./i18n";

export type SlashCommandId =
  | "compact"
  | "new"
  | "clear"
  | "stop"
  | "status"
  | "model"
  | "remember";

export interface SlashCommand {
  id: SlashCommandId;
  descriptionKey: TranslationKey;
  /** Works only in a direct chat with a Bot. */
  botOnly?: boolean;
  /** Needs text after the name, so picking it from the menu fills the composer. */
  takesArgument?: boolean;
  /** Works only with the Bots of this device. */
  nearOnly?: boolean;
}

export const SLASH_COMMANDS: readonly SlashCommand[] = [
  { id: "compact", descriptionKey: "chat.cmdCompactDesc" },
  { id: "new", descriptionKey: "chat.cmdNewDesc" },
  { id: "clear", descriptionKey: "chat.cmdClearDesc" },
  { id: "stop", descriptionKey: "chat.cmdStopDesc" },
  { id: "status", descriptionKey: "chat.cmdStatusDesc", nearOnly: true },
  { id: "model", descriptionKey: "chat.cmdModelDesc", botOnly: true, nearOnly: true },
  {
    id: "remember",
    descriptionKey: "chat.cmdRememberDesc",
    botOnly: true,
    takesArgument: true,
    nearOnly: true,
  },
];

export function isSlashCommandAvailable(
  command: SlashCommand,
  channelId: string,
): boolean {
  if (command.nearOnly && deviceOfChannel(channelId)) return false;
  return !command.botOnly || channelId.startsWith("bot:");
}

/**
 * Commands to offer for the text typed after `/`. Names match by prefix only, because Enter runs
 * the first match. Descriptions match only for non-ASCII input, which can never be a name.
 */
export function filterSlashCommands(
  channelId: string,
  query: string,
  t: TranslateFn,
): SlashCommand[] {
  const q = query.trim().toLowerCase();
  const searchDescriptions = [...q].some((ch) => ch.charCodeAt(0) > 127);
  return SLASH_COMMANDS.filter(
    (command) =>
      isSlashCommandAvailable(command, channelId) &&
      (command.id.startsWith(q) ||
        (searchDescriptions &&
          t(command.descriptionKey).toLowerCase().includes(q))),
  );
}

/**
 * Matches a whole submitted message against the native commands. Unknown names, and extra text
 * after a command that takes none, return `null` so the message is sent as normal text.
 */
export function matchSlashCommand(
  input: string,
): { command: SlashCommand; argument: string } | null {
  const match = /^\/([a-z]+)(?:\s+([\s\S]*))?$/i.exec(input.trim());
  if (!match) return null;
  const name = match[1].toLowerCase();
  const argument = (match[2] ?? "").trim();
  const command = SLASH_COMMANDS.find((c) => c.id === name);
  if (!command || (argument && !command.takesArgument)) return null;
  return { command, argument };
}
