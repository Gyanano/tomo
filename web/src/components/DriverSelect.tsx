import {
  API_PROVIDER_IDS,
  CLI_PROVIDER_IDS,
  getInstalledRealProviders,
} from "@/lib/bots";
import { translateDriver, useI18n } from "@/lib/i18n";
import type { DriverChoice, ReviewDriverChoice } from "@/lib/types";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

interface DriverSelectProps {
  value: string;
  onValueChange: (next: string) => void;
  installedClis?: readonly string[];
  readyApiProviders?: readonly string[];
  includeAuto?: boolean;
  includeCompare?: boolean;
  showStatusTags?: boolean;
  disabled?: boolean;
  ariaLabel?: string;
  placeholder?: string;
  className?: string;
}

export function DriverSelect({
  value,
  onValueChange,
  installedClis = [],
  readyApiProviders = [],
  includeAuto = false,
  includeCompare = false,
  showStatusTags = false,
  disabled = false,
  ariaLabel,
  placeholder,
  className,
}: DriverSelectProps) {
  const { t } = useI18n();
  const readySet = new Set(
    getInstalledRealProviders(installedClis, readyApiProviders),
  );
  const allKnown = new Set<string>([
    ...CLI_PROVIDER_IDS,
    ...API_PROVIDER_IDS,
    ...(includeAuto ? ["auto"] : []),
    ...(includeCompare ? ["compare"] : []),
  ]);
  const isUnknownSaved = value.length > 0 && !allKnown.has(value);

  const renderLabel = (id: DriverChoice | ReviewDriverChoice, isApi = false) => {
    const base = translateDriver(t, id);
    if (!showStatusTags) return base;
    const ready = readySet.has(id as DriverChoice);
    const tag = ready
      ? t(isApi ? "settings.apiStatusReady" : "provider.installedTag")
      : t("provider.notInstalledTag");
    return `${base} · ${tag}`;
  };

  return (
    <Select value={value} onValueChange={onValueChange} disabled={disabled}>
      <SelectTrigger aria-label={ariaLabel} className={className}>
        <SelectValue placeholder={placeholder} />
      </SelectTrigger>
      <SelectContent>
        {includeAuto && (
          <SelectItem value="auto">{t("settings.reviewAuto")}</SelectItem>
        )}
        <SelectGroup>
          <SelectLabel>{t("settings.groupCli")}</SelectLabel>
          {CLI_PROVIDER_IDS.map((id) => (
            <SelectItem key={id} value={id}>
              {renderLabel(id, false)}
            </SelectItem>
          ))}
        </SelectGroup>
        <SelectGroup>
          <SelectLabel>{t("settings.groupApi")}</SelectLabel>
          {API_PROVIDER_IDS.map((id) => (
            <SelectItem key={id} value={id}>
              {renderLabel(id, true)}
            </SelectItem>
          ))}
        </SelectGroup>
        {includeCompare && (
          <SelectItem value="compare">{t("composer.driverCompare")}</SelectItem>
        )}
        {isUnknownSaved && (
          <SelectItem value={value}>
            {translateDriver(t, value)} ({t("provider.missingBadge")})
          </SelectItem>
        )}
      </SelectContent>
    </Select>
  );
}
