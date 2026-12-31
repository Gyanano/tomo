import { isWindows } from "@/lib/desktop";
import { Gauge } from "@phosphor-icons/react";
import { useI18n, translateState } from "@/lib/i18n";
import { formatElapsed, stateTone } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Progress } from "@/components/ui/progress";

interface ContextMeterProps {
  turnsUsed: number;
  elapsedMs: number;
  changedFilesCount: number;
  sessionId: string | null;
  sandboxTier: string;
  verifyOutcome: string;
  maxTurnsHint?: number;
}

export function Context({
  children,
}: {
  children: React.ReactNode;
}) {
  return <Popover>{children}</Popover>;
}

export function ContextTrigger({
  turnsUsed,
  changedFilesCount,
}: {
  turnsUsed: number;
  changedFilesCount: number;
}) {
  const { t } = useI18n();
  return (
    <PopoverTrigger asChild>
      <button
        type="button"
        className="press-scale inline-flex h-7 items-center gap-1.5 rounded-md border border-border bg-bg-elevated px-2 text-[11px] font-mono text-fg-muted hover:border-border-strong hover:text-fg"
        aria-label={t("ai.contextTitle")}
      >
        <Gauge className="h-3.5 w-3.5 shrink-0 text-accent" />
        <span>{turnsUsed}t</span>
        <span className="text-fg-subtle">/</span>
        <span>{changedFilesCount}f</span>
      </button>
    </PopoverTrigger>
  );
}

export function ContextContent({
  turnsUsed,
  elapsedMs,
  changedFilesCount,
  sessionId,
  sandboxTier,
  verifyOutcome,
  maxTurnsHint = 10,
}: ContextMeterProps) {
  const { t } = useI18n();
  const pct = Math.min(100, Math.round((turnsUsed / Math.max(1, maxTurnsHint)) * 100));

  return (
    <PopoverContent align="end" className="w-64 p-3">
      <div className="mb-2 flex items-center justify-between gap-2">
        <span className="text-[11px] font-semibold text-fg">
          {t("ai.contextTitle")}
        </span>
        <Badge variant={stateTone(verifyOutcome)}>
          {translateState(t, verifyOutcome || "None")}
        </Badge>
      </div>

      <div className="mb-2.5 flex flex-col gap-1">
        <div className="flex items-center justify-between font-mono text-[10px] text-fg-muted">
          <span>{t("inspector.turns")}</span>
          <span>
            {turnsUsed} / {maxTurnsHint}
          </span>
        </div>
        <Progress value={pct} />
      </div>

      <div className="divide-y divide-border rounded-md border border-border bg-bg-base text-[11px]">
        <div className="flex items-center justify-between px-2.5 py-1.5">
          <span className="text-fg-muted">{t("inspector.elapsed")}</span>
          <span className="font-mono text-fg">{formatElapsed(elapsedMs)}</span>
        </div>
        <div className="flex items-center justify-between px-2.5 py-1.5">
          <span className="text-fg-muted">{t("ai.changedFiles")}</span>
          <span className="font-mono text-fg">{changedFilesCount}</span>
        </div>
        <div className="flex items-center justify-between px-2.5 py-1.5">
          <span className="text-fg-muted">{t("inspector.sandbox")}</span>
          <span className="font-mono text-fg">{isWindows ? t("settings.sandboxNone") : sandboxTier}</span>
        </div>
        <div className="flex items-center justify-between gap-2 px-2.5 py-1.5">
          <span className="shrink-0 text-fg-muted">{t("inspector.sessionRef")}</span>
          <span className="truncate font-mono text-[10px] text-fg">
            {sessionId ? sessionId.slice(0, 12) : t("common.none")}
          </span>
        </div>
      </div>
    </PopoverContent>
  );
}
