import { useState } from "react";
import {
  ArrowClockwise,
  CaretDown,
  CaretRight,
  Plugs,
  XCircle,
} from "@phosphor-icons/react";
import type { InterruptionFact } from "@/lib/types";
import { isInterruptionBusy } from "@/lib/busy";
import { useI18n } from "@/lib/i18n";
import {
  MAX_AUTOMATIC_RESUMES,
  formatMoment,
  humanizeInterruptionReason,
} from "@/lib/humanize";
import { cn, driverLabel } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Separator } from "@/components/ui/separator";
import { Tip } from "@/components/ui/tooltip";

interface InterruptionCardProps {
  fact: InterruptionFact;
  /** Whether the user lets TOMO continue interrupted tasks. */
  autoResume: boolean;
  hasToken: boolean;
  busyKeys: ReadonlySet<string>;
  onResume: (fact: InterruptionFact) => void;
  /** Engines that could go on instead. */
  others?: string[];
  onResumeWith?: (fact: InterruptionFact, driver: string) => void;
  onAbandon: (fact: InterruptionFact) => void;
  className?: string;
}

/** Facts of one interrupted attempt, with the two decisions a human can take. */
export function InterruptionCard({
  fact,
  hasToken,
  autoResume,
  busyKeys,
  onResume,
  others = [],
  onResumeWith,
  onAbandon,
  className,
}: InterruptionCardProps) {
  const { t, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const number = new Intl.NumberFormat(locale);
  const unresolved = [...fact.effects.dispatching, ...fact.effects.unknown];
  const blocked = unresolved.length > 0;
  // TOMO retries by itself only for causes that can pass, and only a few times without progress.
  const resumesItself =
    autoResume &&
    !blocked &&
    fact.resume_count < MAX_AUTOMATIC_RESUMES &&
    !["DriverStartFailed", "AuthExpired"].includes(
      fact.observed.normalized_reason,
    );
  const busy = isInterruptionBusy(
    busyKeys,
    fact.interruption_id,
    fact.attempt_id,
  );
  const readonlyTip = hasToken ? undefined : t("common.readonlyTooltip");
  const ids = (list: number[]) =>
    list.length > 0
      ? list.map((id) => `#${id}`).join(", ")
      : t("interruption.none");

  const summary: [string, string][] = [
    [
      t("interruption.automaticResume"),
      resumesItself
        ? t("interruption.resumesAt", {
            time: formatMoment(Math.max(fact.not_before_ms, Date.now())),
          })
        : t("interruption.waitsForYou"),
    ],
  ];
  const details: [string, string][] = [
    [
      t("interruption.resumeCount"),
      t("interruption.resumeCountValue", {
        count: fact.resume_count,
        max: MAX_AUTOMATIC_RESUMES,
      }),
    ],
    [
      t("interruption.budgetLeft"),
      t("interruption.budgetValue", {
        turns: number.format(fact.budget_left.turns),
        tokens: number.format(fact.budget_left.tokens),
      }),
    ],
    [t("interruption.id"), `#${fact.interruption_id}`],
    [
      t("interruption.exitStatus"),
      fact.observed.exit_status?.toString() ?? t("interruption.none"),
    ],
    [
      t("interruption.uncommitted"),
      fact.workspace.dirty ? t("interruption.yes") : t("interruption.no"),
    ],
    [t("interruption.snapshot"), fact.workspace.snapshot_ref],
    [
      t("interruption.session"),
      fact.session_ref?.session_id ?? t("interruption.none"),
    ],
    [t("interruption.effectsCommitted"), ids(fact.effects.committed)],
    [t("interruption.effectsUnresolved"), ids(unresolved)],
  ];

  return (
    <Card
      data-testid="interruption-card"
      className={cn("border-status-warn/40 bg-bg-surface", className)}
    >
      <CardHeader className="flex-wrap px-4 py-3">
        <div className="flex min-w-0 items-center gap-2">
          <Plugs className="h-4 w-4 shrink-0 text-status-warn" />
          <span className="text-xs font-semibold text-fg">
            {t("interruption.title")}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge variant="warn">
            {humanizeInterruptionReason(t, fact.observed.normalized_reason)}
          </Badge>
          {blocked && (
            <Badge variant="danger">{t("interruption.unresolvedBadge")}</Badge>
          )}
        </div>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 p-4 text-xs leading-relaxed text-fg-muted">
        <p>{t("interruption.description")}</p>
        <FactList rows={summary} />
        {blocked && (
          <p className="text-status-danger">{t("interruption.blockedHint")}</p>
        )}
        <Collapsible open={open} onOpenChange={setOpen}>
          <CollapsibleTrigger asChild>
            <Button
              variant="ghost"
              size="sm"
              data-no-press-scale
              className="h-7 gap-1.5 px-2 text-[11px] font-normal text-fg-muted hover:text-fg"
            >
              <CaretRight
                className={cn(
                  "h-3.5 w-3.5 transition-transform",
                  open && "rotate-90",
                )}
              />
              {t("interruption.details")}
            </Button>
          </CollapsibleTrigger>
          <CollapsibleContent className="pt-2">
            <div className="rounded-md border border-border bg-bg-base/60 p-3">
              <FactList rows={details} mono />
            </div>
          </CollapsibleContent>
        </Collapsible>
        <Separator />
        <div className="flex flex-wrap items-center gap-2">
          <Tip
            label={
              readonlyTip ??
              (blocked
                ? t("interruption.blockedHint")
                : t("interruption.resumeTooltip"))
            }
          >
            <span>
              <Button
                variant="success"
                size="sm"
                disabled={!hasToken || busy || blocked}
                onClick={() => onResume(fact)}
              >
                <ArrowClockwise className="h-3.5 w-3.5" />
                {t("interruption.resume")}
              </Button>
            </span>
          </Tip>
          {onResumeWith && others.length > 0 && !blocked && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="outline" size="sm" disabled={!hasToken || busy}>
                  {t("interruption.otherEngine")}
                  <CaretDown className="h-3 w-3" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start">
                {others.map((driver) => (
                  <DropdownMenuItem key={driver} onSelect={() => onResumeWith(fact, driver)}>
                    {driverLabel(driver)}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
          )}
          <Tip label={readonlyTip ?? t("interruption.abandonTooltip")}>
            <span>
              <Button
                variant="danger"
                size="sm"
                disabled={!hasToken || busy}
                onClick={() => onAbandon(fact)}
              >
                <XCircle className="h-3.5 w-3.5" />
                {t("interruption.abandon")}
              </Button>
            </span>
          </Tip>
        </div>
      </CardContent>
    </Card>
  );
}

function FactList({
  rows,
  mono = false,
}: {
  rows: [string, string][];
  mono?: boolean;
}) {
  return (
    <dl className="grid grid-cols-[minmax(0,auto)_minmax(0,1fr)] gap-x-4 gap-y-1">
      {rows.map(([label, value]) => (
        <div key={label} className="contents">
          <dt className="text-fg-subtle">{label}</dt>
          <dd
            className={cn(
              "text-fg [overflow-wrap:anywhere]",
              mono && "font-mono text-[11px]",
            )}
          >
            {value}
          </dd>
        </div>
      ))}
    </dl>
  );
}
