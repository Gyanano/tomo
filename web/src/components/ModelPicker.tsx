import { useEffect, useMemo, useState } from "react";
import { CaretDown, Check, PencilSimple } from "@phosphor-icons/react";
import type { BotProfile, DriverChoice, ReasoningEffort, UserSettings } from "@/lib/types";
import { isBotProviderAvailable, REAL_PROVIDER_PRIORITY } from "@/lib/bots";
import { loadModels, useCatalog } from "@/lib/catalog";
import {
  engineOwnModel,
  formatModelDisplayLabel,
  getDriverModelPresets,
  EFFORT_LABELS,
  formatContextK,
  getSupportedReasoningEfforts,
  normalizeBotEffort,
  resolveBotModel,
  resolveModelContextWindow,
} from "@/lib/models";
import { translateDriver, useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

export type UpdateBotModel = (
  botId: string,
  model: string,
  effort: "" | ReasoningEffort,
  driver?: DriverChoice,
) => Promise<boolean>;

const DEFAULT_EFFORT = "default";

/** Chooses engine, model and thinking depth of a Bot in one step. */
export function ModelPicker({
  bot,
  settings,
  installedClis,
  readyApiProviders,
  without = [],
  disabled,
  onUpdate,
  onCustom,
  className,
}: {
  bot: BotProfile;
  settings: UserSettings | null;
  installedClis: readonly string[];
  readyApiProviders: readonly string[];
  /** Engines that are not offered. */
  without?: readonly string[];
  disabled: boolean;
  onUpdate: UpdateBotModel;
  /** Opens the editor for a model that is not listed. */
  onCustom?: () => void;
  className?: string;
}) {
  const { t } = useI18n();
  const catalog = useCatalog();
  const [open, setOpen] = useState(false);
  const chosen = bot.model_override?.trim() ?? "";
  const running = resolveBotModel(bot.driver, chosen, settings);
  const effort = normalizeBotEffort(bot.driver, running, bot.reasoning_effort);
  const efforts = getSupportedReasoningEfforts(bot.driver, running);

  const engines = useMemo(() => {
    const ready = REAL_PROVIDER_PRIORITY.filter(
      (driver) =>
        driver === bot.driver ||
        (!without.includes(driver) &&
          isBotProviderAvailable(driver, installedClis, readyApiProviders)),
    );
    return ready.sort(
      (a, b) => Number(b === bot.driver) - Number(a === bot.driver),
    );
  }, [bot.driver, installedClis, readyApiProviders, without]);

  useEffect(() => {
    if (open) engines.forEach((driver) => void loadModels(driver));
  }, [open, engines]);

  const pick = (driver: string, model: string) => {
    setOpen(false);
    if (driver === bot.driver && model === chosen) return;
    const next = resolveBotModel(driver, model, settings);
    void onUpdate(
      bot.id,
      model,
      normalizeBotEffort(driver, next, bot.reasoning_effort),
      driver as DriverChoice,
    );
  };

  const label = running
    ? formatModelDisplayLabel(bot.driver, running)
    : t("model.engineDefault", { engine: translateDriver(t, bot.driver) });
  const known = getDriverModelPresets(bot.driver).some((p) => p.value === chosen);

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={disabled}
          data-testid="composer-model"
          aria-label={t("model.choose")}
          className={cn(
            "h-8 min-w-0 max-w-[220px] gap-1 rounded-full px-2.5 text-xs font-normal text-fg-muted hover:text-fg",
            className,
          )}
        >
          <span className="truncate font-medium text-fg">{label}</span>
          {effort && <span className="shrink-0">{t(EFFORT_LABELS[effort])}</span>}
          <CaretDown className="h-3 w-3 shrink-0" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" side="top" className="w-72 overflow-hidden rounded-xl p-0">
        <Command>
          <CommandInput placeholder={t("model.search")} className="h-9 text-xs" />
          <CommandList className="max-h-72">
            <CommandEmpty>{t("model.none")}</CommandEmpty>
            {engines.map((driver) => {
              const name = translateDriver(t, driver);
              const usual = resolveBotModel(driver, "", settings) || engineOwnModel(driver);
              const rows = [
                {
                  value: "",
                  text: usual
                    ? t("model.defaultIs", { model: formatModelDisplayLabel(driver, usual) })
                    : t("model.default"),
                },
                ...getDriverModelPresets(driver).map((p) => ({ value: p.value, text: p.label })),
              ];
              if (driver === bot.driver && chosen && !known) {
                rows.push({ value: chosen, text: chosen });
              }
              return (
                <CommandGroup
                  key={driver}
                  heading={name}
                  className="[&_[cmdk-group-heading]]:px-2.5 [&_[cmdk-group-heading]]:pb-1 [&_[cmdk-group-heading]]:pt-2 [&_[cmdk-group-heading]]:text-[10px] [&_[cmdk-group-heading]]:text-fg-subtle"
                >
                  {rows.map(({ value, text }) => {
                    const current = driver === bot.driver && value === chosen;
                    return (
                      <CommandItem
                        key={value || "default"}
                        value={`${name} ${text} ${value} ${driver}`}
                        onSelect={() => pick(driver, value)}
                        className="py-1.5"
                      >
                        <span className={cn("min-w-0 flex-1 truncate", current && "text-fg")}>
                          {text}
                        </span>
                        {value && (
                          <span className="shrink-0 text-[10px] tabular-nums text-fg-subtle">
                            {formatContextK(resolveModelContextWindow(driver, value))}
                          </span>
                        )}
                        <Check
                          className={cn("h-3.5 w-3.5 shrink-0 text-fg", !current && "invisible")}
                        />
                      </CommandItem>
                    );
                  })}
                  {catalog[driver]?.loading && rows.length === 1 && (
                    <p className="px-2.5 py-1.5 text-[11px] text-fg-subtle">{t("engines.asking")}</p>
                  )}
                </CommandGroup>
              );
            })}
          </CommandList>
        </Command>
        {(efforts.length > 0 || onCustom) && (
          <div className="flex flex-col gap-2 border-t border-border p-2.5">
            {efforts.length > 0 && (
              <div className="flex flex-col gap-1.5">
                <span className="text-[10px] text-fg-subtle">
                  {t("settings.botThinkingOverride")}
                </span>
                <ToggleGroup
                  type="single"
                  value={effort || DEFAULT_EFFORT}
                  aria-label={t("settings.botThinkingOverride")}
                  className="w-full"
                  onValueChange={(next) => {
                    if (!next) return;
                    const level = efforts.find((e) => e === next) ?? "";
                    void onUpdate(bot.id, chosen, level);
                  }}
                >
                  {[DEFAULT_EFFORT, ...efforts].map((level) => (
                    <ToggleGroupItem
                      key={level}
                      value={level}
                      className="min-w-0 flex-1 px-1 text-[11px] data-[state=on]:bg-bg-hover"
                    >
                      {level === DEFAULT_EFFORT
                        ? t("model.effortDefault")
                        : t(EFFORT_LABELS[level as ReasoningEffort])}
                    </ToggleGroupItem>
                  ))}
                </ToggleGroup>
              </div>
            )}
            {onCustom && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-7 justify-start gap-1.5 px-1.5 text-[11px] text-fg-muted"
                onClick={() => {
                  setOpen(false);
                  onCustom();
                }}
              >
                <PencilSimple className="h-3 w-3" />
                {t("model.custom")}
              </Button>
            )}
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}
