import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Microphone, MicrophoneSlash, PhoneDisconnect } from "@phosphor-icons/react";
import { CallApproval } from "./CallApproval";
import type { Approval } from "@/lib/callApproval";
import { notifyCall } from "@/lib/desktop";
import { BotAvatar } from "./BotAvatar";
import { callError } from "./CallSettings";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { toast } from "@/components/ui/sonner";
import { callUrl } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { stopReading } from "@/lib/readAloud";
import type { BotProfile } from "@/lib/types";
import { connectCall, type CallState } from "@/lib/voiceCall";

function Timer() {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const start = Date.now();
    const timer = setInterval(() => setSeconds(Math.floor((Date.now() - start) / 1000)), 1000);
    return () => clearInterval(timer);
  }, []);
  const pad = (n: number) => String(n).padStart(2, "0");
  return <span className="tabular-nums text-fg-muted">{pad(Math.floor(seconds / 60))}:{pad(seconds % 60)}</span>;
}

/** A call as a window of its own, or floating over the page where there are no windows. */
export function CallPanel({ bot, token, away, floating, onReturn, onHandled, onEnd }: {
  bot: BotProfile;
  token: string | null;
  away: boolean;
  floating?: boolean;
  onReturn: () => void;
  onHandled: () => void;
  onEnd: () => void;
}) {
  const { t } = useI18n();
  const call = useRef<ReturnType<typeof connectCall> | null>(null);
  const [state, setState] = useState<CallState>();
  const [request, setRequest] = useState<Approval | null>(null);
  const [muted, setMuted] = useState(false);
  const [user, setUser] = useState("");
  const [reply, setReply] = useState("");
  /** Why the call is over. */
  const [over, setOver] = useState("");
  const captions = useRef<HTMLDivElement>(null);
  const approval = useEffectEvent((next: Approval | null) => {
    setRequest(next);
    if (next && (away || document.hidden || !document.hasFocus())) {
      const session = call.current;
      void notifyCall(t("call.notification", { bot: bot.name }), t("call.tap"), () => {
        if (call.current === session) onReturn();
      }).catch(() => {});
    }
  });
  const error = useEffectEvent((code: string) => {
    if (code === "no_speech") return toast.info(t("call.again"));
    setRequest(null);
    setOver(t(callError(code, code === "microphone" ? "call.microphone" : "call.ended")));
  });
  const ended = useEffectEvent(() => {
    setRequest(null);
    setOver(t("call.over"));
    window.setTimeout(onEnd, 900);
  });
  useEffect(() => {
    stopReading();
    const session = connectCall(callUrl(bot.id), {
      state(next) {
        if (next === "thinking") {
          setUser("");
          setReply("");
        }
        setState(next);
      },
      subtitle(role, text) {
        if (role === "user") setUser(text);
        else setReply((current) => current + text);
      },
      approval,
      error,
      ended,
    });
    call.current = session;
    return () => {
      call.current = null;
      session.hangUp();
    };
  }, [bot.id]);
  useEffect(() => {
    const el = captions.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [user, reply]);

  const muteLabel = muted ? t("call.unmute") : t("call.mute");
  const status = over || (state === "thinking" ? t("call.thinking") : state === "speaking" ? t("call.speaking")
    : muted ? t("call.muted") : state ? t("call.listening") : t("call.connecting"));
  const panel = (
    <>
      <div data-tauri-drag-region className="flex shrink-0 flex-col items-center gap-2 px-5 pt-9 text-center">
        <BotAvatar avatar={bot.avatar} size={request ? 48 : 84} className="pointer-events-none" />
        <div className="pointer-events-none max-w-full truncate text-base font-semibold">{bot.name}</div>
        <div className="pointer-events-none flex items-center gap-2 text-xs">
          <span role="status" className={over ? "text-fg-muted" : "text-accent"}>{status}</span>
          {state && !over && <Timer />}
        </div>
      </div>
      <div ref={captions} aria-label={t("call.captions")}
        className="thin-scroll my-3 flex min-h-0 flex-1 flex-col gap-1.5 overflow-y-auto px-5 text-center text-xs leading-relaxed [overflow-wrap:anywhere]">
        {user && <p className="text-fg-muted">{t("call.you", { text: user })}</p>}
        {reply && <p>{reply}</p>}
      </div>
      {request && token && (
        <div className="shrink-0 px-3">
          <CallApproval key={JSON.stringify(request)} bot={bot} token={token} request={request}
            onHandled={(approved) => {
              if (!approved && request.kind === "merge") call.current?.dismissMerge(request);
              // A newer request can arrive while the previous HTTP response is in flight.
              setRequest(current => current === request ? null : current);
              onHandled();
            }} />
        </div>
      )}
      <div className="flex shrink-0 justify-center gap-8 px-5 pb-6 pt-3">
        {!over && (
          <div className="flex flex-col items-center gap-1.5 text-[11px] text-fg-muted">
            <Button variant={muted ? "default" : "secondary"} aria-label={muteLabel} aria-pressed={muted} disabled={!state}
              className="h-12 w-12 rounded-full p-0" onClick={() => {
                call.current?.mute(!muted);
                setMuted(!muted);
              }}>
              {muted ? <MicrophoneSlash size={21} /> : <Microphone size={21} />}
            </Button>
            <span aria-hidden>{muteLabel}</span>
          </div>
        )}
        <div className="flex flex-col items-center gap-1.5 text-[11px] text-fg-muted">
          <Button variant="danger" aria-label={over ? t("common.close") : t("call.end")} className="h-12 w-12 rounded-full p-0"
            onClick={() => { call.current?.hangUp(); onEnd(); }}>
            <PhoneDisconnect weight="fill" size={22} />
          </Button>
          <span aria-hidden>{over ? t("common.close") : t("call.end")}</span>
        </div>
      </div>
    </>
  );
  if (!floating) return <main className="flex h-full w-full select-none flex-col bg-bg-surface text-fg">{panel}</main>;
  return (
    <Card data-testid="call-panel" className="fixed right-5 top-16 z-40 flex h-[26rem] max-h-[calc(100vh-6rem)] w-72 flex-col overflow-hidden rounded-2xl shadow-panel">
      {panel}
    </Card>
  );
}
