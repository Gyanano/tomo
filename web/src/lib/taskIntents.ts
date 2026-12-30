import type { ChatMessage, ChatStateResponse } from "./types";

/** One user request together with the tasks that were created from it. */
export interface TaskIntent {
  key: string;
  channelId: string;
  /** Null when the chat no longer holds the user message. */
  source: ChatMessage | null;
  reply: ChatMessage;
  workItemIds: number[];
}

/**
 * Links user messages to the tasks of one project that they led to, oldest first. Each task belongs
 * to the first answer that mentions it, so later reports never claim it again.
 */
export function collectTaskIntents(
  chatState: ChatStateResponse | null,
  repoPath: string | null | undefined,
): TaskIntent[] {
  if (!chatState || !repoPath) return [];
  const answers: Array<{ reply: ChatMessage; prior: ChatMessage | null }> = [];
  for (const list of Object.values(chatState.messages)) {
    let prior: ChatMessage | null = null;
    for (const msg of list) {
      if (msg.role === "user") prior = msg;
      else if (msg.runs?.length) answers.push({ reply: msg, prior });
    }
  }
  answers.sort((a, b) => a.reply.created_at_ms - b.reply.created_at_ms);

  const claimed = new Set<number>();
  const intents = new Map<string, TaskIntent>();
  for (const { reply, prior } of answers) {
    const workItemIds: number[] = [];
    for (const id of reply.runs ?? []) {
      const run = chatState.runs[String(id)];
      if (!run || run.repo_path !== repoPath || claimed.has(id)) continue;
      claimed.add(id);
      workItemIds.push(run.work_item_id);
    }
    if (workItemIds.length === 0) continue;
    const origin = prior ?? reply;
    const key = `${origin.channel_id}-${origin.id}`;
    const existing = intents.get(key);
    if (existing) existing.workItemIds.push(...workItemIds);
    else {
      intents.set(key, {
        key,
        channelId: origin.channel_id,
        source: prior,
        reply,
        workItemIds,
      });
    }
  }
  return Array.from(intents.values());
}
