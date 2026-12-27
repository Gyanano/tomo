import { ArrowRight } from "@phosphor-icons/react";
import type { ViewsSnapshot } from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import {
  humanizeTimelineReason,
  humanizeTimelineState,
} from "@/lib/humanize";
import { stateTone } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";

export function TimelineView({
  views,
  onOpenAttempt,
}: {
  views: ViewsSnapshot | null;
  onOpenAttempt: (workItemId: number, attemptId: number) => void;
}) {
  const { t } = useI18n();
  const lanes = views
    ? Object.entries(views.timeline.lanes).sort(
        ([a], [b]) => Number(b) - Number(a),
      )
    : [];

  return (
    <ScrollArea className="flex-1 bg-bg-base">
      <div className="mx-auto flex w-full max-w-4xl flex-col gap-5 p-6">
        <div className="flex flex-col gap-1">
          <h1 className="text-base font-semibold text-fg">
            {t("timeline.title")}
          </h1>
          <p className="text-xs text-fg-muted">{t("timeline.subtitle")}</p>
        </div>

        {lanes.length === 0 ? (
          <Card>
            <CardContent className="p-6 text-center text-xs text-fg-subtle">
              {t("timeline.empty")}
            </CardContent>
          </Card>
        ) : (
          <div className="flex flex-col gap-3">
            {lanes.map(([attemptKey, transitions]) => {
              const attemptId = Number(attemptKey);
              const attDiff = views?.diffs.attempts[attemptKey];
              const workItemId = attDiff?.work_item_id;
              const wiTitle =
                workItemId !== undefined
                  ? views?.diffs.work_items[String(workItemId)]?.title
                  : undefined;

              return (
                <Card key={attemptKey}>
                  <CardContent className="flex flex-col gap-3 p-4">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="font-mono text-xs font-semibold text-fg">
                          {t("inbox.attemptBadge", { id: attemptKey })}
                        </span>
                        {wiTitle && (
                          <span className="truncate text-xs text-fg-muted">
                            {wiTitle}
                          </span>
                        )}
                      </div>
                      {typeof workItemId === "number" && (
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={() => onOpenAttempt(workItemId, attemptId)}
                        >
                          {t("timeline.inspect")}
                          <ArrowRight className="h-3.5 w-3.5" />
                        </Button>
                      )}
                    </div>

                    <div className="flex flex-wrap items-center gap-2">
                      {transitions.map((tr) => (
                        <div
                          key={`${tr.seq_id}-${tr.to}`}
                          className="inline-flex items-center gap-1.5 rounded-md border border-border bg-bg-base px-2 py-1 text-[11px]"
                        >
                          <span className="font-mono text-[10px] text-fg-subtle">
                            #{tr.seq_id}
                          </span>
                          <span className="text-fg-muted">
                            {humanizeTimelineState(t, tr.from)}
                          </span>
                          <ArrowRight className="h-3 w-3 text-fg-subtle" />
                          <Badge variant={stateTone(tr.to)}>
                            {humanizeTimelineState(t, tr.to)}
                          </Badge>
                          {tr.reason && (
                            <span
                              className="max-w-[200px] truncate text-[10px] text-fg-subtle"
                              title={humanizeTimelineReason(t, tr.reason)}
                            >
                              {humanizeTimelineReason(t, tr.reason)}
                            </span>
                          )}
                        </div>
                      ))}
                    </div>
                  </CardContent>
                </Card>
              );
            })}
          </div>
        )}
      </div>
    </ScrollArea>
  );
}
