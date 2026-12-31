import { useEffect, useState } from "react";
import type { ContextBudgetSnapshot, ContextPart, ContextReport, ContextRowId } from "@/lib/types";
import { fetchChannelContext } from "@/lib/api";
import { formatContextK, formatTokenCount } from "@/lib/models";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import {
  Accordion,
  AccordionContent,
  AccordionItem,
  AccordionTrigger,
} from "@/components/ui/accordion";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Skeleton } from "@/components/ui/skeleton";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

const WARN_AT = 60;
const DANGER_AT = 80;
const RADIUS = 7;
const LENGTH = 2 * Math.PI * RADIUS;
const SHOWN_PARTS = 12;

const ROWS: Record<ContextRowId, { label: TranslationKey; color: string }> = {
  my_words: { label: "context.myWords", color: "bg-context-1" },
  replies: { label: "context.replies", color: "bg-context-2" },
  other_messages: { label: "context.otherMessages", color: "bg-context-3" },
  tomo: { label: "context.tomo", color: "bg-context-4" },
  system_prompt: { label: "context.systemPrompt", color: "bg-context-5" },
  system_tools: { label: "context.systemTools", color: "bg-context-6" },
  skills: { label: "context.skills", color: "bg-context-7" },
  mcp: { label: "context.mcp", color: "bg-context-8" },
  memory_files: { label: "context.memoryFiles", color: "bg-context-9" },
  agents: { label: "context.agents", color: "bg-context-10" },
  engine: { label: "context.engine", color: "bg-fg-subtle" },
  reserved: { label: "context.reserved", color: "bg-border-strong" },
  on_demand: { label: "context.onDemand", color: "bg-transparent" },
};
const ORDER = Object.keys(ROWS) as ContextRowId[];

function tone(percent: number): string {
  if (percent >= DANGER_AT) return "text-status-danger";
  return percent >= WARN_AT ? "text-status-warn" : "text-accent";
}

function percentText(part: number, whole: number): string {
  const value = whole > 0 ? (part / whole) * 100 : 0;
  return value > 0 && value < 0.1 ? "<0.1%" : `${Math.round(value * 10) / 10}%`;
}

/** Shows how full the context of a chat is. Hover for the numbers, click for what fills it. */
export function ContextRing({
  channelId,
  budget,
  token,
  hasToken,
  busy,
  onCompact,
}: {
  channelId: string;
  budget: ContextBudgetSnapshot;
  token: string | null;
  hasToken: boolean;
  /** A turn runs now, so the chat cannot be compacted. */
  busy: boolean;
  onCompact?: (channelId: string) => Promise<void>;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const percent = Math.min(100, budget.usage_ratio * 100);
  const sizes = `${formatTokenCount(budget.estimated_tokens)} / ${formatContextK(budget.context_window)}`;
  const share = percentText(budget.estimated_tokens, budget.context_window);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <Tooltip>
        <TooltipTrigger asChild>
          <PopoverTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              data-testid="context-ring"
              className={cn("h-8 w-8 rounded-full", tone(percent))}
              aria-label={`${t("context.title")} ${share}`}
            >
              <svg viewBox="0 0 18 18" className="h-[18px] w-[18px] -rotate-90" aria-hidden>
                <circle
                  cx="9"
                  cy="9"
                  r={RADIUS}
                  fill="none"
                  strokeWidth="2.5"
                  className="stroke-border-strong"
                />
                <circle
                  cx="9"
                  cy="9"
                  r={RADIUS}
                  fill="none"
                  strokeWidth="2.5"
                  stroke="currentColor"
                  strokeLinecap="round"
                  strokeDasharray={LENGTH}
                  // A little is always visible once there is something.
                  strokeDashoffset={LENGTH * (1 - Math.max(percent, percent > 0 ? 3 : 0) / 100)}
                  className="transition-[stroke-dashoffset] duration-300"
                />
              </svg>
            </Button>
          </PopoverTrigger>
        </TooltipTrigger>
        {!open && (
          <TooltipContent side="top" className="w-52 p-2.5">
            <div className="flex items-baseline justify-between gap-2 tabular-nums">
              <span>{t("context.title")}</span>
              <span className={tone(percent)}>{share}</span>
            </div>
            <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-bg-hover">
              <div
                className={cn("h-full rounded-full bg-current", tone(percent))}
                style={{ width: `${percent}%` }}
              />
            </div>
            <div className="mt-1.5 flex justify-between gap-2 font-normal tabular-nums text-fg-muted">
              <span>{sizes}</span>
              <span>{t("context.clickForMore")}</span>
            </div>
          </TooltipContent>
        )}
      </Tooltip>
      <PopoverContent
        align="end"
        side="top"
        collisionPadding={12}
        className="flex max-h-[min(70vh,var(--radix-popover-content-available-height))] w-80 flex-col overflow-hidden rounded-xl p-0"
      >
        <Details
          channelId={channelId}
          budget={budget}
          token={token}
          footer={
            onCompact && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="w-full"
                disabled={!hasToken || busy || budget.message_count <= 10}
                onClick={() => {
                  setOpen(false);
                  void onCompact(channelId);
                }}
              >
                {t("chat.compactContextBtn")}
              </Button>
            )
          }
        />
      </PopoverContent>
    </Popover>
  );
}

