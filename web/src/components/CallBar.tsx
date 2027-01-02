import { useEffect, useEffectEvent, useRef, useState } from "react";
import { ClosedCaptioning, Microphone, MicrophoneSlash, PhoneDisconnect } from "@phosphor-icons/react";
import { CallApproval } from "./CallApproval";
import type { Approval } from "@/lib/callApproval";
import { notifyCall } from "@/lib/desktop";
import { BotAvatar } from "./BotAvatar";
import { callError } from "./CallSettings";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { toast } from "@/components/ui/sonner";
import { Tip } from "@/components/ui/tooltip";
import { callUrl } from "@/lib/api";
import { cn } from "@/lib/utils";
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

export function CallBar({ bot, token, away, onReturn, onHandled, onEnd }: {
  bot: BotProfile;
  token: string | null;
  away: boolean;
  onReturn: () => void;
  onHandled: () => void;
  onEnd: (missing: boolean) => void;
}) {
  const { t } = useI18n();
  const call = useRef<ReturnType<typeof connectCall> | null>(null);
  const [state, setState] = useState<CallState>();
  const [request, setRequest] = useState<Approval | null>(null);
  const approval = useEffectEvent((next: Approval | null) => {
    setRequest(next);
    if (next && (away || document.hidden || !document.hasFocus())) {
      const session = call.current;
      void notifyCall(t("call.notification", { bot: bot.name }), t("call.tap"), () => {
        if (call.current === session) onReturn();
      }).catch(() => {});
    }
  });
  const [muted, setMuted] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [user, setUser] = useState("");
  const [reply, setReply] = useState("");
  const captions = useRef<HTMLDivElement>(null);
  const error = useEffectEvent((code: string) => {
    if (code === "no_speech") return toast.info(t("call.again"));
    const fallback = code === "microphone" ? "call.microphone" : "call.ended";
    toast.error(t(callError(code, fallback)));
    onEnd(code === "missing_key");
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
  }, [expanded, user, reply]);

  const muteLabel = muted ? t("call.unmute") : t("call.mute");
  const status = state === "thinking" ? t("call.thinking") : state === "speaking" ? t("call.speaking")
    : muted ? t("call.muted") : state ? t("call.listening") : t("common.connecting");
  return (
    <div className={cn("sticky top-0 z-10 my-1.5 flex w-[min(24rem,96%)] shrink-0 flex-col gap-1.5 self-center",
      request && "h-12")}>
      {request && token && (
        <CallApproval key={JSON.stringify(request)} bot={bot} token={token} request={request}
          onHandled={(approved) => {
            if (!approved && request.kind === "merge") call.current?.dismissMerge(request);
            // A newer request can arrive while the previous HTTP response is in flight.
            setRequest(current => current === request ? null : current);
            onHandled();
          }} />
      )}
      <Collapsible open={expanded} onOpenChange={setExpanded} asChild>
        <Card className="shrink-0 rounded-2xl shadow-panel">
          <CardHeader className="gap-2 border-0 px-2 py-1.5">
            <BotAvatar avatar={bot.avatar} size={32} />
            <div className="min-w-0 flex-1 text-xs">
              <div className="truncate font-medium">{bot.name}</div>
              <div className="flex items-center gap-2 text-[11px]">
                <span role="status" className="text-accent">{status}</span>
                {state && <Timer />}
              </div>
            </div>
            <Tip label={t("call.captions")} side="bottom">
              <CollapsibleTrigger asChild>
                <Button variant={expanded ? "secondary" : "ghost"} size="icon" aria-label={t("call.captions")}>
                  <ClosedCaptioning size={19} />
                </Button>
              </CollapsibleTrigger>
            </Tip>
            <Tip label={muteLabel} side="bottom">
              <Button variant={muted ? "secondary" : "ghost"} size="icon" aria-label={muteLabel}
                aria-pressed={muted} disabled={!state} onClick={() => {
                  call.current?.mute(!muted);
                  setMuted(!muted);
                }}>
                {muted ? <MicrophoneSlash size={18} /> : <Microphone size={18} />}
              </Button>
            </Tip>
            <Tip label={t("call.end")} side="bottom">
              <Button variant="danger" size="icon" className="rounded-full" aria-label={t("call.end")}
                onClick={() => { call.current?.hangUp(); onEnd(false); }}>
                <PhoneDisconnect weight="fill" size={19} />
              </Button>
            </Tip>
          </CardHeader>
          <CollapsibleContent>
            <CardContent className="border-t border-border px-3 py-2">
              <div ref={captions} className="flex max-h-24 flex-col gap-1 overflow-y-auto break-words text-xs leading-relaxed">
                {user && <p className="text-fg-muted">{t("call.you", { text: user })}</p>}
                {reply && <p>{reply}</p>}
                {!user && !reply && <p className="text-fg-muted">{t("call.waiting")}</p>}
              </div>
            </CardContent>
          </CollapsibleContent>
        </Card>
      </Collapsible>
    </div>
  );
}
