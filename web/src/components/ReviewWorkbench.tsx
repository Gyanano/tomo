import { useEffect, useState, type PointerEvent, type ReactNode } from "react";
import {
  ArrowsOutLineHorizontal,
  CaretDown,
  CaretLeft,
  CaretRight,
  Check,
  CheckCircle,
  Columns,
  MinusCircle,
  PaperPlaneTilt,
  SlidersHorizontal,
  Trash,
  X,
} from "@phosphor-icons/react";
import { fetchReviewPicture } from "@/lib/api";
import { formatRelativeTime } from "@/lib/humanize";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { toDataUrl } from "@/lib/results";
import { useReviews, type Picked, type Reviews } from "@/lib/reviews";
import type { BotProfile, OpenReview, Review, ReviewSide, ReviewVerdict } from "@/lib/types";
import { cn } from "@/lib/utils";
import { BotAvatar } from "@/components/BotAvatar";
import { SafeMarkdown } from "@/components/ai/message";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";
import { Slider } from "@/components/ui/slider";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";

const VERDICTS: Record<ReviewVerdict, TranslationKey> = {
  pending: "review.pending",
  accepted: "review.accepted",
  ignored: "review.ignored",
  sent: "review.sent",
};

function VerdictIcon({ verdict }: { verdict: ReviewVerdict }) {
  const size = "h-3.5 w-3.5 shrink-0";
  if (verdict === "accepted") return <CheckCircle weight="fill" className={`${size} text-status-ok`} />;
  if (verdict === "sent") return <PaperPlaneTilt weight="fill" className={`${size} text-status-info`} />;
  if (verdict === "ignored") return <MinusCircle className={`${size} text-fg-subtle`} />;
  return <span className="mx-1 h-1.5 w-1.5 shrink-0 rounded-full bg-status-warn" />;
}

/** In the chat: suggestions of this Bot that wait for the user. */
export function ReviewNotice({ review, onOpen }: { review: OpenReview; onOpen: () => void }) {
  const { t } = useI18n();
  return (
    <Card data-testid={`review-notice-${review.id}`} className="ml-[34px] flex w-[calc(100%-34px)] items-center gap-3 p-3">
      <Columns className="h-5 w-5 shrink-0 text-fg-muted" />
      <div className="min-w-0 flex-1">
        <p className="truncate text-xs font-semibold text-fg">{review.title}</p>
        <p className="truncate text-[11px] text-fg-muted">{review.pending > 0 ? t("review.waiting", { count: review.pending }) : t("review.unsent", { count: review.accepted })}</p>
      </div>
      <Button variant="default" size="sm" type="button" onClick={onOpen}>{t("review.look")}</Button>
    </Card>
  );
}

/** What the app gives to a page of a plugin that is part of the app itself. */
export interface NativePageProps {
  token: string | null;
  hasToken: boolean;
  bots: BotProfile[];
  /** Changes whenever there can be something new. */
  version: string;
  /** Button that opens the left side when it is hidden. */
  leading: ReactNode;
  /** The places of the chats: the list at the left, and the rest. */
  layout: (left: ReactNode, main: ReactNode) => ReactNode;
  /** The user picked something at the left. */
  onPicked: () => void;
  onOpenChannel: (channelId: string) => void;
}

/** The plugin for reviews of an interface. */
export function ReviewWorkbench({ token, hasToken, bots, version, leading, layout, onPicked, onOpenChannel }: NativePageProps) {
  const reviews = useReviews(token, version);
  return layout(
    <ReviewList reviews={reviews} bots={bots} onPicked={onPicked} />,
    <ReviewDetail {...{ reviews, bots, token, hasToken, leading }} onSent={(review) => onOpenChannel(review.channel_id)} />,
  );
}

