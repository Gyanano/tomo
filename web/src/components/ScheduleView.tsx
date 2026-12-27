import { useCallback, useEffect, useState } from "react";
import {
  ArrowUpRight,
  CalendarDots,
  CaretDown,
  Play,
  Plus,
  SpinnerGap,
  Trash,
  WarningCircle,
} from "@phosphor-icons/react";
import {
  ApiError,
  createSchedule,
  deleteSchedule,
  fetchSchedules,
  runScheduleNow,
  updateSchedule,
} from "@/lib/api";
import type {
  BotProfile,
  ProjectSummary,
  ScheduledJob,
  ScheduleKind,
} from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import { formatRelativeTime } from "@/lib/humanize";
import { basename, formatClock } from "@/lib/utils";
import { Alert, AlertDescription } from "./ui/alert";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Card } from "./ui/card";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "./ui/collapsible";
import { Input } from "./ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "./ui/select";
import { Separator } from "./ui/separator";
import { Skeleton } from "./ui/skeleton";
import { Switch } from "./ui/switch";
import { Textarea } from "./ui/textarea";
import { toast } from "./ui/sonner";

const NONE_VALUE = "__none__";

export function useSchedule(
  enabled = true,
  epoch = 0,
  token?: string | null,
) {
  const [jobs, setJobs] = useState<ScheduledJob[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    if (!enabled) return;
    setLoading(true);
    try {
      const res = await fetchSchedules(undefined, token);
      setJobs(res.jobs ?? []);
      setError(null);
    } catch (err) {
      if (err instanceof ApiError && err.status === 404) {
        setJobs([]);
        setError(null);
      } else {
        setError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      setLoading(false);
    }
  }, [enabled, token]);

  useEffect(() => {
    void refresh();
  }, [refresh, epoch]);

  return { jobs, setJobs, loading, error, refresh };
}

function pad2(n: number): string {
  return String(Math.max(0, Math.floor(n))).padStart(2, "0");
}

function statusBadgeVariant(
  status: string | null,
): "ok" | "danger" | "warn" | "info" | "neutral" {
  if (!status) return "neutral";
  const s = status.toLowerCase();
  if (s === "ok" || s === "succeeded" || s === "dispatched" || s === "passed")
    return "ok";
  if (s === "failed" || s === "error") return "danger";
  if (s === "running" || s === "queued") return "info";
  if (s === "skipped" || s === "warn" || s === "blocked") return "warn";
  return "neutral";
}

