import { useCallback, useEffect, useState } from "react";
import { ArrowLeft, CaretLeft, CaretRight, CheckCircle, MinusCircle, PaperPlaneTilt, SpinnerGap } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Review, ReviewSide } from "@/lib/types";
import { SafeMarkdown } from "@/components/ai/message";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { fileOf, handOn, judge, reviewOf, type Computer } from "./link";
import { Fading, awayWords, explain } from "./parts";

/** The suggestions of a Bot, one after the other, each to accept or ignore. */
export function ReviewPage({ computer, id, onBack, onDone }: {
  computer: Computer;
  id: number;
  onBack: () => void;
  onDone: () => void;
}) {
  const { t, locale } = useI18n();
  const [review, setReview] = useState<Review | null>(null);
  const [at, setAt] = useState(0);
  const [busy, setBusy] = useState(false);
  const away = awayWords(t, computer, locale);
  const bot = computer.bots.find((b) => b.id === review?.bot_id);

  // Another device may judge too, and the list of open ones tells when it did.
  const mark = JSON.stringify(computer.tasks.reviews?.find((r) => r.id === id) ?? null);
  const load = useCallback(async () => {
    try {
      const next = await reviewOf(computer.id, id);
      setReview((before) => {
        if (!before) setAt(Math.max(0, next.items.findIndex((i) => i.verdict === "pending")));
        return next;
      });
    } catch (err) {
      toast.error(explain(t, err));
    }
  }, [computer.id, id, t]);
  useEffect(() => void load(), [load, mark]);

  const item = review?.items[at];
  const count = review?.items.length ?? 0;
  const left = review?.items.filter((i) => i.verdict === "pending").length ?? 0;
  const accepted = review?.items.filter((i) => i.verdict === "accepted").length ?? 0;
  const settled = item?.verdict === "sent";

  const act = async (work: () => Promise<void>) => {
    setBusy(true);
    try {
      await work();
    } catch (err) {
      toast.error(explain(t, err));
    } finally {
      setBusy(false);
    }
  };
  const decide = (verdict: "accepted" | "ignored") =>
    act(async () => {
      await judge(computer.id, id, at, verdict);
      setReview((r) => r && { ...r, items: r.items.map((i, n) => (n === at ? { ...i, verdict } : i)) });
      const open = (n: number) => n !== at && review?.items[n].verdict === "pending";
      const order = Array.from({ length: count }, (_, n) => (at + 1 + n) % count);
      const next = order.find(open);
      if (next !== undefined) setAt(next);
    });
  const give = () =>
    act(async () => {
      const made = await handOn(computer.id, id, t("review.taskTitle", { title: review?.title ?? "" }));
      toast.success(t(made.started ? "phone.reviewGiven" : "review.onlyPlanned"));
      onDone();
    });

  return (
    <div className="phone-push phone-top phone-bottom fixed inset-0 z-30 flex flex-col bg-bg-base">
      <header className="flex h-16 shrink-0 items-center gap-2.5 border-b border-border/70 pl-2 pr-2">
        <Button variant="ghost" aria-label={t("phone.back")} onClick={onBack} className="h-11 w-11 rounded-full p-0">
          <ArrowLeft className="h-6 w-6 text-fg" />
        </Button>
        <div className="min-w-0 flex-1">
          <div className="truncate text-[17px] font-semibold leading-tight text-fg">{review?.title ?? t("review.name")}</div>
          <div className="truncate text-[13px] text-fg-muted">{[bot?.name, review?.project].filter(Boolean).join(" · ")}</div>
        </div>
        {count > 1 && (
          <div className="flex shrink-0 items-center">
            <Button variant="ghost" aria-label={t("review.prev")} disabled={at === 0} onClick={() => setAt(at - 1)} className="h-11 w-10 rounded-full p-0">
              <CaretLeft className="h-5 w-5" />
            </Button>
            <span className="min-w-9 text-center text-[13px] tabular-nums text-fg-muted">{at + 1}/{count}</span>
            <Button variant="ghost" aria-label={t("review.next")} disabled={at >= count - 1} onClick={() => setAt(at + 1)} className="h-11 w-10 rounded-full p-0">
              <CaretRight className="h-5 w-5" />
            </Button>
          </div>
        )}
      </header>
      {!review || !item ? (
        <div className="flex flex-1 flex-col gap-4 p-5">
          <Skeleton className="h-7 w-2/3" />
          <Skeleton className="h-24" />
          <Skeleton className="h-56" />
        </div>
      ) : (
        <Fading key={at} className="min-h-0 flex-1" inner="flex flex-col gap-4 px-5 pb-8 pt-5">
          <div className="flex items-start gap-2">
            <h2 className={cn("min-w-0 flex-1 text-xl font-semibold leading-snug text-fg [overflow-wrap:anywhere]", item.verdict === "ignored" && "text-fg-muted")}>{item.title}</h2>
            <Verdict verdict={item.verdict} />
          </div>
          <div className="phone-words text-fg">
            <div className="phone-markdown">
              <SafeMarkdown text={item.reason} />
            </div>
          </div>
          {item.place && <p className="text-[13px] text-fg-muted [overflow-wrap:anywhere]">{item.place}</p>}
          <Side computer={computer.id} review={id} item={at} which="before" side={item.before} />
          <Side computer={computer.id} review={id} item={at} which="after" side={item.after} />
        </Fading>
      )}
      <div className="flex shrink-0 flex-col gap-2.5 border-t border-border/70 px-4 py-3">
        {away ? (
          <p className="text-sm leading-relaxed text-fg-muted">{away}</p>
        ) : (
          <>
            {item && !settled && (
              <div className="flex gap-2.5">
                <Button variant="secondary" disabled={busy} aria-pressed={item.verdict === "ignored"} onClick={() => void decide("ignored")} className="h-[52px] flex-1 rounded-2xl text-base">
                  {t("review.ignore")}
                </Button>
                <Button variant={left > 0 ? "default" : "secondary"} disabled={busy} aria-pressed={item.verdict === "accepted"} onClick={() => void decide("accepted")} className="h-[52px] flex-1 rounded-2xl text-base">
                  {t("review.accept")}
                </Button>
              </div>
            )}
            {accepted > 0 && (
              <Button variant={left === 0 ? "default" : "ghost"} disabled={busy} onClick={() => void give()} className="h-[52px] gap-2 rounded-2xl text-base">
                {busy ? <SpinnerGap className="h-5 w-5 animate-spin" /> : <PaperPlaneTilt className="h-5 w-5" />}
                {t("review.start", { bot: bot?.name ?? "Bot", count: accepted })}
              </Button>
            )}
          </>
        )}
      </div>
    </div>
  );
}

