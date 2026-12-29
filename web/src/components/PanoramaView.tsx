import { useMemo, useState } from "react";
import {
  ArrowClockwise,
  ListChecks,
  MagnifyingGlass,
  UsersThree,
  WarningCircle,
} from "@phosphor-icons/react";
import { getAvailableBots } from "@/lib/bots";
import { formatUsageTokens } from "@/lib/humanize";
import { useI18n } from "@/lib/i18n";
import {
  buildBotMap,
  computeSummaryCounts,
  filterPanoramaTasks,
  type PanoramaBucketFilter,
  type PanoramaGroupMode,
  type PanoramaTimeRange,
} from "@/lib/panorama";
import { TONE_DOT, type FlowTone } from "@/lib/taskFlow";
import type { PanoramaResponse, UserSettings } from "@/lib/types";
import { cn } from "@/lib/utils";
import { PanoramaTaskTree } from "./PanoramaTaskTree";
import { PanoramaTeam } from "./PanoramaTeam";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Tip } from "@/components/ui/tooltip";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

export interface PanoramaViewProps {
  data: PanoramaResponse | null;
  loadError: string | null;
  settings: UserSettings | null;
  onOpenThread: (workItemId: number, attemptId: number | null) => void;
  onOpenLineage: (workItemId: number) => void;
  onRetry: () => void;
}

type PanoramaTab = "tasks" | "team";

const SUMMARY_CARDS: ReadonlyArray<{
  key: PanoramaBucketFilter;
  tone: FlowTone;
  labelKey:
    | "panorama.cardAll"
    | "panorama.cardNeedsYou"
    | "panorama.cardActive"
    | "panorama.cardFailed"
    | "panorama.cardDone";
}> = [
  { key: "all", tone: "neutral", labelKey: "panorama.cardAll" },
  { key: "needs_you", tone: "warn", labelKey: "panorama.cardNeedsYou" },
  { key: "active", tone: "info", labelKey: "panorama.cardActive" },
  { key: "failed", tone: "danger", labelKey: "panorama.cardFailed" },
  { key: "done", tone: "ok", labelKey: "panorama.cardDone" },
];