/** Left side of the workbench: every review with its suggestions. */
function ReviewList({ reviews, bots, onPicked }: {
  reviews: Reviews;
  bots: BotProfile[];
  onPicked: () => void;
}) {
  const { t } = useI18n();
  const [openOnly, setOpenOnly] = useState(true);
  const all = reviews.reviews ?? [];
  const isOpen = (r: Review) => r.items.some((i) => i.verdict === "pending" || i.verdict === "accepted");
  const shown = openOnly ? all.filter((r) => isOpen(r) || r.id === reviews.open?.review.id) : all;
  return (
    <aside data-testid="review-list" className="flex h-full w-full min-w-0 flex-col border-r border-border/60 bg-bg-surface">
      <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border/60 px-3">
        <h1 className="truncate text-xs font-semibold text-fg">{t("review.name")}</h1>
        <ToggleGroup type="single" value={openOnly ? "open" : "all"} onValueChange={(v) => v && setOpenOnly(v === "open")} aria-label={t("review.filter")}>
          <ToggleGroupItem value="open" className="px-2 text-[11px]">{t("review.openOnly")}</ToggleGroupItem>
          <ToggleGroupItem value="all" className="px-2 text-[11px]">{t("review.all")}</ToggleGroupItem>
        </ToggleGroup>
      </div>
      <ScrollArea className="min-h-0 flex-1" viewportClassName="[&>div]:!block">
        <div className="flex flex-col gap-4 px-2 py-3">
          {reviews.reviews === null && <Skeleton className="mx-1 h-24" />}
          {shown.map((review) => {
            const bot = bots.find((b) => b.id === review.bot_id);
            return (
              <section key={review.id} className="group flex flex-col gap-0.5">
                <div className="flex items-center gap-2 px-2 pb-1">
                  <BotAvatar avatar={bot?.avatar} size={18} label={bot?.name ?? "Bot"} />
                  <div className="min-w-0 flex-1">
                    <h2 className="truncate text-xs font-semibold text-fg" title={review.title}>{review.title}</h2>
                    <p className="truncate text-[10px] text-fg-subtle">
                      {[review.project, formatRelativeTime(review.created_at_ms, t)].filter(Boolean).join(" · ")}
                    </p>
                  </div>
                  <Tip label={t("review.remove")}>
                    <Button variant="ghost" size="icon-sm" type="button" aria-label={`${t("review.remove")}: ${review.title}`} onClick={() => void reviews.remove(review)} className="h-6 w-6 text-fg-subtle opacity-0 focus-visible:opacity-100 group-hover:opacity-100">
                      <Trash className="h-3.5 w-3.5" />
                    </Button>
                  </Tip>
                </div>
                {review.items.map((item, index) => {
                  const active = reviews.open?.review.id === review.id && reviews.open.index === index;
                  return (
                    <Button
                      key={index}
                      variant={active ? "secondary" : "ghost"}
                      type="button"
                      aria-current={active ? "true" : undefined}
                      onClick={() => {
                        reviews.pick({ review, item, index });
                        onPicked();
                      }}
                      className="h-auto min-h-8 w-full justify-start gap-2 whitespace-normal px-2 py-1.5 text-left font-normal"
                    >
                      <VerdictIcon verdict={item.verdict} />
                      <span className={cn("min-w-0 flex-1 text-xs leading-snug", item.verdict === "ignored" ? "text-fg-subtle line-through" : "text-fg")}>{item.title}</span>
                    </Button>
                  );
                })}
              </section>
            );
          })}
        </div>
      </ScrollArea>
    </aside>
  );
}

function usePicture(token: string | null, picked: Picked, side: "before" | "after"): string | null | undefined {
  const [url, setUrl] = useState<string | null>();
  const { review, index } = picked;
  const has = Boolean(picked.item[side].image);
  useEffect(() => {
    if (!has) return undefined;
    let gone = false;
    setUrl(undefined);
    fetchReviewPicture(token, review.id, index, side)
      .then(({ bytes, type }) => toDataUrl(bytes, type))
      .then((next) => !gone && setUrl(next))
      .catch(() => !gone && setUrl(null));
    return () => {
      gone = true;
    };
  }, [token, review.id, index, side, has]);
  return has ? url : null;
}

function SideCard({ label, after, side, url, waiting }: {
  label: string;
  after: boolean;
  side: ReviewSide;
  url: string | null | undefined;
  waiting: boolean;
}) {
  const { t } = useI18n();
  return (
    <Card className="flex min-w-0 flex-col overflow-hidden bg-bg-surface">
      <div className="flex items-center gap-2 border-b border-border/60 px-3 py-2 text-[11px] font-medium text-fg-muted">
        <span className={cn("h-1.5 w-1.5 rounded-full", after ? "bg-status-ok" : "bg-fg-subtle")} />
        {label}
      </div>
      {waiting && <Skeleton className="m-3 h-48" />}
      {url && <img src={url} alt={label} className="max-h-[62vh] w-full bg-bg-base object-contain" />}
      {side.text ? (
        <div className="flex flex-col gap-2 px-3 py-3 text-xs leading-relaxed text-fg [overflow-wrap:anywhere]">
          <SafeMarkdown text={side.text} />
        </div>
      ) : (
        !url && !waiting && <p className="px-3 py-6 text-center text-[11px] text-fg-subtle">{t("review.noSide")}</p>
      )}
    </Card>
  );
}

