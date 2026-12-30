import {
  ArrowsClockwise,
  CheckCircle,
  GitBranch,
  SpinnerGap,
  WarningCircle,
} from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { BotAvatar } from "@/components/BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";

export type HandoffCardProps =
  | {
      variant: "delivered";
      botName: string;
      botAvatar?: string | null;
      /** Teammate whose last check did not pass; empty when its name is unknown. */
      failedCheckBy?: string | null;
      reviewerName?: string | null;
      /** False when the project had no check that applies to the change. */
      checked: boolean;
      onViewChanges: () => void;
    }
  | {
      variant: "decision";
      botName: string;
      botAvatar?: string | null;
      /** Teammate whose last check did not pass; empty when its name is unknown. */
      failedCheckBy?: string | null;
      reviewerName?: string | null;
      preflightPassed?: boolean;
      hasToken: boolean;
      busy: boolean;
      onApproveDeliver: () => void;
      onSendBack: () => void;
    }
  | {
      variant: "stuck";
      botName: string;
      botAvatar?: string | null;
      /** Teammate whose last check did not pass; empty when its name is unknown. */
      failedCheckBy?: string | null;
      rounds: number;
      blockedBy?: string | null;
      summary?: string | null;
      hasToken: boolean;
      busy: boolean;
      onContinueFix: () => void;
      onSwitchBot: () => void;
      onInspect: () => void;
    }
  | {
      variant: "sync";
      count: number;
      hasToken: boolean;
      busy: boolean;
      onSync: () => void;
    }
  | {
      variant: "checking";
      botName: string;
      botAvatar?: string | null;
      stage: "preflight" | "review";
    };

/** Tells the user that a teammate did not pass the result and nobody checked it again. */
export function FailedCheckHint({ by }: { by?: string | null }) {
  const { t } = useI18n();
  if (by == null) return null;
  return (
    <p className="mt-1 flex items-start gap-1.5 text-[11px] text-fg-muted">
      <WarningCircle className="mt-px h-3.5 w-3.5 shrink-0 text-status-warn" weight="fill" />
      <span>{t("handoff.failedCheck", { checker: by || t("common.unknown") })}</span>
    </p>
  );
}

/**
 * Human-team delivery card (#12 reported composite: Card + Badge + Button + Avatar).
 * Keeps branches, OIDs, diffs, and raw test output in the right sidebar.
 */
