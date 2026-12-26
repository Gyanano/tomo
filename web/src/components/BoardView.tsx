import type { ViewsSnapshot } from "@/lib/types";
import { stateTone } from "@/lib/utils";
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
  onSelectThread,
}: {
  views: ViewsSnapshot | null;
  onSelectThread: (workItemId: number) => void;
}) {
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

  const visibleColumns = allColumns.filter((col) => resolveCards(col).length > 0);

  return (
    <div className="flex h-full flex-col bg-bg-base p-4 sm:p-6 min-h-0">
      <div className="mb-4 flex flex-col gap-1 shrink-0">
        <h1 className="text-base font-semibold text-fg">Board</h1>
        <p className="text-xs text-fg-muted">
          WorkItems grouped by lifecycle state. Click any card to open its
          thread.
        </p>
      </div>

      {visibleColumns.length === 0 ? (
        <div className="rounded-lg border border-dashed border-border bg-bg-surface p-8 text-center text-xs text-fg-subtle">
          No WorkItems on the board yet.
        </div>
      ) : (
        <ScrollArea horizontal className="flex-1 min-h-0">
          <div className="flex gap-3 pb-4 min-h-full items-start">
            {visibleColumns.map((col) => {
              const cards = resolveCards(col);
              return (
                <div
                  key={col}
                  className="flex min-w-[190px] w-[220px] shrink-0 flex-col rounded-lg border border-border bg-bg-surface"
                >
                  <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2">
                    <span className="text-xs font-semibold text-fg truncate">
                      {col}
                    </span>
                    <Badge variant={stateTone(col)}>{cards.length}</Badge>
                  </div>
                  <div className="flex flex-col gap-2 p-2.5">
                    {cards.map((card) => (
                      <button
                        key={card.work_item_id}
                        type="button"
                        onClick={() => onSelectThread(card.work_item_id)}
                        className="flex w-full flex-col gap-1.5 rounded-md border border-border bg-bg-elevated p-2.5 text-left transition-colors hover:border-border-strong hover:bg-bg-hover"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="font-mono text-[10px] text-fg-subtle">
                            #{card.work_item_id}
                          </span>
                          <Badge variant="neutral">{card.trust}</Badge>
                        </div>
                        <div className="text-xs font-medium text-fg leading-snug break-words">
                          {card.title}
                        </div>
                        {typeof card.winner_attempt_id === "number" && (
                          <div className="font-mono text-[10px] text-status-ok">
                            winner: #{card.winner_attempt_id}
                          </div>
                        )}
                      </button>
                    ))}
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
