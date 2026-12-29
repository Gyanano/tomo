import { useEffect, useMemo, useState } from "react";
import { Fingerprint, ShieldWarning, SpinnerGap } from "@phosphor-icons/react";
import { toast } from "sonner";
import type { AutoMergeMode } from "@/lib/types";
import { sendCommand } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { humanizeAuthorizationError } from "@/lib/humanize";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";

export interface AutonomyPolicyState {
  host_cap_bits: number;
  auto_continue: boolean;
  auto_complete_noncode: boolean;
  auto_merge: AutoMergeMode;
  protected_branches?: string[];
  presence_available?: boolean;
}

export interface AutonomySwitchesProps {
  token: string | null;
  hasToken: boolean;
  policyRevision: number;
  policy: AutonomyPolicyState;
  onChanged: () => void | Promise<void>;
}

const DEFAULT_PROTECTED = ["main", "master"];

function normalizeBranchPattern(raw: string): string {
  return raw.trim().replace(/^refs\/heads\//i, "");
}

function parsePatterns(raw: string): string[] {
  const out: string[] = [];
  for (const part of raw.split(/[,\n]+/)) {
    const clean = normalizeBranchPattern(part);
    if (clean && !out.includes(clean)) out.push(clean);
  }
  return out;
}

function matchesBranchPattern(pattern: string, branch: string): boolean {
  const p = pattern.toLowerCase();
  const b = branch.toLowerCase();
  if (p === b) return true;
  if (p.endsWith("*")) {
    return b.startsWith(p.slice(0, -1));
  }
  return false;
}

function hitsProtectedBranch(
  patterns: string[],
  protectedBranches: string[],
): boolean {
  const floor = protectedBranches.length > 0 ? protectedBranches : DEFAULT_PROTECTED;
  return patterns.some((pat) => {
    if (pat === "*" || pat === "**") return true;
    return floor.some(
      (prot) =>
        matchesBranchPattern(pat, prot) || matchesBranchPattern(prot, pat),
    );
  });
}

function sameAutoMerge(a: AutoMergeMode, b: AutoMergeMode): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === "Off" || b.kind === "Off") return true;
  if (a.target_patterns.length !== b.target_patterns.length) return false;
  const setA = new Set(a.target_patterns);
  return b.target_patterns.every((p) => setA.has(p));
}

function formatPatterns(mode: AutoMergeMode): string {
  return mode.kind === "On" ? mode.target_patterns.join(", ") : "";
}