/** Both pictures on top of each other, with a line to drag. */
function Curtain({ before, after }: { before: string; after: string }) {
  const { t } = useI18n();
  const [split, setSplit] = useState(50);
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const box = e.currentTarget.getBoundingClientRect();
    setSplit(Math.round(Math.max(0, Math.min(1, (e.clientX - box.left) / box.width)) * 100));
  };
  return (
    <div className="flex flex-col gap-2">
      <div className="flex justify-between px-1 text-[11px] font-medium text-fg-muted">
        <span>{t("review.before")}</span>
        <span>{t("review.after")}</span>
      </div>
      <Card
        className="relative isolate cursor-ew-resize touch-none select-none overflow-hidden bg-bg-base"
        onPointerDown={(e) => {
          if (!e.isPrimary || e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          move(e);
        }}
        onPointerMove={(e) => e.currentTarget.hasPointerCapture(e.pointerId) && move(e)}
      >
        <img src={after} alt={t("review.after")} draggable={false} className="max-h-[62vh] w-full object-contain" />
        <img src={before} alt={t("review.before")} draggable={false} className="absolute inset-0 h-full w-full object-contain" style={{ clipPath: `inset(0 ${100 - split}% 0 0)` }} />
        {/* Visible on light and dark pictures. */}
        <div className="pointer-events-none absolute inset-y-0 w-0.5 -translate-x-1/2 bg-white mix-blend-difference" style={{ left: `${split}%` }} />
        <div className="pointer-events-none absolute inset-y-0 w-0" style={{ left: `${split}%` }}>
          <Badge className="absolute left-1/2 top-1/2 h-8 -translate-x-1/2 -translate-y-1/2 rounded-full bg-bg-elevated px-1 text-fg shadow-panel">
            <ArrowsOutLineHorizontal size={15} />
          </Badge>
        </div>
      </Card>
      <Slider value={[split]} min={0} max={100} step={1} onValueChange={([v]) => setSplit(v)} aria-label={t("review.drag")} className="h-6" />
    </div>
  );
}

/** Right side of the workbench: one suggestion with its before and after. */
function ReviewDetail({ reviews, bots, token, hasToken, leading, onSent }: {
  reviews: Reviews;
  bots: BotProfile[];
  token: string | null;
  hasToken: boolean;
  /** Button that opens the list when it is hidden. */
  leading?: ReactNode;
  onSent: (review: Review) => void;
}) {
  const { t } = useI18n();
  const { open } = reviews;
  if (!open) {
    return (
      <div className="flex h-full flex-col">
        {leading && <div className="flex h-11 items-center px-3">{leading}</div>}
        <div className="m-auto flex max-w-xs flex-col items-center gap-2 px-6 text-center">
          <Columns className="h-6 w-6 text-fg-subtle" />
          <p className="text-xs leading-relaxed text-fg-muted">{t(reviews.reviews === null ? "common.loading" : "review.nothing")}</p>
        </div>
      </div>
    );
  }
  return <Suggestion key={`${open.review.id}/${open.index}`} {...{ reviews, open, bots, token, hasToken, leading, onSent }} />;
}

