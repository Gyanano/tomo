import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { Microphone, MicrophoneSlash, PhoneDisconnect, SpeakerHigh } from "@phosphor-icons/react";
import { CallApproval } from "@/components/CallApproval";
import { Button } from "@/components/ui/button";
import { toast } from "@/components/ui/sonner";
import type { Approval } from "@/lib/callApproval";
import { isTauriRuntime } from "@/lib/desktop";
import { useI18n } from "@/lib/i18n";
import { stopReading } from "@/lib/readAloud";
import { connectCall, type CallState } from "@/lib/voiceCall";
import { phoneApproval, phoneSocket } from "./call";
import * as link from "./link";
import { Face } from "./parts";

export function CallPage({ computer, bot, onBack }: { computer: link.Computer; bot: link.Bot; onBack: () => void }) {
  const { t } = useI18n();
  const [state, setState] = useState<CallState>();
  const [muted, setMuted] = useState(false);
  const [speaker, setSpeaker] = useState(false);
  const [user, setUser] = useState("");
  const [reply, setReply] = useState("");
  const [request, setRequest] = useState<Approval | null>(null);
  const [problem, setProblem] = useState("");
  const call = useRef<ReturnType<typeof connectCall> | null>(null);
  const captions = useRef<HTMLDivElement>(null);
  const [session] = useState(() => crypto.randomUUID());
  const mails = request?.kind === "mail" ? computer.tasks.mails : undefined;
  const phone = useMemo(() => phoneApproval(link, computer.id, bot.id, mails), [computer.id, bot.id, mails]);
  const error = useEffectEvent((code: string) => {
    if (code === "no_speech") return toast.info(t("call.again"));
    setRequest(null);
    setState(undefined);
    setProblem(code === "microphone" ? t("phone.microphone")
      : code === "audio_service" ? t("phone.audioService")
      : ["missing_key", "invalid_key", "local_unavailable"].includes(code) ? t("phone.callSettings")
      : code === "insufficient_balance" ? t("call.balance")
      : code === "rate_limited" ? t("call.limit")
      : code === "network" ? t("call.network") : t("call.ended"));
  });
  useEffect(() => {
    let ended = false;
    const release = () => {
      if (ended) return;
      ended = true;
      if (!call.current) return;
      call.current.hangUp();
      call.current = null;
      void link.askPhone(`call:stop:${session}`);
    };
    // StrictMode can mount and immediately unmount the page before the first frame.
    queueMicrotask(() => {
      if (ended) return;
      stopReading();
      call.current = connectCall(phoneSocket(link.grant, computer.id, bot.id, session), {
        async microphoneReady() {
          if (!isTauriRuntime() || !/Android/i.test(navigator.userAgent)) return true;
          const started = await link.askPhone<{ ok: boolean }>(`call:start:${session}`);
          if (ended) void link.askPhone(`call:stop:${session}`);
          return !!started?.ok;
        },
        state(next) {
          if (next === "thinking") { setUser(""); setReply(""); }
          setState(next);
        },
        subtitle(role, text) {
          if (role === "user") setUser(text);
          else setReply(current => current + text);
        },
        approval: setRequest,
        ended() {
          release();
          onBack();
        },
        error(code) {
          if (code !== "no_speech") release();
          error(code);
        },
      });
    });
    window.addEventListener("pagehide", release);
    return () => {
      window.removeEventListener("pagehide", release);
      release();
    };
  }, [computer.id, bot.id, session]);
  useEffect(() => {
    const el = captions.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [user, reply]);

  async function route() {
    const result = await link.askPhone<{ ok: boolean }>(`call:${speaker ? "private" : "speaker"}:${session}`);
    if (result?.ok) setSpeaker(!speaker);
    else toast.error(t("phone.routeFailed"));
  }

  const status = state === "speaking" ? t("call.speaking") : state === "thinking" ? t("call.thinking")
    : !state ? t("call.connecting") : muted ? t("call.muted") : t("call.listening");
  return (
    <main className="phone-top phone-bottom fixed inset-0 z-40 flex flex-col bg-bg-base">
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-5">
        <div className="my-auto flex shrink-0 flex-col items-center gap-3 py-5 text-center">
          <Face computer={computer.id} bot={bot} size={request ? 56 : 96} />
          <h1 className="max-w-full truncate text-xl font-semibold">{bot.name}</h1>
          {problem ? <p role="alert">{problem}</p> : <p role="status" className="text-accent">{status}</p>}
        </div>
        {!problem && (
          <div ref={captions} aria-label={t("call.captions")} className="mb-5 flex max-h-[26vh] min-h-14 shrink-0 flex-col gap-2 overflow-y-auto text-center leading-relaxed [overflow-wrap:anywhere]">
            {user && <p className="text-fg-muted">{t("call.you", { text: user })}</p>}
            {reply && <p>{reply}</p>}
            {!user && !reply && <p className="text-fg-muted">{t("call.waiting")}</p>}
          </div>
        )}
        {request && (
          <CallApproval key={JSON.stringify(request)} phone={phone} bot={bot} request={request}
            onHandled={approved => {
              if (!approved && request.kind === "merge") call.current?.dismissMerge(request);
              setRequest(current => current === request ? null : current);
            }} />
        )}
      </div>
      <footer className="flex shrink-0 justify-evenly gap-2 px-3 py-5">
        {!problem && (
          <Button variant={muted ? "default" : "secondary"} disabled={!state} aria-pressed={muted}
            className="h-16 min-w-20 flex-col rounded-2xl" onClick={() => {
              call.current?.mute(!muted);
              setMuted(!muted);
            }}>
            {muted ? <MicrophoneSlash data-icon="inline-start" size={23} /> : <Microphone data-icon="inline-start" size={23} />}
            {muted ? t("call.unmute") : t("call.mute")}
          </Button>
        )}
        <Button variant="danger" className="h-16 min-w-20 flex-col rounded-2xl" onClick={() => { call.current?.hangUp(); onBack(); }}>
          <PhoneDisconnect data-icon="inline-start" weight="fill" size={23} />
          {problem ? t("phone.back") : t("call.end")}
        </Button>
        {!problem && (
          <Button variant={speaker ? "default" : "secondary"} disabled={!state} aria-pressed={speaker}
            className="h-16 min-w-20 flex-col rounded-2xl" onClick={() => void route()}>
            <SpeakerHigh data-icon="inline-start" size={23} />
            {t("phone.speaker")}
          </Button>
        )}
      </footer>
    </main>
  );
}
