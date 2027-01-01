import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { ArrowLeft, CaretRight, ChatCircleDots, CheckCircle, File, FileText, ImageSquare, SpinnerGap, Warning, XCircle } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { isTauriRuntime } from "@/lib/desktop";
import { humanizeInterruptionReason } from "@/lib/humanize";
import { questionText } from "@/lib/question";
import { formatSize } from "@/lib/results";
import { cn, driverLabel } from "@/lib/utils";
import type { ResultFileKind } from "@/lib/types";
import { SafeMarkdown } from "@/components/ai/message";
import { parseUnifiedDiff } from "@/components/DiffViewer";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Drawer, DrawerContent, DrawerDescription, DrawerTitle } from "@/components/ui/drawer";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { Textarea } from "@/components/ui/textarea";
import { ask, askPhone, decide, fileOf, lookAt, say, type Computer, type PhoneState, type Plan, type Question, type RunLook } from "./link";
import { RunProgress } from "@/components/RunProgress";
import { Face, Fading, RunMark, awayWords, explain, useRunWords } from "./parts";

const WIDE = "h-[52px] w-full rounded-2xl text-base";

/** What is shown in place of the task: one of its files, or its changes. */
export type Inside = { file: number; name: string; kind: ResultFileKind } | { path: string; kind: ResultFileKind } | "diff" | null;

/** One task from the bottom of the page: what it asks, why it stopped, what came out of it. */
export function TaskSheet({ computer, id, inside, chatOpen, onInside, onClose, onChat }: {
  computer: Computer | undefined;
  id: number | undefined;
  inside: Inside;
  /** The chat behind the sheet. */
  chatOpen: string | undefined;
  onInside: (what: Inside) => void;
  onClose: () => void;
  onChat: (channel: string) => void;
}) {
  const { t } = useI18n();
  const plan = computer?.tasks.plans.find((p) => p.id === id);
  // The last task stays in place while the sheet moves away.
  const [shown, setShown] = useState<{ computer: string; id: number } | null>(null);
  useEffect(() => {
    if (computer && id !== undefined) setShown({ computer: computer.id, id });
  }, [computer, id]);
  const open = computer !== undefined && id !== undefined;
  return (
    <Drawer open={open} onOpenChange={(next) => !next && onClose()} repositionInputs={false}>
      <DrawerContent className="phone-bottom" onOpenAutoFocus={(e) => e.preventDefault()}>
        <DrawerDescription className="sr-only">{t("run.open")}</DrawerDescription>
        {computer && plan ? (
          <PlanView computer={computer} plan={plan} onClose={onClose} />
        ) : computer && id !== undefined ? (
          <RunView key={`${computer.id}/${id}`} computer={computer} id={id} inside={inside} chatOpen={chatOpen} onInside={onInside} onClose={onClose} onChat={onChat} />
        ) : (
          shown && <div className="h-40" />
        )}
      </DrawerContent>
    </Drawer>
  );
}

function Head({ computer, botId, title, about }: { computer: Computer; botId: string; title: string; about: string }) {
  const bot = computer.bots.find((b) => b.id === botId);
  return (
    <div className="flex items-start gap-3 px-5 pb-3 pt-1">
      <Face computer={computer.id} bot={bot} size={40} />
      <div className="min-w-0 flex-1">
        <DrawerTitle className="text-lg font-bold leading-snug text-fg">{title}</DrawerTitle>
        <p className="truncate text-sm text-fg-muted">{[bot?.name, about].filter(Boolean).join(" · ")}</p>
      </div>
    </div>
  );
}

