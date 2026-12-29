import { useMemo, useState } from "react";
import { CaretDown, GitBranch, UsersThree } from "@phosphor-icons/react";
import { formatUsageTokens, humanizeBlocker } from "@/lib/humanize";
import { useI18n } from "@/lib/i18n";
import {
  blockerBadgeVariant,
  bucketTone,
  buildFixedTeamRoster,
  formatModelMeta,
  getPrimaryAttempt,
} from "@/lib/panorama";
import { TONE_DOT } from "@/lib/taskFlow";
import type { PanoramaResponse, UserSettings } from "@/lib/types";
import { cn } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { Tip } from "@/components/ui/tooltip";

interface PanoramaTeamProps {
  data: PanoramaResponse;
  settings: UserSettings | null;
  includeArchived: boolean;
  onOpenThread: (workItemId: number, attemptId: number | null) => void;
  onOpenLineage: (workItemId: number) => void;
}

export function PanoramaTeam({
  data,
  settings,
  includeArchived,
  onOpenThread,
  onOpenLineage,
}: PanoramaTeamProps) {
  const { t, locale } = useI18n();
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => new Set());

  const roster = useMemo(
    () => buildFixedTeamRoster(data, settings, includeArchived),
    [data, settings, includeArchived],
  );

  const toggleExpanded = (botId: string) => {
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(botId)) next.delete(botId);
      else next.add(botId);
      return next;
    });
  };

  if (roster.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center gap-2 p-12 text-center text-xs text-fg-subtle">
        <UsersThree className="h-6 w-6 text-fg-subtle/70" />
        <span>{t("panorama.empty")}</span>
      </div>
    );
  }

  return (
    <div className="grid grid-cols-1 gap-3 p-4 sm:p-6 lg:grid-cols-2 xl:grid-cols-3">
      {roster.map((member) => {
        const { bot, active, needs_you, done, usage, activeTasks } = member;
        const isIdle = active === 0 && needs_you === 0;
        const expanded = expandedIds.has(bot.id);
        const modelMeta = formatModelMeta(
          bot.driver,
          bot.model_override,
          bot.reasoning_effort,
        );

        return (
          <Card
            key={bot.id}
            className="flex flex-col gap-3 rounded-xl border-border bg-bg-elevated p-4 transition-colors duration-150 hover:border-border-strong"
          >
            <div className="flex items-start gap-3">
              <BotAvatar avatar={bot.avatar} size={36} label={bot.name} />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <span className="truncate text-sm font-semibold text-fg">
                    {bot.name}
                  </span>
                  {isIdle ? (
                    <Badge variant="neutral" className="ml-auto">
                      {t("panorama.memberIdle")}
                    </Badge>
                  ) : (
                    <Badge
                      variant={needs_you > 0 ? "warn" : "info"}
                      className="ml-auto tabular-nums"
                    >
                      {t("panorama.memberTasks", { count: active + needs_you })}
                    </Badge>
                  )}
                </div>
                <div className="truncate text-xs text-fg-muted">{bot.role}</div>
                {modelMeta && (
                  <div className="mt-0.5 truncate font-mono text-[10px] text-fg-subtle">
                    {modelMeta}
                  </div>
                )}
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5 rounded-lg border border-border/80 bg-bg-surface/60 px-3 py-2.5">
              <LoadMetric
                tone="warn"
                label={t("panorama.loadNeedsYou", { count: needs_you })}
                active={needs_you > 0}
              />
              <LoadMetric
                tone="info"
                label={t("panorama.loadActive", { count: active })}
                active={active > 0}
              />
              <LoadMetric
                tone="ok"
                label={t("panorama.loadDone", { count: done })}
                active={done > 0}
              />
            </div>

            {(usage.turns > 0 || usage.tokens_reported > 0) && (
              <div className="flex items-center justify-between gap-2 text-[11px] text-fg-subtle tabular-nums">
                <span>{t("panorama.totalTurns", { n: usage.turns })}</span>
                <Tip label={t("panorama.tokensHint")}>
                  <span className="cursor-default font-mono text-[11px] text-fg-muted">
                    {formatUsageTokens(t, usage, locale)}
                  </span>
                </Tip>
              </div>
            )}

            {activeTasks.length > 0 && (
              <Collapsible
                open={expanded}
                onOpenChange={() => toggleExpanded(bot.id)}
              >
                <div className="border-t border-border pt-2">
                  <CollapsibleTrigger asChild>
                    <Button
                      variant="ghost"
                      size="sm"
                      className="h-7 w-full justify-between px-2 text-[11px] text-fg-muted hover:text-fg"
                    >
                      <span className="tabular-nums">
                        {t("panorama.memberTasks", { count: activeTasks.length })}
                      </span>
                      <CaretDown
                        className={cn(
                          "h-3 w-3 transition-transform duration-150",
                          !expanded && "-rotate-90",
                        )}
                      />
                    </Button>
                  </CollapsibleTrigger>

                  <CollapsibleContent>
                    <div className="mt-1.5 flex flex-col gap-1">
                      {activeTasks.map((task) => {
                        const primary = getPrimaryAttempt(task);
                        const blockerText = humanizeBlocker(t, task.blocker);
                        const blockerVariant = blockerBadgeVariant(task.blocker);
                        const tone = bucketTone(task.bucket);

                        return (
                          <div
                            key={task.work_item_id}
                            className="flex items-center gap-1 rounded-md border border-border/70 bg-bg-surface/70 pr-1"
                          >
                            <Button
                              variant="ghost"
                              size="sm"
                              onClick={() =>
                                onOpenThread(
                                  task.work_item_id,
                                  primary?.attempt_id ?? null,
                                )
                              }
                              className="h-auto min-w-0 flex-1 justify-start gap-2 rounded-md px-2 py-1.5 text-left font-normal hover:bg-bg-hover/60"
                            >
                              <span
                                className={cn(
                                  "h-1.5 w-1.5 shrink-0 rounded-full",
                                  TONE_DOT[tone],
                                )}
                                aria-hidden="true"
                              />
                              <span
                                className="min-w-0 flex-1 truncate text-[11px] font-medium text-fg"
                                title={task.title}
                              >
                                {task.title}
                              </span>
                              {blockerText && blockerVariant && (
                                <Badge
                                  variant={blockerVariant}
                                  className="max-w-[110px] truncate text-[10px]"
                                >
                                  {blockerText}
                                </Badge>
                              )}
                            </Button>
                            <Tip label={t("panorama.openLineage")}>
                              <Button
                                variant="ghost"
                                size="icon-sm"
                                aria-label={t("panorama.openLineage")}
                                onClick={() => onOpenLineage(task.work_item_id)}
                                className="h-6 w-6 text-fg-subtle hover:text-fg"
                              >
                                <GitBranch className="h-3 w-3" />
                              </Button>
                            </Tip>
                          </div>
                        );
                      })}
                    </div>
                  </CollapsibleContent>
                </div>
              </Collapsible>
            )}
          </Card>
        );
      })}
    </div>
  );
}

function LoadMetric({
  tone,
  label,
  active,
}: {
  tone: "warn" | "info" | "ok";
  label: string;
  active: boolean;
}) {
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap text-[11px] tabular-nums",
        active ? "font-medium text-fg" : "text-fg-subtle",
      )}
    >
      <span
        className={cn(
          "h-1.5 w-1.5 shrink-0 rounded-full",
          active ? TONE_DOT[tone] : "bg-border-strong",
        )}
        aria-hidden="true"
      />
      <span>{label}</span>
    </span>
  );
}
