import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Check,
  PencilSimple,
  Plus,
  SpinnerGap,
  Trash,
  X,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import type {
  AutonomyGrant,
  AutonomyProposal,
  PreferencesPageData,
} from "@/lib/types";
import { getPreferences, sendCommand } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { humanizeAuthorizationError } from "@/lib/humanize";
import { cn } from "@/lib/utils";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Skeleton } from "@/components/ui/skeleton";
import { Textarea } from "@/components/ui/textarea";
import { Tip } from "@/components/ui/tooltip";

const MAX_TEXT_BYTES = 2000;
const CONTROL_CHAR_EXCEPT_NEWLINE_RE = /[\u0000-\u0009\u000b-\u001f\u007f]/;

const textEncoder = new TextEncoder();

function countScalars(text: string): number {
  return Array.from(text).length;
}

function isValidPreferenceText(text: string, maxScalars: number): boolean {
  if (text.trim().length === 0) return false;
  if (countScalars(text) > maxScalars) return false;
  if (textEncoder.encode(text).length > MAX_TEXT_BYTES) return false;
  if (CONTROL_CHAR_EXCEPT_NEWLINE_RE.test(text)) return false;
  return true;
}

type ProposalWithDigest = AutonomyProposal & { text_digest?: string };

export interface PreferencesSectionProps {
  token: string | null;
  hasToken: boolean;
  botName?: (botId: string) => string;
  botIds?: string[];
}

/**
 * Soft autonomy preferences per Bot.
 * Kept strictly separate from standing Rules inside the Rules page.
 */
