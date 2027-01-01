import { useEffect, useMemo, useState, type ReactNode } from "react";
import {
  ArrowSquareOut,
  ArrowUUpLeft,
  ArrowUUpRight,
  CaretDown,
  ChatCircle,
  CheckCircle,
  DownloadSimple,
  File,
  FileCsv,
  FileHtml,
  FileText,
  FilmStrip,
  FolderOpen,
  Image as ImageIcon,
  SpinnerGap,
  X,
  XCircle,
} from "@phosphor-icons/react";
import {
  fetchResult,
  fetchResultContent,
  openResultFile,
  previewResult,
  runFileAction,
  undoResult,
} from "@/lib/api";
import type { ResultFileKind, ResultUndo, RunProgress as Progress, TaskGoal, TaskResult } from "@/lib/types";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import {
  decodeText,
  formatSize,
  parseTable,
  plainOutput,
  toDataUrl,
  type ResultTarget,
} from "@/lib/results";
import { cn } from "@/lib/utils";
import { MediaPreview, PagePreview } from "@/components/PagePreview";
import { GoalTries, RunProgress } from "@/components/RunProgress";
import { DiffViewer } from "@/components/DiffViewer";
import { SafeMarkdown } from "@/components/ai/message";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { Tip } from "@/components/ui/tooltip";

const MAX_TEXT = 200_000;
const MAX_ROWS = 201;

/** Kinds that can be shown here. The others open in the program for their type. */
const VIEWABLE: ReadonlySet<ResultFileKind> = new Set(["image", "markdown", "table", "text", "html", "video", "audio"]);
/** These come in parts, so their size does not matter. */
const STREAMED: ReadonlySet<ResultFileKind> = new Set(["video", "audio"]);

type Which = { file: number } | { path: string };

const ICONS: Record<ResultFileKind, typeof File> = {
  image: ImageIcon,
  video: FilmStrip,
  audio: File,
  html: FileHtml,
  markdown: FileText,
  table: FileCsv,
  text: FileText,
  other: File,
};