export function ScheduleView({
  jobs,
  setJobs,
  loading,
  error,
  refresh,
  token,
  hasToken,
  bots = [],
  projects = [],
  onDraft,
  onOpenWorkItem,
}: ReturnType<typeof useSchedule> & {
  token: string | null;
  hasToken: boolean;
  bots?: BotProfile[];
  projects?: ProjectSummary[];
  onDraft: (brief: string) => void;
  onOpenWorkItem?: (workItemId: number, repoPath?: string) => void;
}) {
  const { t } = useI18n();
  const [formOpen, setFormOpen] = useState(false);

  useEffect(() => {
    const timer = window.setInterval(() => {
      void refresh();
    }, 15000);
    return () => window.clearInterval(timer);
  }, [refresh]);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);

  const [name, setName] = useState("");
  const [prompt, setPrompt] = useState("");
  const [botId, setBotId] = useState(NONE_VALUE);
  const [repoPath, setRepoPath] = useState(NONE_VALUE);
  const [kindMode, setKindMode] = useState<ScheduleKind["kind"]>("daily");
  const [hour, setHour] = useState("9");
  const [minute, setMinute] = useState("0");
  const [weekday, setWeekday] = useState("1");
  const [everyMinutes, setEveryMinutes] = useState("60");

  const weekdayLabel = (day: number) => {
    const map = [
      "schedule.weekday0",
      "schedule.weekday1",
      "schedule.weekday2",
      "schedule.weekday3",
      "schedule.weekday4",
      "schedule.weekday5",
      "schedule.weekday6",
    ] as const;
    return t(map[Math.max(0, Math.min(6, day))]);
  };

  const formatKind = (kind: ScheduleKind): string => {
    if (kind.kind === "interval_minutes") {
      return t("schedule.intervalLabel", { minutes: kind.every_minutes });
    }
    const time = `${pad2(kind.hour)}:${pad2(kind.minute)}`;
    if (kind.kind === "weekly") {
      return t("schedule.weeklyAt", { day: weekdayLabel(kind.weekday), time });
    }
    return t("schedule.dailyAt", { time });
  };

  const handleToggle = async (job: ScheduledJob, enabled: boolean) => {
    if (!hasToken) return;
    setBusyId(job.id);
    try {
      const res = await updateSchedule(token, job.id, { enabled });
      setJobs((prev) => prev.map((j) => (j.id === job.id ? res.job : j)));
    } catch (err) {
      toast.error(t("schedule.loadFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusyId(null);
    }
  };

  const handleRunNow = async (job: ScheduledJob) => {
    if (!hasToken) return;
    setBusyId(job.id);
    try {
      const res = await runScheduleNow(token, job.id);
      setJobs((prev) => prev.map((j) => (j.id === job.id ? res.job : j)));
      const normalized = (res.status || "").toLowerCase();
      if (normalized === "error" || normalized === "failed") {
        toast.error(t("schedule.runFailed"), {
          description: res.job.last_run_summary || job.name,
        });
      } else if (
        normalized === "partial" ||
        normalized === "warn" ||
        normalized === "skipped"
      ) {
        toast.warning(t("schedule.runPartial"), {
          description: res.job.last_run_summary || job.name,
        });
      } else {
        toast.success(t("schedule.triggered"), {
          description: res.status || job.name,
        });
      }
    } catch (err) {
      toast.error(t("schedule.runFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (job: ScheduledJob) => {
    if (!hasToken) return;
    setBusyId(job.id);
    try {
      await deleteSchedule(token, job.id);
      setJobs((prev) => prev.filter((j) => j.id !== job.id));
      toast.success(t("schedule.deleted"), { description: job.name });
    } catch (err) {
      toast.error(t("schedule.loadFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusyId(null);
    }
  };

  const handleCreate = async () => {
    const trimmedName = name.trim();
    const trimmedPrompt = prompt.trim();
    if (!hasToken || !trimmedName || !trimmedPrompt || creating) return;

    const parsedHour = Math.max(0, Math.min(23, Number.parseInt(hour, 10) || 0));
    const parsedMinute = Math.max(
      0,
      Math.min(59, Number.parseInt(minute, 10) || 0),
    );
    const parsedWeekday = Math.max(
      0,
      Math.min(6, Number.parseInt(weekday, 10) || 0),
    );
    const parsedInterval = Math.max(
      1,
      Number.parseInt(everyMinutes, 10) || 60,
    );

    const schedule_kind: ScheduleKind =
      kindMode === "weekly"
        ? {
            kind: "weekly",
            weekday: parsedWeekday,
            hour: parsedHour,
            minute: parsedMinute,
          }
        : kindMode === "interval_minutes"
          ? { kind: "interval_minutes", every_minutes: parsedInterval }
          : { kind: "daily", hour: parsedHour, minute: parsedMinute };

    setCreating(true);
    try {
      const res = await createSchedule(token, {
        name: trimmedName,
        prompt: trimmedPrompt,
        bot_id: botId === NONE_VALUE ? null : botId,
        repo_path: repoPath === NONE_VALUE ? null : repoPath,
        enabled: true,
        schedule_kind,
      });
      setJobs((prev) => [res.job, ...prev]);
      setName("");
      setPrompt("");
      setBotId(NONE_VALUE);
      setRepoPath(NONE_VALUE);
      setFormOpen(false);
    } catch (err) {
      toast.error(t("schedule.loadFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setCreating(false);
    }
  };

  return (
    <div className="mx-auto w-full max-w-3xl overflow-y-auto p-5 sm:p-8">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="flex items-center gap-2 text-lg font-semibold">
          <CalendarDots size={22} />
          {t("rail.schedule")}
        </h1>
        <Button
          variant="outline"
          size="sm"
          className="rounded-full"
          disabled={!hasToken}
          onClick={() => setFormOpen((o) => !o)}
        >
          <Plus size={14} />
          {t("schedule.new")}
        </Button>
      </div>
      <p className="mb-5 mt-2 text-sm leading-relaxed text-muted-foreground">
        {t("schedule.note")}
      </p>

      <Collapsible open={formOpen} onOpenChange={setFormOpen} className="mb-5">
        <Card className="rounded-2xl p-4">
          <CollapsibleTrigger asChild>
            <Button
              variant="ghost"
              size="sm"
              className="group w-full justify-between px-1 text-xs font-semibold"
            >
              <span className="flex items-center gap-1.5">
                <Plus size={14} />
                {t("schedule.new")}
              </span>
              <CaretDown
                size={14}
                className="transition-transform group-data-[state=open]:rotate-180"
              />
            </Button>
          </CollapsibleTrigger>
          <CollapsibleContent className="flex flex-col gap-3 pt-3 data-[state=closed]:hidden">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="flex flex-col gap-1">
                <label className="text-[11px] font-medium text-fg-muted">
                  {t("schedule.name")}
                </label>
                <Input
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder={t("schedule.namePlaceholder")}
                  disabled={!hasToken || creating}
                />
              </div>
              <div className="flex flex-col gap-1">
                <label className="text-[11px] font-medium text-fg-muted">
                  {t("schedule.kind")}
                </label>
                <Select
                  value={kindMode}
                  onValueChange={(v) => setKindMode(v as ScheduleKind["kind"])}
                  disabled={!hasToken || creating}
                >
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="daily">
                      {t("schedule.kindDaily")}
                    </SelectItem>
                    <SelectItem value="weekly">
                      {t("schedule.kindWeekly")}
                    </SelectItem>
                    <SelectItem value="interval_minutes">
                      {t("schedule.kindInterval")}
                    </SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="flex flex-col gap-1">
              <label className="text-[11px] font-medium text-fg-muted">
                {t("schedule.prompt")}
              </label>
              <Textarea
                rows={2}
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
                placeholder={t("schedule.promptPlaceholder")}
                disabled={!hasToken || creating}
              />
            </div>

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              {kindMode === "interval_minutes" ? (
                <div className="flex flex-col gap-1">
                  <label className="text-[11px] font-medium text-fg-muted">
                    {t("schedule.everyMinutes")}
                  </label>
                  <Input
                    type="number"
                    min={1}
                    max={10080}
                    value={everyMinutes}
                    onChange={(e) => setEveryMinutes(e.target.value)}
                    disabled={!hasToken || creating}
                  />
                </div>
              ) : (
                <>
                  {kindMode === "weekly" && (
                    <div className="flex flex-col gap-1">
                      <label className="text-[11px] font-medium text-fg-muted">
                        {t("schedule.weekday")}
                      </label>
                      <Select
                        value={weekday}
                        onValueChange={setWeekday}
                        disabled={!hasToken || creating}
                      >
                        <SelectTrigger>
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {[0, 1, 2, 3, 4, 5, 6].map((d) => (
                            <SelectItem key={d} value={String(d)}>
                              {weekdayLabel(d)}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </div>
                  )}
                  <div className="flex flex-col gap-1">
                    <label className="text-[11px] font-medium text-fg-muted">
                      {t("schedule.hour")}
                    </label>
                    <Input
                      type="number"
                      min={0}
                      max={23}
                      value={hour}
                      onChange={(e) => setHour(e.target.value)}
                      disabled={!hasToken || creating}
                    />
                  </div>
                  <div className="flex flex-col gap-1">
                    <label className="text-[11px] font-medium text-fg-muted">
                      {t("schedule.minute")}
                    </label>
                    <Input
                      type="number"
                      min={0}
                      max={59}
                      value={minute}
                      onChange={(e) => setMinute(e.target.value)}
                      disabled={!hasToken || creating}
                    />
                  </div>
                </>
              )}
            </div>

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="flex flex-col gap-1">
                <label className="text-[11px] font-medium text-fg-muted">
                  {t("schedule.bot")}
                </label>
                <Select
                  value={botId}
                  onValueChange={setBotId}
                  disabled={!hasToken || creating}
                >
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={NONE_VALUE}>
                      {t("schedule.botDefault")}
                    </SelectItem>
                    {bots.map((b) => (
                      <SelectItem key={b.id} value={b.id}>
                        {b.name}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
              <div className="flex flex-col gap-1">
                <label className="text-[11px] font-medium text-fg-muted">
                  {t("schedule.repo")}
                </label>
                <Select
                  value={repoPath}
                  onValueChange={setRepoPath}
                  disabled={!hasToken || creating}
                >
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={NONE_VALUE}>
                      {t("schedule.repoDefault")}
                    </SelectItem>
                    {projects.map((p) => (
                      <SelectItem key={p.repo_path} value={p.repo_path}>
                        {p.name}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="flex justify-end">
              <Button
                variant="default"
                size="sm"
                disabled={
                  !hasToken || !name.trim() || !prompt.trim() || creating
                }
                onClick={() => void handleCreate()}
              >
                {creating && <SpinnerGap size={13} className="animate-spin" />}
                {t("schedule.create")}
              </Button>
            </div>
          </CollapsibleContent>
        </Card>
      </Collapsible>

      {loading && jobs.length === 0 ? (
        <div className="flex flex-col gap-3" data-testid="schedule-loading">
          <Skeleton className="h-28 w-full rounded-2xl" />
          <Skeleton className="h-28 w-full rounded-2xl" />
        </div>
      ) : error ? (
        <Alert variant="danger" data-testid="schedule-error">
          <WarningCircle size={16} />
          <AlertDescription className="flex flex-wrap items-center justify-between gap-2">
            <span>
              {t("schedule.loadFailed")}: {error}
            </span>
            <Button
              variant="outline"
              size="sm"
              onClick={() => void refresh()}
            >
              {t("schedule.retry")}
            </Button>
          </AlertDescription>
        </Alert>
      ) : jobs.length === 0 ? (
        <Card
          data-testid="schedule-empty"
          className="rounded-2xl border-dashed p-8 text-center text-sm text-muted-foreground"
        >
          {t("schedule.empty")}
        </Card>
      ) : (
        <div className="flex flex-col gap-4" data-testid="schedule-list">
          {jobs.map((job) => {
            const isBusy = busyId === job.id;
            const botName = job.bot_id
              ? bots.find((b) => b.id === job.bot_id)?.name || job.bot_id
              : null;
            const repoName = job.repo_path
              ? projects.find((p) => p.repo_path === job.repo_path)?.name ||
                basename(job.repo_path)
              : null;
            const lastRunText = job.last_run_at_ms
              ? formatRelativeTime(job.last_run_at_ms, t) ||
                formatClock(job.last_run_at_ms)
              : t("schedule.neverRun");

            return (
              <Card
                className="rounded-2xl p-5"
                key={job.id}
                data-testid={`schedule-job-${job.id}`}
              >
                <div className="flex items-center justify-between gap-3">
                  <div className="min-w-0">
                    <h2 className="truncate text-sm font-semibold">
                      {job.name}
                    </h2>
                  </div>
                  <Switch
                    aria-label={job.name}
                    checked={job.enabled}
                    disabled={!hasToken || isBusy}
                    onCheckedChange={(value) => void handleToggle(job, value)}
                  />
                </div>
                <p className="mt-2 whitespace-pre-wrap text-sm leading-relaxed text-muted-foreground">
                  {job.prompt}
                </p>

                <div className="mt-3 flex flex-wrap items-center gap-1.5">
                  <Badge variant="neutral" className="rounded-full px-2 py-1">
                    {formatKind(job.schedule_kind)}
                  </Badge>
                  {botName && (
                    <Badge variant="info" className="rounded-full px-2 py-1">
                      {botName}
                    </Badge>
                  )}
                  {repoName && (
                    <Badge variant="neutral" className="rounded-full px-2 py-1">
                      {repoName}
                    </Badge>
                  )}
                  {job.last_run_status && (
                    <Badge
                      variant={statusBadgeVariant(job.last_run_status)}
                      className="rounded-full px-2 py-1"
                    >
                      {job.last_run_status}
                    </Badge>
                  )}
                </div>

                {(job.last_run_at_ms || job.last_run_summary) && (
                  <p className="mt-2 text-xs text-fg-muted">
                    {t("schedule.lastRun")}: {lastRunText}
                    {job.last_run_summary ? ` · ${job.last_run_summary}` : ""}
                  </p>
                )}

                <Separator className="my-4" />

                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <Button
                      variant="outline"
                      size="sm"
                      className="rounded-full"
                      disabled={!hasToken || isBusy}
                      onClick={() => void handleRunNow(job)}
                    >
                      {isBusy ? (
                        <SpinnerGap size={13} className="animate-spin" />
                      ) : (
                        <Play size={13} />
                      )}
                      {isBusy ? t("schedule.running") : t("schedule.runNow")}
                    </Button>
                    {job.last_work_item_id !== null && onOpenWorkItem && (
                      <Button
                        variant="ghost"
                        size="sm"
                        className="rounded-full"
                        onClick={() =>
                          onOpenWorkItem(
                            job.last_work_item_id!,
                            job.last_repo_path ?? job.repo_path ?? undefined,
                          )
                        }
                      >
                        {t("schedule.openWorkItem", {
                          id: job.last_work_item_id,
                        })}
                        <ArrowUpRight size={13} />
                      </Button>
                    )}
                    <Button
                      variant="ghost"
                      size="sm"
                      className="rounded-full"
                      onClick={() => onDraft(job.prompt)}
                    >
                      {t("schedule.draft")}
                      <ArrowUpRight size={13} />
                    </Button>
                  </div>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={!hasToken || isBusy}
                    aria-label={t("common.delete")}
                    onClick={() => void handleDelete(job)}
                  >
                    <Trash size={14} className="text-status-danger" />
                  </Button>
                </div>
              </Card>
            );
          })}
        </div>
      )}
    </div>
  );
}