export function PanoramaView({
  data,
  loadError,
  settings,
  onOpenThread,
  onOpenLineage,
  onRetry,
}: PanoramaViewProps) {
  const { t, locale } = useI18n();
  const [tab, setTab] = useState<PanoramaTab>("tasks");
  const [bucket, setBucket] = useState<PanoramaBucketFilter>("all");
  const [groupBy, setGroupBy] = useState<PanoramaGroupMode>("initiator");
  const [range, setRange] = useState<PanoramaTimeRange>("all");
  const [botId, setBotId] = useState<string>("all");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [query, setQuery] = useState("");

  const fixedBots = useMemo(() => getAvailableBots(settings), [settings]);
  const botMap = useMemo(() => buildBotMap(settings), [settings]);

  const counts = useMemo(
    () => (data ? computeSummaryCounts(data, includeArchived) : null),
    [data, includeArchived],
  );

  const filteredTasks = useMemo(() => {
    if (!data) return [];
    return filterPanoramaTasks(
      data.tasks,
      { bucket, range, botId, includeArchived, query },
      botMap,
    );
  }, [data, bucket, range, botId, includeArchived, query, botMap]);

  const hasActiveFilter =
    bucket !== "all" ||
    range !== "all" ||
    botId !== "all" ||
    query.trim().length > 0;

  const resetFilters = () => {
    setBucket("all");
    setRange("all");
    setBotId("all");
    setQuery("");
  };

  const handleBucketClick = (nextBucket: PanoramaBucketFilter) => {
    setBucket(nextBucket);
    if (tab !== "tasks") setTab("tasks");
  };

  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(locale),
    [locale],
  );

  return (
    <div className="flex h-full min-h-0 flex-col gap-4 bg-bg-base p-4 sm:p-6">
      <div className="flex shrink-0 flex-wrap items-end justify-between gap-3">
        <div className="flex flex-col gap-1">
          <h1 className="text-lg font-semibold tracking-tight text-fg">
            {t("panorama.title")}
          </h1>
          <p className="text-xs text-fg-muted">{t("panorama.subtitle")}</p>
        </div>

        <Tabs value={tab} onValueChange={(v) => setTab(v as PanoramaTab)}>
          <TabsList className="bg-bg-surface">
            <TabsTrigger value="tasks" className="gap-1.5 px-3 py-1.5 text-xs">
              <ListChecks className="h-3.5 w-3.5" />
              {t("panorama.tabTasks")}
            </TabsTrigger>
            <TabsTrigger value="team" className="gap-1.5 px-3 py-1.5 text-xs">
              <UsersThree className="h-3.5 w-3.5" />
              {t("panorama.tabTeam")}
            </TabsTrigger>
          </TabsList>
        </Tabs>
      </div>

      {loadError && data && (
        <div className="flex shrink-0 items-center justify-between gap-3 rounded-lg border border-status-danger/35 bg-status-danger-soft px-3.5 py-2 text-xs text-status-danger">
          <span className="flex min-w-0 items-center gap-2">
            <WarningCircle className="h-4 w-4 shrink-0" />
            <span className="truncate">
              {t("panorama.loadFailed")}: {loadError}
            </span>
          </span>
          <Button
            variant="outline"
            size="sm"
            onClick={onRetry}
            className="h-7 shrink-0 gap-1.5"
          >
            <ArrowClockwise className="h-3.5 w-3.5" />
            {t("common.retry")}
          </Button>
        </div>
      )}

      {!data && !loadError ? (
        <PanoramaLoadingSkeleton />
      ) : !data && loadError ? (
        <Card className="flex min-h-[260px] flex-1 flex-col items-center justify-center rounded-xl border-border bg-bg-surface/40 p-8 text-center">
          <CardContent className="flex max-w-sm flex-col items-center gap-3 p-0">
            <span className="inline-flex h-10 w-10 items-center justify-center rounded-xl border border-status-danger/30 bg-status-danger-soft text-status-danger">
              <WarningCircle className="h-5 w-5" />
            </span>
            <div className="flex flex-col gap-1">
              <h2 className="text-sm font-semibold text-fg">
                {t("panorama.loadFailed")}
              </h2>
              <p className="break-words text-xs text-fg-muted">{loadError}</p>
            </div>
            <Button
              variant="secondary"
              size="sm"
              onClick={onRetry}
              className="mt-1 gap-1.5"
            >
              <ArrowClockwise className="h-3.5 w-3.5" />
              {t("common.retry")}
            </Button>
          </CardContent>
        </Card>
      ) : data && counts ? (
        <>
          <div className="flex shrink-0 flex-col gap-3 lg:flex-row lg:items-stretch lg:justify-between">
            <div className="grid flex-1 grid-cols-2 gap-2.5 sm:grid-cols-3 lg:grid-cols-5">
              {SUMMARY_CARDS.map((card) => {
                const value = counts[card.key];
                const isSelected = tab === "tasks" && bucket === card.key;
                return (
                  <Button
                    key={card.key}
                    variant="outline"
                    aria-pressed={isSelected}
                    onClick={() => handleBucketClick(card.key)}
                    className={cn(
                      "h-auto flex-col items-start justify-between gap-2 rounded-xl border p-3.5 text-left font-normal transition-colors",
                      isSelected
                        ? "border-border-strong bg-bg-elevated ring-1 ring-border-strong/60"
                        : "border-border bg-bg-surface/80 hover:border-border-strong hover:bg-bg-elevated/80",
                    )}
                  >
                    <span className="flex items-center gap-1.5 text-[11px] font-medium text-fg-muted">
                      <span
                        className={cn(
                          "h-1.5 w-1.5 rounded-full",
                          TONE_DOT[card.tone],
                        )}
                        aria-hidden="true"
                      />
                      {t(card.labelKey)}
                    </span>
                    <span className="text-2xl font-semibold leading-none tracking-tight text-fg tabular-nums">
                      {numberFormatter.format(value)}
                    </span>
                  </Button>
                );
              })}
            </div>

            <div className="flex shrink-0 items-center justify-end gap-4 px-1 text-right lg:flex-col lg:items-end lg:justify-center lg:gap-1 lg:px-2">
              <span className="text-xs text-fg-muted tabular-nums">
                {t("panorama.totalTurns", {
                  n: numberFormatter.format(counts.turns),
                })}
              </span>
              <Tip label={t("panorama.tokensHint")}>
                <span className="cursor-default font-mono text-xs font-medium text-fg tabular-nums">
                  {formatUsageTokens(
                    t,
                    {
                      turns: counts.turns,
                      tokens_reported: counts.tokens_reported,
                      is_estimated: counts.is_estimated,
                    },
                    locale,
                  )}
                </span>
              </Tip>
            </div>
          </div>

          {tab === "tasks" && (
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              <ToggleGroup
                type="single"
                value={groupBy}
                onValueChange={(next) => {
                  if (next === "initiator" || next === "task") setGroupBy(next);
                }}
                className="h-8 bg-bg-surface"
              >
                <ToggleGroupItem
                  value="initiator"
                  className="h-7 px-2.5 text-[11px] data-[state=on]:bg-bg-elevated data-[state=on]:border-border-strong"
                >
                  {t("panorama.groupByInitiator")}
                </ToggleGroupItem>
                <ToggleGroupItem
                  value="task"
                  className="h-7 px-2.5 text-[11px] data-[state=on]:bg-bg-elevated data-[state=on]:border-border-strong"
                >
                  {t("panorama.groupByTask")}
                </ToggleGroupItem>
              </ToggleGroup>

              <Select
                value={range}
                onValueChange={(v) => setRange(v as PanoramaTimeRange)}
              >
                <SelectTrigger className="h-8 w-[124px] bg-bg-surface">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">{t("panorama.rangeAll")}</SelectItem>
                  <SelectItem value="24h">{t("panorama.range24h")}</SelectItem>
                  <SelectItem value="7d">{t("panorama.range7d")}</SelectItem>
                  <SelectItem value="30d">{t("panorama.range30d")}</SelectItem>
                </SelectContent>
              </Select>

              <Select value={botId} onValueChange={setBotId}>
                <SelectTrigger className="h-8 w-[148px] bg-bg-surface">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">{t("panorama.allBots")}</SelectItem>
                  {fixedBots.map((bot) => (
                    <SelectItem key={bot.id} value={bot.id}>
                      {bot.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>

              <div className="flex h-8 items-center gap-2 rounded-md border border-border bg-bg-surface px-2.5">
                <Checkbox
                  id="panorama-include-archived"
                  checked={includeArchived}
                  onCheckedChange={(checked) =>
                    setIncludeArchived(checked === true)
                  }
                />
                <Label
                  htmlFor="panorama-include-archived"
                  className="cursor-pointer whitespace-nowrap text-xs font-normal text-fg-muted"
                >
                  {t("panorama.includeArchived")}
                </Label>
              </div>

              <div className="relative min-w-[200px] flex-1">
                <MagnifyingGlass
                  className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-fg-subtle"
                  aria-hidden="true"
                />
                <Input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("panorama.searchPlaceholder")}
                  aria-label={t("panorama.searchPlaceholder")}
                  className="h-8 bg-bg-surface pl-8"
                />
              </div>

              {hasActiveFilter && (
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={resetFilters}
                  className="h-8 px-2.5 text-xs text-fg-muted hover:text-fg"
                >
                  {t("common.reset")}
                </Button>
              )}
            </div>
          )}

          <Card className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border-border bg-bg-surface/35">
            <ScrollArea
              viewportClassName="[&>div]:!block [&>div]:w-full [&>div]:min-w-0"
              className={cn(
                "min-h-0 flex-1",
                "bg-[radial-gradient(hsl(var(--fg-subtle-hsl)/0.22)_1px,transparent_1px)] [background-size:18px_18px]",
              )}
            >
              {tab === "team" ? (
                <PanoramaTeam
                  data={data}
                  settings={settings}
                  includeArchived={includeArchived}
                  onOpenThread={onOpenThread}
                  onOpenLineage={onOpenLineage}
                />
              ) : data.tasks.length === 0 ? (
                <div className="flex min-h-[280px] flex-col items-center justify-center gap-2 p-8 text-center">
                  <ListChecks className="h-6 w-6 text-fg-subtle/70" />
                  <p className="text-xs text-fg-muted">{t("panorama.empty")}</p>
                </div>
              ) : filteredTasks.length === 0 ? (
                <div className="flex min-h-[280px] flex-col items-center justify-center gap-3 p-8 text-center">
                  <MagnifyingGlass className="h-6 w-6 text-fg-subtle/70" />
                  <p className="text-xs text-fg-muted">
                    {t("panorama.emptyFiltered")}
                  </p>
                  {hasActiveFilter && (
                    <Button variant="outline" size="sm" onClick={resetFilters}>
                      {t("common.reset")}
                    </Button>
                  )}
                </div>
              ) : (
                <PanoramaTaskTree
                  tasks={filteredTasks}
                  groupBy={groupBy}
                  settings={settings}
                  onOpenThread={onOpenThread}
                  onOpenLineage={onOpenLineage}
                />
              )}
            </ScrollArea>
          </Card>
        </>
      ) : null}
    </div>
  );
}

function PanoramaLoadingSkeleton() {
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4" aria-busy="true">
      <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-3 lg:grid-cols-5">
        {Array.from({ length: 5 }).map((_, i) => (
          <Skeleton key={i} className="h-[74px] rounded-xl" />
        ))}
      </div>
      <Skeleton className="h-8 w-full rounded-md" />
      <Card className="flex min-h-[260px] flex-1 flex-col gap-4 rounded-xl border-border bg-bg-surface/35 p-6">
        {Array.from({ length: 3 }).map((_, i) => (
          <div key={i} className="flex flex-col gap-3 md:flex-row md:gap-8">
            <Skeleton className="h-[76px] w-full rounded-xl md:w-[228px]" />
            <div className="flex flex-1 flex-col gap-2.5">
              <Skeleton className="h-[76px] w-full rounded-xl" />
              {i === 0 && <Skeleton className="h-[76px] w-full rounded-xl" />}
            </div>
          </div>
        ))}
      </Card>
    </div>
  );
}
