import { useSyncExternalStore } from "react";
import { isTauriRuntime } from "@/lib/desktop";
import type { BotProfile, ChatMessage, ChatRun, MailDraft, MailFinal, OpenReview, Review, ReviewVerdict, SendChatMessageBody, TaskResult } from "@/lib/types";

/** A task that is not over, with what it asks. */
export interface OpenRun extends ChatRun {
  ask?: { question: string; command: string | null };
}

export interface Plan {
  id: number;
  channel_id: string;
  bot_id: string;
  title: string;
  note: string;
  project?: string | null;
  created_at_ms: number;
}

export interface Chat {
  messages: ChatMessage[];
  /** There are older messages than these. */
  more?: boolean;
  live: { bot_id: string; started_at_ms: number; activity: string } | null;
  queued: number[] | null;
  runs: ChatRun[];
}

export type Bot = Pick<BotProfile, "id" | "name" | "role" | "avatar" | "driver" | "persona_prompt"> & {
  /** A group has Bots as members. */
  kind?: "group";
  members?: string[];
};

export const channelOf = (bot: Bot) => `${bot.kind === "group" ? "group" : "bot"}:${bot.id}`;

export interface Computer {
  id: string;
  name: string;
  os: string;
  state: "connecting" | "online" | "offline" | "unpaired";
  since_ms: number;
  route: "lan" | "tailscale" | "other" | null;
  bots: Bot[];
  tasks: { open: OpenRun[]; plans: Plan[]; reviews?: OpenReview[]; mails?: MailDraft[] };
  chats: Record<string, Chat>;
}

export interface Interruption {
  interruption_id: number;
  attempt_epoch: number;
  reason: string;
  not_before_ms: number;
  dirty: boolean;
  unclear: boolean;
}

export interface Question {
  attempt_id: number;
  ask_id: number;
  question: string;
  options: Array<{ id: string; label: string; effect?: string | null; future_tradeoff?: string | null }>;
  recommended: string | null;
  tainted: boolean;
  host_command: string | null;
}

/** Everything about one task. */
export interface RunLook {
  run: ChatRun;
  sandboxed: boolean;
  question?: Question | null;
  revision?: number | null;
  interruption?: Interruption;
  engines?: string[];
  result?: TaskResult & { added: number; removed: number };
}

interface Changes {
  at: number;
  name: string;
  computers: Array<
    Omit<Computer, "bots" | "tasks" | "chats"> & {
      bots: Bot[] | null;
      tasks: Computer["tasks"] | null;
      chats: Record<string, Chat>;
    }
  >;
}

/** Asks the app for something. The errors are short words that `explain` turns into sentences. */
export async function grant<T>(wish: Record<string, unknown>): Promise<T> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<T>("tomo", { wish }).catch((err) => {
      throw new Error(String(err));
    });
  }
  const answer = await fetch("/tomo", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(wish),
  });
  if (!answer.ok) throw new Error(await answer.text());
  return answer.json() as Promise<T>;
}

/** What the phone lets the app do. */
export interface PhoneState {
  notifications: boolean;
  unrestricted: boolean;
  /** It has a screen lock. */
  secure: boolean;
  /** It starts an app by itself only when the user allows that in its settings. */
  asks_autostart: boolean;
  name: string;
}

/** Asks the phone itself. */
export async function askPhone<T>(wish: string): Promise<T | null> {
  if (!isTauriRuntime()) return null;
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T | null>("phone", { wish }).catch(() => null);
}

let computers: Computer[] | null = null;
const listeners = new Set<() => void>();

function merge(changes: Changes) {
  const before = new Map((computers ?? []).map((c) => [c.id, c]));
  computers = changes.computers.map((next) => {
    const known = before.get(next.id);
    return {
      ...next,
      bots: next.bots ?? known?.bots ?? [],
      tasks: next.tasks ?? known?.tasks ?? { open: [], plans: [] },
      chats: { ...known?.chats, ...next.chats },
    };
  });
  listeners.forEach((tell) => tell());
}

