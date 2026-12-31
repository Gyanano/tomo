import { useEffect, useRef, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { loadModels, useCatalog } from "@/lib/catalog";
import { useI18n } from "@/lib/i18n";
import {
  CUSTOM_MODEL_VALUE,
  DEFAULT_MODEL_VALUE,
  EFFORT_LABELS,
  formatContextK,
  getDriverModelPresets,
  getSupportedReasoningEfforts,
  isValidModelIdInput,
  normalizeBotEffort,
  resolveModelContextWindow,
} from "@/lib/models";
import type { ReasoningEffort } from "@/lib/types";
import { cn, isImeKey } from "@/lib/utils";

interface BotModelPickerProps {
  driver: string;
  value: string;
  onChange: (nextModel: string) => void;
  disabled?: boolean;
  className?: string;
  compact?: boolean;
  /** Words for no choice. */
  unset?: string;
  /** `"blur"` keeps a local draft and commits on blur/Enter to avoid dropped keystrokes on auto-save panels. */
  commitMode?: "change" | "blur";
}

export function BotModelPicker({
  driver,
  value,
  onChange,
  disabled = false,
  className,
  compact = false,
  unset,
  commitMode = "change",
}: BotModelPickerProps) {
  const { t } = useI18n();
  useCatalog();
  useEffect(() => void loadModels(driver), [driver]);
  const presets = getDriverModelPresets(driver);
  const trimmed = value.trim();
  const inPresets = presets.some((p) => p.value === trimmed);
  const [customOpen, setCustomOpen] = useState(
    () => trimmed.length > 0 && !inPresets,
  );
  const [draft, setDraft] = useState(value);
  const prevDriverRef = useRef(driver);
  const lastEmittedRef = useRef(value);

  useEffect(() => {
    const driverChanged = driver !== prevDriverRef.current;
    const externalValueChanged = value !== lastEmittedRef.current;
    if (!driverChanged && !externalValueChanged) return;
    prevDriverRef.current = driver;
    lastEmittedRef.current = value;
    const nextTrimmed = value.trim();
    const nextInPresets = getDriverModelPresets(driver).some(
      (p) => p.value === nextTrimmed,
    );
    setDraft(value);
    setCustomOpen(nextTrimmed.length > 0 && !nextInPresets);
  }, [driver, value]);

  const showCustomInput = customOpen;
  const selectValue = customOpen
    ? CUSTOM_MODEL_VALUE
    : trimmed.length === 0
      ? DEFAULT_MODEL_VALUE
      : trimmed;
  const draftInvalid = !isValidModelIdInput(draft);

  const commitDraft = () => {
    const cleaned = draft.trim();
    if (!isValidModelIdInput(cleaned)) return;
    if (cleaned !== lastEmittedRef.current.trim()) {
      lastEmittedRef.current = cleaned;
      onChange(cleaned);
    }
  };

  return (
    <div className={cn("flex flex-col gap-1.5", className)}>
      <Select
        value={selectValue}
        disabled={disabled}
        onValueChange={(v) => {
          if (v === DEFAULT_MODEL_VALUE) {
            setCustomOpen(false);
            setDraft("");
            lastEmittedRef.current = "";
            onChange("");
          } else if (v === CUSTOM_MODEL_VALUE) {
            setCustomOpen(true);
            setDraft(trimmed);
          } else {
            setCustomOpen(false);
            setDraft(v);
            lastEmittedRef.current = v;
            onChange(v);
          }
        }}
      >
        <SelectTrigger className={cn(compact ? "h-7 text-[11px]" : "h-8 text-xs")}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={DEFAULT_MODEL_VALUE}>
            {unset ?? t("settings.botModelOverridePlaceholder")}
          </SelectItem>
          {presets.map((p) => (
            <SelectItem key={p.value} value={p.value}>
              <span
                className={p.label === p.value ? "font-mono text-[11px]" : "font-sans text-xs"}
              >
                {p.label}
              </span>
              <Badge className="ml-1.5 text-[10px]">
                {formatContextK(resolveModelContextWindow(driver, p.value))}
              </Badge>
            </SelectItem>
          ))}
          <SelectItem value={CUSTOM_MODEL_VALUE}>
            {t("settings.botModelCustomOption")}
          </SelectItem>
        </SelectContent>
      </Select>
      {showCustomInput && (
        <Input
          value={draft}
          disabled={disabled}
          aria-invalid={draftInvalid}
          onChange={(e) => {
            const next = e.target.value;
            setDraft(next);
            if (commitMode === "change") {
              lastEmittedRef.current = next;
              onChange(next);
            }
          }}
          onBlur={() => {
            if (commitMode === "blur") commitDraft();
          }}
          onKeyDown={(e) => {
            if (commitMode === "blur" && e.key === "Enter" && !isImeKey(e)) {
              e.preventDefault();
              (e.target as HTMLInputElement).blur();
            }
          }}
          placeholder={t("settings.botModelCustomPlaceholder")}
          className={cn(
            "font-mono text-[11px]",
            compact ? "h-7" : "h-8",
            draftInvalid && "border-status-danger",
          )}
        />
      )}
    </div>
  );
}

export function BotReasoningSelect({
  driver,
  model,
  value,
  disabled = false,
  onChange,
}: {
  driver: string;
  model: string;
  value?: "" | ReasoningEffort;
  disabled?: boolean;
  onChange: (effort: "" | ReasoningEffort) => void;
}) {
  const { t } = useI18n();
  useCatalog();
  const levels = getSupportedReasoningEfforts(driver, model);
  return (
    <div className="flex flex-col gap-1">
      <label className="text-[11px] font-medium text-fg-muted">
        {t("settings.botThinkingOverride")}
      </label>
      {levels.length === 0 ? (
        <span className="flex min-h-8 items-center text-xs text-fg-muted">
          {t("settings.effortManagedByModel")}
        </span>
      ) : (
        <Select
          value={normalizeBotEffort(driver, model, value) || "__inherit__"}
          disabled={disabled}
          onValueChange={(v) => onChange(levels.find((level) => level === v) ?? "")}
        >
          <SelectTrigger className="h-8 text-xs" aria-label={t("settings.botThinkingOverride")}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__inherit__">{t("settings.apiThinkingInherit")}</SelectItem>
            {levels.map((level) => (
              <SelectItem key={level} value={level}>
                {t(EFFORT_LABELS[level])}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )}
    </div>
  );
}
