import { memo, useEffect, useState, type ReactNode } from "react";
import {
  ArrowCounterClockwise,
  ArrowsClockwise,
  Brain,
  CalendarBlank,
  Play,
  CalendarDots,
  CaretDown,
  CheckCircle,
  FileText,
  Info,
  MagnifyingGlass,
  SpinnerGap,
  WarningCircle,
  X,
} from "@phosphor-icons/react";
import type {
  ActionProposalRecord,
  BotProfile,
  ChatMessage,
  ContextBudgetSnapshot,
  ReasoningEffort,
  UserSettings,
} from "@/lib/types";
import { loginCommand } from "@/lib/engines";
import { translateDriver, useI18n, type TranslationKey } from "@/lib/i18n";
import { formatMoment, formatScheduleKind } from "@/lib/humanize";
import {
  EFFORT_LABELS,
  formatModelDisplayLabel,
  formatTokenCount,
  isValidModelIdInput,
  normalizeBotEffort,
  resolveBotModel,
} from "@/lib/models";
import { SafeMarkdown } from "@/components/ai/message";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Progress } from "@/components/ui/progress";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { BotModelPicker, BotReasoningSelect } from "./BotModelPicker";

const TURN_FAILED_LABELS: Record<string, TranslationKey> = {
  rate_limited: "chat.turnRateLimited",
  auth_expired: "chat.turnAuthExpired",
  start_failed: "chat.turnStartFailed",
  stopped: "chat.turnStopped",
};

function EventDivider({ children }: { children: ReactNode }) {
  return (
    <div className="flex w-full items-center gap-3">
      <Separator className="flex-1" />
      <Card className="flex max-w-[85%] flex-wrap items-center justify-center gap-x-2 gap-y-1 rounded-2xl px-3 py-1.5 text-center text-[11px] text-fg-muted">
        {children}
      </Card>
      <Separator className="flex-1" />
    </div>
  );
}

function ExpandableText({ label, text }: { label: string; text: string }) {
  return (
    <Collapsible className="w-full">
      <CollapsibleTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          type="button"
          data-no-press-scale
          className="group h-6 gap-1 px-1.5 text-[11px] font-normal text-fg-muted"
        >
          <CaretDown className="h-3 w-3 transition-transform group-data-[state=open]:rotate-180" />
          {label}
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent>
        <ScrollArea
          className="mt-1 max-h-60 rounded-md border border-border bg-bg-base text-xs text-fg-muted"
          viewportClassName="[&>div]:!block"
        >
          <div className="break-words p-2.5">
            <SafeMarkdown text={text} />
          </div>
        </ScrollArea>
      </CollapsibleContent>
    </Collapsible>
  );
}

