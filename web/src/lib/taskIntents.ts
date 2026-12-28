import type { ChatMessage, ChatStateResponse } from "./types";

/** One user request together with the tasks that were created from it. */
export interface TaskIntent {
  key: string;
  channelId: string;
  /** Null when the chat no longer holds the user message. */
  source: ChatMessage | null;
  reply: ChatMessage;
  understanding: string;
  workItemIds: number[];
}

function createdWorkItemIds(reply: ChatMessage): number[] {
  const steps = reply.dispatch?.steps ?? [];
  const followedUp = new Set<number>();
  const created = new Set<number>(reply.linked_work_item_ids ?? []);
  for (const step of steps) {
    if (typeof step.work_item_id !== "number") continue;
    if (step.action === "followup_attempt") followedUp.add(step.work_item_id);
    else created.add(step.work_item_id);
  }
  return Array.from(created).filter((id) => !followedUp.has(id));
}

/**
 * Links user messages to the tasks they created, oldest first. Each task belongs to the first
 * request that mentions it, so later follow-ups never claim it again.
 */
export function collectTaskIntents(
  chatState: ChatStateResponse | null,
): TaskIntent[] {
  if (!chatState) return [];
  const byId = new Map<number, ChatMessage>();
  const candidates: Array<{ reply: ChatMessage; prior: ChatMessage | null }> =
    [];
  for (const list of Object.values(chatState.messages)) {
    let prior: ChatMessage | null = null;
    for (const msg of [...list].sort((a, b) => a.id - b.id)) {
      byId.set(msg.id, msg);
      if (msg.role === "user") {
        prior = msg;
      } else if (msg.dispatch || typeof msg.source_message_id === "number") {
        // Kernel status notifications have neither field and are skipped.
        candidates.push({ reply: msg, prior });
      }
    }
  }

  const claimed = new Set<number>();
  const intents = new Map<string, TaskIntent>();
  candidates.sort((a, b) => a.reply.id - b.reply.id);
  for (const { reply, prior } of candidates) {
    const ids = createdWorkItemIds(reply).filter((id) => !claimed.has(id));
    if (ids.length === 0) continue;
    for (const id of ids) claimed.add(id);

    const source =
      typeof reply.source_message_id === "number"
        ? (byId.get(reply.source_message_id) ?? prior)
        : prior;
    const key = source ? `msg-${source.id}` : `reply-${reply.id}`;
    const existing = intents.get(key);
    if (existing) {
      existing.workItemIds.push(...ids);
      continue;
    }
    intents.set(key, {
      key,
      channelId: (source ?? reply).channel_id,
      source,
      reply,
      understanding:
        reply.dispatch?.denoised_summary?.trim() ||
        reply.dispatch?.rationale?.trim() ||
        "",
      workItemIds: ids,
    });
  }
  return Array.from(intents.values());
}
