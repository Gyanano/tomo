import { useCallback, useEffect, useMemo, useState } from "react";
import {
  CalendarBlank,
  CircleDashed,
  MagnifyingGlass,
  Play,
  Plus,
  SpinnerGap,
} from "@phosphor-icons/react";
import type {
  ChatPlan,
  ChatRun,
  ChatStateResponse,
  ProjectSummary,
  RunPage,
} from "@/lib/types";
import { createPlan, deletePlan, findRuns, startPlan, updatePlan } from "@/lib/api";
import { projectLabel, formatScheduleKind } from "@/lib/humanize";
import { useI18n, type TranslateFn } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { RunIcon, runStatusText } from "./RunCard";
import { useSchedule } from "./ScheduleView";
import { RunResult } from "./ResultBadge";
import { TicketLink } from "./TicketLink";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Textarea } from "@/components/ui/textarea";
import { Tip } from "@/components/ui/tooltip";
import { toast } from "@/components/ui/sonner";

const ALL = "__all__";
const NONE = "__none__";
const PAGE = 20;
const DAY_MS = 24 * 60 * 60 * 1000;

/** Heading for the day or month in which a task ended. */
function endedIn(t: TranslateFn, locale: string, at: number): string {
  // Tasks from before the main chats may have no time.
  if (at <= 0) return t("tasks.earlier");
  const midnight = new Date();
  midnight.setHours(0, 0, 0, 0);
  if (at >= midnight.getTime()) return t("tasks.today");
  if (at >= midnight.getTime() - DAY_MS) return t("tasks.yesterday");
  if (at >= midnight.getTime() - 6 * DAY_MS) return t("tasks.thisWeek");
  return new Date(at).toLocaleDateString(locale, { year: "numeric", month: "long" });
}