function PlanView({ computer, plan, onClose }: { computer: Computer; plan: Plan; onClose: () => void }) {
  const { t, locale } = useI18n();
  const [busy, setBusy] = useState(false);
  const away = awayWords(t, computer, locale);
  const start = async () => {
    setBusy(true);
    try {
      await ask(computer.id, "POST", `/v1/phone/plans/${plan.id}/start`, {});
      onClose();
    } catch (err) {
      toast.error(explain(t, err));
      setBusy(false);
    }
  };
  return (
    <>
      <Head computer={computer} botId={plan.bot_id} title={plan.title} about={plan.project ?? t("phone.planned")} />
      {plan.note && (
        <div className="phone-words min-h-0 overflow-y-auto px-5 pb-4">
          <div className="phone-markdown">
            <SafeMarkdown text={plan.note} />
          </div>
        </div>
      )}
      <Bottom away={away}>
        <Button variant="default" disabled={busy || !!away} onClick={() => void start()} className={WIDE}>
          {busy && <SpinnerGap className="h-5 w-5 animate-spin" />}
          {t("phone.start")}
        </Button>
      </Bottom>
    </>
  );
}

const Bottom = ({ away, children }: { away: string | null; children: ReactNode }) => (
  <div className="flex shrink-0 flex-col gap-2.5 border-t border-border/70 px-5 pb-5 pt-3.5">
    {away && <p className="text-sm text-status-warn">{away}</p>}
    {children}
  </div>
);

/** Asks for the fingerprint, or the code of the phone. Returns whether it was the owner. */
async function isOwner(reason: string, cancel: string): Promise<boolean> {
  const { authenticate } = await import("@tauri-apps/plugin-biometric");
  return authenticate(reason, { allowDeviceCredential: true, title: reason, cancelTitle: cancel, confirmationRequired: false }).then(
    () => true,
    () => false,
  );
}

interface Sure {
  title: string;
  words: string;
  yes: string;
  /** Shown whole. A long one can be scrolled, and the buttons stay in place. */
  command?: string;
  decision: Record<string, unknown>;
}