function Suggestion({ reviews, open, bots, token, hasToken, leading, onSent }: {
  reviews: Reviews;
  open: Picked;
  bots: BotProfile[];
  token: string | null;
  hasToken: boolean;
  leading?: ReactNode;
  onSent: (review: Review) => void;
}) {
  const { t } = useI18n();
  const [curtain, setCurtain] = useState(false);
  const [busy, setBusy] = useState(false);
  const { review, item } = open;
  const before = usePicture(token, open, "before");
  const after = usePicture(token, open, "after");
  const bot = bots.find((b) => b.id === review.bot_id);
  const accepted = review.items.filter((i) => i.verdict === "accepted").length;
  const settled = item.verdict === "sent" || !hasToken;

  // Accept or ignore one after the other without the mouse.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const typing = (e.target as Element | null)?.closest?.("input, textarea, [contenteditable], [role=dialog], [role=menu], [role=slider]");
      if (typing || e.metaKey || e.ctrlKey || e.altKey || e.isComposing) return;
      if (e.key === "ArrowLeft") reviews.step(-1);
      else if (e.key === "ArrowRight") reviews.step(1);
      else if (settled) return;
      else if (e.key === "a") void reviews.decide(open, "accepted");
      else if (e.key === "x") void reviews.decide(open, "ignored");
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const send = async (start: boolean) => {
    setBusy(true);
    const sent = await reviews.send(review, start);
    setBusy(false);
    if (sent && start) onSent(review);
  };
  const judge = (verdict: ReviewVerdict) => void reviews.decide(open, item.verdict === verdict ? "pending" : verdict);

  return (
    <main data-testid="review-detail" className="flex h-full min-w-0 flex-1 flex-col bg-bg-base">
      <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-5 py-5 thin-scroll">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="flex min-w-0 flex-1 items-start gap-2">
            {leading}
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="text-base font-semibold tracking-tight text-fg [overflow-wrap:anywhere]">{item.title}</h2>
                <Badge variant={item.verdict === "accepted" ? "ok" : item.verdict === "sent" ? "info" : "neutral"}>{t(VERDICTS[item.verdict])}</Badge>
              </div>
              {item.place && <p className="mt-1 font-mono text-[11px] text-fg-subtle [overflow-wrap:anywhere]">{item.place}</p>}
            </div>
          </div>
          {before && after && (
            <ToggleGroup type="single" value={curtain ? "drag" : "side"} onValueChange={(v) => v && setCurtain(v === "drag")}>
              <ToggleGroupItem value="side" className="gap-1.5 px-2 text-[11px]"><Columns size={14} />{t("review.side")}</ToggleGroupItem>
              <ToggleGroupItem value="drag" className="gap-1.5 px-2 text-[11px]"><SlidersHorizontal size={14} />{t("review.drag")}</ToggleGroupItem>
            </ToggleGroup>
          )}
        </div>
        <div className="flex max-w-2xl flex-col gap-2 text-xs leading-relaxed text-fg [overflow-wrap:anywhere]">
          <SafeMarkdown text={item.reason} />
        </div>
        {curtain && before && after ? (
          <Curtain before={before} after={after} />
        ) : (
          <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,280px),1fr))] items-start gap-3">
            <SideCard label={t("review.before")} after={false} side={item.before} url={before} waiting={before === undefined} />
            <SideCard label={t("review.after")} after side={item.after} url={after} waiting={after === undefined} />
          </div>
        )}
      </div>
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-border/60 px-5 py-3">
        <div className="flex items-center gap-0.5">
          <Button variant="ghost" size="icon-sm" type="button" disabled={reviews.position <= 0} onClick={() => reviews.step(-1)} aria-label={t("review.prev")}>
            <CaretLeft className="h-3.5 w-3.5" />
          </Button>
          <span className="min-w-12 text-center text-[11px] tabular-nums text-fg-muted">{open.index + 1} / {review.items.length}</span>
          <Button variant="ghost" size="icon-sm" type="button" disabled={reviews.position >= reviews.count - 1} onClick={() => reviews.step(1)} aria-label={t("review.next")}>
            <CaretRight className="h-3.5 w-3.5" />
          </Button>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Tip label={`${t("review.ignore")} (X)`}>
            <Button variant={item.verdict === "ignored" ? "secondary" : "ghost"} size="sm" type="button" disabled={settled} aria-pressed={item.verdict === "ignored"} onClick={() => judge("ignored")}>
              <X className="h-3.5 w-3.5" />
              {t("review.ignore")}
            </Button>
          </Tip>
          <Tip label={`${t("review.accept")} (A)`}>
            <Button variant={item.verdict === "accepted" ? "success" : "outline"} size="sm" type="button" disabled={settled} aria-pressed={item.verdict === "accepted"} onClick={() => judge("accepted")}>
              <Check className="h-3.5 w-3.5" />
              {t("review.accept")}
            </Button>
          </Tip>
          {accepted > 0 && (
            <div className="flex items-center gap-px">
              <Button variant="default" size="sm" type="button" disabled={busy || !hasToken} onClick={() => void send(true)} className="rounded-r-none">
                <PaperPlaneTilt className="h-3.5 w-3.5" />
                {t("review.start", { bot: bot?.name ?? "Bot", count: accepted })}
              </Button>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button variant="default" size="sm" type="button" disabled={busy || !hasToken} aria-label={t("review.more")} className="rounded-l-none px-1.5">
                    <CaretDown className="h-3 w-3" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem onSelect={() => void send(false)}>{t("review.plan")}</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          )}
        </div>
      </div>
    </main>
  );
}