/** Everything a Bot works on, did, or will do. Old tasks are looked up on demand. */
export function TaskPanel({
  channelId,
  chatState,
  projects,
  token,
  hasToken,
  activeRunId,
  onOpenRun,
  onOpenSchedules,
  onChanged,
}: {
  channelId: string;
  chatState: ChatStateResponse | null;
  projects: ProjectSummary[];
  token: string | null;
  hasToken: boolean;
  activeRunId: number | null;
  onOpenRun: (run: ChatRun) => void;
  onOpenSchedules: () => void;
  onChanged: () => void;
}) {
  const { t, locale } = useI18n();
  const [query, setQuery] = useState("");
  const [project, setProject] = useState(ALL);
  const [ended, setEnded] = useState<RunPage | null>(null);
  const [loading, setLoading] = useState(false);
  const [editing, setEditing] = useState<ChatPlan | "new" | null>(null);
  const [starting, setStarting] = useState<number | null>(null);
  const { jobs } = useSchedule(hasToken, 0, token);

  const words = query.trim().toLowerCase();
  const fits = useCallback(
    (title: string, itsProject?: string | null, id?: number) => {
      if (project !== ALL && itsProject !== project) return false;
      const text = `${title} ${itsProject ?? ""} ${id ? `t${id}` : ""}`.toLowerCase();
      return words.split(/\s+/).every((word) => text.includes(word));
    },
    [project, words],
  );

  const open = useMemo(
    () =>
      Object.values(chatState?.runs ?? {})
        .filter((r) => r.channel_id === channelId)
        .filter((r) => r.status === "needs_you" || r.status === "working")
        .sort((a, b) => b.id - a.id),
    [chatState?.runs, channelId],
  );
  const needsYou = open.filter((r) => r.status === "needs_you" && fits(r.title, r.project, r.id));
  const working = open.filter((r) => r.status === "working" && fits(r.title, r.project, r.id));
  const plans = Object.values(chatState?.plans ?? {})
    .filter((p) => p.channel_id === channelId && fits(p.title, p.project, p.id))
    .sort((a, b) => b.id - a.id);
  const schedules = jobs.filter(
    (job) => job.bot_id && channelId === `bot:${job.bot_id}` && project === ALL && fits(job.name),
  );

  // Ends of tasks change this, so the list below follows.
  const endedKey = Object.values(chatState?.runs ?? {})
    .filter((r) => r.channel_id === channelId)
    .map((r) => `${r.id}${r.status}`)
    .join();
  const load = useCallback(
    async (offset: number, signal?: AbortSignal) => {
      setLoading(true);
      try {
        const page = await findRuns(
          token,
          {
            channel: channelId,
            q: words,
            project: project === ALL ? undefined : project,
            offset,
            limit: PAGE,
          },
          signal,
        );
        setEnded((known) =>
          offset > 0 && known ? { ...page, runs: [...known.runs, ...page.runs] } : page,
        );
      } catch {
        // An aborted look is followed by the next one.
      } finally {
        if (!signal?.aborted) setLoading(false);
      }
    },
    [token, channelId, words, project],
  );
  useEffect(() => setEnded(null), [channelId]);
  useEffect(() => {
    const stop = new AbortController();
    const timer = window.setTimeout(() => void load(0, stop.signal), words ? 250 : 0);
    return () => {
      window.clearTimeout(timer);
      stop.abort();
    };
  }, [load, words, endedKey]);

  const projectNames = useMemo(() => {
    const names = new Set(ended?.projects ?? []);
    for (const run of open) names.add(run.project);
    if (project !== ALL) names.add(project);
    return Array.from(names).sort((a, b) => a.localeCompare(b));
  }, [ended?.projects, open, project]);

  const start = async (plan: ChatPlan) => {
    setStarting(plan.id);
    try {
      await startPlan(token, plan.id);
      onChanged();
    } catch (err) {
      toast.error(t("tasks.startFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setStarting(null);
    }
  };

  const groups: Array<[string, ChatRun[]]> = [];
  for (const run of ended?.runs ?? []) {
    const name = endedIn(t, locale, run.updated_at_ms);
    const last = groups[groups.length - 1];
    if (last?.[0] === name) last[1].push(run);
    else groups.push([name, [run]]);
  }
  const nothing =
    needsYou.length + working.length + plans.length + schedules.length === 0 &&
    ended !== null &&
    ended.total === 0;

  const row = (run: ChatRun) => (
    <Row
      key={run.id}
      icon={<RunIcon run={run} />}
      title={run.title}
      detail={run.device && run.device !== run.project ? `${run.project} · ${run.device}` : run.project}
      hint={run.status === "needs_you" ? runStatusText(run, t) : undefined}
      active={run.id === activeRunId}
      onClick={() => onOpenRun(run)}
      action={
        <>
          <RunResult run={run} compact />
          <TicketLink ticket={run.ticket} />
        </>
      }
    />
  );

  return (
    <div data-testid="task-panel" className="flex h-full min-h-0 flex-col">
      <div className="flex shrink-0 flex-col gap-2 px-3 pb-2 pt-3">
        <div className="flex items-center gap-1.5">
          <div className="relative min-w-0 flex-1">
            <MagnifyingGlass className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-fg-subtle" />
            <Input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("tasks.search")}
              aria-label={t("tasks.search")}
              className="h-8 pl-8 text-xs"
            />
          </div>
          <Tip label={t("tasks.add")} side="bottom">
            <Button
              variant="outline"
              size="icon-sm"
              className="h-8 w-8 shrink-0"
              disabled={!hasToken}
              onClick={() => setEditing("new")}
              aria-label={t("tasks.add")}
            >
              <Plus className="h-3.5 w-3.5" />
            </Button>
          </Tip>
        </div>
        {projectNames.length > 1 && (
          <Select value={project} onValueChange={setProject}>
            <SelectTrigger className="h-7 text-[11px]" aria-label={t("tasks.project")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL}>{t("tasks.allProjects")}</SelectItem>
              {projectNames.map((name) => (
                <SelectItem key={name} value={name}>
                  {name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-4 thin-scroll">
        <Section title={t("tasks.needsYou")} count={needsYou.length} urgent>
          {needsYou.map(row)}
        </Section>
        <Section title={t("tasks.working")} count={working.length}>
          {working.map(row)}
        </Section>
        <Section title={t("tasks.planned")} count={plans.length}>
          {plans.map((plan) => (
            <Row
              key={plan.id}
              icon={<CircleDashed className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />}
              title={plan.title}
              detail={plan.project ?? undefined}
              onClick={() => setEditing(plan)}
              action={
                <>
                <TicketLink ticket={plan.ticket} />
                <Tip label={t("tasks.start")} side="left">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    className="h-7 w-7 shrink-0"
                    disabled={!hasToken || starting !== null}
                    onClick={() => void start(plan)}
                    aria-label={t("tasks.start")}
                  >
                    {starting === plan.id ? (
                      <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <Play className="h-3.5 w-3.5" />
                    )}
                  </Button>
                </Tip>
                </>
              }
            />
          ))}
        </Section>
        <Section title={t("tasks.scheduled")} count={schedules.length}>
          {schedules.map((job) => (
            <Row
              key={job.id}
              icon={
                <CalendarBlank
                  className={cn("h-3.5 w-3.5 shrink-0", job.enabled ? "text-fg-muted" : "text-fg-subtle")}
                />
              }
              title={job.name}
              detail={job.enabled ? formatScheduleKind(t, job.schedule_kind) : t("tasks.paused")}
              onClick={onOpenSchedules}
            />
          ))}
        </Section>
        {ended === null ? (
          <div className="flex flex-col gap-2 px-2 pt-3">
            <Skeleton className="h-7 w-full" />
            <Skeleton className="h-7 w-full" />
          </div>
        ) : (
          <>
            <Section title={t("tasks.ended")} count={ended.total}>
              {groups.map(([name, runs]) => (
                <div key={name} className="pb-1.5">
                  <h4 className="px-2 py-1 text-[10px] text-fg-subtle">{name}</h4>
                  {runs.map(row)}
                </div>
              ))}
            </Section>
            {ended.runs.length < ended.total && (
              <Button
                variant="ghost"
                size="sm"
                disabled={loading}
                onClick={() => void load(ended.runs.length)}
                className="mt-1 h-7 w-full text-[11px] text-fg-muted"
              >
                {t("tasks.more", { count: ended.total - ended.runs.length })}
              </Button>
            )}
          </>
        )}
        {nothing && (
          <p className="px-3 py-8 text-center text-[11px] text-fg-subtle">
            {words || project !== ALL ? t("tasks.noMatch") : t("tasks.empty")}
          </p>
        )}
      </div>
      {editing && (
        <PlanDialog
          plan={editing === "new" ? null : editing}
          channelId={channelId}
          projects={projects}
          token={token}
          onStart={start}
          onClose={() => setEditing(null)}
          onChanged={onChanged}
        />
      )}
    </div>
  );
}

function Section({
  title,
  count,
  urgent = false,
  children,
}: {
  title: string;
  count: number;
  urgent?: boolean;
  children: React.ReactNode;
}) {
  if (count === 0) return null;
  return (
    <section className="pt-2.5">
      <h3
        className={cn(
          "flex items-center gap-1.5 px-2 pb-1 text-[10px] font-semibold",
          urgent ? "text-status-warn" : "text-fg-subtle",
        )}
      >
        <span className="truncate">{title}</span>
        <span className="tabular-nums opacity-80">{count}</span>
      </h3>
      {children}
    </section>
  );
}

function Row({
  icon,
  title,
  detail,
  hint,
  active = false,
  action,
  onClick,
}: {
  icon: React.ReactNode;
  title: string;
  detail?: string;
  hint?: string;
  active?: boolean;
  action?: React.ReactNode;
  onClick: () => void;
}) {
  return (
    <div className="flex items-center gap-1">
      <Button
        variant={active ? "secondary" : "ghost"}
        onClick={onClick}
        className="h-auto min-w-0 flex-1 justify-start gap-2 rounded-md px-2 py-1.5 text-left font-normal"
      >
        {icon}
        <span className="flex min-w-0 flex-1 flex-col">
          <span className="truncate text-xs text-fg" title={title}>
            {title}
          </span>
          {hint && <span className="truncate text-[10px] text-status-warn">{hint}</span>}
        </span>
        {detail && (
          <span className="max-w-[40%] shrink-0 truncate text-[10px] text-fg-subtle">{detail}</span>
        )}
      </Button>
      {action}
    </div>
  );
}

function PlanDialog({
  plan,
  channelId,
  projects,
  token,
  onStart,
  onClose,
  onChanged,
}: {
  plan: ChatPlan | null;
  channelId: string;
  projects: ProjectSummary[];
  token: string | null;
  onStart: (plan: ChatPlan) => Promise<void>;
  onClose: () => void;
  onChanged: () => void;
}) {
  const { t } = useI18n();
  const [title, setTitle] = useState(plan?.title ?? "");
  const [note, setNote] = useState(plan?.note ?? "");
  const [repoPath, setRepoPath] = useState(plan?.repo_path ?? NONE);
  const [busy, setBusy] = useState(false);

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await work();
      onChanged();
      onClose();
    } catch (err) {
      toast.error(t("tasks.saveFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
      setBusy(false);
    }
  };
  const save = async (): Promise<ChatPlan> => {
    const body = { title: title.trim(), note, repo_path: repoPath === NONE ? null : repoPath };
    const saved = plan
      ? await updatePlan(token, plan.id, body)
      : await createPlan(token, { channel_id: channelId, ...body });
    return saved.plan;
  };
  return (
    <Dialog open onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t(plan ? "tasks.editTitle" : "tasks.add")}</DialogTitle>
          <DialogDescription>{t("tasks.planHint")}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-4 py-4">
          <div className="flex flex-col gap-1">
            <Label htmlFor="plan-title">{t("tasks.titleLabel")}</Label>
            <Input
              id="plan-title"
              autoFocus
              maxLength={120}
              value={title}
              onChange={(e) => setTitle(e.target.value)}
            />
          </div>
          <div className="flex flex-col gap-1">
            <Label htmlFor="plan-note">{t("tasks.noteLabel")}</Label>
            <Textarea
              id="plan-note"
              rows={5}
              value={note}
              onChange={(e) => setNote(e.target.value)}
              placeholder={t("tasks.notePlaceholder")}
            />
          </div>
          <div className="flex flex-col gap-1">
            <Label>{t("tasks.project")}</Label>
            <Select value={repoPath} onValueChange={setRepoPath}>
              <SelectTrigger aria-label={t("tasks.project")}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={NONE}>{t("tasks.noProject")}</SelectItem>
                {projects.map((p) => (
                  <SelectItem key={p.repo_path} value={p.repo_path}>
                    {projectLabel(p, projects)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </div>
        <DialogFooter>
          {plan && (
            <Button
              variant="ghost"
              disabled={busy}
              className="mr-auto text-status-danger"
              onClick={() => void run(() => deletePlan(token, plan.id))}
            >
              {t("common.delete")}
            </Button>
          )}
          <Button
            variant="outline"
            disabled={busy || !title.trim()}
            onClick={() => void run(save)}
          >
            {t("common.save")}
          </Button>
          <Button
            disabled={busy || !title.trim()}
            onClick={() => void run(async () => onStart(await save()))}
          >
            {t("tasks.startNow")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