/** Compact kernel autonomy switchboard rendered inside the Rules section. */
export function AutonomySwitches({
  token,
  hasToken,
  policyRevision,
  policy,
  onChanged,
}: AutonomySwitchesProps) {
  const { t } = useI18n();
  const [autoContinue, setAutoContinue] = useState(policy.auto_continue);
  const [autoCompleteNonCode, setAutoCompleteNonCode] = useState(
    policy.auto_complete_noncode,
  );
  const [autoMergeOn, setAutoMergeOn] = useState(policy.auto_merge.kind === "On");
  const [patternsInput, setPatternsInput] = useState(() =>
    formatPatterns(policy.auto_merge),
  );
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setAutoContinue(policy.auto_continue);
    setAutoCompleteNonCode(policy.auto_complete_noncode);
    setAutoMergeOn(policy.auto_merge.kind === "On");
    setPatternsInput(formatPatterns(policy.auto_merge));
  }, [
    policy.auto_continue,
    policy.auto_complete_noncode,
    policy.auto_merge,
    policyRevision,
  ]);

  const parsedPatterns = useMemo(
    () => parsePatterns(patternsInput),
    [patternsInput],
  );
  const protectedBranches = policy.protected_branches ?? DEFAULT_PROTECTED;
  const protectedDenied =
    autoMergeOn &&
    parsedPatterns.length > 0 &&
    hitsProtectedBranch(parsedPatterns, protectedBranches);
  const autoMergeEmpty = autoMergeOn && parsedPatterns.length === 0;

  const nextAutoMerge: AutoMergeMode = autoMergeOn
    ? { kind: "On", target_patterns: parsedPatterns }
    : { kind: "Off" };

  const dirty =
    autoContinue !== policy.auto_continue ||
    autoCompleteNonCode !== policy.auto_complete_noncode ||
    !sameAutoMerge(nextAutoMerge, policy.auto_merge);

  const presenceAvailable = policy.presence_available !== false;
  const existingMergePatterns =
    policy.auto_merge.kind === "On" ? policy.auto_merge.target_patterns : null;
  const isWidening =
    (autoContinue && !policy.auto_continue) ||
    (autoCompleteNonCode && !policy.auto_complete_noncode) ||
    (autoMergeOn && existingMergePatterns === null) ||
    (autoMergeOn &&
      existingMergePatterns !== null &&
      parsedPatterns.some((p) => !existingMergePatterns.includes(p)));

  const canSave =
    hasToken &&
    dirty &&
    !saving &&
    !protectedDenied &&
    !autoMergeEmpty &&
    (!isWidening || presenceAvailable);

  const handleSave = async () => {
    if (!canSave) return;
    setSaving(true);
    try {
      await sendCommand(token, {
        kind: "AmendPolicy",
        expected_revision: policyRevision,
        // Preserve host capabilities verbatim so toggling autonomy never mutates cap bits.
        cap_after_bits: policy.host_cap_bits,
        summary: "Update autonomy switches",
        auto_continue: autoContinue,
        auto_complete_noncode: autoCompleteNonCode,
        auto_merge: nextAutoMerge,
      });
      toast.success(t("autonomy.toastSaved"));
      await onChanged();
    } catch (err) {
      toast.error(t("rules.toastFailed"), {
        description: humanizeAuthorizationError(t, err),
      });
    } finally {
      setSaving(false);
    }
  };

  return (
    <Card data-testid="autonomy-switches">
      <CardHeader className="flex-col items-start gap-1 px-4 py-3">
        <span className="text-xs font-semibold text-fg">
          {t("autonomy.title")}
        </span>
        <p className="text-[11px] leading-snug text-fg-muted">
          {t("autonomy.description")}
        </p>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 p-4">
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0 flex-1">
            <Label
              htmlFor="autonomy-auto-continue"
              className="text-xs font-medium text-fg"
            >
              {t("autonomy.autoContinue")}
            </Label>
            <p className="mt-0.5 text-[11px] leading-snug text-fg-subtle">
              {t("autonomy.autoContinueHint")}
            </p>
          </div>
          <Switch
            id="autonomy-auto-continue"
            checked={autoContinue}
            disabled={!hasToken || saving || (!autoContinue && !presenceAvailable)}
            onCheckedChange={setAutoContinue}
          />
        </div>

        <Separator />

        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0 flex-1">
            <Label
              htmlFor="autonomy-auto-complete"
              className="text-xs font-medium text-fg"
            >
              {t("autonomy.autoCompleteNonCode")}
            </Label>
            <p className="mt-0.5 text-[11px] leading-snug text-fg-subtle">
              {t("autonomy.autoCompleteNonCodeHint")}
            </p>
          </div>
          <Switch
            id="autonomy-auto-complete"
            checked={autoCompleteNonCode}
            disabled={
              !hasToken ||
              saving ||
              (!autoCompleteNonCode && !presenceAvailable)
            }
            onCheckedChange={setAutoCompleteNonCode}
          />
        </div>

        <Separator />

        <div className="flex flex-col gap-2.5">
          <div className="flex items-start justify-between gap-4">
            <div className="min-w-0 flex-1">
              <Label
                htmlFor="autonomy-auto-merge"
                className="text-xs font-medium text-fg"
              >
                {t("autonomy.autoMerge")}
              </Label>
              <p className="mt-0.5 text-[11px] leading-snug text-fg-subtle">
                {t("autonomy.autoMergeHint")}
              </p>
            </div>
            <Switch
              id="autonomy-auto-merge"
              checked={autoMergeOn}
              disabled={!hasToken || saving || (!autoMergeOn && !presenceAvailable)}
              onCheckedChange={setAutoMergeOn}
            />
          </div>

          {autoMergeOn && (
            <div className="flex flex-col gap-1.5">
              <Label
                htmlFor="autonomy-merge-patterns"
                className="text-[11px] font-medium text-fg-muted"
              >
                {t("autonomy.autoMergePatterns")}
              </Label>
              <Input
                id="autonomy-merge-patterns"
                value={patternsInput}
                disabled={!hasToken || saving}
                onChange={(e) => setPatternsInput(e.target.value)}
                placeholder="feat/*, fix/*"
                className="h-8 font-mono text-xs"
              />
              {protectedDenied && (
                <Alert variant="danger" data-testid="autonomy-protected-denied">
                  <ShieldWarning className="h-4 w-4 shrink-0" />
                  <AlertDescription className="mt-0">
                    {t("autonomy.protectedDenied")}
                  </AlertDescription>
                </Alert>
              )}
            </div>
          )}
        </div>

        <Separator />

        <div className="flex flex-wrap items-center justify-between gap-2">
          <span
            data-testid="autonomy-presence-note"
            className="inline-flex min-w-0 flex-1 items-center gap-1.5 text-[11px] leading-snug text-fg-subtle"
          >
            <Fingerprint className="h-3.5 w-3.5 shrink-0" />
            <span>
              {presenceAvailable
                ? t("autonomy.presenceNote")
                : t("rules.presenceUnavailable")}
            </span>
          </span>
          <Button
            variant="default"
            size="sm"
            data-testid="autonomy-save"
            disabled={!canSave}
            onClick={() => void handleSave()}
          >
            {saving && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
            {t("prefs.save")}
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}
