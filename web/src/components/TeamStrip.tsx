import {
  CheckCircle,
  SpinnerGap,
  WarningCircle,
  XCircle,
} from "@phosphor-icons/react";
import type { UserSettings, ViewsSnapshot } from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { resolveBotForAttempt } from "@/lib/bots";
import { getAttemptMeta, getAttemptState } from "@/lib/selectors";
import { BotAvatar } from "@/components/BotAvatar";
import { Button } from "@/components/ui/button";

function StatusIcon({ state }: { state: string }) {
  const s = state.toLowerCase();
  if (s === "returned" || s === "integrated") {
    return (
      <CheckCircle className="h-3.5 w-3.5 text-status-ok" weight="fill" />
    );
  }
  if (s === "cancelled" || s === "failed") {
    return <XCircle className="h-3.5 w-3.5 text-fg-subtle" weight="fill" />;
  }
  if (s === "waitinghuman" || s === "cooldown") {
    return (
      <WarningCircle className="h-3.5 w-3.5 text-status-warn" weight="fill" />
    );
  }
  return <SpinnerGap className="h-3.5 w-3.5 animate-spin text-accent" />;
}

/** Members of one task: the lead and everyone it assigned, each with a live state. */
export function TeamStrip({
  views,
  settings,
  attemptIds,
  selectedId = null,
  onSelect,
  className,
}: {
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  attemptIds: number[];
  selectedId?: number | null;
  onSelect: (attemptId: number) => void;
  className?: string;
}) {
  const { t } = useI18n();
  return (
    <div
      data-testid="team-strip"
      className={cn("flex flex-col gap-0.5", className)}
    >
      {attemptIds.map((id) => {
        const bot = resolveBotForAttempt(views, settings, id);
        const isLead = !getAttemptMeta(views, id)?.parent_attempt_id;
        return (
          <Button
            key={id}
            variant="ghost"
            size="sm"
            aria-pressed={selectedId === id}
            onClick={(e) => {
              e.stopPropagation();
              onSelect(id);
            }}
            className={cn(
              "h-7 w-full justify-start gap-2 px-2 text-[11px] font-normal text-fg-muted hover:text-fg",
              selectedId === id && "bg-bg-hover text-fg",
            )}
          >
            <BotAvatar avatar={bot.avatar} size={16} />
            <span className="shrink-0 font-medium text-fg">{bot.name}</span>
            <span className="min-w-0 flex-1 truncate text-left">
              {isLead ? t("team.lead") : getAttemptMeta(views, id)?.title}
            </span>
            <StatusIcon state={getAttemptState(views, id)} />
          </Button>
        );
      })}
    </div>
  );
}
