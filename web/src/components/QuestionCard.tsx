import { useCallback, useEffect, useState } from "react";
import {
  CheckCircle,
  ChatCircleText,
  Info,
  ShieldWarning,
  SpinnerGap,
  XCircle,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import type { AnswerChoice, QuestionCardData } from "@/lib/types";
import { getQuestionCard, sendCommand } from "@/lib/api";
import { SafeMarkdown } from "@/components/ai/message";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import { Skeleton } from "@/components/ui/skeleton";
import { Textarea } from "@/components/ui/textarea";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";

export interface QuestionCardProps {
  attemptId: number;
  token?: string | null;
  repoPath?: string | null;
  hasToken: boolean;
  onAnswered?: () => void | Promise<void>;
  className?: string;
}

/** Start of each kernel notice (`default_question` in `turn_ops.rs`) and its text for the user. */
const SYSTEM_NOTICES: [string, TranslationKey][] = [
  ["The turn ended without declaring an outcome", "question.downgradeUndeclared"],
  ["The declared turn outcome was invalid", "question.downgradeMalformed"],
  ["Changes touched a protected path", "question.downgradeProtected"],
  ["This attempt read untrusted external content", "question.downgradeTainted"],
  ["Budget is exhausted", "question.downgradeBudget"],
  ["An external effect has an unknown outcome", "question.downgradeEffect"],
  ["Multiple candidate attempts exist", "question.downgradeCandidates"],
  ["The declared turn outcome did not satisfy", "question.downgradeGuard"],
];

function isStaleError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err);
  return /\b(404|409)\b|stale|not\s+found|no\s+longer\s+open|already\s+answered/i.test(
    msg,
  );
}