/** Persisted feedback card for `/compact`, `/new`, `/clear`, restores, and `/remember`. */
export const SystemEventCard = memo(function SystemEventCard({
  message,
  botById,
  hasToken,
  onRestoreContext,
  onRetry,
}: {
  message: ChatMessage;
  botById: Map<string, BotProfile>;
  hasToken: boolean;
  onRestoreContext?: (channelId: string, messageId: number) => Promise<void>;
  /** Set on the newest failed turn. */
  onRetry?: (channelId: string) => void;
}) {
  const { t } = useI18n();
  const [restoring, setRestoring] = useState(false);
  const event = message.system_event;

  const handleRestore = async () => {
    if (!onRestoreContext || restoring) return;
    setRestoring(true);
    try {
      await onRestoreContext(message.channel_id, message.id);
    } finally {
      setRestoring(false);
    }
  };

  switch (event?.kind) {
    case "compact":
      return (
        <Card
          data-testid={`system-event-${message.id}`}
          className="flex w-full flex-col gap-1.5 rounded-xl px-3 py-2.5"
        >
          <div className="flex flex-wrap items-center gap-2 text-xs text-fg-muted">
            <Badge variant="info" className="font-mono">
              /compact
            </Badge>
            <span>
              {t("chat.compactResult", {
                count: event.compacted_count,
                before: formatTokenCount(event.tokens_before),
                after: formatTokenCount(event.tokens_after),
              })}
            </span>
          </div>
          {event.summary && (
            <ExpandableText
              label={t("chat.compactViewSummary")}
              text={event.summary}
            />
          )}
        </Card>
      );
    case "context_reset":
      return (
        <div data-testid={`system-event-${message.id}`}>
          <EventDivider>
            <Badge variant="neutral" className="font-mono">
              /{event.command}
            </Badge>
            <span>
              {event.command === "new"
                ? t("chat.contextResetNew")
                : t("chat.contextResetClear")}
            </span>
            {!event.restored && onRestoreContext && (
              <Button
                variant="ghost"
                size="sm"
                type="button"
                disabled={!hasToken || restoring}
                onClick={() => void handleRestore()}
                className="h-6 gap-1 px-2 text-[11px]"
              >
                {restoring ? (
                  <SpinnerGap className="h-3 w-3 animate-spin" />
                ) : (
                  <ArrowCounterClockwise className="h-3 w-3" />
                )}
                {t("chat.restoreContext")}
              </Button>
            )}
          </EventDivider>
        </div>
      );
    case "context_restored":
      return (
        <div data-testid={`system-event-${message.id}`}>
          <EventDivider>
            <ArrowCounterClockwise className="h-3 w-3 shrink-0" />
            <span>{t("chat.contextRestored")}</span>
          </EventDivider>
        </div>
      );
    case "remembered":
      return (
        <Card
          data-testid={`system-event-${message.id}`}
          className="flex w-full items-start gap-2 rounded-xl px-3 py-2.5 text-xs"
        >
          <Brain className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-ok" />
          <div className="min-w-0 flex-1">
            <div className="text-fg">
              {t("chat.remembered", {
                bot: botById.get(event.bot_id)?.name ?? event.bot_id,
              })}
            </div>
            <p className="mt-0.5 line-clamp-3 whitespace-pre-wrap break-words text-[11px] text-fg-muted">
              {event.note}
            </p>
          </div>
        </Card>
      );
    case "turn_failed": {
      const reason = TURN_FAILED_LABELS[event.reason] ?? "chat.turnFailed";
      const driver = event.driver ?? "";
      const command = event.reason === "auth_expired" ? loginCommand(driver) : undefined;
      return (
        <Card
          data-testid={`system-event-${message.id}`}
          className="flex w-full flex-col gap-1.5 rounded-xl px-3 py-2.5 text-xs"
        >
          <div className="flex flex-wrap items-center gap-2">
            <WarningCircle className="h-3.5 w-3.5 shrink-0 text-status-warn" weight="fill" />
            <span className="min-w-0 flex-1 text-fg">
              {t(reason, { engine: driver ? translateDriver(t, driver) : t("chat.theEngine") })}
              {command && ` ${t("chat.turnSignIn", { command })}`}
            </span>
            {onRetry && (
              <Button
                variant="outline"
                size="sm"
                type="button"
                disabled={!hasToken}
                onClick={() => onRetry(message.channel_id)}
              >
                <ArrowCounterClockwise className="h-3 w-3" />
                {t("chat.turnRetry")}
              </Button>
            )}
          </div>
          {event.detail && (
            <ExpandableText label={t("chat.turnDetail")} text={event.detail} />
          )}
        </Card>
      );
    }
    case "engine_switched":
      return (
        <div data-testid={`system-event-${message.id}`}>
          <EventDivider>
            <ArrowsClockwise className="h-3 w-3 shrink-0" />
            <span>
              {t(event.exact ? "chat.engineSwitched" : "chat.engineSwitchedGuess", {
                from: translateDriver(t, event.from),
                to: translateDriver(t, event.to),
                time: formatMoment(event.until_ms),
              })}
            </span>
          </EventDivider>
        </div>
      );
    case "plan_started":
      return (
        <div data-testid={`system-event-${message.id}`}>
          <EventDivider>
            <Play className="h-3 w-3 shrink-0" />
            <span>{t("tasks.startedEvent", { name: event.title })}</span>
          </EventDivider>
        </div>
      );
    case "schedule_started":
      return (
        <div data-testid={`system-event-${message.id}`}>
          <EventDivider>
            <CalendarBlank className="h-3 w-3 shrink-0" />
            <span>{t("chat.scheduleStarted", { name: event.name })}</span>
          </EventDivider>
        </div>
      );
    default:
      // An event kind from a newer kernel still carries readable fallback text.
      return <EventDivider>{message.content}</EventDivider>;
  }
});

