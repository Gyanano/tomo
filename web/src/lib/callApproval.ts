import type * as api from "./api";
import type { ChatRun, MailDraft, QuestionCardData } from "./types";

// Only references cross the audio socket. Read the originals with the user's token.
export type Approval =
  | { kind: "command"; run: number; attempt: number; ask: number }
  | { kind: "merge"; run: number; attempt: number; revision: number; untrusted: boolean }
  | { kind: "mail"; draft: number; version: number };

export type CardData =
  | { kind: "command"; run: ChatRun; question: QuestionCardData }
  | { kind: "merge"; run: ChatRun; revision: number; untrusted: boolean }
  | { kind: "mail"; draft: MailDraft };

export async function loadApproval(client: Pick<typeof api, "getChatState" | "getQuestionCard">,
  token: string, bot: string, ref: Approval, signal: AbortSignal): Promise<CardData> {
  const state = await client.getChatState(token, signal);
  if (ref.kind === "mail") {
    const draft = state.mail_drafts?.find(d => d.id === ref.draft && d.version === ref.version && d.bot_id === bot);
    if (draft?.state === "waiting") return { kind: "mail", draft };
  } else {
    const run = state.runs[ref.run];
    if (run && !run.device && run.attempt_id === ref.attempt && run.repo_path &&
      (run.channel_id === `bot:${bot}` || run.bot_id === bot || run.lead_bot_id === bot)) {
      if (ref.kind === "merge") return { ...ref, run };
      const question = await client.getQuestionCard(token, ref.attempt, run.repo_path, signal);
      if (question.attempt_id === ref.attempt && question.ask_id === ref.ask && question.host_command) {
        return { kind: "command", run, question };
      }
    }
  }
  throw new Error("stale");
}

export async function decide(client: Pick<typeof api, "sendCommand" | "verifyAndMerge" | "sendMailDraft" | "dropMailDraft">,
  token: string, card: CardData, approve: boolean) {
  if (card.kind === "mail") {
    const { id, version, to, cc, subject, body } = card.draft;
    const result = approve
      ? await client.sendMailDraft(token, id, { version, to, cc, subject, body })
      : await client.dropMailDraft(token, id);
    if (!result.ok) throw new Error("mail");
  } else if (card.kind === "command") {
    const { attempt_id, ask_id } = card.question;
    await client.sendCommand(token, {
      kind: "AnswerQuestion", attempt_id, ask_id, choice: { Option: approve ? "approve" : "deny" },
    }, card.run.repo_path);
  } else if (approve) {
    const result = await client.verifyAndMerge(token, card.run.attempt_id,
      { expected_revision: card.revision }, card.run.repo_path);
    if (!result.ok || result.outcome !== "Passed") throw new Error("merge");
  }
}