function Verdict({ verdict }: { verdict: Review["items"][number]["verdict"] }) {
  const { t } = useI18n();
  if (verdict === "pending") return null;
  const Mark = verdict === "accepted" ? CheckCircle : verdict === "ignored" ? MinusCircle : PaperPlaneTilt;
  return (
    <span className={cn("mt-1 flex shrink-0 items-center gap-1 text-[13px]", verdict === "accepted" ? "text-status-ok" : "text-fg-muted")}>
      <Mark weight="fill" className="h-4 w-4" />
      {t(verdict === "accepted" ? "review.accepted" : verdict === "ignored" ? "review.ignored" : "review.sent")}
    </span>
  );
}

function Side({ computer, review, item, which, side }: {
  computer: string;
  review: number;
  item: number;
  which: "before" | "after";
  side: ReviewSide;
}) {
  const { t } = useI18n();
  const [src, setSrc] = useState<string | null | undefined>();
  useEffect(() => {
    if (!side.image) return;
    let gone = false;
    setSrc(undefined);
    fileOf(computer, `/api/v1/reviews/${review}/picture?item=${item}&side=${which}`, false).then((s) => !gone && setSrc(s), () => !gone && setSrc(null));
    return () => {
      gone = true;
    };
  }, [computer, review, item, which, side.image]);
  if (!side.image && !side.text) return null;
  return (
    <section className="overflow-hidden rounded-2xl border border-border/70 bg-bg-surface">
      <h3 className="flex items-center gap-2 px-4 py-2.5 text-[13px] font-medium text-fg-muted">
        <span className={cn("h-2 w-2 rounded-full", which === "after" ? "bg-status-ok" : "bg-fg-subtle")} />
        {t(which === "after" ? "review.after" : "review.before")}
      </h3>
      {side.image && src === undefined && <Skeleton className="h-52 rounded-none" />}
      {src && <img src={src} alt={t(which === "after" ? "review.after" : "review.before")} className="w-full bg-bg-base object-contain" />}
      {src === null && <p className="px-4 pb-3 text-sm text-fg-muted">{t("phone.noPicture")}</p>}
      {side.text && (
        <div className="phone-words px-4 py-3 text-fg">
          <div className="phone-markdown">
            <SafeMarkdown text={side.text} />
          </div>
        </div>
      )}
    </section>
  );
}
