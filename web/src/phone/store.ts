import { useSyncExternalStore } from "react";
import type { Computer } from "./link";

const READ = "tomo.phone.read";
const DRAFTS = "tomo.phone.drafts";

function load<T>(key: string, empty: T): T {
  try {
    return { ...empty, ...(JSON.parse(window.localStorage.getItem(key) ?? "{}") as T) };
  } catch {
    return empty;
  }
}

function save(key: string, value: unknown) {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Without it the page only forgets what was read.
  }
}

let read: Record<string, number> = load(READ, {});
const listeners = new Set<() => void>();

export const chatKey = (computer: string, channel: string) => `${computer}/${channel}`;

/** ID of the last message that the user saw, by chat. */
export function useRead(): Record<string, number> {
  return useSyncExternalStore(
    (tell) => {
      listeners.add(tell);
      return () => listeners.delete(tell);
    },
    () => read,
  );
}

export function markRead(key: string, id: number) {
  if ((read[key] ?? -1) >= id) return;
  read = { ...read, [key]: id };
  save(READ, read);
  listeners.forEach((tell) => tell());
}

/** What is in a chat when it is seen for the first time counts as read. */
export function meetChats(computers: Computer[]) {
  const fresh: Record<string, number> = {};
  for (const computer of computers) {
    for (const [channel, chat] of Object.entries(computer.chats)) {
      const key = chatKey(computer.id, channel);
      if (read[key] === undefined) fresh[key] = chat.messages.at(-1)?.id ?? 0;
    }
  }
  if (Object.keys(fresh).length === 0) return;
  read = { ...read, ...fresh };
  save(READ, read);
  listeners.forEach((tell) => tell());
}

export const draftOf = (key: string): string => load<Record<string, string>>(DRAFTS, {})[key] ?? "";

export function keepDraft(key: string, text: string) {
  const drafts = load<Record<string, string>>(DRAFTS, {});
  if (text) drafts[key] = text;
  else delete drafts[key];
  save(DRAFTS, drafts);
}
