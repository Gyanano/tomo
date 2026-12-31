import { useMemo, useState } from "react";
import { CaretDown, GitBranch, Globe, User } from "@phosphor-icons/react";
import { formatRelativeTime, humanizeBlocker } from "@/lib/humanize";
import { translateState, useI18n } from "@/lib/i18n";
import {
  blockerBadgeVariant,
  bucketTone,
  buildBotMap,
  countTaskWorkers,
  dispatchedByName,
  formatModelMeta,
  getPrimaryAttempt,
  groupPanoramaTasks,
  latestTaskTimestamp,
  producerLabel,
  resolveTaskBot,
  type PanoramaGroupMode,
} from "@/lib/panorama";
import { flowTone, TONE_DOT, type FlowTone } from "@/lib/taskFlow";
import type {
  BotProfile,
  PanoramaProducer,
  PanoramaTask,
  PanoramaWorker,
  UserSettings,
} from "@/lib/types";
import { cn } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { ItemResult } from "./ResultBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Collapsible, CollapsibleContent } from "@/components/ui/collapsible";
import { Tip } from "@/components/ui/tooltip";

const CONNECTOR_STROKE: Record<FlowTone, string> = {
  ok: "text-status-ok/55",
  warn: "text-status-warn/75",
  danger: "text-status-danger/70",
  info: "text-status-info/65",
  neutral: "text-border-strong",
};

const ROW_ANCHOR_Y = 38;
const TRUNK_X = 16;

interface PanoramaTaskTreeProps {
  tasks: PanoramaTask[];
  groupBy: PanoramaGroupMode;
  settings: UserSettings | null;
  onOpenThread: (workItemId: number, attemptId: number | null) => void;
  onOpenLineage: (workItemId: number) => void;
}

