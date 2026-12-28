import { useCallback, useEffect, useState } from "react";
import {
  ArrowLeft,
  ArrowUpRight,
  CalendarDots,
  PencilSimple,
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
import { ToggleGroup, ToggleGroupItem } from "./ui/toggle-group";
import { toast } from "./ui/sonner";
import { SafeMarkdown } from "./ai/message";

const NONE_VALUE = "__none__";
const HOURS = Array.from({ length: 24 }, (_, i) => i);
const MINUTES = [0, 5, 10, 15, 20, 30, 40, 45, 50, 55];
const QUICK_TIMES = [
  { label: "09:00", h: 9, m: 0 },
  { label: "14:00", h: 14, m: 0 },
  { label: "18:00", h: 18, m: 0 },
  { label: "21:00", h: 21, m: 0 },
];
const QUICK_INTERVALS = [
  { label: "15m", value: 15 },
  { label: "30m", value: 30 },
  { label: "1h", value: 60 },
  { label: "6h", value: 360 },
  { label: "24h", value: 1440 },
];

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
  const [viewMode, setViewMode] = useState<"list" | "create" | "edit">("list");
  const [editingJob, setEditingJob] = useState<ScheduledJob | null>(null);

  useEffect(() => {
    if (viewMode !== "list") return;
    const timer = window.setInterval(() => {
      void refresh();
    }, 15000);
    return () => window.clearInterval(timer);
  }, [refresh, viewMode]);

  const [busyId, setBusyId] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const [name, setName] = useState("");
  const [prompt, setPrompt] = useState("");
  const [enabledDraft, setEnabledDraft] = useState(true);
  const [botId, setBotId] = useState(NONE_VALUE);
  const [repoPath, setRepoPath] = useState(NONE_VALUE);
  const [kindMode, setKindMode] = useState<ScheduleKind["kind"]>("daily");
  const [hour, setHour] = useState("9");
  const [minute, setMinute] = useState("0");
  const [weekday, setWeekday] = useState("1");
  const [everyMinutes, setEveryMinutes] = useState("60");

  const openCreatePage = () => {
    setEditingJob(null);
    setName("");
    setPrompt("");
    setEnabledDraft(true);
    setBotId(NONE_VALUE);
    setRepoPath(NONE_VALUE);
    setKindMode("daily");
    setHour("9");
    setMinute("0");
    setWeekday("1");
    setEveryMinutes("60");
    setViewMode("create");
  };

  const openEditPage = (job: ScheduledJob) => {
    setEditingJob(job);
    setName(job.name);
    setPrompt(job.prompt);
    setEnabledDraft(job.enabled);
    setBotId(job.bot_id ?? NONE_VALUE);
    setRepoPath(job.repo_path ?? NONE_VALUE);
    setKindMode(job.schedule_kind.kind);
    if (job.schedule_kind.kind === "daily") {
      setHour(String(job.schedule_kind.hour));
      setMinute(String(job.schedule_kind.minute));
    } else if (job.schedule_kind.kind === "weekly") {
      setWeekday(String(job.schedule_kind.weekday));
      setHour(String(job.schedule_kind.hour));
      setMinute(String(job.schedule_kind.minute));
    } else {
      setEveryMinutes(String(job.schedule_kind.every_minutes));
    }
    setViewMode("edit");
  };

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

  /** Seeded jobs keep their English name on the server; a renamed job shows its own name. */
  const jobDisplayName = (job: ScheduledJob): string => {
    if (job.id === "daily-brief" && job.name === "Daily Brief") {
      return t("schedule.daily");
    }
    if (job.id === "weekly-review" && job.name === "Weekly Review") {
      return t("schedule.weekly");
    }
    return job.name;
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

  const buildScheduleKind = (): ScheduleKind => {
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
      Math.min(10080, Number.parseInt(everyMinutes, 10) || 60),
    );
    return kindMode === "weekly"
      ? {
          kind: "weekly",
          weekday: parsedWeekday,
          hour: parsedHour,
          minute: parsedMinute,
        }
      : kindMode === "interval_minutes"
        ? { kind: "interval_minutes", every_minutes: parsedInterval }
        : { kind: "daily", hour: parsedHour, minute: parsedMinute };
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
          description: res.job.last_run_summary || jobDisplayName(job),
        });
      } else if (
        normalized === "partial" ||
        normalized === "warn" ||
        normalized === "skipped"
      ) {
        toast.warning(t("schedule.runPartial"), {
          description: res.job.last_run_summary || jobDisplayName(job),
        });
      } else if (normalized === "ok") {
        toast.success(t("schedule.triggered"), {
          description: jobDisplayName(job),
        });
      } else {
        toast.warning(t("schedule.triggered"), {
          description: res.status || t("common.unknown"),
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
      toast.success(t("schedule.deleted"), {
        description: jobDisplayName(job),
      });
      if (editingJob?.id === job.id) {
        setEditingJob(null);
        setViewMode("list");
      }
    } catch (err) {
      toast.error(t("schedule.loadFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusyId(null);
    }
  };

  const handleSave = async () => {
    const trimmedName = name.trim();
    const trimmedPrompt = prompt.trim();
    if (!hasToken || !trimmedName || !trimmedPrompt || saving) return;

    const schedule_kind = buildScheduleKind();
    setSaving(true);
    try {
      if (viewMode === "edit" && editingJob) {
        const res = await updateSchedule(token, editingJob.id, {
          name: trimmedName,
          prompt: trimmedPrompt,
          bot_id: botId === NONE_VALUE ? null : botId,
          repo_path: repoPath === NONE_VALUE ? null : repoPath,
          enabled: enabledDraft,
          schedule_kind,
        });
        setJobs((prev) =>
          prev.map((j) => (j.id === editingJob.id ? res.job : j)),
        );
        toast.success(t("schedule.saved"));
      } else {
        const res = await createSchedule(token, {
          name: trimmedName,
          prompt: trimmedPrompt,
          bot_id: botId === NONE_VALUE ? null : botId,
          repo_path: repoPath === NONE_VALUE ? null : repoPath,
          enabled: enabledDraft,
          schedule_kind,
        });
        setJobs((prev) => [res.job, ...prev]);
        toast.success(t("schedule.created"));
      }
      setEditingJob(null);
      setViewMode("list");
    } catch (err) {
      toast.error(t("schedule.loadFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setSaving(false);
    }
  };

  // Dedicated configuration page (ChatGPT Tasks / Workbuddy style)
  if (viewMode === "create" || viewMode === "edit") {
    const liveSummary = formatKind(buildScheduleKind());
    const minuteOptions = MINUTES.includes(Number.parseInt(minute, 10))
      ? MINUTES
      : [...MINUTES, Number.parseInt(minute, 10) || 0].sort((a, b) => a - b);

    return (
      <div
        data-testid="schedule-config-page"
        className="mx-auto w-full max-w-2xl overflow-y-auto p-5 sm:p-8"
      >
        <div className="mb-6 flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <Button
              variant="ghost"
              size="sm"
              className="gap-1.5 rounded-full px-2.5"
              onClick={() => {
                setEditingJob(null);
                setViewMode("list");
              }}
            >
              <ArrowLeft size={14} />
              {t("schedule.backToList")}
            </Button>
            <Separator orientation="vertical" className="h-4" />
            <h1 className="text-base font-semibold">
              {viewMode === "edit" ? t("schedule.editTitle") : t("schedule.new")}
            </h1>
          </div>
          <div className="flex items-center gap-3">
            <div className="flex items-center gap-2">
              <span className="text-xs text-fg-muted">
                {t("schedule.enabledLabel")}
              </span>
              <Switch
                checked={enabledDraft}
                disabled={!hasToken || saving}
                onCheckedChange={setEnabledDraft}
                aria-label={t("schedule.enabledLabel")}
              />
            </div>
            {viewMode === "edit" && editingJob && (
              <Button
                variant="ghost"
                size="icon-sm"
                disabled={!hasToken || busyId === editingJob.id || saving}
                aria-label={t("common.delete")}
                onClick={() => void handleDelete(editingJob)}
              >
                <Trash size={14} className="text-status-danger" />
              </Button>
            )}
          </div>
        </div>

        <div className="flex flex-col gap-4">
          {/* Section 1: Task Definition */}
          <Card className="flex flex-col gap-4 rounded-2xl p-5">
            <div className="flex flex-col gap-1.5">
              <label className="text-xs font-medium text-fg">
                {t("schedule.name")}
              </label>
              <Input
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder={t("schedule.namePlaceholder")}
                disabled={!hasToken || saving}
              />
            </div>
            <div className="flex flex-col gap-1.5">
              <label className="text-xs font-medium text-fg">
                {t("schedule.prompt")}
              </label>
              <Textarea
                rows={4}
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
                placeholder={t("schedule.promptPlaceholder")}
                disabled={!hasToken || saving}
                className="leading-relaxed"
              />
            </div>
          </Card>

          {/* Section 2: Frequency & Timing */}
          <Card className="flex flex-col gap-4 rounded-2xl p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-xs font-medium text-fg">
                {t("schedule.kind")}
              </span>
              <Badge variant="info" className="rounded-full px-2.5 py-0.5">
                {liveSummary}
              </Badge>
            </div>

            <ToggleGroup
              type="single"
              value={kindMode}
              onValueChange={(v) => {
                if (v === "daily" || v === "weekly" || v === "interval_minutes") {
                  setKindMode(v);
                }
              }}
              className="w-full justify-start"
            >
              <ToggleGroupItem value="daily" className="flex-1 text-xs">
                {t("schedule.kindDaily")}
              </ToggleGroupItem>
              <ToggleGroupItem value="weekly" className="flex-1 text-xs">
                {t("schedule.kindWeekly")}
              </ToggleGroupItem>
              <ToggleGroupItem
                value="interval_minutes"
                className="flex-1 text-xs"
              >
                {t("schedule.kindInterval")}
              </ToggleGroupItem>
            </ToggleGroup>

            {kindMode === "weekly" && (
              <div className="flex flex-col gap-2">
                <span className="text-[11px] font-medium text-fg-muted">
                  {t("schedule.weekday")}
                </span>
                <ToggleGroup
                  type="single"
                  value={weekday}
                  onValueChange={(v) => {
                    if (v) setWeekday(v);
                  }}
                  className="grid w-full grid-cols-7 gap-1"
                >
                  {[0, 1, 2, 3, 4, 5, 6].map((d) => (
                    <ToggleGroupItem
                      key={d}
                      value={String(d)}
                      className="text-[11px]"
                    >
                      {weekdayLabel(d)}
                    </ToggleGroupItem>
                  ))}
                </ToggleGroup>
              </div>
            )}

            {kindMode === "interval_minutes" ? (
              <div className="flex flex-col gap-3">
                <div className="flex flex-wrap gap-1.5">
                  {QUICK_INTERVALS.map((preset) => {
                    const active = Number.parseInt(everyMinutes, 10) === preset.value;
                    return (
                      <Button
                        key={preset.value}
                        type="button"
                        variant={active ? "default" : "outline"}
                        size="sm"
                        className="rounded-full"
                        onClick={() => setEveryMinutes(String(preset.value))}
                      >
                        {preset.label}
                      </Button>
                    );
                  })}
                </div>
                <div className="flex max-w-[180px] flex-col gap-1.5">
                  <label className="text-[11px] font-medium text-fg-muted">
                    {t("schedule.everyMinutes")}
                  </label>
                  <Input
                    type="number"
                    min={1}
                    max={10080}
                    value={everyMinutes}
                    onChange={(e) => setEveryMinutes(e.target.value)}
                    disabled={!hasToken || saving}
                  />
                </div>
              </div>
            ) : (
              <div className="flex flex-col gap-3">
                <div className="grid grid-cols-2 gap-3">
                  <div className="flex flex-col gap-1.5">
                    <label className="text-[11px] font-medium text-fg-muted">
                      {t("schedule.hour")}
                    </label>
                    <Select
                      value={String(Number.parseInt(hour, 10) || 0)}
                      onValueChange={setHour}
                      disabled={!hasToken || saving}
                    >
                      <SelectTrigger>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {HOURS.map((h) => (
                          <SelectItem key={h} value={String(h)}>
                            {pad2(h)}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <label className="text-[11px] font-medium text-fg-muted">
                      {t("schedule.minute")}
                    </label>
                    <Select
                      value={String(Number.parseInt(minute, 10) || 0)}
                      onValueChange={setMinute}
                      disabled={!hasToken || saving}
                    >
                      <SelectTrigger>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {minuteOptions.map((m) => (
                          <SelectItem key={m} value={String(m)}>
                            {pad2(m)}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {QUICK_TIMES.map((preset) => {
                    const active =
                      Number.parseInt(hour, 10) === preset.h &&
                      Number.parseInt(minute, 10) === preset.m;
                    return (
                      <Button
                        key={preset.label}
                        type="button"
                        variant={active ? "default" : "outline"}
                        size="sm"
                        className="rounded-full font-mono"
                        onClick={() => {
                          setHour(String(preset.h));
                          setMinute(String(preset.m));
                        }}
                      >
                        {preset.label}
                      </Button>
                    );
                  })}
                </div>
              </div>
            )}
          </Card>

          {/* Section 3: Execution Target */}
          <Card className="grid grid-cols-1 gap-4 rounded-2xl p-5 sm:grid-cols-2">
            <div className="flex flex-col gap-1.5">
              <label className="text-xs font-medium text-fg">
                {t("schedule.bot")}
              </label>
              <Select
                value={botId}
                onValueChange={setBotId}
                disabled={!hasToken || saving}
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
            <div className="flex flex-col gap-1.5">
              <label className="text-xs font-medium text-fg">
                {t("schedule.repo")}
              </label>
              <Select
                value={repoPath}
                onValueChange={setRepoPath}
                disabled={!hasToken || saving}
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
          </Card>

          <div className="flex items-center justify-end gap-2 pt-1">
            <Button
              variant="ghost"
              disabled={saving}
              onClick={() => {
                setEditingJob(null);
                setViewMode("list");
              }}
            >
              {t("common.cancel")}
            </Button>
            <Button
              variant="default"
              disabled={!hasToken || !name.trim() || !prompt.trim() || saving}
              onClick={() => void handleSave()}
            >
              {saving && <SpinnerGap size={14} className="animate-spin" />}
              {viewMode === "edit"
                ? t("schedule.saveChanges")
                : t("schedule.create")}
            </Button>
          </div>
        </div>
      </div>
    );
  }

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
          data-testid="schedule-new-btn"
          disabled={!hasToken}
          onClick={openCreatePage}
        >
          <Plus size={14} />
          {t("schedule.new")}
        </Button>
      </div>
      <p className="mb-6 mt-2 text-sm leading-relaxed text-muted-foreground">
        {t("schedule.note")}
      </p>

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
                  <h2 className="min-w-0 truncate text-sm font-semibold">
                    {jobDisplayName(job)}
                  </h2>
                  <Switch
                    aria-label={jobDisplayName(job)}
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
                  <div className="mt-2 text-xs text-fg-muted">
                    <div>
                      {t("schedule.lastRun")}: {lastRunText}
                    </div>
                    {job.last_run_summary && (
                      <div className="mt-1 max-h-48 overflow-y-auto [overflow-wrap:anywhere] thin-scroll">
                        <SafeMarkdown text={job.last_run_summary} />
                      </div>
                    )}
                  </div>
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
                    <Button
                      variant="ghost"
                      size="sm"
                      className="rounded-full"
                      disabled={!hasToken || isBusy}
                      onClick={() => openEditPage(job)}
                    >
                      <PencilSimple size={13} />
                      {t("schedule.edit")}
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