function RunView({ computer, id, inside, chatOpen, onInside, onClose, onChat }: {
  computer: Computer;
  id: number;
  inside: Inside;
  chatOpen: string | undefined;
  onInside: (what: Inside) => void;
  onClose: () => void;
  onChat: (channel: string) => void;
}) {
  const { t, locale } = useI18n();
  const [look, setLook] = useState<RunLook | null>(null);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  const [sure, setSure] = useState<Sure | null>(null);
  const [engines, setEngines] = useState(false);
  const [chosen, setChosen] = useState<Choice>({ ask: null, option: null, text: null });
  const away = awayWords(t, computer, locale);

  // It is asked again whenever the computer tells that something about the task changed.
  const known = computer.tasks.open.find((r) => r.id === id) ?? Object.values(computer.chats).flatMap((c) => c.runs).find((r) => r.id === id);
  const mark = JSON.stringify(known ?? null);
  const load = useCallback(async () => {
    try {
      setLook(await lookAt(computer.id, id));
      setProblem("");
    } catch (err) {
      setProblem(explain(t, err));
    }
  }, [computer.id, id, t]);
  useEffect(() => void load(), [load, mark, computer.state]);

  const act = async (decision: Record<string, unknown>, owner?: string) => {
    if (owner && isTauriRuntime()) {
      const phone = await askPhone<PhoneState>("state");
      if (phone?.secure === false) {
        // There is nothing that could tell the owner from somebody else, so it is asked once more.
        setSure({ title: owner, words: t("phone.noLock"), yes: t("phone.yes"), command: typeof decision.command === "string" ? decision.command : undefined, decision });
        return;
      }
      if (!(await isOwner(owner, t("common.cancel")))) {
        toast.error(t("phone.notVerified"));
        return;
      }
    }
    setBusy(true);
    try {
      await decide(computer.id, id, decision);
      if (decision.do === "answer") onClose();
    } catch (err) {
      toast.error(explain(t, err));
    } finally {
      setBusy(false);
      void load();
    }
  };

  const run = known ?? look?.run;
  if (!run) {
    return problem ? (
      <p className="px-5 pb-10 pt-6 text-center text-[15px] text-fg-muted">{problem}</p>
    ) : (
      <div className="flex flex-col gap-3 p-5">
        <Skeleton className="h-6 w-2/3" />
        <Skeleton className="h-24 w-full rounded-2xl" />
      </div>
    );
  }
  if (inside && look?.result) {
    return inside === "diff" ? (
      <DiffView computer={computer.id} id={id} onBack={onClose} />
    ) : (
      <FileView computer={computer.id} id={id} what={inside} onBack={onClose} />
    );
  }
  const disabled = busy || !!away;
  const needs = run.status === "needs_you";
  const question = needs ? look?.question : null;
  // What was chosen for an earlier question does not count for the next one.
  const choice: Choice = question && chosen.ask === question.ask_id ? chosen : { ask: null, option: null, text: null };
  const answer = (rest: Record<string, unknown>, owner?: string) => void act({ do: "answer", ask_id: question?.ask_id, ...rest }, owner);
  const own = choice.text?.trim();
  const stopped = needs ? look?.interruption : undefined;
  const result = look?.result;
  // A result that Tomo did not take by itself. The user may take it after having seen it.
  const waits = needs && !question && !stopped && !run.device && ["merge", "untrusted", "review", "checks", "conflict"].includes(run.reason ?? "");
  const fixes = waits && (run.reason === "checks" || run.reason === "conflict") && run.channel_id.startsWith("bot:");
  const fixer = computer.bots.find((b) => b.id === run.bot_id)?.name ?? "Bot";
  const askToFix = async () => {
    setBusy(true);
    try {
      const text = t(run.reason === "checks" ? "phone.fixChecks" : "phone.fixConflict", { title: run.title });
      await say(computer.id, run.channel_id, { text, files: [] }, crypto.randomUUID());
      onChat(run.channel_id);
    } catch (err) {
      toast.error(explain(t, err));
      setBusy(false);
    }
  };
  const canTalk = run.channel_id.startsWith("bot:") && run.channel_id !== chatOpen;
  const stop: Sure = { title: t("phone.stopTitle"), words: t("phone.stopWords"), yes: t("phone.stopTask"), decision: { do: "stop" } };

  return (
    <>
      <Head computer={computer} botId={run.bot_id} title={run.title} about={[run.project, run.device].filter(Boolean).join(" · ")} />
      <Fading className="min-h-0 flex-1" inner="px-5 pb-5">
        {!question && <StatusLine run={run} />}
        {question && (
          <Asked question={question} disabled={disabled} sandboxed={look?.sandboxed ?? true} choice={choice} onChoose={(next) => setChosen({ ...choice, ...next, ask: question.ask_id })} />
        )}
        {stopped && (
          <Note tone="warn" title={humanizeInterruptionReason(t, stopped.reason)}>
            {t(stopped.unclear ? "phone.unclear" : stopped.dirty || result?.changed.length ? "phone.keptChanges" : "phone.noChanges")}
          </Note>
        )}
        {waits && <Note tone="warn" title={t("phone.waitsTitle")}>{t(run.reason === "untrusted" ? "phone.waitsUntrusted" : run.reason === "checks" ? "phone.waitsChecks" : run.reason === "conflict" ? "phone.waitsConflict" : "phone.waitsReview")}</Note>}
        {needs && run.device && <Note tone="warn" title={t("phone.elsewhereTitle")}>{t("phone.elsewhere", { name: run.device })}</Note>}
        {result?.undo?.why && <Note tone="danger" title={t("phone.undoFailed")}>{result.undo.detail || t("phone.undoFailedWhy")}</Note>}
        {run.progress && <div className="pb-4"><RunProgress progress={run.progress} roomy /></div>}
        {result && <Result result={result} onOpen={onInside} />}
      </Fading>
      {(run.status === "working" || needs || result?.undo || canTalk) && (
        <Bottom away={away}>
          {question?.host_command ? (
              <Button
                variant="default"
                disabled={disabled}
                onClick={() => answer({ option: "approve", command: question.host_command }, t("phone.confirmCommand"))}
                className={WIDE}
              >
                {busy && <SpinnerGap className="h-5 w-5 animate-spin" />}
                {t("question.commandApprove")}
              </Button>
          ) : (
            question && (
              <Button
                variant="default"
                disabled={disabled || !(choice.option || own)}
                onClick={() => answer(choice.option ? { option: choice.option } : { text: own })}
                className={WIDE}
              >
                {busy && <SpinnerGap className="h-5 w-5 animate-spin" />}
                {t("question.submit")}
              </Button>
            )
          )}
          {stopped && !engines && (
            <>
              <Button
                variant="default"
                disabled={disabled}
                onClick={() => void act({ do: "resume", interruption_id: stopped.interruption_id, attempt_epoch: stopped.attempt_epoch })}
                className={WIDE}
              >
                {busy && <SpinnerGap className="h-5 w-5 animate-spin" />}
                {t("phone.resume")}
              </Button>
              <div className="flex gap-2.5">
                {!stopped.unclear && (look?.engines?.length ?? 0) > 0 && (
                  <Button variant="secondary" disabled={disabled} onClick={() => setEngines(true)} className="h-12 flex-1 rounded-2xl text-[15px]">
                    {t("phone.otherEngine")}
                  </Button>
                )}
                <Button
                  variant="secondary"
                  disabled={disabled}
                  onClick={() =>
                    setSure({
                      title: t("phone.abandonTitle"),
                      words: t("phone.abandonWords"),
                      yes: t("phone.abandon"),
                      decision: { do: "abandon", interruption_id: stopped.interruption_id, attempt_epoch: stopped.attempt_epoch },
                    })
                  }
                  className="h-12 flex-1 rounded-2xl text-[15px] text-status-danger"
                >
                  {t("phone.abandon")}
                </Button>
              </div>
            </>
          )}
          {stopped && engines && (
            <div className="flex flex-wrap gap-2">
              {look?.engines?.map((driver) => (
                <Button
                  key={driver}
                  variant="secondary"
                  disabled={disabled}
                  onClick={() => {
                    setEngines(false);
                    setSure({
                      title: t("phone.switchTitle", { engine: driverLabel(driver) }),
                      words: t("phone.switchWords"),
                      yes: t("phone.switch"),
                      decision: { do: "switch", driver },
                    });
                  }}
                  className="h-12 rounded-2xl px-4 text-[15px]"
                >
                  {driverLabel(driver)}
                </Button>
              ))}
            </div>
          )}
          {fixes && (
            <Button variant="default" disabled={disabled} onClick={() => void askToFix()} className={WIDE}>
              {busy && <SpinnerGap className="h-5 w-5 animate-spin" />}
              {t("phone.letFix", { name: fixer })}
            </Button>
          )}
          {waits && typeof look?.revision === "number" && (
            <Button variant={fixes ? "secondary" : "default"} disabled={disabled} onClick={() => void act({ do: "merge", revision: look.revision }, t("phone.confirmMerge"))} className={WIDE}>
              {busy && !fixes && <SpinnerGap className="h-5 w-5 animate-spin" />}
              {t(fixes ? "phone.mergeAgain" : "phone.merge")}
            </Button>
          )}
          <div className="flex gap-2.5 empty:hidden">
            {question?.host_command && (
              <Button variant="secondary" disabled={disabled} onClick={() => answer({ option: "deny" })} className="h-12 flex-1 rounded-2xl text-[15px]">
                {t("question.commandDeny")}
              </Button>
            )}
            {canTalk && (
              <Button variant="secondary" onClick={() => onChat(run.channel_id)} className="h-12 flex-1 gap-2 rounded-2xl text-[15px]">
                <ChatCircleDots className="h-5 w-5" />
                {t("phone.talk")}
              </Button>
            )}
            {(run.status === "working" || (needs && !stopped && !question)) && (
              <Button variant="secondary" disabled={disabled} onClick={() => setSure(stop)} className="h-12 flex-1 rounded-2xl text-[15px] text-status-danger">
                {t("phone.stopTask")}
              </Button>
            )}
            {result?.undo && !needs && run.status !== "working" && (
              <Button
                variant="secondary"
                disabled={disabled || result.undo.running}
                onClick={() =>
                  setSure(
                    result.undo?.undone
                      ? { title: t("phone.redoTitle"), words: t("phone.redoWords", { title: run.title }), yes: t("phone.redo"), decision: { do: "redo" } }
                      : { title: t("phone.undoTitle"), words: t("phone.undoWords", { title: run.title }), yes: t("phone.undo"), decision: { do: "undo" } },
                  )
                }
                className="h-12 flex-1 rounded-2xl text-[15px]"
              >
                {result.undo.running && <SpinnerGap className="h-4 w-4 animate-spin" />}
                {t(result.undo.undone ? "phone.redo" : "phone.undo")}
              </Button>
            )}
          </div>
        </Bottom>
      )}
      <AlertDialog open={sure !== null} onOpenChange={(next) => !next && setSure(null)}>
        <AlertDialogContent className="max-w-[calc(100vw-48px)] rounded-3xl">
          <AlertDialogHeader>
            <AlertDialogTitle className="text-lg">{sure?.title}</AlertDialogTitle>
            <AlertDialogDescription className="text-[15px] leading-relaxed">{sure?.words}</AlertDialogDescription>
          </AlertDialogHeader>
          {sure?.command && <WholeCommand command={sure.command} />}
          <AlertDialogFooter className="flex-row gap-2.5">
            <AlertDialogCancel className="h-12 flex-1 rounded-xl text-[15px]">{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction className="h-12 flex-1 rounded-xl text-[15px]" onClick={() => sure && void act(sure.decision)}>
              {sure?.yes}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

function StatusLine({ run }: { run: RunLook["run"] }) {
  const words = useRunWords(run);
  return (
    <p className="flex items-center gap-2 pb-4 text-[15px] text-fg-muted">
      <RunMark run={run} />
      {words}
    </p>
  );
}

function Note({ tone, title, children }: { tone: "warn" | "danger"; title: string; children: ReactNode }) {
  return (
    <div className={cn("mb-4 rounded-2xl p-4", tone === "warn" ? "bg-status-warn-soft" : "bg-status-danger-soft")}>
      <p className="text-base font-semibold text-fg">{title}</p>
      <p className="mt-1 whitespace-pre-wrap text-[15px] leading-relaxed text-fg-muted [overflow-wrap:anywhere]">{children}</p>
    </div>
  );
}

/** A command in a box of its own. */
function WholeCommand({ command }: { command: string }) {
  return (
    <Fading className="max-h-[38vh] rounded-xl bg-bg-elevated">
      <pre className="whitespace-pre-wrap p-3.5 font-mono text-[13px] leading-relaxed text-fg [overflow-wrap:anywhere]">{command}</pre>
    </Fading>
  );
}

/** What the user is about to answer. Choosing and sending are two steps, since a finger easily slips. */
interface Choice {
  ask: number | null;
  option: string | null;
  /** Set when the user writes an answer of their own. */
  text: string | null;
}

/** The question of a Bot. What sends the answer is below it, where it is always in sight. */
function Asked({ question, disabled, sandboxed, choice, onChoose }: {
  question: Question;
  disabled: boolean;
  sandboxed: boolean;
  choice: Choice;
  onChoose: (next: Partial<Choice>) => void;
}) {
  const { t } = useI18n();
  const words = questionText(t, question.question).text;
  const writing = choice.text !== null;
  const tainted = question.tainted && (
    <p className="mb-3 flex items-start gap-2 text-sm leading-relaxed text-status-warn">
      <Warning weight="fill" className="mt-0.5 h-4 w-4 shrink-0" />
      {t("question.taintedHint")}
    </p>
  );
  if (question.host_command) {
    return (
      <>
        <p className="pb-3 text-lg font-semibold leading-snug text-fg">{t("phone.runCommand")}</p>
        {words && <p className="phone-words pb-3 text-[15px] leading-relaxed text-fg-muted [overflow-wrap:anywhere]">{words}</p>}
        {tainted}
        <p className="pb-3 text-sm leading-relaxed text-fg-muted">
          {t("phone.commandHint")}
          {!sandboxed && ` ${t("phone.noSandbox")}`}
        </p>
        <pre className="phone-words whitespace-pre-wrap rounded-2xl bg-bg-elevated p-4 font-mono text-sm leading-relaxed text-fg [overflow-wrap:anywhere]">
          {question.host_command}
        </pre>
      </>
    );
  }
  return (
    <>
      <div className="phone-words pb-4 pt-1 text-[15px] font-medium text-fg">
        <div className="phone-markdown">
          <SafeMarkdown text={words} />
        </div>
      </div>
      {tainted}
      <div className="flex flex-col gap-2.5">
        {question.options.map((option) => {
          const picked = choice.option === option.id;
          return (
            <Button
              key={option.id}
              variant="secondary"
              role="radio"
              aria-checked={picked}
              disabled={disabled}
              onClick={() => onChoose({ option: option.id, text: null })}
              className={cn(
                "h-auto w-full flex-col items-start gap-1 whitespace-normal rounded-2xl bg-bg-base px-4 py-3.5 text-left",
                picked && "border-accent bg-accent-soft ring-1 ring-accent hover:border-accent",
              )}
            >
              <span className="flex w-full items-center gap-2 text-base font-semibold leading-snug text-fg">
                {picked ? (
                  <CheckCircle weight="fill" className="h-5 w-5 shrink-0 text-accent" />
                ) : (
                  <span className="h-5 w-5 shrink-0 rounded-full border-2 border-border-strong" />
                )}
                <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{option.label}</span>
                {question.recommended === option.id && (
                  <span className="shrink-0 rounded-full bg-status-ok-soft px-2 py-0.5 text-xs font-medium text-status-ok">{t("question.recommended")}</span>
                )}
              </span>
              {option.effect && <span className="pl-7 text-sm font-normal leading-relaxed text-fg-muted [overflow-wrap:anywhere]">{option.effect}</span>}
              {option.future_tradeoff && (
                <span className="pl-7 text-sm font-normal leading-relaxed text-fg-muted [overflow-wrap:anywhere]">
                  {t("phone.later")}{option.future_tradeoff}
                </span>
              )}
            </Button>
          );
        })}
        {writing || question.options.length === 0 ? (
          <Textarea
            autoFocus={question.options.length > 0}
            value={choice.text ?? ""}
            onChange={(e) => onChoose({ text: e.target.value, option: null })}
            placeholder={t("question.freeTextPlaceholder")}
            aria-label={t("phone.ownAnswer")}
            className="h-28 resize-none rounded-2xl p-4 text-base"
          />
        ) : (
          <Button
            variant="ghost"
            disabled={disabled}
            onClick={() => onChoose({ option: null, text: "" })}
            className="h-12 rounded-2xl border border-dashed border-border-strong text-[15px]"
          >
            {t("phone.ownAnswer")}
          </Button>
        )}
      </div>
    </>
  );
}

const KIND_ICONS: Partial<Record<ResultFileKind, typeof File>> = { image: ImageSquare, markdown: FileText, text: FileText };
const SHOWN = new Set<ResultFileKind>(["image", "markdown", "text", "table", "html"]);

function Row({ icon, name, hint, onClick }: { icon: ReactNode; name: string; hint?: string; onClick?: () => void }) {
  return (
    <Button
      variant="ghost"
      disabled={!onClick}
      onClick={onClick}
      className="h-auto min-h-12 w-full justify-start gap-3 rounded-none px-4 py-2.5 text-left disabled:opacity-100"
    >
      {icon}
      <span className="min-w-0 flex-1 truncate text-[15px] font-normal text-fg">{name}</span>
      {hint && <span className="shrink-0 text-[13px] font-normal tabular-nums text-fg-muted">{hint}</span>}
      {onClick && <CaretRight className="h-4 w-4 shrink-0 text-fg-subtle" />}
    </Button>
  );
}

function Result({ result, onOpen }: { result: NonNullable<RunLook["result"]>; onOpen: (what: Inside) => void }) {
  const { t } = useI18n();
  const list = "mb-4 divide-y divide-border/60 overflow-hidden rounded-2xl bg-bg-elevated";
  return (
    <>
      {result.words && (
        <div className="phone-words pb-5 text-fg">
          <div className="phone-markdown">
            <SafeMarkdown text={result.words} />
          </div>
        </div>
      )}
      {result.check && (
        <Collapsible className={list}>
          <CollapsibleTrigger asChild>
            <Button variant="ghost" className="h-auto min-h-12 w-full justify-start gap-3 rounded-none px-4 py-2.5 text-left">
              {result.check.ok ? (
                <CheckCircle weight="fill" className="h-5 w-5 shrink-0 text-status-ok" />
              ) : (
                <XCircle weight="fill" className="h-5 w-5 shrink-0 text-status-danger" />
              )}
              <span className="flex-1 text-[15px] font-normal text-fg">{t(result.check.ok ? "phone.checksOk" : "phone.checksFailed")}</span>
              <CaretRight className="h-4 w-4 shrink-0 text-fg-subtle" />
            </Button>
          </CollapsibleTrigger>
          <CollapsibleContent>
            <pre className="phone-words max-h-64 overflow-auto whitespace-pre-wrap px-4 py-3 font-mono text-xs leading-relaxed text-fg-muted [overflow-wrap:anywhere]">
              {`$ ${result.check.command}\n${result.check.output}`}
            </pre>
          </CollapsibleContent>
        </Collapsible>
      )}
      {result.files.length > 0 && (
        <div className={list}>
          {result.files.map((file, n) => {
            const Icon = KIND_ICONS[file.kind] ?? File;
            return (
              <Row
                key={n}
                icon={<Icon className="h-5 w-5 shrink-0 text-fg-muted" />}
                name={file.name}
                hint={formatSize(file.size)}
                onClick={file.here && file.preview && SHOWN.has(file.kind) ? () => onOpen({ file: n, name: file.name, kind: file.kind }) : undefined}
              />
            );
          })}
        </div>
      )}
      {result.changed.length > 0 && (
        <div className={list}>
          <Row
            icon={<FileText className="h-5 w-5 shrink-0 text-fg-muted" />}
            name={t("run.files", { count: result.changed.length })}
            hint={`+${result.added} −${result.removed}`}
            onClick={() => onOpen("diff")}
          />
          {result.changed.filter((c) => c.kind === "image" && c.change !== "deleted").slice(0, 8).map((c) => (
            <Row
              key={c.path}
              icon={<ImageSquare className="h-5 w-5 shrink-0 text-fg-muted" />}
              name={c.path.split("/").at(-1) ?? c.path}
              onClick={() => onOpen({ path: c.path, kind: c.kind })}
            />
          ))}
        </div>
      )}
    </>
  );
}

function InsideHead({ title, onBack }: { title: string; onBack: () => void }) {
  const { t } = useI18n();
  return (
    <div className="flex items-center gap-1 border-b border-border/70 px-2 pb-2">
      <Button variant="ghost" aria-label={t("phone.back")} onClick={onBack} className="h-11 w-11 rounded-full p-0">
        <ArrowLeft className="h-6 w-6 text-fg" />
      </Button>
      <DrawerTitle className="min-w-0 flex-1 truncate text-base font-semibold text-fg">{title}</DrawerTitle>
    </div>
  );
}

function FileView({ computer, id, what, onBack }: {
  computer: string;
  id: number;
  what: Exclude<Inside, "diff" | null>;
  onBack: () => void;
}) {
  const { t } = useI18n();
  const [data, setData] = useState<string | null>(null);
  const [problem, setProblem] = useState("");
  const query = "file" in what ? `file=${what.file}` : `path=${encodeURIComponent(what.path)}`;
  const name = "file" in what ? what.name : (what.path.split("/").at(-1) ?? what.path);
  useEffect(() => {
    let gone = false;
    fileOf(computer, `/v1/phone/runs/${id}/content?${query}`, false).then(
      (d) => !gone && setData(d),
      (err) => !gone && setProblem(explain(t, err)),
    );
    return () => {
      gone = true;
    };
  }, [computer, id, query, t]);
  const text = useMemo(() => {
    if (!data || what.kind === "image") return "";
    const raw = atob(data.slice(data.indexOf(",") + 1));
    return new TextDecoder().decode(Uint8Array.from(raw, (c) => c.charCodeAt(0)));
  }, [data, what.kind]);
  return (
    <>
      <InsideHead title={name} onBack={onBack} />
      <div className="min-h-[50vh] flex-1 overflow-auto p-4">
        {problem && <p className="py-10 text-center text-[15px] text-fg-muted">{problem}</p>}
        {!data && !problem && <SpinnerGap className="mx-auto mt-10 h-6 w-6 animate-spin text-fg-subtle" />}
        {data && what.kind === "image" && <img src={data} alt={name} className="mx-auto max-w-full rounded-xl" />}
        {data && what.kind === "markdown" && (
          <div className="phone-words text-fg">
            <div className="phone-markdown">
              <SafeMarkdown text={text} />
            </div>
          </div>
        )}
        {data && what.kind !== "image" && what.kind !== "markdown" && (
          <pre className="phone-words whitespace-pre-wrap font-mono text-[13px] leading-relaxed text-fg [overflow-wrap:anywhere]">{text}</pre>
        )}
      </div>
    </>
  );
}

const MAX_ROWS = 1500;

function DiffView({ computer, id, onBack }: { computer: string; id: number; onBack: () => void }) {
  const { t } = useI18n();
  const [diff, setDiff] = useState<string | null>(null);
  const [problem, setProblem] = useState("");
  useEffect(() => {
    lookAt(computer, id, true).then((look) => setDiff(look.result?.diff ?? ""), (err) => setProblem(explain(t, err)));
  }, [computer, id, t]);
  const files = useMemo(() => parseUnifiedDiff(diff ?? ""), [diff]);
  let left = MAX_ROWS;
  return (
    <>
      <InsideHead title={t("phone.changes")} onBack={onBack} />
      <div className="min-h-[50vh] flex-1 overflow-y-auto pb-6">
        {problem && <p className="py-10 text-center text-[15px] text-fg-muted">{problem}</p>}
        {diff === null && !problem && <SpinnerGap className="mx-auto mt-10 h-6 w-6 animate-spin text-fg-subtle" />}
        {files.map((file) => {
          const rows = file.rows.filter((row) => row.kind !== "meta").slice(0, Math.max(0, left));
          left -= rows.length;
          return (
            <section key={file.path} className="border-b border-border/70">
              <h3 className="sticky top-0 flex items-baseline gap-2 bg-bg-elevated px-4 py-2 text-[13px] font-medium text-fg">
                <span className="min-w-0 flex-1 truncate">
                  {file.path.split("/").at(-1)}
                  <span className="pl-2 font-normal text-fg-subtle">{file.path.split("/").slice(0, -1).join("/")}</span>
                </span>
                <span className="shrink-0 tabular-nums text-status-ok">+{file.additions}</span>
                <span className="shrink-0 tabular-nums text-status-danger">−{file.deletions}</span>
              </h3>
              <div className="phone-words overflow-x-auto py-1 font-mono text-xs leading-5">
                <div className="w-max min-w-full">
                  {rows.map((row, n) => (
                    <div
                      key={n}
                      className={cn(
                        "whitespace-pre px-4",
                        row.kind === "add" && "bg-[var(--diff-add-bg)] text-[var(--diff-add-fg)]",
                        row.kind === "del" && "bg-[var(--diff-del-bg)] text-[var(--diff-del-fg)]",
                        row.kind === "hunk" && "text-fg-subtle",
                      )}
                    >
                      {row.text || " "}
                    </div>
                  ))}
                </div>
              </div>
            </section>
          );
        })}
        {left <= 0 && <p className="px-4 py-6 text-center text-sm text-fg-muted">{t("phone.longDiff")}</p>}
      </div>
    </>
  );
}