export function PanoramaTaskTree({
  tasks,
  groupBy,
  settings,
  onOpenThread,
  onOpenLineage,
}: PanoramaTaskTreeProps) {
  const { t } = useI18n();
  const [expandedTaskIds, setExpandedTaskIds] = useState<Set<number>>(
    () => new Set(),
  );
  const botMap = useMemo(() => buildBotMap(settings), [settings]);
  const groups = useMemo(
    () => groupPanoramaTasks(tasks, botMap),
    [tasks, botMap],
  );

  const toggleWorkers = (workItemId: number) => {
    setExpandedTaskIds((prev) => {
      const next = new Set(prev);
      if (next.has(workItemId)) next.delete(workItemId);
      else next.add(workItemId);
      return next;
    });
  };

  if (groupBy === "task") {
    return (
      <div className="mx-auto flex w-full max-w-4xl flex-col gap-2.5 p-4 sm:p-6">
        {tasks.map((task) => (
          <PanoramaTaskCard
            key={task.work_item_id}
            task={task}
            botMap={botMap}
            showInitiator
            expanded={expandedTaskIds.has(task.work_item_id)}
            onToggleWorkers={() => toggleWorkers(task.work_item_id)}
            onOpenThread={onOpenThread}
            onOpenLineage={onOpenLineage}
          />
        ))}
      </div>
    );
  }

  return (
    <div className="flex w-full min-w-0 flex-col gap-7 overflow-hidden p-4 sm:p-6">
      {groups.map((group) => (
        <section
          key={group.key}
          aria-label={producerLabel(group.producer, botMap, t)}
          className="flex w-full min-w-0 flex-col gap-3 md:flex-row md:items-start md:gap-0"
        >
          <InitiatorCard
            producer={group.producer}
            botMap={botMap}
            counts={group.counts}
          />

          <div className="flex min-w-0 flex-1 flex-col">
            {group.tasks.map((task, idx) => {
              const isFirst = idx === 0;
              const isLast = idx === group.tasks.length - 1;
              const tone = bucketTone(task.bucket);

              return (
                <div
                  key={task.work_item_id}
                  className="relative flex min-w-0 items-stretch"
                >
                  <div
                    className="relative hidden w-10 shrink-0 select-none md:block"
                    aria-hidden="true"
                  >
                    <svg
                      className="pointer-events-none absolute inset-0 h-full w-full overflow-visible"
                      aria-hidden="true"
                    >
                      {isFirst && (
                        <line
                          x1={0}
                          y1={ROW_ANCHOR_Y}
                          x2={TRUNK_X}
                          y2={ROW_ANCHOR_Y}
                          stroke="currentColor"
                          strokeWidth={1.5}
                          strokeLinecap="square"
                          className="text-border-strong"
                        />
                      )}
                      {isFirst && !isLast && (
                        <line
                          x1={TRUNK_X}
                          y1={ROW_ANCHOR_Y}
                          x2={TRUNK_X}
                          y2="100%"
                          stroke="currentColor"
                          strokeWidth={1.5}
                          strokeLinecap="square"
                          className="text-border-strong"
                        />
                      )}
                      {!isFirst && !isLast && (
                        <line
                          x1={TRUNK_X}
                          y1={0}
                          x2={TRUNK_X}
                          y2="100%"
                          stroke="currentColor"
                          strokeWidth={1.5}
                          strokeLinecap="square"
                          className="text-border-strong"
                        />
                      )}
                      {!isFirst && isLast && (
                        <line
                          x1={TRUNK_X}
                          y1={0}
                          x2={TRUNK_X}
                          y2={ROW_ANCHOR_Y - 12}
                          stroke="currentColor"
                          strokeWidth={1.5}
                          strokeLinecap="square"
                          className="text-border-strong"
                        />
                      )}
                      <path
                        d={
                          isFirst
                            ? `M ${TRUNK_X} ${ROW_ANCHOR_Y} L 40 ${ROW_ANCHOR_Y}`
                            : `M ${TRUNK_X} ${ROW_ANCHOR_Y - 12} Q ${TRUNK_X} ${ROW_ANCHOR_Y} ${TRUNK_X + 12} ${ROW_ANCHOR_Y} L 40 ${ROW_ANCHOR_Y}`
                        }
                        fill="none"
                        stroke="currentColor"
                        strokeWidth={1.5}
                        strokeLinecap="round"
                        className={CONNECTOR_STROKE[tone]}
                      />
                    </svg>
                  </div>

                  <div
                    className={cn(
                      "min-w-0 flex-1 overflow-hidden",
                      !isLast && "pb-2.5",
                    )}
                  >
                    <PanoramaTaskCard
                      task={task}
                      botMap={botMap}
                      showInitiator={false}
                      expanded={expandedTaskIds.has(task.work_item_id)}
                      onToggleWorkers={() => toggleWorkers(task.work_item_id)}
                      onOpenThread={onOpenThread}
                      onOpenLineage={onOpenLineage}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </section>
      ))}
    </div>
  );
}

function InitiatorCard({
  producer,
  botMap,
  counts,
}: {
  producer: PanoramaProducer;
  botMap: Map<string, BotProfile>;
  counts: {
    all: number;
    needs_you: number;
    active: number;
    failed: number;
    done: number;
  };
}) {
  const { t } = useI18n();
  const label = producerLabel(producer, botMap, t);
  const bot =
    producer.kind === "bot" ? botMap.get(producer.bot_id) ?? null : null;

  const allSummaryParts: Array<{ key: string; tone: FlowTone; count: number }> = [
    { key: "needs_you", tone: "warn", count: counts.needs_you },
    { key: "active", tone: "info", count: counts.active },
    { key: "failed", tone: "danger", count: counts.failed },
    { key: "done", tone: "ok", count: counts.done },
  ];
  const summaryParts = allSummaryParts.filter((part) => part.count > 0);

  return (
    <Card className="w-full shrink-0 rounded-xl border-border bg-bg-elevated p-3.5 shadow-sm md:w-[228px]">
      <div className="flex items-center gap-2.5">
        {producer.kind === "bot" ? (
          <BotAvatar avatar={bot?.avatar} size={28} label={bot?.name ?? label} />
        ) : (
          <span className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-border bg-bg-surface text-fg-muted">
            {producer.kind === "human" ? (
              <User className="h-3.5 w-3.5" weight="bold" />
            ) : (
              <Globe className="h-3.5 w-3.5" />
            )}
          </span>
        )}
        <div className="min-w-0 flex-1">
          <div className="truncate text-xs font-semibold text-fg" title={label}>
            {label}
          </div>
          <div className="text-[11px] text-fg-subtle tabular-nums">
            {t("panorama.memberTasks", { count: counts.all })}
          </div>
        </div>
      </div>

      {summaryParts.length > 0 && (
        <div className="mt-3 flex flex-wrap items-center gap-2 border-t border-border/70 pt-2.5 text-[11px] text-fg-muted tabular-nums">
          {summaryParts.map((part) => (
            <span key={part.key} className="inline-flex items-center gap-1">
              <span
                className={cn("h-1.5 w-1.5 rounded-full", TONE_DOT[part.tone])}
              />
              {part.count}
            </span>
          ))}
        </div>
      )}
    </Card>
  );
}

function PanoramaTaskCard({
  task,
  botMap,
  showInitiator,
  expanded,
  onToggleWorkers,
  onOpenThread,
  onOpenLineage,
}: {
  task: PanoramaTask;
  botMap: Map<string, BotProfile>;
  showInitiator: boolean;
  expanded: boolean;
  onToggleWorkers: () => void;
  onOpenThread: (workItemId: number, attemptId: number | null) => void;
  onOpenLineage: (workItemId: number) => void;
}) {
  const { t } = useI18n();
  const primaryAttempt = getPrimaryAttempt(task);
  const { id: assignedBotId, bot } = resolveTaskBot(
    task,
    primaryAttempt,
    botMap,
  );
  const tone = bucketTone(task.bucket);
  const blockerText = humanizeBlocker(t, task.blocker);
  const blockerVariant = blockerBadgeVariant(task.blocker);
  const workerCount = countTaskWorkers(task);
  const workers: PanoramaWorker[] = task.attempts.flatMap((a) => a.workers);
  const modelMeta = formatModelMeta(
    primaryAttempt?.driver,
    primaryAttempt?.model,
    primaryAttempt?.reasoning_effort,
  );
  const relTime = formatRelativeTime(latestTaskTimestamp(task), t);
  const originBotName = dispatchedByName(task.producer, botMap);
  const openAttemptId = primaryAttempt?.attempt_id ?? null;

  return (
    <Card
      className={cn(
        "w-full min-w-0 overflow-hidden rounded-xl border bg-bg-elevated transition-colors duration-150",
        task.bucket === "needs_you"
          ? "border-status-warn/40 hover:border-status-warn/65"
          : "border-border hover:border-border-strong",
      )}
    >
      <div className="flex min-h-[76px] flex-wrap items-stretch">
        <Button
          variant="ghost"
          onClick={() => onOpenThread(task.work_item_id, openAttemptId)}
          className="h-auto min-w-0 flex-[1_1_240px] flex-col items-stretch justify-center gap-1.5 whitespace-normal rounded-none px-4 py-3 text-left font-normal hover:bg-bg-hover/40 focus-visible:z-10 focus-visible:ring-inset"
        >
          <span className="flex min-w-0 items-center gap-2">
            <span
              className={cn("h-2 w-2 shrink-0 rounded-full", TONE_DOT[tone])}
              aria-hidden="true"
            />
            {assignedBotId ? (
              <BotAvatar
                avatar={bot?.avatar}
                size={20}
                label={bot?.name ?? assignedBotId}
              />
            ) : null}
            <span
              className="min-w-0 flex-1 truncate text-[13px] font-semibold text-fg"
              title={task.title}
            >
              {task.title}
            </span>
            <span className="shrink-0 font-mono text-[11px] font-normal text-fg-subtle tabular-nums">
              #{task.work_item_id}
            </span>
            {blockerText && blockerVariant && (
              <Badge variant={blockerVariant} className="max-w-[200px] truncate">
                {blockerText}
              </Badge>
            )}
          </span>

          <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 pl-4 text-[11px] text-fg-muted">
            {modelMeta && (
              <span className="truncate font-mono text-[11px] text-fg-muted">
                {modelMeta}
              </span>
            )}
            {modelMeta && <span className="text-fg-subtle/60">·</span>}
            <span className="tabular-nums">
              {t("panorama.turns", { n: task.usage.turns })}
            </span>
            {relTime && (
              <>
                <span className="text-fg-subtle/60">·</span>
                <span className="tabular-nums">{relTime}</span>
              </>
            )}
            {originBotName && (
              <>
                <span className="text-fg-subtle/60">·</span>
                <span className="truncate">
                  {t("panorama.dispatchedBy", { name: originBotName })}
                </span>
              </>
            )}
            {!originBotName && showInitiator && (
              <>
                <span className="text-fg-subtle/60">·</span>
                <span className="truncate">
                  {producerLabel(task.producer, botMap, t)}
                </span>
              </>
            )}
            {!assignedBotId && (
              <>
                <span className="text-fg-subtle/60">·</span>
                <span>{t("panorama.unassigned")}</span>
              </>
            )}
          </span>
        </Button>

        <div className="ml-auto flex shrink-0 items-center gap-1 py-1.5 pr-2.5">
          <ItemResult item={task.work_item_id} title={task.title} className="h-7 px-2.5 text-[11px]" />
          {workerCount > 0 && (
            <Button
              variant="ghost"
              size="sm"
              aria-expanded={expanded}
              onClick={onToggleWorkers}
              className="h-7 gap-1 rounded-full border border-border bg-bg-surface px-2.5 text-[11px] font-medium text-fg-muted hover:border-border-strong hover:text-fg"
            >
              <span className="tabular-nums">
                {t("panorama.workers", { count: workerCount })}
              </span>
              <CaretDown
                className={cn(
                  "h-3 w-3 transition-transform duration-150",
                  !expanded && "-rotate-90",
                )}
              />
            </Button>
          )}
          <Tip label={t("panorama.openLineage")}>
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={t("panorama.openLineage")}
              onClick={() => onOpenLineage(task.work_item_id)}
              className="text-fg-subtle hover:text-fg"
            >
              <GitBranch className="h-3.5 w-3.5" />
            </Button>
          </Tip>
        </div>
      </div>

      {workerCount > 0 && (
        <Collapsible open={expanded}>
          <CollapsibleContent>
            <div className="border-t border-border bg-bg-surface/60 px-4 py-2.5">
              <div className="flex flex-col gap-1 border-l-2 border-border-strong/60 pl-3">
                {workers.map((worker) => {
                  const workerBot = worker.bot_id
                    ? botMap.get(worker.bot_id) ?? null
                    : null;
                  const workerTone = flowTone(worker.state);
                  const workerMeta = formatModelMeta(
                    worker.driver,
                    worker.model,
                    worker.reasoning_effort,
                  );

                  return (
                    <Button
                      key={worker.attempt_id}
                      variant="ghost"
                      size="sm"
                      onClick={() =>
                        onOpenThread(task.work_item_id, worker.attempt_id)
                      }
                      className="h-auto w-full justify-start gap-2 rounded-md px-2 py-1.5 text-left font-normal hover:bg-bg-hover/60"
                    >
                      <span
                        className={cn(
                          "h-1.5 w-1.5 shrink-0 rounded-full",
                          TONE_DOT[workerTone],
                        )}
                        aria-hidden="true"
                      />
                      {worker.bot_id ? (
                        <BotAvatar
                          avatar={workerBot?.avatar}
                          size={16}
                          label={workerBot?.name ?? worker.bot_id}
                        />
                      ) : null}
                      <span className="shrink-0 text-[11px] font-medium text-fg tabular-nums">
                        {t("panorama.workerItem", { id: worker.attempt_id })}
                      </span>
                      <span className="shrink-0 text-[11px] text-fg-muted">
                        {translateState(t, worker.state)}
                      </span>
                      {workerMeta && (
                        <span className="min-w-0 truncate font-mono text-[10px] text-fg-subtle">
                          {workerMeta}
                        </span>
                      )}
                      <span className="ml-auto shrink-0 text-[10px] text-fg-subtle tabular-nums">
                        {t("panorama.turns", { n: worker.usage.turns })}
                      </span>
                    </Button>
                  );
                })}
              </div>
            </div>
          </CollapsibleContent>
        </Collapsible>
      )}
    </Card>
  );
}
