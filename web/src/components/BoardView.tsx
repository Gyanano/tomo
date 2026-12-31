import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";
import type { KanbanCard, UserSettings, ViewsSnapshot } from "@/lib/types";
import { translateState, useI18n, type TranslationKey } from "@/lib/i18n";
import { resolveBotForAttempt } from "@/lib/bots";
import {
  buildThreadSummaries,
  getAttemptIdsForWorkItem,
  getHiddenWorkItemSet,
  isTerminalState,
  normalizeLifecycleState,
  resolveEffectiveWorkItemState,
} from "@/lib/selectors";
import { stateTone } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { ItemResult } from "./ResultBadge";

type BoardColumnKey = "queued" | "running" | "attention" | "done" | "stopped";

interface BoardColumnDef {
  key: BoardColumnKey;
  labelKey: TranslationKey;
  tone: "neutral" | "info" | "warn" | "ok" | "danger";
}

const FIXED_COLUMNS: BoardColumnDef[] = [
  { key: "queued", labelKey: "board.colQueued", tone: "neutral" },
  { key: "running", labelKey: "board.colRunning", tone: "info" },
  { key: "attention", labelKey: "board.colAttention", tone: "warn" },
  { key: "done", labelKey: "board.colDone", tone: "ok" },
  { key: "stopped", labelKey: "board.colStopped", tone: "danger" },
];

interface EnrichedCard extends KanbanCard {
  effectiveState: string;
  /** The task waits only because an answer was delivered; nothing needs a decision. */
  isResult: boolean;
}

function classifyColumn(
  state: string,
  needsAttention: boolean,
  isResult: boolean,
): BoardColumnKey {
  const s = normalizeLifecycleState(state);
  if (
    s.includes("integrated") ||
    s.includes("succeeded") ||
    s.includes("completed") ||
    s.includes("done")
  ) {
    return "done";
  }
  if (
    s.includes("fail") ||
    s.includes("cancel") ||
    s.includes("abort") ||
    s.includes("reject") ||
    s.includes("abandon") ||
    s.includes("return")
  ) {
    return "stopped";
  }
  if (isResult) return "running";
  if (
    needsAttention ||
    s.includes("waitinghuman") ||
    s.includes("quarantin") ||
    s.includes("attention")
  ) {
    return "attention";
  }
  if (
    s.includes("running") ||
    s.includes("executing") ||
    s.includes("verifying") ||
    s === "ready" ||
    s.includes("active")
  ) {
    return "running";
  }
  return "queued";
}