function Details({
  channelId,
  budget,
  token,
  footer,
}: {
  channelId: string;
  budget: ContextBudgetSnapshot;
  token: string | null;
  footer: React.ReactNode;
}) {
  const { t } = useI18n();
  const [report, setReport] = useState<ContextReport | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const stop = new AbortController();
    fetchChannelContext(token, channelId, stop.signal).then(setReport, () => {
      if (!stop.signal.aborted) setFailed(true);
    });
    return () => stop.abort();
  }, [token, channelId]);

  const used = report?.used ?? budget.estimated_tokens;
  const size = report?.window || budget.context_window;
  const percent = size > 0 ? (used / size) * 100 : 0;
  const rows = ORDER.flatMap((id) => report?.rows.find((r) => r.id === id) ?? []);
  const inside = rows.filter((r) => r.id !== "on_demand");
  const reserved = rows.find((r) => r.id === "reserved")?.tokens ?? 0;
  const onDemand = rows.find((r) => r.id === "on_demand");
  const lists: Array<[TranslationKey, ContextPart[]]> = [
    ["context.skills", report?.skills ?? []],
    ["context.mcp", report?.mcp ?? []],
    ["context.memoryFiles", report?.files ?? []],
  ];
  return (
    <>
      <div className="flex shrink-0 flex-col gap-2 p-3.5 pb-2.5">
        <div className="flex items-baseline justify-between gap-2 text-xs">
          <span className="font-medium text-fg">{t("context.title")}</span>
          <span className="tabular-nums text-fg-muted">
            {formatTokenCount(used)} / {formatContextK(size)}{" "}
            <span className={cn("font-semibold", tone(percent))}>{percentText(used, size)}</span>
          </span>
        </div>
        <div className="flex h-2 overflow-hidden rounded-full bg-bg-hover">
          {rows.length === 0 ? (
            <div
              className={cn("h-full bg-current", tone(percent))}
              style={{ width: `${Math.min(100, percent)}%` }}
            />
          ) : (
            inside.map((row) => (
              <div
                key={row.id}
                className={cn("h-full shrink-0", ROWS[row.id].color, row.id === "reserved" && "ml-auto")}
                style={{ width: `${(row.tokens / size) * 100}%` }}
              />
            ))
          )}
        </div>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-3.5 pb-3 thin-scroll">
        {!report && !failed ? (
          <div className="flex flex-col gap-2 py-1" role="status" aria-label={t("context.loading")}>
            {[0, 1, 2, 3, 4].map((n) => (
              <Skeleton key={n} className="h-3.5 w-full" />
            ))}
          </div>
        ) : failed ? (
          <p className="py-1 text-[11px] text-fg-muted">{t("context.failed")}</p>
        ) : (
          <>
            <ul className="flex flex-col gap-1.5 text-[11px]">
              {inside.map((row) => (
                <PartRow
                  key={row.id}
                  name={t(ROWS[row.id].label)}
                  color={ROWS[row.id].color}
                  tokens={row.tokens}
                  share={percentText(row.tokens, size)}
                />
              ))}
              <PartRow
                name={t("context.free")}
                color="bg-bg-hover"
                tokens={Math.max(0, size - used - reserved)}
                share={percentText(Math.max(0, size - used - reserved), size)}
              />
            </ul>
            {onDemand && (
              <p className="mt-2 text-[10px] text-fg-subtle">
                {t("context.onDemandNote", { tokens: formatTokenCount(onDemand.tokens) })}
              </p>
            )}
            <Accordion type="multiple" className="mt-2">
              {lists.map(([label, parts]) =>
                parts.length === 0 ? null : (
                  <AccordionItem key={label} value={label} className="border-border/60">
                    <AccordionTrigger className="py-2 text-[11px] font-medium">
                      {t("context.listTitle", { name: t(label), count: parts.length })}
                    </AccordionTrigger>
                    <AccordionContent className="pb-2">
                      <ul className="flex flex-col gap-1 text-[11px]">
                        {parts.slice(0, SHOWN_PARTS).map((part) => (
                          <PartRow key={part.name} name={part.name} tokens={part.tokens} />
                        ))}
                        {parts.length > SHOWN_PARTS && (
                          <li className="text-fg-subtle">
                            {t("context.moreParts", { count: parts.length - SHOWN_PARTS })}
                          </li>
                        )}
                      </ul>
                    </AccordionContent>
                  </AccordionItem>
                ),
              )}
            </Accordion>
          </>
        )}
        <p className="mt-2 text-[10px] leading-relaxed text-fg-subtle">
          {report && t(report.detailed
            ? "context.sourceDetailed"
            : report.measured
              ? "context.sourceMeasured"
              : "context.sourceEstimated")}
        </p>
      </div>
      {footer && <div className="shrink-0 border-t border-border p-2.5">{footer}</div>}
    </>
  );
}

function PartRow({
  name,
  color,
  tokens,
  share,
}: {
  name: string;
  color?: string;
  tokens: number;
  share?: string;
}) {
  return (
    <li className="flex items-center gap-2">
      {color && <span aria-hidden className={cn("h-2 w-2 shrink-0 rounded-[2px]", color)} />}
      <span className="min-w-0 flex-1 truncate text-fg-muted" title={name}>
        {name}
      </span>
      <span className="shrink-0 tabular-nums text-fg-subtle">{formatTokenCount(tokens)}</span>
      {share && <span className="w-11 shrink-0 text-right tabular-nums text-fg">{share}</span>}
    </li>
  );
}