/** Keeps the computers current for as long as the page is open. */
export async function follow() {
  let at = 0;
  for (;;) {
    try {
      const changes = await grant<Changes>({ do: "wait", since: at });
      if (at === 0 || changes.at !== at) merge(changes);
      at = changes.at;
    } catch {
      await new Promise((done) => setTimeout(done, 1000));
    }
  }
}

/** `null` until the app has said which computers there are. */
export function useComputers(): Computer[] | null {
  return useSyncExternalStore(
    (tell) => {
      listeners.add(tell);
      return () => listeners.delete(tell);
    },
    () => computers,
  );
}

/** Sends a request to a computer. A refusal is an error with its word. */
export async function ask<T>(computer: string, method: string, path: string, body?: unknown): Promise<T> {
  const answer = await grant<{ status: number; body: T }>({ do: "ask", computer, method, path, body: body ?? null });
  if (answer.status >= 200 && answer.status < 300) return answer.body;
  throw new Error(typeof answer.body === "string" ? answer.body : "refused");
}

export const lookAt = (computer: string, run: number, diff = false) =>
  ask<RunLook>(computer, "GET", `/v1/phone/runs/${run}${diff ? "?diff=true" : ""}`);

export const decide = (computer: string, run: number, decision: Record<string, unknown>) =>
  ask<{ running?: boolean }>(computer, "POST", `/v1/phone/runs/${run}`, decision);

/** The suggestions of a Bot, all of them. */
export const reviewOf = async (computer: string, id: number) => {
  const all = await ask<{ reviews: Review[] }>(computer, "GET", "/api/v1/reviews");
  const found = all.reviews.find((r) => r.id === id);
  if (!found) throw new Error("gone");
  return found;
};

export const judge = (computer: string, review: number, item: number, verdict: ReviewVerdict) =>
  ask(computer, "PUT", `/api/v1/reviews/${review}`, { item, verdict });

/** Makes one task of what the user accepted. */
/** Sends a mail of a Bot as the user sees it here. */
export const sendMail = (computer: string, id: number, last: MailFinal) =>
  ask(computer, "POST", `/api/v1/mail-drafts/${id}/send`, last);

export const dropMail = (computer: string, id: number) => ask(computer, "DELETE", `/api/v1/mail-drafts/${id}`);

export const handOn = (computer: string, review: number, title: string) =>
  ask<{ task: number; started: boolean }>(computer, "POST", `/api/v1/reviews/${review}/send`, { start: true, title });

const pictures = new Map<string, Promise<string>>();

/** A file of a computer as a `data:` address. */
export function fileOf(computer: string, path: string, keep: boolean): Promise<string> {
  const key = `${computer}${path}`;
  const known = pictures.get(key);
  if (known) return known;
  const file = grant<string>({ do: "file", computer, path, keep });
  pictures.set(key, file);
  file.catch(() => pictures.delete(key));
  return file;
}

/** Answers a card of a Bot. */
export async function pick(computer: string, channel: string, card: NonNullable<SendChatMessageBody["card"]>): Promise<void> {
  await ask(computer, "POST", `/api/v1/chat/channels/${encodeURIComponent(channel)}/messages`, { card, device: { request: crypto.randomUUID() } });
}

export interface Draft {
  text: string;
  files: Array<{ name: string; kind: string; content: string }>;
}

/** Sends a message with its files. `request` stays the same when it is sent again, so that it
 * arrives once. */
export async function say(computer: string, channel: string, draft: Draft, request: string): Promise<number | null> {
  const attachments: unknown[] = [];
  for (const file of draft.files) {
    attachments.push(await grant({ do: "upload", computer, name: file.name, kind: file.kind, content: file.content }));
  }
  const answer = await ask<{ user_message: ChatMessage | null }>(
    computer,
    "POST",
    `/api/v1/chat/channels/${encodeURIComponent(channel)}/messages`,
    { content: draft.text, attachments, device: { request } },
  );
  return answer.user_message?.id ?? null;
}

export function phoneSpeech(computer: string) {
  const path = "/api/v1/voice/speech";
  return {
    sentences: (text: string) => ask<string[]>(computer, "POST", path, { text, split: true }),
    async audio(text: string) {
      const encoded = await ask<string>(computer, "POST", path, { text });
      return Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0)).buffer;
    },
  };
}
