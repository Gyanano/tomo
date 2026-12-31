import { useCallback, useEffect, useState } from "react";
import {
  ArrowSquareOut,
  ArrowsClockwise,
  GearSix,
  MagnifyingGlass,
  PaperPlaneTilt,
  WarningCircle,
} from "@phosphor-icons/react";
import { fetchTrackerIssues } from "@/lib/api";
import { getEnabledBots } from "@/lib/bots";
import { openTicketPage, isWindows } from "@/lib/desktop";
import { useI18n } from "@/lib/i18n";
import type {
  BotProfile,
  ExternalIssue,
  TrackerProviderId,
  TrackerStatus,
  UserSettings,
} from "@/lib/types";
import { BotAvatar } from "./BotAvatar";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";

interface ExternalTicketsViewProps {
  provider: TrackerProviderId;
  token: string | null;
  hasToken: boolean;
  settings: UserSettings | null;
  trackerStatus: Record<string, TrackerStatus>;
  onOpenTrackerSettings: () => void;
  onDispatchIssue: (issue: ExternalIssue, bot: BotProfile) => Promise<void>;
}

const PRIORITY_LABELS: Record<number, string> = {
  1: "Urgent",
  2: "High",
  3: "Medium",
  4: "Low",
};

export function ExternalTicketsView({
  provider,
  token,
  hasToken,
  settings,
  trackerStatus,
  onOpenTrackerSettings,
  onDispatchIssue,
}: ExternalTicketsViewProps) {
  const { t } = useI18n();
  const [issues, setIssues] = useState<ExternalIssue[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [stateFilter, setStateFilter] = useState("open");
  const [dispatchingId, setDispatchingId] = useState<string | null>(null);

  const status = trackerStatus[provider];
  const enabledBots = getEnabledBots(settings);
  const isReady = Boolean(status?.ready);
  const providerLabel = provider === "linear" ? "Linear" : "GitHub";

  const loadIssues = useCallback(async () => {
    if (!hasToken || !isReady) return;
    setLoading(true);
    setError(null);
    try {
      const res = await fetchTrackerIssues(token, {
        provider,
        query: search.trim(),
        state: stateFilter,
      });
      setIssues(res.issues ?? []);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setIssues([]);
    } finally {
      setLoading(false);
    }
  }, [hasToken, isReady, token, provider, search, stateFilter]);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      void loadIssues();
    }, 180);
    return () => window.clearTimeout(timer);
  }, [loadIssues]);

  if (!isReady) {
    return (
      <div className="flex flex-1 items-center justify-center p-8">
        <Card className="flex max-w-md flex-col items-center gap-3 p-6 text-center">
          <div className="flex h-10 w-10 items-center justify-center rounded-xl border border-border bg-bg-elevated text-fg-muted">
            <GearSix className="h-5 w-5" />
          </div>
          <div className="text-sm font-semibold text-fg">
            {t("trackers.notConfiguredTitle", { provider: providerLabel })}
          </div>
          <p className="text-xs leading-relaxed text-fg-muted">
            {t("trackers.notConfiguredDesc", { provider: providerLabel })}
          </p>
          <Button size="sm" onClick={onOpenTrackerSettings}>
            <GearSix className="h-3.5 w-3.5" />
            {t("trackers.openSettings")}
          </Button>
        </Card>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-5 py-3">
        <div className="relative min-w-[200px] flex-1 max-w-sm">
          <MagnifyingGlass className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-fg-subtle" />
          <Input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={t("trackers.searchPlaceholder", {
              provider: providerLabel,
            })}
            className="h-8 pl-8 text-xs"
          />
        </div>
        <Select value={stateFilter} onValueChange={setStateFilter}>
          <SelectTrigger className="h-8 w-[140px] text-xs">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">{t("trackers.filterAll")}</SelectItem>
            <SelectItem value="open">{t("trackers.filterOpen")}</SelectItem>
            {provider === "linear" && (
              <SelectItem value="started">
                {t("trackers.filterInProgress")}
              </SelectItem>
            )}
            <SelectItem value="completed">{t("trackers.filterDone")}</SelectItem>
          </SelectContent>
        </Select>
        <Button
          variant="outline"
          size="sm"
          className="h-8"
          disabled={loading}
          onClick={() => void loadIssues()}
        >
          <ArrowsClockwise
            className={loading ? "h-3.5 w-3.5 animate-spin" : "h-3.5 w-3.5"}
          />
          {t("common.refresh")}
        </Button>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-5 thin-scroll">
        <div className="mx-auto flex max-w-4xl flex-col gap-2.5">
          {error && (
            <Alert variant="warn">
              <WarningCircle className="h-4 w-4" />
              <AlertDescription>{error}</AlertDescription>
            </Alert>
          )}

          {loading ? (
            <div className="flex flex-col gap-2.5">
              {[0, 1, 2, 3].map((i) => (
                <Skeleton key={i} className="h-[72px] w-full rounded-xl" />
              ))}
            </div>
          ) : issues.length === 0 ? (
            <Card className="p-8 text-center text-xs text-fg-muted">
              {t("trackers.empty", { provider: providerLabel })}
            </Card>
          ) : (
            issues.map((issue) => (
              <Card
                key={`${issue.provider}-${issue.id}`}
                data-testid={`tracker-issue-${issue.key}`}
                className="flex flex-col gap-2 p-3.5 transition-colors hover:border-border-strong sm:flex-row sm:items-center sm:justify-between"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-mono text-[11px] font-semibold text-fg-muted">
                      {issue.key}
                    </span>
                    <span className="truncate text-xs font-semibold text-fg">
                      {issue.title}
                    </span>
                    <Badge variant="neutral" className="text-[10px]">
                      {issue.state}
                    </Badge>
                    {issue.priority > 0 && PRIORITY_LABELS[issue.priority] && (
                      <Badge
                        variant={issue.priority <= 2 ? "warn" : "neutral"}
                        className="text-[10px]"
                      >
                        {PRIORITY_LABELS[issue.priority]}
                      </Badge>
                    )}
                    {issue.labels.slice(0, 3).map((lbl) => (
                      <Badge
                        key={lbl}
                        variant="info"
                        className="px-1.5 py-0 text-[9px]"
                      >
                        {lbl}
                      </Badge>
                    ))}
                  </div>
                  {issue.description && (
                    <p className="mt-1 line-clamp-1 text-[11px] text-fg-muted">
                      {issue.description}
                    </p>
                  )}
                  <div className="mt-1 flex items-center gap-2 text-[10px] text-fg-subtle">
                    <span>{issue.team_or_repo}</span>
                    {issue.assignee && <span>{issue.assignee}</span>}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1.5">
                  {issue.url && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      className="h-7 w-7"
                      aria-label={t("trackers.openExternal")}
                      onClick={() => void openTicketPage(issue.url)}
                    >
                      <ArrowSquareOut className="h-3.5 w-3.5" />
                    </Button>
                  )}
                  <Popover>
                    <PopoverTrigger asChild>
                      <Button
                        size="sm"
                        variant="outline"
                        className="h-7 gap-1 text-[11px]"
                        disabled={
                          isWindows || enabledBots.length === 0 || dispatchingId === issue.id
                        }
                        title={isWindows ? t("trackers.noSandbox") : undefined}
                      >
                        <PaperPlaneTilt className="h-3 w-3" />
                        {t("trackers.dispatchToBot")}
                      </Button>
                    </PopoverTrigger>
                    <PopoverContent align="end" className="w-56 p-1.5">
                      <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wide text-fg-subtle">
                        {t("trackers.pickBot")}
                      </div>
                      <div className="flex flex-col gap-0.5">
                        {enabledBots.map((bot) => (
                          <Button
                            key={bot.id}
                            variant="ghost"
                            size="sm"
                            className="h-8 justify-start gap-2 px-2 text-xs"
                            onClick={async () => {
                              setDispatchingId(issue.id);
                              try {
                                await onDispatchIssue(issue, bot);
                              } finally {
                                setDispatchingId(null);
                              }
                            }}
                          >
                            <BotAvatar avatar={bot.avatar} size={18} />
                            <span className="truncate">{bot.name}</span>
                            <span className="ml-auto truncate text-[10px] text-fg-subtle">
                              {bot.role}
                            </span>
                          </Button>
                        ))}
                      </div>
                    </PopoverContent>
                  </Popover>
                </div>
              </Card>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