export function PreferencesSection({
  token,
  hasToken,
  botName = (id) => id,
  botIds,
}: PreferencesSectionProps) {
  const { t, locale } = useI18n();
  const [data, setData] = useState<PreferencesPageData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const [adding, setAdding] = useState(false);
  const [newBotId, setNewBotId] = useState("");
  const [newText, setNewText] = useState("");

  const [editingId, setEditingId] = useState<number | null>(null);
  const [editText, setEditText] = useState("");

  const load = useCallback(
    async (signal?: AbortSignal) => {
      if (!hasToken) return;
      try {
        const next = await getPreferences(token, undefined, signal);
        if (signal?.aborted) return;
        setData(next);
        setError(null);
      } catch (err) {
        if (!signal?.aborted) setError(humanizeAuthorizationError(t, err));
      }
    },
    [token, hasToken, t],
  );

  useEffect(() => {
    const controller = new AbortController();
    void load(controller.signal);
    return () => controller.abort();
  }, [load]);

  const activeGrants = useMemo<AutonomyGrant[]>(
    () => (data?.grants ?? []).filter((g) => g.revoked_at_ms === null),
    [data],
  );

  const grantsByBot = useMemo(() => {
    const map = new Map<string, AutonomyGrant[]>();
    for (const g of activeGrants) {
      const list = map.get(g.bot_id);
      if (list) list.push(g);
      else map.set(g.bot_id, [g]);
    }
    return Array.from(map.entries()).sort(([a], [b]) => a.localeCompare(b));
  }, [activeGrants]);

  const availableBotIds = useMemo(() => {
    const set = new Set<string>(botIds ?? []);
    for (const g of activeGrants) set.add(g.bot_id);
    for (const p of data?.proposals ?? []) set.add(p.bot_id);
    return Array.from(set);
  }, [botIds, activeGrants, data]);

  useEffect(() => {
    if (!newBotId && availableBotIds.length > 0) {
      setNewBotId(availableBotIds[0]);
    }
  }, [newBotId, availableBotIds]);

  const maxChars = data?.max_text_chars ?? 500;
  const maxGrants = data?.max_grants ?? 20;
  const atLimit = activeGrants.length >= maxGrants;
  const disabled = !hasToken || busy !== null;
  const readonlyTip = hasToken ? undefined : t("common.readonlyTooltip");
  const formatTime = (ms: number) => new Date(ms).toLocaleString(locale);

  const handleCreate = async () => {
    const botId = newBotId.trim();
    if (!botId || !isValidPreferenceText(newText, maxChars)) return;
    setBusy("add");
    try {
      await sendCommand(token, {
        kind: "CreateAutonomyGrant",
        bot_id: botId,
        text: newText,
      });
      setNewText("");
      setAdding(false);
      toast.success(t("prefs.toastCreated"));
    } catch (err) {
      toast.error(t("prefs.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
      await load();
    }
  };

  const handleRevoke = async (grantId: number) => {
    setBusy(`revoke-${grantId}`);
    try {
      await sendCommand(token, {
        kind: "RevokeAutonomyGrant",
        grant_id: grantId,
      });
      if (editingId === grantId) {
        setEditingId(null);
        setEditText("");
      }
      toast.success(t("prefs.toastRevoked"));
    } catch (err) {
      toast.error(t("prefs.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
      await load();
    }
  };

  const handleSaveEdit = async (grant: AutonomyGrant) => {
    if (!isValidPreferenceText(editText, maxChars)) return;
    if (editText === grant.text) {
      setEditingId(null);
      setEditText("");
      return;
    }
    setBusy(`edit-${grant.grant_id}`);
    try {
      // Create the replacement first when space allows so a failed write never drops the grant.
      if (atLimit) {
        await sendCommand(token, {
          kind: "RevokeAutonomyGrant",
          grant_id: grant.grant_id,
        });
        await sendCommand(token, {
          kind: "CreateAutonomyGrant",
          bot_id: grant.bot_id,
          text: editText,
        });
      } else {
        await sendCommand(token, {
          kind: "CreateAutonomyGrant",
          bot_id: grant.bot_id,
          text: editText,
        });
        await sendCommand(token, {
          kind: "RevokeAutonomyGrant",
          grant_id: grant.grant_id,
        });
      }
      setEditingId(null);
      setEditText("");
      toast.success(t("prefs.toastCreated"));
    } catch (err) {
      toast.error(t("prefs.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
      await load();
    }
  };

  const handleConfirmProposal = async (proposal: ProposalWithDigest) => {
    const digest = proposal.text_digest;
    if (!digest) return;
    setBusy(`confirm-${proposal.proposal_id}`);
    try {
      await sendCommand(token, {
        kind: "ConfirmAutonomyProposal",
        proposal_id: proposal.proposal_id,
        text_digest: digest,
      });
      toast.success(t("prefs.toastCreated"));
    } catch (err) {
      toast.error(t("prefs.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
      await load();
    }
  };

  const handleRejectProposal = async (proposalId: number) => {
    setBusy(`reject-${proposalId}`);
    try {
      await sendCommand(token, {
        kind: "RejectAutonomyProposal",
        proposal_id: proposalId,
      });
      toast.success(t("prefs.toastRejected"));
    } catch (err) {
      toast.error(t("prefs.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setBusy(null);
      await load();
    }
  };

  const newCharCount = countScalars(newText);
  const newValid =
    newBotId.trim().length > 0 && isValidPreferenceText(newText, maxChars);
  const editCharCount = countScalars(editText);
  const editValid = isValidPreferenceText(editText, maxChars);

  return (
    <section
      aria-labelledby="preferences-heading"
      data-testid="preferences-section"
      className="flex flex-col gap-5"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex flex-col gap-1">
          <div className="flex items-center gap-2">
            <h3 id="preferences-heading" className="text-xs font-semibold text-fg">
              {t("prefs.title")}
            </h3>
            {data && (
              <Badge>
                {t("prefs.count", {
                  count: activeGrants.length,
                  max: maxGrants,
                })}
              </Badge>
            )}
          </div>
          <p className="text-[11px] leading-snug text-fg-muted">
            {t("prefs.description")}
          </p>
        </div>

        <Tip label={readonlyTip ?? (atLimit ? t("prefs.limitReached") : undefined)}>
          <span>
            <Button
              variant="outline"
              size="sm"
              disabled={disabled || !data || atLimit}
              onClick={() => setAdding((prev) => !prev)}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("prefs.add")}
            </Button>
          </span>
        </Tip>
      </div>

      {data?.projection_path && (
        <p
          data-testid="preferences-projection-path"
          className="font-mono text-[11px] text-fg-subtle [overflow-wrap:anywhere]"
        >
          {t("prefs.projectionPath", { path: data.projection_path })}
        </p>
      )}

      {error && (
        <Alert variant="danger">
          <AlertDescription className="mt-0">{error}</AlertDescription>
        </Alert>
      )}
      {hasToken && !data && !error && <Skeleton className="h-24 w-full" />}

      {data && adding && (
        <Card data-testid="preferences-add-form">
          <CardContent className="flex flex-col gap-3 p-4">
            <div className="flex flex-col gap-1.5">
              <Label
                htmlFor="prefs-bot-select"
                className="text-[11px] font-medium text-fg-muted"
              >
                {t("prefs.bot")}
              </Label>
              <Select
                value={newBotId}
                onValueChange={setNewBotId}
                disabled={disabled}
              >
                <SelectTrigger id="prefs-bot-select" className="h-8 text-xs">
                  <SelectValue placeholder={t("prefs.bot")} />
                </SelectTrigger>
                <SelectContent>
                  {availableBotIds.map((id) => (
                    <SelectItem key={id} value={id}>
                      {botName(id)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="flex flex-col gap-1.5">
              <Textarea
                value={newText}
                disabled={disabled}
                onChange={(e) => setNewText(e.target.value)}
                placeholder={t("prefs.textPlaceholder")}
                className="min-h-[72px] text-xs"
              />
              <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                <span className="text-fg-subtle">
                  {newText.length > 0 && !isValidPreferenceText(newText, maxChars)
                    ? t("prefs.invalid")
                    : ""}
                </span>
                <span
                  className={cn(
                    "font-mono tabular-nums",
                    newCharCount > maxChars
                      ? "text-status-danger"
                      : "text-fg-subtle",
                  )}
                >
                  {t("prefs.charCount", {
                    count: newCharCount,
                    max: maxChars,
                  })}
                </span>
              </div>
            </div>

            <div className="flex items-center justify-end gap-2">
              <Button
                variant="ghost"
                size="sm"
                disabled={busy !== null}
                onClick={() => {
                  setAdding(false);
                  setNewText("");
                }}
              >
                {t("common.cancel")}
              </Button>
              <Button
                variant="default"
                size="sm"
                disabled={disabled || !newValid || atLimit}
                onClick={() => void handleCreate()}
              >
                {busy === "add" && (
                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                )}
                {t("prefs.save")}
              </Button>
            </div>
          </CardContent>
        </Card>
      )}

      {data && (
        <>
          {grantsByBot.length === 0 ? (
            <p className="text-xs text-fg-subtle">{t("prefs.empty")}</p>
          ) : (
            <div className="flex flex-col gap-4">
              {grantsByBot.map(([botId, grants]) => (
                <div key={botId} className="flex flex-col gap-2">
                  <h4 className="text-[11px] font-medium text-fg-muted">
                    {botName(botId)}
                  </h4>
                  {grants.map((grant) => {
                    const isEditing = editingId === grant.grant_id;
                    return (
                      <Card key={grant.grant_id}>
                        <CardContent className="flex flex-col gap-2 p-3">
                          {isEditing ? (
                            <div className="flex flex-col gap-2">
                              <Textarea
                                value={editText}
                                disabled={disabled}
                                onChange={(e) => setEditText(e.target.value)}
                                placeholder={t("prefs.textPlaceholder")}
                                className="min-h-[68px] text-xs"
                              />
                              <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                                <span className="text-fg-subtle">
                                  {editText.length > 0 && !editValid
                                    ? t("prefs.invalid")
                                    : ""}
                                </span>
                                <span
                                  className={cn(
                                    "font-mono tabular-nums",
                                    editCharCount > maxChars
                                      ? "text-status-danger"
                                      : "text-fg-subtle",
                                  )}
                                >
                                  {t("prefs.charCount", {
                                    count: editCharCount,
                                    max: maxChars,
                                  })}
                                </span>
                              </div>
                              <div className="flex items-center justify-end gap-1.5">
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  disabled={busy !== null}
                                  onClick={() => {
                                    setEditingId(null);
                                    setEditText("");
                                  }}
                                >
                                  {t("common.cancel")}
                                </Button>
                                <Button
                                  variant="default"
                                  size="sm"
                                  disabled={disabled || !editValid}
                                  onClick={() => void handleSaveEdit(grant)}
                                >
                                  {busy === `edit-${grant.grant_id}` && (
                                    <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                                  )}
                                  {t("prefs.save")}
                                </Button>
                              </div>
                            </div>
                          ) : (
                            <div className="flex flex-col gap-2 min-[520px]:flex-row min-[520px]:items-center">
                              <div className="flex min-w-0 flex-1 flex-col gap-1">
                                <p className="whitespace-pre-wrap text-xs leading-relaxed text-fg [overflow-wrap:anywhere]">
                                  {grant.text}
                                </p>
                                <span className="text-[11px] text-fg-subtle">
                                  {formatTime(grant.created_at_ms)}
                                </span>
                              </div>
                              <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  disabled={disabled}
                                  onClick={() => {
                                    setEditingId(grant.grant_id);
                                    setEditText(grant.text);
                                  }}
                                >
                                  <PencilSimple className="h-3.5 w-3.5" />
                                  {t("prefs.edit")}
                                </Button>
                                <Button
                                  variant="danger"
                                  size="sm"
                                  disabled={disabled}
                                  onClick={() =>
                                    void handleRevoke(grant.grant_id)
                                  }
                                >
                                  <Trash className="h-3.5 w-3.5" />
                                  {t("prefs.revoke")}
                                </Button>
                              </div>
                            </div>
                          )}
                        </CardContent>
                      </Card>
                    );
                  })}
                </div>
              ))}
            </div>
          )}

          {data.proposals.length > 0 && (
            <div className="flex flex-col gap-2" data-testid="preferences-proposals">
              <Separator />
              <h4 className="pt-2 text-[11px] font-medium text-fg-muted">
                {t("prefs.proposals")}
              </h4>
              {(data.proposals as ProposalWithDigest[]).map((p) => {
                const hasDigest =
                  typeof p.text_digest === "string" && p.text_digest.length > 0;
                return (
                  <Card key={p.proposal_id}>
                    <CardContent className="flex flex-col gap-2 p-3 min-[520px]:flex-row min-[520px]:items-center">
                      <div className="flex min-w-0 flex-1 flex-col gap-1">
                        <p className="whitespace-pre-wrap text-xs leading-relaxed text-fg [overflow-wrap:anywhere]">
                          {p.text}
                        </p>
                        <span className="text-[11px] text-fg-subtle">
                          {botName(p.bot_id)} · {formatTime(p.created_at_ms)}
                        </span>
                      </div>
                      <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                        <Button
                          variant="success"
                          size="sm"
                          disabled={disabled || !hasDigest}
                          onClick={() => void handleConfirmProposal(p)}
                        >
                          {busy === `confirm-${p.proposal_id}` ? (
                            <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                          ) : (
                            <Check className="h-3.5 w-3.5" />
                          )}
                          {t("prefs.confirm")}
                        </Button>
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={disabled}
                          onClick={() =>
                            void handleRejectProposal(p.proposal_id)
                          }
                        >
                          {busy === `reject-${p.proposal_id}` ? (
                            <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                          ) : (
                            <X className="h-3.5 w-3.5" />
                          )}
                          {t("prefs.reject")}
                        </Button>
                      </div>
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          )}
        </>
      )}
    </section>
  );
}