export function HandoffCard(props: HandoffCardProps) {
  const { t } = useI18n();

  if (props.variant === "checking") {
    const label =
      props.stage === "review"
        ? t("handoff.checkingReview", { bot: props.botName })
        : t("handoff.checkingPreflight", { bot: props.botName });
    return (
      <div className="flex items-center gap-2 px-1 py-1 text-xs text-fg-muted">
        <SpinnerGap className="h-3.5 w-3.5 animate-spin text-accent" />
        <span>{label}</span>
      </div>
    );
  }

  if (props.variant === "delivered") {
    const message = props.reviewerName
      ? t("handoff.deliveredWithReview", {
          bot: props.botName,
          reviewer: props.reviewerName,
        })
      : props.checked
        ? t("handoff.deliveredNoReview", { bot: props.botName })
        : t("handoff.deliveredUnchecked", { bot: props.botName });
    return (
      <Card className="border-status-ok/25 bg-bg-surface/80 p-3">
        <CardContent className="flex flex-wrap items-center justify-between gap-2 p-0">
          <div className="flex min-w-0 items-center gap-2.5">
            <BotAvatar avatar={props.botAvatar ?? "avatar-arch"} size={24} label={props.botName} />
            <div className="min-w-0">
              <div className="flex items-center gap-1.5">
                <CheckCircle className="h-3.5 w-3.5 shrink-0 text-status-ok" weight="fill" />
                <span className="text-xs font-medium text-fg">{message}</span>
              </div>
              <FailedCheckHint by={props.failedCheckBy} />
            </div>
          </div>
          <Button variant="outline" size="sm" onClick={props.onViewChanges}>
            {t("handoff.viewChanges")}
          </Button>
        </CardContent>
      </Card>
    );
  }

  if (props.variant === "decision") {
    const message =
      props.preflightPassed && props.reviewerName
        ? t("handoff.decisionWithReview", {
            bot: props.botName,
            reviewer: props.reviewerName,
          })
        : props.preflightPassed
          ? t("handoff.decisionNoReview", { bot: props.botName })
          : t("handoff.decisionUnchecked", { bot: props.botName });
    return (
      <Card className="border-accent/30 bg-bg-surface/90 p-3">
        <CardContent className="flex flex-col gap-2.5 p-0">
          <div className="flex items-center gap-2.5">
            <BotAvatar avatar={props.botAvatar ?? "avatar-arch"} size={24} label={props.botName} />
            <div className="min-w-0">
              <span className="text-xs font-medium text-fg">{message}</span>
              <FailedCheckHint by={props.failedCheckBy} />
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="success"
              size="sm"
              disabled={!props.hasToken || props.busy}
              onClick={props.onApproveDeliver}
            >
              <CheckCircle className="h-3.5 w-3.5" />
              {t("handoff.approveDeliver")}
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={!props.hasToken || props.busy}
              onClick={props.onSendBack}
            >
              {t("handoff.sendBack")}
            </Button>
          </div>
        </CardContent>
      </Card>
    );
  }

  if (props.variant === "stuck") {
    return (
      <Card className="border-status-warn/35 bg-bg-surface/90 p-3">
        <CardContent className="flex flex-col gap-2.5 p-0">
          <div className="flex items-start gap-2.5">
            <BotAvatar avatar={props.botAvatar ?? "avatar-arch"} size={24} label={props.botName} />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-1.5">
                <WarningCircle className="h-3.5 w-3.5 shrink-0 text-status-warn" weight="fill" />
                <span className="text-xs font-medium text-fg">
                  {props.blockedBy === "conflict"
                    ? t("handoff.stuckConflict", { bot: props.botName })
                    : props.blockedBy === "merge"
                      ? t("handoff.stuckMerge", { bot: props.botName })
                      : props.blockedBy === "untrusted"
                        ? t("handoff.stuckUntrusted", { bot: props.botName })
                        : props.rounds > 0
                          ? t("handoff.stuckTitle", {
                              bot: props.botName,
                              rounds: props.rounds,
                            })
                          : t("handoff.stuckChecks", { bot: props.botName })}
                </span>
              </div>
              {props.blockedBy === "untrusted" && (
                <FailedCheckHint by={props.failedCheckBy} />
              )}
              {props.summary && (
                <p className="mt-1 line-clamp-2 text-[11px] text-fg-muted">
                  {props.summary}
                </p>
              )}
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {props.blockedBy !== "untrusted" && (
              <>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={!props.hasToken || props.busy}
                  onClick={props.onContinueFix}
                >
                  <ArrowsClockwise className="h-3.5 w-3.5" />
                  {t("handoff.continueFix", { bot: props.botName })}
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={!props.hasToken || props.busy}
                  onClick={props.onSwitchBot}
                >
                  {t("handoff.switchBot")}
                </Button>
              </>
            )}
            <Button variant="ghost" size="sm" onClick={props.onInspect}>
              {t("handoff.inspect")}
            </Button>
          </div>
        </CardContent>
      </Card>
    );
  }

  return (
    <Card className="border-accent/25 bg-bg-surface/80 p-3">
      <CardContent className="flex flex-wrap items-center justify-between gap-2 p-0">
        <div className="flex items-center gap-2">
          <GitBranch className="h-4 w-4 shrink-0 text-accent" />
          <span className="text-xs font-medium text-fg">
            {t("handoff.syncTitle", { count: props.count })}
          </span>
          <Badge variant="neutral">{props.count}</Badge>
        </div>
        <Button
          variant="success"
          size="sm"
          disabled={!props.hasToken || props.busy}
          onClick={props.onSync}
        >
          {props.busy ? (
            <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <GitBranch className="h-3.5 w-3.5" />
          )}
          {t("handoff.syncNow")}
        </Button>
      </CardContent>
    </Card>
  );
}
