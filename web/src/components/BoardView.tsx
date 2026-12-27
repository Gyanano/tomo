import { Button } from "@/components/ui/button";
import type { UserSettings, ViewsSnapshot } from "@/lib/types";
import { translateState, useI18n } from "@/lib/i18n";
import { resolveBotForAttempt } from "@/lib/bots";
import { getAttemptIdsForWorkItem } from "@/lib/selectors";
import { stateTone } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { ScrollArea } from "@/components/ui/scroll-area";

const COLUMN_ORDER = [
  "Blocked",
  "Runnable",
  "Running",
  "Succeeded",
  "Integrated",
  "Failed",
];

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
  const columns = views?.kanban.columns ?? {};
  const extraKeys = Object.keys(columns).filter(
    (k) => !COLUMN_ORDER.some((o) => o.toLowerCase() === k.toLowerCase()),
  );
  const allColumns = [...COLUMN_ORDER, ...extraKeys.sort()];

  const resolveCards = (colName: string) => {
    const exact = columns[colName];
    if (exact) return exact;
    const matchKey = Object.keys(columns).find(
      (k) => k.toLowerCase() === colName.toLowerCase(),
    );
    return matchKey ? columns[matchKey] : [];
  };

  const visibleColumns = allColumns.filter(
    (col) => resolveCards(col).length > 0,
  );

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg-base p-4 sm:p-6">
      <div className="mb-4 flex shrink-0 flex-col gap-1">
        <h1 className="text-base font-semibold text-fg">{t("board.title")}</h1>
        <p className="text-xs text-fg-muted">{t("board.subtitle")}</p>
      </div>

      {visibleColumns.length === 0 ? (
        <div className="rounded-lg border border-dashed border-border bg-bg-surface p-8 text-center text-xs text-fg-subtle">
          {t("board.empty")}
        </div>
      ) : (
        <ScrollArea horizontal className="min-h-0 flex-1">
          <div className="flex min-h-full items-start gap-3 pb-4">
            {visibleColumns.map((col) => {
              const cards = resolveCards(col);
              return (
                <div
                  key={col}
                  className="flex w-[232px] min-w-[200px] shrink-0 flex-col rounded-lg border border-border bg-bg-surface"
                >
                  <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2">
                    <span className="truncate text-xs font-semibold text-fg">
                      {translateState(t, col)}
                    </span>
                    <Badge variant={stateTone(col)}>{cards.length}</Badge>
                  </div>
                  <div className="flex flex-col gap-2 p-2.5">
                    {cards.map((card) => {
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
                        <Button variant="ghost"
                          key={card.work_item_id}
                          type="button"
                          onClick={() => onSelectThread(card.work_item_id)}
                          className="h-auto justify-start whitespace-normal p-0 press-scale flex w-full flex-col gap-1.5 rounded-md border border-border bg-bg-elevated p-2.5 text-left hover:border-border-strong hover:bg-bg-hover"
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span className="font-mono text-[10px] text-fg-subtle">
                              #{card.work_item_id}
                            </span>
                            {bots.length > 0 && (
                              <span className="inline-flex items-center gap-1 text-[10px] text-fg-muted">
                                <BotAvatar avatar={bots[0].avatar} size={16} />
                                <span className="truncate max-w-[84px]">
                                  {bots.length > 1
                                    ? `${bots[0].name} ${t("bot.versusLabel")} ${bots[1].name}`
                                    : bots[0].name}
                                </span>
                              </span>
                            )}
                          </div>
                          <div className="break-words text-xs font-medium leading-snug text-fg">
                            {card.title}
                          </div>
                          {typeof card.winner_attempt_id === "number" && (
                            <div className="font-mono text-[10px] text-status-ok">
                              {t("board.winner", { id: card.winner_attempt_id })}
                            </div>
                          )}
                        </Button>
                      );
                    })}
                  </div>
                </div>
              );
            })}
          </div>
        </ScrollArea>
      )}
    </div>
  );
}
