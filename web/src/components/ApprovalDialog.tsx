import { useCallback, useEffect, useRef, useState } from "react";
import {
  CaretRight,
  CheckCircle,
  Fingerprint,
  Repeat,
  ShieldWarning,
  SpinnerGap,
  Timer,
  XCircle,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import type { ApprovalCardData, ApprovalTier } from "@/lib/types";
import { getApprovalCard, sendCommand } from "@/lib/api";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import {
  humanizeActionClass,
  humanizeAuthorizationError,
  humanizeRisk,
} from "@/lib/humanize";
import { cn } from "@/lib/utils";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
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
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";

const HOUR_MS = 60 * 60 * 1000;

const DONE_TEXT: Record<ApprovalTier, TranslationKey> = {
  Once: "toast.approved",
  Session: "approval.toastSession",
  Always: "approval.toastAlways",
};

export interface ApprovalTarget {
  attemptId: number;
  requestId: number;
}

interface ApprovalDialogProps {
  target: ApprovalTarget | null;
  token: string | null;
  repoPath?: string | null;
  botName: (botId: string) => string;
  onClose: () => void;
  onDecided: () => Promise<void> | void;
  onReject: (target: ApprovalTarget) => void;
}

/** The authorization card: what the kernel stored about one request, and the tiers it offers. */
export function ApprovalDialog({
  target,
  token,
  repoPath,
  botName,
  onClose,
  onDecided,
  onReject,
}: ApprovalDialogProps) {
  const { t } = useI18n();
  const [card, setCard] = useState<ApprovalCardData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<ApprovalTier | null>(null);
  const onceRef = useRef<HTMLButtonElement>(null);
  const attemptId = target?.attemptId;
  const requestId = target?.requestId;

  const load = useCallback(
    async (signal?: AbortSignal) => {
      if (attemptId === undefined) return;
      try {
        const next = await getApprovalCard(token, attemptId, repoPath, signal);
        if (signal?.aborted) return;
        if (next.request_id !== requestId) {
          setCard(null);
          setError(t("approval.errorStale"));
          return;
        }
        setCard(next);
      } catch (err) {
        if (signal?.aborted) return;
        setCard(null);
        setError(humanizeAuthorizationError(t, err));
      }
    },
    [attemptId, requestId, token, repoPath, t],
  );

  useEffect(() => {
    const controller = new AbortController();
    setCard(null);
    setError(null);
    void load(controller.signal);
    return () => controller.abort();
  }, [load]);

  // The narrowest choice has the focus, so that Enter never grants more than this request.
  useEffect(() => {
    if (card) onceRef.current?.focus();
  }, [card]);

  const decide = async (tier: ApprovalTier) => {
    if (!card) return;
    setPending(tier);
    setError(null);
    try {
      await sendCommand(
        token,
        {
          kind: "Approve",
          attempt_id: card.attempt_id,
          request_id: card.request_id,
          manifest_digest: card.manifest_digest,
          scope_digest: card.scope_digest,
          tier,
        },
        repoPath,
      );
      toast.success(t(DONE_TEXT[tier]));
      onClose();
      await onDecided();
    } catch (err) {
      setError(humanizeAuthorizationError(t, err));
      // Show what the kernel would accept now.
      await load();
    } finally {
      setPending(null);
    }
  };

  const busy = pending !== null;
  return (
    <Dialog
      open={target !== null}
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <DialogContent
        className="flex max-h-[calc(100vh-2rem)] max-w-[560px] flex-col overflow-hidden"
        onOpenAutoFocus={(e) => e.preventDefault()}
      >
        <DialogHeader>
          <DialogTitle>{t("approval.title")}</DialogTitle>
          <DialogDescription>{t("approval.description")}</DialogDescription>
        </DialogHeader>
        <ScrollArea className="min-h-0 flex-1">
          <div className="flex flex-col gap-3 p-4">
            {error && (
              <Alert variant="danger">
                <XCircle className="h-4 w-4 shrink-0" />
                <AlertDescription className="mt-0">{error}</AlertDescription>
              </Alert>
            )}
            {!card && !error && <Skeleton className="h-40 w-full" />}
            {card && (
              <>
                <RequestFacts card={card} botName={botName(card.bot_id)} />
                {card.bot_note && (
                  <Card className="border-dashed">
                    <CardHeader className="px-4 py-2.5">
                      <span className="text-[11px] font-medium text-fg-muted">
                        {t("approval.botNote")}
                      </span>
                    </CardHeader>
                    <CardContent className="max-h-40 overflow-y-auto whitespace-pre-wrap px-4 py-3 text-xs text-fg-muted [overflow-wrap:anywhere] thin-scroll">
                      {card.bot_note}
                    </CardContent>
                  </Card>
                )}
                <TierChoices
                  card={card}
                  botName={botName(card.bot_id)}
                  pending={pending}
                  onceRef={onceRef}
                  onDecide={(tier) => void decide(tier)}
                />
              </>
            )}
          </div>
        </ScrollArea>
        <DialogFooter>
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="danger"
            disabled={busy || !target}
            onClick={() => target && onReject(target)}
          >
            {t("inbox.sendBack")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function RequestFacts({
  card,
  botName,
}: {
  card: ApprovalCardData;
  botName: string;
}) {
  const { t } = useI18n();
  const [detailsOpen, setDetailsOpen] = useState(false);
  const { action, predicate } = card;
  const summaryRows: [string, string][] = [
    [t("approval.bot"), botName],
    [t("approval.target"), action.target_resource],
  ].filter((row): row is [string, string] => row[1].length > 0);
  const techRows: [string, string][] = [
    [t("approval.program"), action.exe_path],
    [t("approval.command"), action.argv.map(quoteArg).join(" ")],
    [t("approval.cwd"), action.cwd_rel],
    [t("approval.paths"), action.affected_paths.join("\n")],
    [
      t("rules.title"),
      predicate
        ? [
            predicate.argv_prefix.map(quoteArg).join(" "),
            predicate.target_pattern ?? "",
            predicate.path_scope.join(", "),
          ]
            .filter(Boolean)
            .join(" · ")
        : "",
    ],
  ].filter((row): row is [string, string] => row[1].length > 0);
  const risky = card.risk === "High" || card.risk === "Critical";
  return (
    <Card data-testid="approval-facts">
      <CardHeader className="flex-wrap px-4 py-3">
        <span className="text-xs font-semibold text-fg">
          {humanizeActionClass(t, action.action_class)}
        </span>
        <Badge variant={risky ? "danger" : "neutral"}>
          {humanizeRisk(t, card.risk)}
        </Badge>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 p-4">
        {card.execution_trust === "UntrustedExternal" && (
          <Alert variant="warn">
            <ShieldWarning className="h-4 w-4 shrink-0" />
            <AlertTitle className="leading-4">{t("approval.tainted")}</AlertTitle>
          </Alert>
        )}
        <dl className="grid grid-cols-[minmax(0,auto)_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-xs">
          {summaryRows.map(([label, value]) => (
            <div key={label} className="contents">
              <dt className="text-fg-subtle">{label}</dt>
              <dd className="whitespace-pre-wrap font-mono text-[11px] text-fg [overflow-wrap:anywhere]">
                {value}
              </dd>
            </div>
          ))}
        </dl>
        {techRows.length > 0 && (
          <Collapsible open={detailsOpen} onOpenChange={setDetailsOpen}>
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
                    detailsOpen && "rotate-90",
                  )}
                />
                {t("thread.technicalDetails")}
              </Button>
            </CollapsibleTrigger>
            <CollapsibleContent className="pt-2">
              <dl className="grid grid-cols-[minmax(0,auto)_minmax(0,1fr)] gap-x-4 gap-y-1.5 rounded-md border border-border bg-bg-base/60 p-3 text-xs">
                {techRows.map(([label, value]) => (
                  <div key={label} className="contents">
                    <dt className="text-fg-subtle">{label}</dt>
                    <dd className="whitespace-pre-wrap font-mono text-[11px] text-fg [overflow-wrap:anywhere]">
                      {value}
                    </dd>
                  </div>
                ))}
              </dl>
            </CollapsibleContent>
          </Collapsible>
        )}
      </CardContent>
    </Card>
  );
}

/** Makes the borders between arguments visible. */
function quoteArg(arg: string): string {
  return /^[\w@%+=:,./-]+$/.test(arg) ? arg : JSON.stringify(arg);
}

function TierChoices({
  card,
  botName,
  pending,
  onceRef,
  onDecide,
}: {
  card: ApprovalCardData;
  botName: string;
  pending: ApprovalTier | null;
  onceRef: React.RefObject<HTMLButtonElement | null>;
  onDecide: (tier: ApprovalTier) => void;
}) {
  const { t } = useI18n();
  const entries = card.predicate?.entry_closure.map((e) => e.path) ?? [];
  const noPresence = card.always_needs_presence && !card.presence_available;
  const tiers: Record<
    ApprovalTier,
    { icon: typeof CheckCircle; label: string; scope: string; hint?: string }
  > = {
    Once: {
      icon: CheckCircle,
      label: t("approval.once"),
      scope: t("approval.onceScope"),
    },
    Session: {
      icon: Timer,
      label: t("approval.session"),
      scope: t("approval.sessionScope", {
        uses: card.session.max_uses,
        hours: Math.round(card.session.lifetime_ms / HOUR_MS),
      }),
    },
    Always: {
      icon: Repeat,
      label: t("approval.always"),
      scope:
        entries.length > 0
          ? t("approval.alwaysScopeFiles", {
              bot: botName,
              files: entries.join(", "),
            })
          : t("approval.alwaysScope", { bot: botName }),
      hint: card.always_needs_presence
        ? noPresence
          ? t("approval.presenceUnavailable")
          : t("approval.presenceHint")
        : undefined,
    },
  };
  return (
    <div className="flex flex-col gap-2" data-testid="approval-tiers">
      {card.offered_tiers.map((tier) => {
        const { icon: Icon, label, scope, hint } = tiers[tier];
        const waiting = pending === tier;
        return (
          <Card key={tier}>
            <CardContent className="flex flex-col gap-2.5 p-3.5 min-[520px]:flex-row min-[520px]:items-center">
              <div className="min-w-0 flex-1 text-xs leading-relaxed">
                <p className="text-fg-muted [overflow-wrap:anywhere]">{scope}</p>
                {hint && (
                  <p className="mt-1 flex items-center gap-1 text-[11px] text-fg-subtle">
                    <Fingerprint className="h-3.5 w-3.5 shrink-0" />
                    {waiting && !noPresence ? t("approval.presenceWaiting") : hint}
                  </p>
                )}
              </div>
              <Button
                ref={tier === "Once" ? onceRef : undefined}
                data-testid={`approve-${tier.toLowerCase()}`}
                variant={tier === "Once" ? "success" : "outline"}
                disabled={pending !== null || (tier === "Always" && noPresence)}
                onClick={() => onDecide(tier)}
              >
                {waiting ? (
                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Icon className="h-3.5 w-3.5" />
                )}
                {label}
              </Button>
            </CardContent>
          </Card>
        );
      })}
    </div>
  );
}
