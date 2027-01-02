import type { Approval, CardData } from "../lib/callApproval";
import type { CallSocket } from "../lib/voiceCall";
import type { Computer, decide, dropMail, grant, lookAt, sendMail } from "./link";

function encode(wav: ArrayBuffer) {
  const bytes = new Uint8Array(wav);
  let raw = "";
  for (let i = 0; i < bytes.length; i += 8192) raw += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return btoa(raw);
}

type Frame = { text: string } | { audio: string };

// Serialize writes so an interrupt always reaches the computer before the next WAV.
export function phoneSocket(bridge: typeof grant, computer: string, bot: string, session: string): CallSocket {
  let closed = false;
  let open = false;
  let sent = Promise.resolve();
  const fail = () => {
    if (!closed) socket.onerror?.(new Event("error"));
  };
  const socket: CallSocket = {
    get readyState() { return closed ? WebSocket.CLOSED : open ? WebSocket.OPEN : WebSocket.CONNECTING; },
    onmessage: null, onerror: null, onclose: null,
    send(data) {
      const frame = typeof data === "string" ? { text: data } : { audio: encode(data) };
      sent = sent.then(() => bridge<void>({ do: "speak", session, ...frame })).catch(fail);
    },
    close() {
      if (closed) return;
      closed = true;
      void sent.then(() => bridge({ do: "hang_up", session })).catch(() => {});
    },
  };
  async function dial() {
    await bridge({ do: "dial", computer, bot, session });
    open = true;
    while (!closed) {
      const frames = await bridge<Frame[]>({ do: "listen", session });
      for (const frame of frames) {
        if (closed) return;
        const data = "text" in frame ? frame.text : Uint8Array.from(atob(frame.audio), c => c.charCodeAt(0)).buffer;
        socket.onmessage?.(new MessageEvent("message", { data }));
      }
    }
  }
  void dial().catch(fail);
  return socket;
}

type Actions = { lookAt: typeof lookAt; decide: typeof decide; sendMail: typeof sendMail; dropMail: typeof dropMail };

export function phoneApproval(api: Actions, computer: string, bot: string, mails: Computer["tasks"]["mails"]) {
  return {
    async load(ref: Approval): Promise<CardData> {
      if (ref.kind === "mail") {
        const draft = mails?.find(d => d.bot_id === bot && d.id === ref.draft && d.version === ref.version);
        if (draft?.state === "waiting") return { kind: "mail", draft };
      } else {
        const { run, question, revision } = await api.lookAt(computer, ref.run);
        if (run.id === ref.run && !run.device && run.attempt_id === ref.attempt &&
          (run.channel_id === `bot:${bot}` || run.bot_id === bot || run.lead_bot_id === bot)) {
          if (ref.kind === "merge" && revision === ref.revision) return { ...ref, run };
          if (ref.kind === "command" && question?.attempt_id === ref.attempt && question.ask_id === ref.ask && question.host_command) {
            return { kind: "command", run, question };
          }
        }
      }
      throw new Error("changed");
    },
    async submit(card: CardData, approve: boolean) {
      if (card.kind === "command") {
        const { ask_id, host_command } = card.question;
        await api.decide(computer, card.run.id, { do: "answer", attempt_id: card.run.attempt_id, ask_id, option: approve ? "approve" : "deny", command: host_command });
      } else if (card.kind === "merge") {
        if (approve) await api.decide(computer, card.run.id, { do: "merge", attempt_id: card.run.attempt_id, revision: card.revision });
      } else {
        const { id, version, to, cc, subject, body } = card.draft;
        if (approve) await api.sendMail(computer, id, { version, to, cc, subject, body });
        else await api.dropMail(computer, id);
      }
    },
  };
}