export function BoardView({
  views,
  settings = null,
  onSelectThread,
}: {
  views: ViewsSnapshot | null;
  settings?: UserSettings | null;
  onSelectThread: (workItemId: number) => void;
}) {
  const { t } = useI18n();

  const buckets: Record<BoardColumnKey, EnrichedCard[]> = {
    queued: [],
    running: [],
    attention: [],
    done: [],
    stopped: [],
  };

  if (views) {
    const attentionKinds = new Map(
      buildThreadSummaries(views).map((th) => [th.workItemId, th.attentionKind]),
    );

    const hidden = getHiddenWorkItemSet(views);
    const cardMap = new Map<number, { card: KanbanCard; fallbackState?: string }>();

    for (const [colState, cards] of Object.entries(views.kanban.columns ?? {})) {
      for (const card of cards) {
        if (!hidden.has(card.work_item_id) && !cardMap.has(card.work_item_id)) {
          cardMap.set(card.work_item_id, { card, fallbackState: colState });
        }
      }
    }
    for (const wi of Object.values(views.diffs.work_items ?? {})) {
      if (!hidden.has(wi.work_item_id) && !cardMap.has(wi.work_item_id)) {
        cardMap.set(wi.work_item_id, {
          card: {
            work_item_id: wi.work_item_id,
            title: wi.title,
            trust: wi.trust,
            winner_attempt_id: wi.winner_attempt_id,
          },
          fallbackState: wi.state,
        });
      }
    }
    for (const node of Object.values(views.dag.nodes ?? {})) {
      if (!hidden.has(node.work_item_id) && !cardMap.has(node.work_item_id)) {
        cardMap.set(node.work_item_id, {
          card: {
            work_item_id: node.work_item_id,
            title: node.title,
            trust: "Standard",
          },
          fallbackState: node.state,
        });
      }
    }

    for (const { card, fallbackState } of cardMap.values()) {
      const effectiveState = resolveEffectiveWorkItemState(
        views,
        card.work_item_id,
        fallbackState,
      );
      const attentionKind = attentionKinds.get(card.work_item_id);
      const needsAttention =
        !isTerminalState(effectiveState) && attentionKind === "decision";
      const isResult =
        attentionKind === "result" &&
        normalizeLifecycleState(effectiveState) === "waitinghuman";
      const col = classifyColumn(effectiveState, needsAttention, isResult);
      buckets[col].push({ ...card, effectiveState, isResult });
    }

    for (const key of Object.keys(buckets) as BoardColumnKey[]) {
      buckets[key].sort((a, b) => b.work_item_id - a.work_item_id);
    }
  }

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg-base p-4 sm:p-6">
      <div className="mb-4 flex shrink-0 flex-col gap-1">
        <h1 className="text-base font-semibold text-fg">{t("board.title")}</h1>
        <p className="text-xs text-fg-muted">{t("board.subtitle")}</p>
      </div>

      <ScrollArea horizontal type="always" className="min-h-0 flex-1">
        <div className="flex min-h-full items-stretch gap-3 pb-4">
          {FIXED_COLUMNS.map((col) => {
            const cards = buckets[col.key];
            return (
              <div
                key={col.key}
                className="flex min-w-[200px] flex-1 flex-col rounded-lg border border-border bg-bg-surface"
              >
                <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2.5">
                  <span className="truncate text-xs font-semibold text-fg">
                    {t(col.labelKey)}
                  </span>
                  <Badge variant={cards.length > 0 ? col.tone : "neutral"}>
                    {cards.length}
                  </Badge>
                </div>

                <div className="flex flex-1 flex-col gap-2 p-2.5">
                  {cards.length === 0 ? (
                    <div className="flex flex-1 items-center justify-center rounded-md border border-dashed border-border/80 bg-bg-base/40 px-3 py-8 text-center text-[11px] text-fg-subtle">
                      {t("board.emptyColumn")}
                    </div>
                  ) : (
                    cards.map((card) => {
                      const attemptIds = getAttemptIdsForWorkItem(
                        views,
                        card.work_item_id,
                      );
                      const bots = attemptIds
                        .slice(0, 2)
                        .map((aid) =>
                          resolveBotForAttempt(views, settings, aid),
                        );
                      return (
                        <Card
                          key={card.work_item_id}
                          className="flex flex-col overflow-hidden rounded-md bg-bg-elevated hover:border-border-strong"
                        >
                          <Button
                            variant="ghost"
                            type="button"
                            onClick={() => onSelectThread(card.work_item_id)}
                            className="flex h-auto w-full flex-col items-stretch justify-start gap-2 whitespace-normal rounded-none p-2.5 text-left hover:bg-bg-hover"
                          >
                            <div className="flex items-center justify-between gap-2">
                              <span className="font-mono text-[10px] text-fg-subtle">
                                #{card.work_item_id}
                              </span>
                              {bots.length > 0 && (
                                <span className="inline-flex min-w-0 items-center gap-1 text-[10px] text-fg-muted">
                                  <BotAvatar avatar={bots[0].avatar} size={16} />
                                  <span className="max-w-[96px] truncate">
                                    {bots.length > 1
                                      ? `${bots[0].name} ${t("bot.versusLabel")} ${bots[1].name}`
                                      : bots[0].name}
                                  </span>
                                </span>
                              )}
                            </div>

                            <div className="line-clamp-3 break-words text-xs font-medium leading-snug text-fg">
                              {card.title}
                            </div>

                            <div className="flex flex-wrap items-center justify-between gap-1.5">
                              <Badge
                                variant={
                                  card.isResult
                                    ? "info"
                                    : stateTone(card.effectiveState)
                                }
                              >
                                {card.isResult
                                  ? t("inbox.resultReady")
                                  : translateState(t, card.effectiveState)}
                              </Badge>
                              {typeof card.winner_attempt_id === "number" && (
                                <span className="font-mono text-[10px] text-status-ok">
                                  {t("board.winner", { id: card.winner_attempt_id })}
                                </span>
                              )}
                            </div>
                        </Button>
                          <ItemResult
                            item={card.work_item_id}
                            title={card.title}
                            className="mx-2.5 mb-2.5 self-start"
                          />
                        </Card>
                      );
                    })
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </ScrollArea>
    </div>
  );
}