function Section({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  return (
    <section className="flex min-w-0 flex-col gap-2">
      <h3 className="text-[11px] font-semibold text-fg-muted">
        {title}
        {count !== undefined && <span className="ml-1 font-normal tabular-nums text-fg-subtle">{count}</span>}
      </h3>
      {children}
    </section>
  );
}

type Shown =
  | { kind: "image"; url: string }
  | { kind: "text" | "markdown"; text: string; cut: boolean }
  | { kind: "table"; rows: string[][]; cut: boolean };

/** What is in a file, in place. */
function Preview({ target, which, name, kind, token }: {
  target: ResultTarget;
  which: Which;
  name: string;
  kind: ResultFileKind;
  token: string | null;
}) {
  const { t } = useI18n();
  const [shown, setShown] = useState<Shown | null>(null);
  const [failed, setFailed] = useState(false);
  const [large, setLarge] = useState(false);
  const { run, repo, item, version } = target;
  const whichKey = "file" in which ? which.file : which.path;

  useEffect(() => {
    const stop = new AbortController();
    const load = async () => {
      const wanted = typeof whichKey === "number" ? { file: whichKey } : { path: whichKey };
      const { bytes, type } = await fetchResultContent(token, { run, repo, item }, wanted, stop.signal);
      if (kind === "image") return { kind, url: await toDataUrl(bytes, type) };
      const text = decodeText(bytes);
      if (kind === "table") {
        const rows = parseTable(text, name.toLowerCase().endsWith(".tsv") ? "\t" : ",", MAX_ROWS + 1);
        return { kind, rows: rows.slice(0, MAX_ROWS), cut: rows.length > MAX_ROWS };
      }
      return {
        kind: kind === "markdown" ? kind : ("text" as const),
        text: text.slice(0, MAX_TEXT),
        cut: text.length > MAX_TEXT,
      };
    };
    setFailed(false);
    load()
      .then((next) => !stop.signal.aborted && setShown(next))
      .catch(() => !stop.signal.aborted && setFailed(true));
    return () => stop.abort();
  }, [token, run, repo, item, version, whichKey, kind, name]);

  if (failed) {
    return <p className="px-3 py-4 text-center text-[11px] text-fg-muted">{t("results.noPreview")}</p>;
  }
  if (!shown) return <Skeleton className="m-3 h-24" />;
  if (shown.kind === "image") {
    return (
      <>
        <Button
          variant="ghost"
          type="button"
          onClick={() => setLarge(true)}
          aria-label={`${t("results.enlarge")}: ${name}`}
          className="h-auto w-full cursor-zoom-in rounded-none bg-bg-base p-2 hover:bg-bg-base"
        >
          <img src={shown.url} alt={name} className="max-h-[420px] max-w-full rounded object-contain" />
        </Button>
        <Dialog open={large} onOpenChange={setLarge}>
          <DialogContent className="max-h-[92vh] w-auto max-w-[94vw] overflow-auto p-2">
            <DialogTitle className="sr-only">{name}</DialogTitle>
            <DialogDescription className="sr-only">{t("results.enlarge")}</DialogDescription>
            <img src={shown.url} alt={name} className="max-h-[88vh] max-w-full object-contain" />
          </DialogContent>
        </Dialog>
      </>
    );
  }
  const cut = shown.cut && (
    <p className="border-t border-border/60 px-3 py-1.5 text-[11px] text-fg-subtle">{t("results.cut")}</p>
  );
  if (shown.kind === "table") {
    const [head = [], ...body] = shown.rows;
    return (
      <>
        <div className="max-h-[420px] overflow-auto thin-scroll">
          <Table className="text-[11px]">
            <TableHeader>
              <TableRow>
                {head.map((cell, i) => (
                  <TableHead key={i} className="whitespace-nowrap">{cell}</TableHead>
                ))}
              </TableRow>
            </TableHeader>
            <TableBody>
              {body.map((row, i) => (
                <TableRow key={i}>
                  {row.map((cell, k) => (
                    <TableCell key={k} className="whitespace-nowrap tabular-nums">{cell}</TableCell>
                  ))}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
        {cut}
      </>
    );
  }
  return (
    <>
      <div className="max-h-[480px] overflow-auto px-3 py-2.5 thin-scroll">
        {shown.kind === "markdown" ? (
          <div className="flex flex-col gap-2 text-xs text-fg">
            <SafeMarkdown text={shown.text} />
          </div>
        ) : (
          <pre className="whitespace-pre font-mono text-[11px] leading-relaxed text-fg">{shown.text}</pre>
        )}
      </div>
      {cut}
    </>
  );
}

/** One file: its name shows it here or opens it, and it can be shown in its folder. */
function FileRow({ target, which, name, note, kind, preview, here, first, token, disabled }: {
  target: ResultTarget;
  which: Which;
  name: string;
  note: string;
  kind: ResultFileKind;
  preview: boolean;
  here: boolean;
  /** Shows what is in it from the start. */
  first: boolean;
  token: string | null;
  disabled: boolean;
}) {
  const { t } = useI18n();
  const viewable = here && (preview || STREAMED.has(kind)) && VIEWABLE.has(kind);
  const [open, setOpen] = useState(first);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (first) setOpen(true);
  }, [first]);
  const Icon = ICONS[kind] ?? File;

  const act = async (work: () => Promise<unknown>, failure: string) => {
    setBusy(true);
    try {
      await work();
    } catch (err) {
      const words = err instanceof Error ? err.message : String(err);
      const known: Record<string, TranslationKey> = {
        device_offline: "devices.unreachable",
        "the file is not here": "results.missing",
      };
      toast.error(failure, { description: known[words] ? t(known[words]) : words });
    } finally {
      setBusy(false);
    }
  };
  const show = (reveal: boolean) =>
    void act(() => openResultFile(token, target, which, reveal), t("files.openFailed"));
  const fetchIt = () => {
    const { run } = target;
    if (run === undefined || !("file" in which)) return;
    void act(() => runFileAction(token, run, which.file, "fetch"), t("files.fetchFailed"));
  };
  const icon = busy ? <SpinnerGap className="h-3.5 w-3.5 animate-spin" /> : null;

  return (
    <li className="min-w-0 overflow-hidden rounded-lg border border-border bg-bg-elevated">
      <div className="flex min-h-9 items-center gap-1.5 px-2.5 py-1">
        <Icon className="h-4 w-4 shrink-0 text-fg-muted" />
        <Button
          variant="ghost"
          type="button"
          disabled={!here || (disabled && !viewable)}
          aria-expanded={viewable ? open : undefined}
          onClick={() => (viewable ? setOpen((o) => !o) : show(false))}
          className="h-auto min-w-0 flex-1 justify-start gap-1 p-0 text-left text-xs font-medium text-fg hover:bg-transparent hover:underline disabled:opacity-100"
        >
          <span className="truncate" title={name}>{name}</span>
          {viewable && (
            <CaretDown className={cn("h-3 w-3 shrink-0 text-fg-subtle transition-transform duration-150", !open && "-rotate-90")} />
          )}
        </Button>
        <span className="shrink-0 text-[11px] tabular-nums text-fg-subtle">{note}</span>
        {here ? (
          <>
            <Tip label={t(kind === "html" ? "results.openBrowser" : "results.openOutside")}>
              <Button
                variant="ghost"
                size="icon-sm"
                type="button"
                disabled={disabled || busy}
                aria-label={`${t(kind === "html" ? "results.openBrowser" : "results.openOutside")}: ${name}`}
                onClick={() => show(false)}
                className="h-7 w-7 shrink-0 text-fg-muted hover:text-fg"
              >
                {icon ?? <ArrowSquareOut className="h-3.5 w-3.5" />}
              </Button>
            </Tip>
            <Tip label={t("files.reveal")}>
              <Button
                variant="ghost"
                size="icon-sm"
                type="button"
                disabled={disabled || busy}
                aria-label={`${t("files.reveal")}: ${name}`}
                onClick={() => show(true)}
                className="h-7 w-7 shrink-0 text-fg-muted hover:text-fg"
              >
                <FolderOpen className="h-3.5 w-3.5" />
              </Button>
            </Tip>
          </>
        ) : (
          <Button
            variant="outline"
            size="sm"
            type="button"
            disabled={disabled || busy}
            onClick={fetchIt}
            className="h-6 gap-1 px-2 text-[10px]"
          >
            {icon ?? <DownloadSimple className="h-3.5 w-3.5" />}
            {t("files.fetch")}
          </Button>
        )}
      </div>
      {viewable && open && (
        <div className="border-t border-border/60">
          {kind === "html" ? (
            <PagePreview key={target.version} name={name} load={() => previewResult(token, target, which)} />
          ) : STREAMED.has(kind) ? (
            <MediaPreview key={target.version} name={name} sound={kind === "audio"} load={() => previewResult(token, target, which)} />
          ) : (
            <Preview target={target} which={which} name={name} kind={kind} token={token} />
          )}
        </div>
      )}
    </li>
  );
}

function CheckView({ check }: { check: NonNullable<TaskResult["check"]> }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(!check.ok);
  useEffect(() => setOpen(!check.ok), [check.ok, check.at_ms]);
  const Icon = check.ok ? CheckCircle : XCircle;
  const output = plainOutput(check.output);
  return (
    <Collapsible open={open} onOpenChange={setOpen} className="overflow-hidden rounded-lg border border-border bg-bg-elevated">
      <CollapsibleTrigger asChild>
        <Button
          variant="ghost"
          type="button"
          disabled={!output}
          className="h-auto min-h-9 w-full justify-start gap-2 rounded-none px-2.5 py-1.5 text-left disabled:opacity-100"
        >
          <Icon weight="fill" className={cn("h-4 w-4 shrink-0", check.ok ? "text-status-ok" : "text-status-danger")} />
          <span className="shrink-0 text-xs font-medium text-fg">
            {t(check.ok ? "results.passed" : "results.notPassed")}
          </span>
          <span className="min-w-0 flex-1 truncate font-mono text-[11px] font-normal text-fg-subtle" title={check.command}>
            {check.command}
          </span>
          {output && (
            <CaretDown className={cn("h-3 w-3 shrink-0 text-fg-subtle transition-transform duration-150", !open && "-rotate-90")} />
          )}
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent>
        <pre className="max-h-80 overflow-auto border-t border-border/60 bg-bg-base px-3 py-2 font-mono text-[11px] leading-relaxed text-fg-muted thin-scroll">
          {output}
        </pre>
      </CollapsibleContent>
    </Collapsible>
  );
}

const UNDO_PROBLEMS: Record<NonNullable<ResultUndo["why"]>, TranslationKey> = {
  conflict: "undo.conflict",
  dirty: "undo.dirty",
  checks: "undo.checks",
  gone: "undo.gone",
  nothing: "undo.nothing",
  error: "undo.error",
};

/** Takes the work of the task out of the main branch, and brings it back. */
function UndoBar({ undo, disabled, onUndo, onAskBot }: {
  undo: ResultUndo;
  disabled: boolean;
  onUndo: (options: { redo?: boolean; force?: boolean }) => void;
  /** Lets the Bot do it by hand. */
  onAskBot?: (words: string) => void;
}) {
  const { t } = useI18n();
  const redo = undo.undone;
  const problem = undo.why && t(UNDO_PROBLEMS[undo.why]);
  const Icon = undo.running ? SpinnerGap : redo ? ArrowUUpRight : ArrowUUpLeft;
  return (
    <div data-testid="undo-bar" className="flex shrink-0 flex-col gap-2 border-t border-border/60 px-3 py-2.5">
      {problem && (
        <Alert variant="warn" className="flex-col gap-1.5">
          <AlertDescription>{problem}</AlertDescription>
          {undo.detail && (
            <pre className="max-h-32 w-full overflow-auto whitespace-pre-wrap font-mono text-[11px] leading-relaxed thin-scroll">
              {plainOutput(undo.detail)}
            </pre>
          )}
          {(undo.why === "conflict" || undo.why === "checks") && (
            <div className="flex flex-wrap gap-2">
              {onAskBot && !redo && (
                <Button variant="secondary" size="sm" type="button" disabled={disabled} onClick={() => onAskBot(undo.detail)}>
                  {t("undo.askBot")}
                </Button>
              )}
              {undo.why === "checks" && (
                <Button variant="ghost" size="sm" type="button" disabled={disabled} onClick={() => onUndo({ redo, force: true })}>
                  {t("undo.force")}
                </Button>
              )}
            </div>
          )}
        </Alert>
      )}
      {undo.unpushed && (
        <p className="text-[11px] text-status-warn [overflow-wrap:anywhere]">{t("push.failed", { reason: undo.unpushed })}</p>
      )}
      <div className="flex items-center justify-between gap-2">
        <span className="min-w-0 truncate text-[11px] text-fg-muted">
          {t(undo.running ? "undo.running" : redo ? "undo.isUndone" : "undo.isMerged")}
        </span>
        <Button
          variant="outline"
          size="sm"
          type="button"
          disabled={disabled || undo.running}
          onClick={() => onUndo({ redo })}
          className="shrink-0 gap-1.5"
        >
          <Icon className={cn("h-3.5 w-3.5", undo.running && "animate-spin")} />
          {t(redo ? "undo.redo" : "undo.undo")}
        </Button>
      </div>
    </div>
  );
}

function progressOf(goal: TaskGoal): Progress {
  const { name, unit, lower, target, best, tries } = goal;
  return {
    name, unit, lower, target, best,
    first: tries[0]?.value ?? best,
    tries: tries.slice(1).filter((t) => t.note).length,
    kept: tries.slice(1).filter((t) => t.kept && t.note).length,
    line: tries.flatMap((t): Array<[number, boolean]> => (t.value === null ? [] : [[t.value, t.kept]])),
  };
}

/** What a task left: closing words, files, changes and its check. */
export function ResultPanel({ target, token, hasToken, onOpenTask, onAskBot, onChanged, onClose }: {
  target: ResultTarget;
  token: string | null;
  hasToken: boolean;
  onOpenTask?: () => void;
  /** Sends words to the Bot that gave the task. */
  onAskBot?: (words: string) => void;
  /** Something about the task is different now. */
  onChanged: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [result, setResult] = useState<TaskResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [asked, setAsked] = useState(0);
  const { run, repo, item, version } = target;

  useEffect(() => {
    const stop = new AbortController();
    setError(null);
    fetchResult(token, { run, repo, item }, stop.signal)
      .then(setResult)
      .catch((err) => {
        if (!stop.signal.aborted) setError(err instanceof Error ? err.message : String(err));
      });
    return () => stop.abort();
  }, [token, run, repo, item, version, asked]);

  // The checks run before anything is taken out, so it takes a while.
  const undoing = result?.undo?.running ?? false;
  useEffect(() => {
    if (!undoing) return undefined;
    const timer = window.setInterval(() => setAsked((n) => n + 1), 1500);
    return () => {
      window.clearInterval(timer);
      onChanged();
    };
  }, [undoing, onChanged]);
  const undo = async (options: { redo?: boolean; force?: boolean }) => {
    try {
      await undoResult(token, { run, repo, item }, options);
      setAsked((n) => n + 1);
    } catch (err) {
      toast.error(t("undo.error"), { description: err instanceof Error ? err.message : String(err) });
    }
  };

  // Code is read as a change. The rest is easier to judge when it is shown as it is.
  const worthSeeing = useMemo(
    () => {
      const seen = (result?.changed ?? []).filter(
        (c) => c.change !== "deleted" && c.kind !== "text" && c.kind !== "other",
      );
      // Pages and pictures say more than a README does.
      const last = (c: { kind: ResultFileKind }) => (c.kind === "markdown" ? 1 : 0);
      return seen.sort((a, b) => last(a) - last(b));
    },
    [result],
  );
  const firstFile = target.file ?? 0;
  const disabled = !hasToken;
  const empty =
    result && !result.words && !result.check && !result.goal && result.files.length + result.changed.length === 0;
  const changes = { added: "results.added", changed: "results.changed", deleted: "results.changed" } as const;

  return (
    <aside data-testid="result-panel" className="flex h-full w-full min-w-0 flex-col border-l border-border/60 bg-bg-surface">
      <div className="flex h-11 shrink-0 items-center gap-1.5 border-b border-border/60 px-3">
        <h2 className="min-w-0 flex-1 truncate text-xs font-semibold text-fg" title={target.title}>
          {t("results.title")}
          <span className="font-normal text-fg-muted"> · {result?.title ?? target.title}</span>
        </h2>
        {onOpenTask && (
          <Tip label={t("results.openTask")} side="bottom">
            <Button variant="ghost" size="icon-sm" className="h-7 w-7 shrink-0" onClick={onOpenTask} aria-label={t("results.openTask")}>
              <ChatCircle className="h-3.5 w-3.5" />
            </Button>
          </Tip>
        )}
        <Button variant="ghost" size="icon-sm" className="h-7 w-7 shrink-0" onClick={onClose} aria-label={t("common.close")}>
          <X className="h-3.5 w-3.5" />
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3 thin-scroll">
        {error ? (
          <p className="py-8 text-center text-xs text-fg-muted">{t("results.failed", { reason: error })}</p>
        ) : !result ? (
          <div className="flex flex-col gap-3">
            <Skeleton className="h-16" />
            <Skeleton className="h-40" />
          </div>
        ) : empty ? (
          <p className="py-8 text-center text-xs text-fg-muted">{t("results.empty")}</p>
        ) : (
          <div className="flex min-w-0 flex-col gap-5">
            {result.goal && (
              <Section title={t("improve.title")}>
                <RunProgress progress={progressOf(result.goal)} />
                <GoalTries
                  goal={result.goal}
                  load={async (n) => decodeText((await fetchResultContent(token, { run, repo, item }, { try: n })).bytes)}
                />
              </Section>
            )}
            {result.files.length > 0 && (
              <Section title={t("results.files")} count={result.files.length}>
                <ul className="flex min-w-0 flex-col gap-1.5">
                  {result.files.map((file, i) => (
                    <FileRow
                      key={file.name}
                      target={target}
                      which={{ file: i }}
                      name={file.name}
                      note={formatSize(file.size)}
                      kind={file.kind}
                      preview={file.preview}
                      here={file.here}
                      first={i === firstFile}
                      token={token}
                      disabled={disabled}
                    />
                  ))}
                </ul>
              </Section>
            )}
            {worthSeeing.length > 0 && (
              <Section title={t("results.pages")} count={worthSeeing.length}>
                <ul className="flex min-w-0 flex-col gap-1.5">
                  {worthSeeing.map((file, i) => (
                    <FileRow
                      key={file.path}
                      target={target}
                      which={{ path: file.path }}
                      name={file.path}
                      note={t(changes[file.change])}
                      kind={file.kind}
                      preview
                      here
                      first={i === 0 && result.files.length === 0}
                      token={token}
                      disabled={disabled}
                    />
                  ))}
                </ul>
              </Section>
            )}
            {result.check && (
              <Section title={t("results.check")}>
                <CheckView check={result.check} />
              </Section>
            )}
            {result.words && (
              <Section title={t("results.words")}>
                <div className="flex min-w-0 flex-col gap-2 text-xs leading-relaxed text-fg [overflow-wrap:anywhere]">
                  <SafeMarkdown text={result.words} />
                </div>
              </Section>
            )}
            {result.changed.length > 0 && (
              <Section title={t("results.changes")}>
                <DiffViewer files={result.changed.map((c) => c.path)} diffText={result.diff} protectedPaths={[]} />
                {result.diff_cut && <p className="text-[11px] text-fg-subtle">{t("results.cut")}</p>}
              </Section>
            )}
          </div>
        )}
      </div>
      {result?.undo && (
        <UndoBar
          undo={result.undo}
          disabled={disabled}
          onUndo={(options) => void undo(options)}
          onAskBot={
            onAskBot &&
            ((detail) => onAskBot(t("undo.askBotWords", { title: result.title, detail })))
          }
        />
      )}
    </aside>
  );
}
