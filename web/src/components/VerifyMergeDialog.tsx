import { useEffect, useState, type FormEvent } from "react";
import { GitMerge, SpinnerGap } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import type { VerifyRecipeBody, VerifyRecipePreset } from "@/lib/types";
import { formatArgs, hasUnclosedQuote, parseArgs } from "@/lib/utils";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";

const CURRENT = "current";
const CUSTOM = "custom";
const PRESET_PREFIX = "preset:";

function formatRecipe(recipe: VerifyRecipeBody): string {
  return formatArgs([recipe.program, ...recipe.args]);
}

export interface VerifyMergeDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  attemptId: number | null;
  currentRecipe?: VerifyRecipeBody | null;
  presets?: VerifyRecipePreset[];
  isNoCode?: boolean;
  isSubmitting?: boolean;
  /** `verify_recipe` is omitted when the task's current recipe is kept. */
  onConfirm: (opts: {
    verify_recipe?: VerifyRecipeBody;
  }) => void | Promise<void>;
  onAdopt?: () => void | Promise<void>;
}

export function VerifyMergeDialog({
  open,
  onOpenChange,
  attemptId,
  currentRecipe = null,
  presets = [],
  isNoCode = false,
  isSubmitting = false,
  onConfirm,
  onAdopt,
}: VerifyMergeDialogProps) {
  const { t } = useI18n();
  // `null` follows the default, which can change while live views are still loading.
  const [choice, setChoice] = useState<string | null>(null);
  const [program, setProgram] = useState("");
  const [argsText, setArgsText] = useState("");

  useEffect(() => {
    if (!open) return;
    setChoice(null);
    setProgram("");
    setArgsText("");
  }, [open, attemptId]);

  const current = currentRecipe?.program.trim() ? currentRecipe : null;
  const findPreset = (value: string | null) =>
    presets.find((p) => `${PRESET_PREFIX}${p.id}` === value);

  const fallbackChoice = current
    ? CURRENT
    : presets.length > 0
      ? `${PRESET_PREFIX}${presets[0].id}`
      : CUSTOM;
  const isChoiceValid =
    choice === CUSTOM ||
    (choice === CURRENT && current !== null) ||
    findPreset(choice) !== undefined;
  const selected = choice !== null && isChoiceValid ? choice : fallbackChoice;

  const isCustom = selected === CUSTOM;
  const selectedPreset = findPreset(selected);
  const argsInvalid = isCustom && hasUnclosedQuote(argsText);
  const recipe: VerifyRecipeBody | null = isCustom
    ? program.trim() && !argsInvalid
      ? { program: program.trim(), args: parseArgs(argsText) }
      : null
    : selectedPreset
      ? { program: selectedPreset.program, args: selectedPreset.args }
      : current;

  const handleChoice = (next: string) => {
    // Start a custom command from the recipe that was selected before.
    if (next === CUSTOM && !isCustom && !program && !argsText && recipe) {
      setProgram(recipe.program);
      setArgsText(formatArgs(recipe.args));
    }
    setChoice(next);
  };

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    // React bubbles synthetic submits through portals, so keep this one from an outer form.
    e.stopPropagation();
    if (isSubmitting || isNoCode || !recipe) return;
    void onConfirm(selected === CURRENT ? {} : { verify_recipe: recipe });
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <form onSubmit={handleSubmit}>
          <DialogHeader>
            <DialogTitle>
              {t("verifyMerge.title", { id: attemptId ?? "" })}
            </DialogTitle>
            <DialogDescription>
              {isNoCode ? t("verifyMerge.noCodeHint") : t("verifyMerge.desc")}
            </DialogDescription>
          </DialogHeader>

          {isNoCode ? (
            <div className="p-4">
              <Alert variant="info">
                <div>
                  <AlertTitle>{t("verifyMerge.noCodeTitle")}</AlertTitle>
                  <AlertDescription>
                    {t("verifyMerge.noCodeDesc")}
                  </AlertDescription>
                </div>
              </Alert>
            </div>
          ) : (
            <div className="flex flex-col gap-4 p-4">
              <div className="flex flex-col gap-1.5">
                <span className="text-xs font-medium leading-none">
                  {t("verifyMerge.currentRecipe")}
                </span>
                {current ? (
                  <code className="break-all font-mono text-[11px] text-fg-muted">
                    {formatRecipe(current)}
                  </code>
                ) : (
                  <div>
                    <Badge variant="warn" className="whitespace-normal">
                      {t("verifyMerge.noCurrentRecipe")}
                    </Badge>
                  </div>
                )}
              </div>

              <Separator />

              <div className="flex flex-col gap-1.5">
                <Label htmlFor="verify-merge-recipe">
                  {t("verifyMerge.recipeLabel")}
                </Label>
                <Select
                  value={selected}
                  onValueChange={handleChoice}
                  disabled={isSubmitting}
                >
                  <SelectTrigger id="verify-merge-recipe">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {current && (
                      <SelectItem value={CURRENT}>
                        {t("verifyMerge.useCurrent")}
                      </SelectItem>
                    )}
                    {presets.length > 0 && (
                      <SelectGroup>
                        <SelectLabel>{t("verifyMerge.presetGroup")}</SelectLabel>
                        {presets.map((p) => (
                          <SelectItem
                            key={p.id}
                            value={`${PRESET_PREFIX}${p.id}`}
                          >
                            {p.label}
                          </SelectItem>
                        ))}
                      </SelectGroup>
                    )}
                    <SelectItem value={CUSTOM}>
                      {t("verifyMerge.customCommand")}
                    </SelectItem>
                  </SelectContent>
                </Select>
              </div>

              {isCustom && (
                <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]">
                  <div className="flex flex-col gap-1.5">
                    <Label htmlFor="verify-merge-program">
                      {t("verifyMerge.program")}
                    </Label>
                    <Input
                      id="verify-merge-program"
                      value={program}
                      onChange={(e) => setProgram(e.target.value)}
                      placeholder="cargo"
                      autoCapitalize="off"
                      autoCorrect="off"
                      spellCheck={false}
                      disabled={isSubmitting}
                      className="font-mono"
                    />
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <Label htmlFor="verify-merge-args">
                      {t("verifyMerge.args")}
                    </Label>
                    <Input
                      id="verify-merge-args"
                      value={argsText}
                      onChange={(e) => setArgsText(e.target.value)}
                      placeholder="test --workspace"
                      autoCapitalize="off"
                      autoCorrect="off"
                      spellCheck={false}
                      disabled={isSubmitting}
                      aria-invalid={argsInvalid}
                      aria-describedby="verify-merge-args-hint"
                      className="font-mono"
                    />
                  </div>
                  <p
                    id="verify-merge-args-hint"
                    className={
                      argsInvalid
                        ? "text-[11px] text-status-danger sm:col-span-2"
                        : "text-[11px] text-fg-muted sm:col-span-2"
                    }
                  >
                    {argsInvalid
                      ? t("verifyMerge.argsInvalid")
                      : t("verifyMerge.argsHint")}
                  </p>
                </div>
              )}

              {recipe && selected !== CURRENT && (
                <div className="flex flex-col gap-1.5">
                  <span className="text-xs font-medium leading-none">
                    {t("verifyMerge.willRun")}
                  </span>
                  <code className="break-all rounded-md border border-border bg-bg-base px-2.5 py-2 font-mono text-[11px] text-fg">
                    {formatRecipe(recipe)}
                  </code>
                </div>
              )}
            </div>
          )}

          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              onClick={() => onOpenChange(false)}
            >
              {isNoCode && !onAdopt ? t("common.close") : t("common.cancel")}
            </Button>
            {!isNoCode && (
              <Button
                type="submit"
                variant="default"
                disabled={isSubmitting || !recipe}
              >
                {isSubmitting ? (
                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <GitMerge className="h-3.5 w-3.5" />
                )}
                {isSubmitting
                  ? t("thread.verifying")
                  : t("thread.verifyAndMerge")}
              </Button>
            )}
            {isNoCode && onAdopt && (
              <Button
                type="button"
                variant="default"
                disabled={isSubmitting}
                onClick={() => void onAdopt()}
              >
                {isSubmitting && (
                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                )}
                {isSubmitting
                  ? t("verifyMerge.adopting")
                  : t("verifyMerge.adopt")}
              </Button>
            )}
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
