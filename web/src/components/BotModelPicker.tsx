import { useState } from "react";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import {
  CUSTOM_MODEL_VALUE,
  DEFAULT_MODEL_VALUE,
  formatContextK,
  getDriverModelPresets,
} from "@/lib/models";
import { cn } from "@/lib/utils";

interface BotModelPickerProps {
  driver: string;
  value: string;
  onChange: (nextModel: string) => void;
  disabled?: boolean;
  className?: string;
  compact?: boolean;
}

export function BotModelPicker({
  driver,
  value,
  onChange,
  disabled = false,
  className,
  compact = false,
}: BotModelPickerProps) {
  const { t } = useI18n();
  const presets = getDriverModelPresets(driver);
  const trimmed = value.trim();
  const inPresets = presets.some((p) => p.value === trimmed);
  const [customOpen, setCustomOpen] = useState(
    () => trimmed.length > 0 && !inPresets,
  );

  const showCustomInput = customOpen || (trimmed.length > 0 && !inPresets);
  const selectValue = showCustomInput
    ? CUSTOM_MODEL_VALUE
    : trimmed.length === 0
      ? DEFAULT_MODEL_VALUE
      : trimmed;

  return (
    <div className={cn("flex flex-col gap-1.5", className)}>
      <Select
        value={selectValue}
        disabled={disabled}
        onValueChange={(v) => {
          if (v === DEFAULT_MODEL_VALUE) {
            setCustomOpen(false);
            onChange("");
          } else if (v === CUSTOM_MODEL_VALUE) {
            setCustomOpen(true);
            if (inPresets) onChange("");
          } else {
            setCustomOpen(false);
            onChange(v);
          }
        }}
      >
        <SelectTrigger className={cn(compact ? "h-7 text-[11px]" : "h-8 text-xs")}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={DEFAULT_MODEL_VALUE}>
            {t("settings.botModelOverridePlaceholder")}
          </SelectItem>
          {presets.map((p) => (
            <SelectItem key={p.value} value={p.value}>
              <span className="font-mono text-[11px]">{p.label}</span>
              {p.contextK ? (
                <span className="ml-1.5 text-[10px] text-fg-subtle">
                  {formatContextK(p.contextK * 1000)}
                </span>
              ) : null}
            </SelectItem>
          ))}
          <SelectItem value={CUSTOM_MODEL_VALUE}>
            {t("settings.botModelCustomOption")}
          </SelectItem>
        </SelectContent>
      </Select>
      {showCustomInput && (
        <Input
          value={value}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          placeholder={t("settings.botModelCustomPlaceholder")}
          className={cn(
            "font-mono text-[11px]",
            compact ? "h-7" : "h-8",
          )}
        />
      )}
    </div>
  );
}