/** Clarification question card from a Bot. Answering never grants permissions. */
export function QuestionCard({
  attemptId,
  token = null,
  repoPath = null,
  hasToken,
  onAnswered,
  className,
}: QuestionCardProps) {
  const { t } = useI18n();
  const [card, setCard] = useState<QuestionCardData | null>(null);
  const [loading, setLoading] = useState(true);
  const [stale, setStale] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selectedOption, setSelectedOption] = useState("");
  const [freeText, setFreeText] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [answered, setAnswered] = useState(false);

  const load = useCallback(
    async (signal?: AbortSignal) => {
      setLoading(true);
      setError(null);
      setStale(false);
      try {
        const next = await getQuestionCard(token, attemptId, repoPath, signal);
        if (signal?.aborted) return;
        setCard(next);
        setAnswered(Boolean(next.answered));
      } catch (err) {
        if (signal?.aborted) return;
        setCard(null);
        if (isStaleError(err)) {
          setStale(true);
        } else {
          setError(err instanceof Error ? err.message : t("question.failed"));
        }
      } finally {
        if (!signal?.aborted) setLoading(false);
      }
    },
    [attemptId, token, repoPath, t],
  );

  useEffect(() => {
    const controller = new AbortController();
    setSelectedOption("");
    setFreeText("");
    setAnswered(false);
    void load(controller.signal);
    return () => controller.abort();
  }, [load]);

  const isTainted =
    Boolean(card?.tainted) || card?.execution_trust === "UntrustedExternal";
  const trimmedFreeText = freeText.trim();
  const canSubmit =
    Boolean(card) &&
    hasToken &&
    !submitting &&
    !answered &&
    !stale &&
    (selectedOption.length > 0 || trimmedFreeText.length > 0);
  const readonlyTip = hasToken ? undefined : t("common.readonlyTooltip");

  const submitChoice = async (choice: AnswerChoice) => {
    if (!card || !hasToken || submitting || answered || stale) return;
    setSubmitting(true);
    setError(null);
    try {
      await sendCommand(
        token,
        {
          kind: "AnswerQuestion",
          attempt_id: card.attempt_id,
          ask_id: card.ask_id,
          choice,
        },
        repoPath,
      );
      setAnswered(true);
      toast.success(t("question.answered"));
      await onAnswered?.();
    } catch (err) {
      if (isStaleError(err)) {
        setStale(true);
        setError(t("question.stale"));
      } else {
        const msg = err instanceof Error ? err.message : t("question.failed");
        setError(msg);
        toast.error(t("question.failed"), { description: msg });
      }
    } finally {
      setSubmitting(false);
    }
  };

  const handleSubmit = async () => {
    if (!canSubmit) return;
    const choice: AnswerChoice =
      trimmedFreeText.length > 0
        ? { FreeText: trimmedFreeText }
        : { Option: selectedOption };
    await submitChoice(choice);
  };

  // TOMO itself stopped the task; the kernel text is English and must not look like a Bot's words.
  const systemNotice = SYSTEM_NOTICES.find(([start]) =>
    (card?.question ?? "").trim().startsWith(start),
  );
  const localizedQuestion = (() => {
    const raw = (card?.question ?? "").trim();
    if (systemNotice) return t(systemNotice[1]);
    const exhaustedMatch = raw.match(
      /^\[TOMO_PREFLIGHT_EXHAUSTED:(verify|review):(\d+)\](?:\r?\n([\s\S]*))?$/,
    );
    if (exhaustedMatch) {
      const [, sourceKey, rounds, tail] = exhaustedMatch;
      const head =
        sourceKey === "review"
          ? t("handoff.reviewExhaustedQuestion", { rounds })
          : rounds === "0"
            ? t("handoff.verifyFailedAsk")
            : t("handoff.verifyExhaustedQuestion", { rounds });
      return tail?.trim() ? `${head}\n\n${tail.trim()}` : head;
    }
    return raw;
  })();

  if (loading && !card) {
    return (
      <Card data-testid="question-card" className={className}>
        <CardContent className="flex flex-col gap-3 p-4">
          <Skeleton className="h-4 w-40" />
          <Skeleton className="h-14 w-full" />
          <Skeleton className="h-14 w-full" />
        </CardContent>
      </Card>
    );
  }

  if (stale && !card) {
    return (
      <Alert data-testid="question-card-stale" className={className}>
        <Info className="h-4 w-4 shrink-0" />
        <AlertDescription className="mt-0 flex flex-wrap items-center justify-between gap-2">
          <span>{t("question.stale")}</span>
          <Button
            variant="ghost"
            size="sm"
            onClick={() => void load()}
          >
            {t("common.refresh")}
          </Button>
        </AlertDescription>
      </Alert>
    );
  }

  if (error && !card) {
    return (
      <Alert variant="danger" data-testid="question-card-error" className={className}>
        <XCircle className="h-4 w-4 shrink-0" />
        <AlertDescription className="mt-0 flex flex-wrap items-center justify-between gap-2">
          <span>{error}</span>
          <Button variant="ghost" size="sm" onClick={() => void load()}>
            {t("common.refresh")}
          </Button>
        </AlertDescription>
      </Alert>
    );
  }

  if (!card) return null;

  return (
    <Card
      data-testid="question-card"
      className={cn("border-border-strong bg-bg-surface", className)}
    >
      <CardHeader className="flex-wrap px-4 py-3">
        <div className="flex min-w-0 items-center gap-2">
          <ChatCircleText className="h-4 w-4 shrink-0 text-accent" />
          <span className="text-xs font-semibold text-fg">
            {card.host_command
              ? t("question.commandTitle")
              : systemNotice
                ? t("question.systemTitle")
                : t("question.title")}
          </span>
        </div>
        {answered && (
          <Badge variant="ok">
            <CheckCircle className="h-3 w-3" weight="fill" />
            {t("question.answered")}
          </Badge>
        )}
      </CardHeader>

      <CardContent className="flex flex-col gap-3 p-4">
        <div className="text-xs leading-relaxed text-fg [overflow-wrap:anywhere]">
          <SafeMarkdown text={localizedQuestion} />
        </div>

        {card.host_command && (
          <div className="flex flex-col gap-1.5">
            <pre
              data-testid="question-host-command"
              className="overflow-x-auto rounded-md border border-border bg-bg-base/60 px-3 py-2 font-mono text-[11px] whitespace-pre-wrap text-fg [overflow-wrap:anywhere]"
            >
              {card.host_command}
            </pre>
            <span className="text-[11px] text-fg-muted">
              {t("question.commandHint")}
            </span>
          </div>
        )}

        {isTainted && (
          <Alert variant="warn" data-testid="question-tainted-hint">
            <ShieldWarning className="h-4 w-4 shrink-0" />
            <AlertDescription className="mt-0">
              {t("question.taintedHint")}
            </AlertDescription>
          </Alert>
        )}

        {error && (
          <Alert variant="danger">
            <XCircle className="h-4 w-4 shrink-0" />
            <AlertDescription className="mt-0">{error}</AlertDescription>
          </Alert>
        )}

        {card.host_command && !answered && !stale && (
          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="success"
              size="sm"
              disabled={!hasToken || submitting}
              data-testid="question-command-approve"
              onClick={() => void submitChoice({ Option: "approve" })}
            >
              <CheckCircle className="h-3.5 w-3.5" />
              {t("question.commandApprove")}
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={!hasToken || submitting}
              data-testid="question-command-deny"
              onClick={() => void submitChoice({ Option: "deny" })}
            >
              <XCircle className="h-3.5 w-3.5" />
              {t("question.commandDeny")}
            </Button>
          </div>
        )}

        {!card.host_command && card.options.length > 0 && (
          <ToggleGroup
            type="single"
            value={selectedOption}
            disabled={!hasToken || submitting || answered || stale}
            onValueChange={(val) => {
              setSelectedOption(val);
              if (val) setFreeText("");
            }}
            className="flex flex-col items-stretch gap-2 border-0 bg-transparent p-0"
          >
            {card.options.map((opt) => {
              const isSelected = selectedOption === opt.id;
              const showRecommended =
                !isTainted && card.recommended === opt.id;
              return (
                <ToggleGroupItem
                  key={opt.id}
                  value={opt.id}
                  data-testid={`question-option-${opt.id}`}
                  className={cn(
                    "h-auto w-full flex-col items-stretch justify-start gap-1.5 rounded-lg border px-3 py-2.5 text-left whitespace-normal transition-colors",
                    isSelected
                      ? "border-accent/55 bg-accent-soft text-fg"
                      : "border-border bg-bg-elevated/60 text-fg hover:border-border-strong hover:bg-bg-hover",
                  )}
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-xs font-medium leading-snug text-fg">
                      {opt.label}
                    </span>
                    {showRecommended && (
                      <Badge variant="accent">
                        {t("question.recommended")}
                      </Badge>
                    )}
                  </div>
                  {(opt.effect?.trim() || opt.future_tradeoff?.trim()) && (
                      <div className="flex flex-col gap-0.5 text-[11px] leading-snug text-fg-muted">
                        {opt.effect?.trim() && (
                          <div className="flex gap-1.5 [overflow-wrap:anywhere]">
                            <span className="shrink-0 font-medium text-fg-subtle">
                              {t("question.now")}:
                            </span>
                            <span>{opt.effect.trim()}</span>
                          </div>
                        )}
                        {opt.future_tradeoff?.trim() && (
                          <div className="flex gap-1.5 [overflow-wrap:anywhere]">
                            <span className="shrink-0 font-medium text-fg-subtle">
                              {t("question.later")}:
                            </span>
                            <span>{opt.future_tradeoff.trim()}</span>
                          </div>
                        )}
                      </div>
                    )}
                </ToggleGroupItem>
              );
            })}
          </ToggleGroup>
        )}

        {card.options.length === 0 && !answered && !stale && (
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={!hasToken || submitting}
              data-testid="question-quick-approve"
              onClick={() =>
                void submitChoice({ FreeText: t("question.quickApprove") })
              }
            >
              <CheckCircle className="h-3.5 w-3.5 text-status-ok" />
              {t("question.quickApprove")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={!hasToken || submitting}
              data-testid="question-quick-reject"
              onClick={() =>
                void submitChoice({ FreeText: t("question.quickReject") })
              }
            >
              <XCircle className="h-3.5 w-3.5 text-status-danger" />
              {t("question.quickReject")}
            </Button>
          </div>
        )}

        {!card.host_command && (
        <div className="flex flex-col gap-1.5">
          <Label
            htmlFor={`question-free-text-${card.attempt_id}-${card.ask_id}`}
            className="text-[11px] font-medium text-fg-muted"
          >
            {t("question.freeTextLabel")}
          </Label>
          <Textarea
            id={`question-free-text-${card.attempt_id}-${card.ask_id}`}
            value={freeText}
            disabled={!hasToken || submitting || answered || stale}
            onChange={(e) => {
              setFreeText(e.target.value);
              if (e.target.value.trim().length > 0 && selectedOption) {
                setSelectedOption("");
              }
            }}
            placeholder={t("question.freeTextPlaceholder")}
            className="min-h-[64px] text-xs"
          />
        </div>
        )}

        <Separator />

        <div className="flex flex-wrap items-center justify-between gap-2">
          <span
            data-testid="question-no-grant"
            className="inline-flex items-center gap-1.5 text-[11px] text-fg-subtle"
          >
            <Info className="h-3.5 w-3.5 shrink-0" />
            {card.host_command
              ? t("question.commandOnce")
              : t("question.noGrant")}
          </span>
          {!card.host_command && (
          <Tip label={readonlyTip}>
            <span>
              <Button
                variant="default"
                size="sm"
                data-testid="question-submit"
                disabled={!canSubmit}
                onClick={() => void handleSubmit()}
              >
                {submitting && (
                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                )}
                {t("question.submit")}
              </Button>
            </span>
          </Tip>
          )}
        </div>
      </CardContent>
    </Card>
  );
}
