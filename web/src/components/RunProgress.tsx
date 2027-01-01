import { useState } from "react";
import { ArrowUUpLeft, CaretDown, CheckCircle, Flag } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { RunProgress as Progress, TaskGoal } from "@/lib/types";
import { DiffViewer } from "@/components/DiffViewer";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Skeleton } from "@/components/ui/skeleton";

export function amount(value: number, unit: string): string {
  const text = value.toLocaleString(undefined, { maximumFractionDigits: Math.abs(value) >= 100 ? 1 : Math.abs(value) >= 10 ? 2 : 3 });
  return unit && unit !== "%" ? `${text} ${unit}` : text + unit;
}

const WIDTH = 240;
const HEIGHT = 44;
const EDGE = 5;

/** The best value after each try, with the tries that did not help next to it. */
function Curve({ progress, className }: { progress: Progress; className?: string }) {
  const { line, target } = progress;
  if (line.length < 2) return null;
  const all = [...line.map(([value]) => value), ...(target === null ? [] : [target])];
  const [low, high] = [Math.min(...all), Math.max(...all)];
  const x = (n: number) => EDGE + (n / (line.length - 1)) * (WIDTH - 2 * EDGE);
  const y = (value: number) => (high === low ? HEIGHT / 2 : EDGE + ((high - value) / (high - low)) * (HEIGHT - 2 * EDGE));
  let best = line[0][0];
  const steps = line.map(([value, kept], n) => {
    const from = y(best);
    if (kept) best = value;
    return n === 0 ? `M${x(0)} ${from}` : `H${x(n)} V${y(best)}`;
  });
  return (
    <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="xMinYMid meet" aria-hidden="true" className={cn("h-11 w-full max-w-[320px] overflow-visible", className)}>
      {target !== null && (
        <line x1={0} x2={WIDTH} y1={y(target)} y2={y(target)} className="stroke-fg-subtle" strokeWidth={1} strokeDasharray="3 4" />
      )}
      <path d={steps.join(" ")} fill="none" className="stroke-status-ok" strokeWidth={1.75} strokeLinejoin="round" strokeLinecap="round" />
      {line.map(([value, kept], n) => (
        <circle
          key={n}
          cx={x(n)}
          cy={y(value)}
          r={kept ? 2.75 : 2.25}
          className={kept ? "fill-status-ok" : "fill-bg-surface stroke-fg-subtle"}
          strokeWidth={kept ? 0 : 1.25}
        />
      ))}
    </svg>
  );
}

/** What a task that keeps improving has reached so far. */
export function RunProgress({ progress, roomy = false }: { progress: Progress; roomy?: boolean }) {
  const { t } = useI18n();
  const { name, unit, first, best, target, lower, tries, kept } = progress;
  const reached = target !== null && (lower ? best <= target : best >= target);
  return (
    <div data-testid="run-progress" className={cn("flex flex-col gap-1.5", roomy ? "text-sm" : "text-[11px]")}>
      <p className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-fg-muted">
        <span className="[overflow-wrap:anywhere]">{name}</span>
        <span className={cn("font-semibold tabular-nums text-fg", roomy ? "text-[15px]" : "text-xs")}>
          {tries === 0 ? amount(first, unit) : `${amount(first, unit)} → ${amount(best, unit)}`}
        </span>
        {target !== null && (
          <span className={cn("inline-flex items-center gap-1", reached && "text-status-ok")}>
            <Flag weight={reached ? "fill" : "regular"} className="h-3 w-3" />
            {t(reached ? "improve.reached" : "improve.target", { value: amount(target, unit) })}
          </span>
        )}
      </p>
      <Curve progress={progress} />
      <p className="text-fg-subtle">{tries === 0 ? t("improve.measured") : t("improve.tries", { tries, kept })}</p>
    </div>
  );
}

function filesOf(diff: string): string[] {
  return [...new Set([...diff.matchAll(/^diff --git a\/.* b\/(.*)$/gm)].map((m) => m[1]))];
}

/** Every try of a task that keeps improving, with what was put back again. */
export function GoalTries({ goal, load }: { goal: TaskGoal; load: (n: number) => Promise<string> }) {
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-2">
      <p className="text-[11px] leading-relaxed text-fg-muted [overflow-wrap:anywhere]">
        {t("improve.how")} <code className="rounded bg-bg-elevated px-1 py-0.5 font-mono text-[10px] text-fg">{goal.command}</code>
      </p>
      <ol className="overflow-hidden rounded-lg border border-border bg-bg-elevated">
        {goal.tries.map((attempt, n) => (
          <TryRow key={n} attempt={attempt} n={n} last={n === goal.tries.length - 1} unit={goal.unit} load={load} />
        ))}
      </ol>
    </div>
  );
}

function TryRow({ attempt, n, last, unit, load }: {
  attempt: TaskGoal["tries"][number];
  n: number;
  last: boolean;
  unit: string;
  load: (n: number) => Promise<string>;
}) {
  const { t } = useI18n();
  const [diff, setDiff] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const back = !attempt.kept;
  const words = n === 0 ? t("improve.start") : attempt.note || t("improve.atEnd");
  const row = (
    <>
      {n === 0 ? (
        <Flag className="mt-px h-3.5 w-3.5 shrink-0 text-fg-subtle" />
      ) : back ? (
        <ArrowUUpLeft aria-label={t("improve.back")} role="img" className="mt-px h-3.5 w-3.5 shrink-0 text-fg-subtle" />
      ) : (
        <CheckCircle aria-label={t("improve.kept")} role="img" weight="fill" className="mt-px h-3.5 w-3.5 shrink-0 text-status-ok" />
      )}
      <span className={cn("min-w-0 flex-1 text-left text-xs leading-relaxed [overflow-wrap:anywhere]", back ? "text-fg-muted" : "text-fg")}>{words}</span>
      <span className={cn("shrink-0 text-xs tabular-nums", back ? "text-fg-subtle" : "font-medium text-fg")}>
        {attempt.value === null ? t("improve.dropped") : amount(attempt.value, unit)}
      </span>
    </>
  );
  const box = "flex min-h-9 w-full items-start gap-2 px-2.5 py-2";
  return (
    <li className={cn(!last && "border-b border-border/60")}>
      {back ? (
        <Collapsible onOpenChange={(open) => open && diff === null && load(n).then(setDiff, () => setFailed(true))}>
          <CollapsibleTrigger asChild>
            <Button variant="ghost" type="button" className={cn("group h-auto justify-start whitespace-normal rounded-none font-normal", box)}>
              {row}
              <CaretDown className="mt-0.5 h-3 w-3 shrink-0 -rotate-90 text-fg-subtle transition-transform duration-150 group-data-[state=open]:rotate-0" />
            </Button>
          </CollapsibleTrigger>
          <CollapsibleContent className="border-t border-border/60">
            {failed ? (
              <p className="px-3 py-3 text-[11px] text-fg-muted">{t("improve.noDiff")}</p>
            ) : diff === null ? (
              <Skeleton className="m-3 h-16" />
            ) : (
              <div className="p-2"><DiffViewer files={filesOf(diff)} diffText={diff} protectedPaths={[]} /></div>
            )}
          </CollapsibleContent>
        </Collapsible>
      ) : (
        <div className={box}>{row}</div>
      )}
    </li>
  );
}