/** Local answer to `/status`. It is never stored or sent. */
export function ChannelStatusCard({
  bot,
  budget,
  settings,
  onDismiss,
}: {
  bot: BotProfile | null;
  budget: ContextBudgetSnapshot | null;
  settings: UserSettings | null;
  onDismiss: () => void;
}) {
  const { t } = useI18n();
  const driver = bot?.driver ?? settings?.default_driver ?? "";
  const configuredModel = bot
    ? resolveBotModel(bot.driver, bot.model_override, settings)
    : "";
  const model = configuredModel || budget?.model_name || "";
  const effort = bot
    ? normalizeBotEffort(bot.driver, configuredModel, bot.reasoning_effort)
    : "";
  const pct = budget
    ? Math.min(100, Math.round(budget.usage_ratio * 100))
    : 0;

  const rows: Array<[string, string]> = [
    [
      t("chat.statusEngine"),
      driver ? translateDriver(t, driver) : t("common.unknown"),
    ],
    [
      t("settings.botModelOverride"),
      model
        ? formatModelDisplayLabel(driver, model)
        : t("settings.botModelOverridePlaceholder"),
    ],
  ];
  if (bot) {
    rows.push([
      t("settings.botThinkingOverride"),
      effort ? t(EFFORT_LABELS[effort]) : t("settings.apiThinkingInherit"),
    ]);
  }

  return (
    <Card
      data-testid="channel-status-card"
      className="flex w-full flex-col gap-2.5 rounded-xl p-3 text-xs"
    >
      <div className="flex items-center gap-2">
        <Info className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
        <span className="font-semibold text-fg">{t("chat.statusTitle")}</span>
        <Badge variant="neutral" className="text-[10px]">
          {t("chat.statusLocalOnly")}
        </Badge>
        <Button
          variant="ghost"
          size="icon-sm"
          type="button"
          onClick={onDismiss}
          aria-label={t("common.close")}
          className="ml-auto h-6 w-6"
        >
          <X className="h-3.5 w-3.5" />
        </Button>
      </div>
      <div className="grid grid-cols-1 gap-x-4 gap-y-1 sm:grid-cols-2">
        {rows.map(([label, value]) => (
          <div key={label} className="flex min-w-0 justify-between gap-2">
            <span className="shrink-0 text-fg-muted">{label}</span>
            <span className="truncate text-fg">{value}</span>
          </div>
        ))}
      </div>
      <Separator />
      {budget ? (
        <>
            <div className="flex flex-col gap-1.5">
              <div className="flex justify-between gap-2 tabular-nums">
                <span className="text-fg-muted">{t("chat.statusContext")}</span>
                <span className="text-fg">
                  {formatTokenCount(budget.estimated_tokens)} /{" "}
                  {formatTokenCount(budget.context_window)} · {pct}%
                </span>
              </div>
              <Progress value={pct} className="h-1.5" />
            </div>
          <div className="flex flex-wrap gap-x-4 gap-y-1 text-[11px] tabular-nums text-fg-muted">
            <span>
              {t("chat.contextMessages", { count: budget.message_count })}
            </span>
            <span>
              {t("chat.contextCompacted", { count: budget.compacted_count })}
            </span>
            <span>
              {t("chat.contextInTok", {
                count: formatTokenCount(budget.total_input_tokens),
              })}
            </span>
            <span>
              {t("chat.contextOutTok", {
                count: formatTokenCount(budget.total_output_tokens),
              })}
            </span>
          </div>
        </>
      ) : (
        <span className="text-[11px] text-fg-muted">
          {t("chat.statusNoUsage")}
        </span>
      )}
    </Card>
  );
}

