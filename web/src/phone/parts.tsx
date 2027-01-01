import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  CheckCircle,
  CircleNotch,
  StopCircle,
  WarningCircle,
  XCircle,
  type Icon,
} from "@phosphor-icons/react";
import { useI18n, type TranslateFn } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { BotAvatar } from "@/components/BotAvatar";
import { runStatusText } from "@/components/RunCard";
import type { ChatRun } from "@/lib/types";
import { fileOf, type Bot, type Computer } from "./link";

/** Sentences for the words with which a request fails. */
export function explain(t: TranslateFn, err: unknown): string {
  const word = (err instanceof Error ? err.message : String(err)).trim();
  switch (word) {
    case "offline":
    case "unreachable":
      return t("phone.errorOffline");
    case "lost":
      return t("phone.errorLost");
    case "changed":
      return t("phone.errorChanged");
    case "answered":
      return t("card.already");
    case "gone":
      return t("phone.errorGone");
    case "large":
      return t("phone.errorLarge");
    case "code_invalid":
      return t("devices.codeInvalid");
    case "code_unreadable":
      return t("devices.codeUnreadable");
    default:
      return t("phone.errorRefused");
  }
}

/** Time of today, a weekday of this week, or the date. */
export function shortTime(atMs: number, locale: string): string {
  const at = new Date(atMs);
  const days = (new Date().setHours(0, 0, 0, 0) - new Date(atMs).setHours(0, 0, 0, 0)) / 86_400_000;
  if (days <= 0) return at.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
  if (days < 7) return at.toLocaleDateString(locale, { weekday: "short" });
  return at.toLocaleDateString(locale, { month: "numeric", day: "numeric" });
}

/** The words of a message in one line. */
export const oneLine = (text: string) => text.replace(/[*`#>]/g, "").replace(/\s+/g, " ").trim();

/** Up to four of its Bots stand for a group. */
export function GroupFace({ computer, group, bots, size, faded, badge }: {
  computer: string;
  group: Bot;
  bots: Bot[];
  size: number;
  faded?: boolean;
  badge?: ReactNode;
}) {
  const members = (group.members ?? []).flatMap((id) => bots.find((b) => b.kind !== "group" && b.id === id) ?? []).slice(0, 4);
  const tile = Math.floor((size - 8) / 2);
  return (
    <span className="relative shrink-0">
      <span
        style={{ width: size, height: size }}
        className={cn("grid grid-cols-2 place-content-center place-items-center gap-0.5 rounded-[28%] bg-bg-elevated p-0.5", faded && "opacity-45 grayscale")}
      >
        {members.map((bot) => <Face key={bot.id} computer={computer} bot={bot} size={tile} />)}
      </span>
      {badge && <span className="absolute -bottom-1 -right-1 flex h-5 w-5 items-center justify-center rounded-full bg-bg-base">{badge}</span>}
    </span>
  );
}

/** Picture of a Bot, which may be a file on its computer. `badge` sits at its corner. */
export function Face({ computer, bot, size, faded, badge }: {
  computer: string;
  bot: Bot | undefined;
  size: number;
  faded?: boolean;
  badge?: ReactNode;
}) {
  const file = bot?.avatar?.startsWith("custom:") ? bot.avatar.slice("custom:".length) : null;
  const [picture, setPicture] = useState<string | null>(null);
  useEffect(() => {
    if (!file) return;
    let gone = false;
    fileOf(computer, `/api/v1/avatars/${file}`, true).then((p) => !gone && setPicture(p), () => undefined);
    return () => {
      gone = true;
    };
  }, [computer, file]);
  return (
    <span className="relative shrink-0">
      <BotAvatar
        avatar={file ? picture : bot?.avatar}
        size={size}
        label={bot?.name}
        className={cn("rounded-[28%]", faded && "opacity-45 grayscale")}
      />
      {badge && (
        <span className="absolute -bottom-1 -right-1 flex h-5 w-5 items-center justify-center rounded-full bg-bg-base">
          {badge}
        </span>
      )}
    </span>
  );
}

const LOOKS: Record<ChatRun["status"], [Icon, string]> = {
  working: [CircleNotch, "text-status-info"],
  needs_you: [WarningCircle, "text-status-warn"],
  done: [CheckCircle, "text-status-ok"],
  failed: [XCircle, "text-status-danger"],
  stopped: [StopCircle, "text-fg-subtle"],
};

export function RunMark({ run, className = "h-5 w-5" }: { run: ChatRun; className?: string }) {
  const [Mark, tone] = LOOKS[run.status];
  return (
    <Mark
      weight={run.status === "working" ? "bold" : "fill"}
      className={cn("shrink-0", tone, run.status === "working" && "animate-spin [animation-duration:1.6s]", className)}
    />
  );
}

/** Status of a task in words, for one that goes on with how long it has. */
export function useRunWords(run: ChatRun): string {
  const { t } = useI18n();
  const [, tick] = useState(0);
  const working = run.status === "working";
  useEffect(() => {
    if (!working) return;
    const timer = window.setInterval(() => tick((n) => n + 1), 30_000);
    return () => window.clearInterval(timer);
  }, [working]);
  if (!working) return runStatusText(run, t);
  const minutes = Math.max(0, Math.floor((Date.now() - run.created_at_ms) / 60_000));
  if (minutes < 1) return t("run.working");
  const since = minutes < 60 ? t("phone.minutes", { n: minutes }) : t("phone.hours", { n: Math.floor(minutes / 60) });
  return `${t("run.working")} · ${since}`;
}

export const isAway = (computer: Computer) => computer.state === "offline" || computer.state === "unpaired";

/** Why nothing can be sent to a computer, or nothing when it can. */
export function awayWords(t: TranslateFn, computer: Computer, locale: string): string | null {
  if (computer.state === "unpaired") return t("phone.unpaired", { name: computer.name });
  if (computer.state === "offline") {
    return t("phone.away", { name: computer.name, time: shortTime(computer.since_ms, locale) });
  }
  return computer.state === "connecting" ? t("phone.connecting", { name: computer.name }) : null;
}

/** Scrolls what does not fit. Where more follows, the last lines fade out. */
export function Fading({ className, inner, children }: { className?: string; inner?: string; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState(false);
  const look = () => {
    const el = box.current;
    if (el) setMore(el.scrollHeight - el.scrollTop - el.clientHeight > 4);
  };
  useEffect(() => {
    const watch = new ResizeObserver(look);
    if (box.current) watch.observe(box.current);
    if (content.current) watch.observe(content.current);
    return () => watch.disconnect();
  }, []);
  return (
    // The box keeps its color, and only what is in it fades.
    <div className={cn("flex flex-col overflow-hidden", className)}>
      <div ref={box} onScroll={look} className={cn("phone-fade min-h-0 flex-1 overflow-y-auto overscroll-contain", more && "phone-more")}>
        <div ref={content} className={inner}>
          {children}
        </div>
      </div>
    </div>
  );
}