/** Asks the user to confirm or dismiss an action that a Bot proposed. */
export function ActionProposalCard({
  proposal,
  botById,
  hasToken,
  onConfirm,
  onDismiss,
}: {
  proposal: ActionProposalRecord;
  botById: Map<string, BotProfile>;
  hasToken: boolean;
  onConfirm: (proposalId: string) => Promise<void>;
  onDismiss: (proposalId: string) => Promise<void>;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState<"confirm" | "dismiss" | null>(null);
  const { kind } = proposal;
  const botName = (id: string) => botById.get(id)?.name ?? id;

  const run = async (action: "confirm" | "dismiss") => {
    if (busy) return;
    setBusy(action);
    try {
      await (action === "confirm" ? onConfirm : onDismiss)(proposal.id);
    } finally {
      setBusy(null);
    }
  };

  let icon: ReactNode;
  let typeLabel: string;
  let title: string;
  let body: string;
  const facts: string[] = [];
  switch (kind.type) {
    case "contract_update":
      icon = <FileText className="h-3 w-3" />;
      typeLabel = t("chat.proposalContract");
      title = kind.title || kind.contract_id;
      body = kind.content;
      facts.push(kind.contract_id);
      break;
    case "request_review":
      icon = <MagnifyingGlass className="h-3 w-3" />;
      typeLabel = t("chat.proposalReview");
      title = t("chat.proposalAttempt", { id: kind.attempt_id });
      body = kind.reason;
      if (kind.reviewer_bot_id) {
        facts.push(
          t("chat.proposalReviewer", { bot: botName(kind.reviewer_bot_id) }),
        );
      }
      break;
    case "create_schedule":
      icon = <CalendarDots className="h-3 w-3" />;
      typeLabel = t("chat.proposalSchedule");
      title = kind.name;
      body = kind.prompt;
      facts.push(formatScheduleKind(t, kind.schedule_kind));
      if (kind.bot_id) {
        facts.push(t("chat.proposalAssignee", { bot: botName(kind.bot_id) }));
      }
      break;
  }

  return (
    <Card
      data-testid={`action-proposal-${proposal.id}`}
      className="flex flex-col gap-2 bg-card p-3"
    >
      <div className="flex flex-wrap items-center gap-1.5">
        <Badge variant="accent" className="text-[10px]">
          {icon}
          {typeLabel}
        </Badge>
        <span className="min-w-0 truncate text-xs font-semibold text-fg">
          {title}
        </span>
        {proposal.creator_bot_id && (
          <span className="text-[11px] text-fg-muted">
            {t("chat.proposalFrom", { bot: botName(proposal.creator_bot_id) })}
          </span>
        )}
      </div>
      {proposal.summary && (
        <p className="line-clamp-4 break-words text-[11px] leading-relaxed text-fg-muted">
          {proposal.summary}
        </p>
      )}
      {facts.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {facts.map((fact) => (
            <Badge
              key={fact}
              variant="neutral"
              className="max-w-full shrink truncate text-[10px]"
            >
              {fact}
            </Badge>
          ))}
        </div>
      )}
      {body && (
        <ExpandableText label={t("chat.proposalViewContent")} text={body} />
      )}
      {proposal.error && (
        <Alert variant="danger" className="py-2">
          <AlertDescription className="mt-0 break-words text-[11px]">
            {t("chat.proposalLastError", { error: proposal.error })}
          </AlertDescription>
        </Alert>
      )}
      <div className="flex items-center justify-end gap-2">
        <Button
          variant="ghost"
          size="sm"
          type="button"
          disabled={!hasToken || busy !== null}
          onClick={() => void run("dismiss")}
        >
          {busy === "dismiss" && (
            <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
          )}
          {t("chat.proposalDismiss")}
        </Button>
        <Button
          variant="default"
          size="sm"
          type="button"
          disabled={!hasToken || busy !== null}
          onClick={() => void run("confirm")}
        >
          {busy === "confirm" ? (
            <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <CheckCircle className="h-3.5 w-3.5" />
          )}
          {t("chat.proposalConfirm")}
        </Button>
      </div>
    </Card>
  );
}

/** Model and thinking depth editor opened by `/model`. */
export function BotModelDialog({
  bot,
  settings,
  open,
  onOpenChange,
  onSave,
}: {
  bot: BotProfile;
  settings: UserSettings | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSave: (
    botId: string,
    model: string,
    effort: "" | ReasoningEffort,
  ) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const [model, setModel] = useState(bot.model_override ?? "");
  const [effort, setEffort] = useState<"" | ReasoningEffort>(
    bot.reasoning_effort ?? "",
  );
  const [saving, setSaving] = useState(false);

  // Reload only on open or Bot change, so a settings refresh keeps unsaved edits.
  useEffect(() => {
    if (!open) return;
    setModel(bot.model_override ?? "");
    setEffort(bot.reasoning_effort ?? "");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, bot.id]);

  const effectiveModel = resolveBotModel(
    bot.driver,
    model,
    settings,
  );

  const handleSave = async () => {
    setSaving(true);
    try {
      const saved = await onSave(
        bot.id,
        model.trim(),
        normalizeBotEffort(bot.driver, effectiveModel, effort),
      );
      if (saved) onOpenChange(false);
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="max-w-sm"
        data-testid="bot-model-dialog"
        tabIndex={-1}
        onOpenAutoFocus={(e) => {
          e.preventDefault();
          (e.currentTarget as HTMLElement | null)?.focus();
        }}
      >
        <DialogHeader>
          <DialogTitle>
            {t("chat.modelDialogTitle", { bot: bot.name })}
          </DialogTitle>
          <DialogDescription>{t("chat.modelDialogDesc")}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-4 py-3">
          <div className="flex flex-col gap-1">
            <span className="text-[11px] font-medium text-fg-muted">
              {t("settings.botModelOverride")}
            </span>
            <BotModelPicker
              driver={bot.driver}
              value={model}
              disabled={saving}
              onChange={setModel}
            />
          </div>
          <BotReasoningSelect
            driver={bot.driver}
            model={effectiveModel}
            value={effort}
            onChange={setEffort}
          />
        </div>
        <DialogFooter>
          <Button
            variant="ghost"
            size="sm"
            type="button"
            disabled={saving}
            onClick={() => onOpenChange(false)}
          >
            {t("common.cancel")}
          </Button>
          <Button
            variant="default"
            size="sm"
            type="button"
            disabled={saving || !isValidModelIdInput(model)}
            onClick={() => void handleSave()}
          >
            {saving && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
            {t("common.save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
