import { useCallback, useEffect, useState } from "react";
import { ArrowDown, ArrowUp, Plus, X } from "@phosphor-icons/react";
import type { BotProfile, DriverChoice, EngineLimit, FallbackSettings, UserSettings } from "@/lib/types";
import { clearEngineLimit, fetchEngineLimits } from "@/lib/api";
import { isBotProviderAvailable, REAL_PROVIDER_PRIORITY } from "@/lib/bots";
import { formatMoment } from "@/lib/humanize";
import { useDevices } from "@/lib/devices";
import { translateDriver, useI18n } from "@/lib/i18n";
import { EngineLogo } from "./EngineLogo";
import { ModelPicker } from "./ModelPicker";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Tip } from "@/components/ui/tooltip";
import { toast } from "@/components/ui/sonner";

const REFRESH_MS = 10_000;
const NOBODY = "__nobody__";

/** Engines that stand in, one after the other, while the engine of a Bot has no quota left. */
export function FallbackChain({
  fallback,
  settings,
  installedClis,
  readyApiProviders,
  token,
  disabled,
  onChange,
}: {
  fallback: FallbackSettings;
  settings: UserSettings | null;
  installedClis: readonly string[];
  readyApiProviders: readonly string[];
  token: string | null;
  disabled: boolean;
  onChange: (next: FallbackSettings) => void;
}) {
  const { t } = useI18n();
  const [limits, setLimits] = useState<EngineLimit[]>([]);
  const refresh = useCallback(async () => {
    try {
      setLimits((await fetchEngineLimits(token)).limits);
    } catch {
      // The next look tries again.
    }
  }, [token]);
  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const { devices } = useDevices();
  const farBots = devices.flatMap((d) => d.bots.map((b) => ({ id: b.id, name: b.name, device: d.name })));
  const { chain } = fallback;
  const change = (next: FallbackSettings["chain"]) => onChange({ ...fallback, chain: next });
  const free = REAL_PROVIDER_PRIORITY.filter(
    (driver) =>
      isBotProviderAvailable(driver, installedClis, readyApiProviders) &&
      !chain.some((e) => e.driver === driver),
  );
  const swap = (a: number, b: number) => {
    const next = [...chain];
    [next[a], next[b]] = [next[b], next[a]];
    change(next);
  };
  const back = (limit: EngineLimit) =>
    t(limit.exact ? "fallback.backAt" : "fallback.backGuess", { time: formatMoment(limit.until_ms) });

  return (
    <section
      data-testid="fallback-chain"
      className="flex flex-col gap-3 rounded-lg border border-border bg-bg-base/50 p-3.5"
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <Label htmlFor="fallback-enabled">{t("fallback.title")}</Label>
          <p className="mt-0.5 text-[11px] leading-relaxed text-fg-muted">{t("fallback.hint")}</p>
        </div>
        <Switch
          id="fallback-enabled"
          checked={fallback.enabled}
          disabled={disabled}
          onCheckedChange={(enabled) => {
            // An empty chain would do nothing, so it starts with what is there.
            const start = chain.length ? chain : free.slice(0, 1).map((driver) => ({ driver, model: "", reasoning_effort: "" as const }));
            onChange({ enabled, chain: enabled ? start : chain });
          }}
        />
      </div>
      {fallback.enabled && (
        <div className="flex flex-col gap-1.5">
          <ol className="flex flex-col divide-y divide-border/60 rounded-lg border border-border">
            {chain.map((engine, n) => {
              const limit = limits.find((l) => l.driver === engine.driver);
              const usable = isBotProviderAvailable(engine.driver, installedClis, readyApiProviders);
              const others = chain.filter((e) => e !== engine).map((e) => e.driver);
              return (
                <li key={engine.driver} className="flex items-center gap-2 px-2.5 py-1.5">
                  <span className="w-4 shrink-0 text-center text-[11px] tabular-nums text-fg-subtle">
                    {n + 1}
                  </span>
                  <EngineLogo driver={engine.driver} className="h-4 w-4" />
                  <span className="shrink-0 text-xs font-medium text-fg">
                    {translateDriver(t, engine.driver)}
                  </span>
                  <ModelPicker
                    bot={{ ...PSEUDO_BOT, id: engine.driver, driver: engine.driver as DriverChoice, model_override: engine.model, reasoning_effort: engine.reasoning_effort }}
                    settings={settings}
                    installedClis={installedClis}
                    readyApiProviders={readyApiProviders}
                    without={others}
                    disabled={disabled}
                    onUpdate={async (_, model, effort, driver) => {
                      const next = [...chain];
                      next[n] = { driver: driver ?? engine.driver, model, reasoning_effort: effort };
                      change(next);
                      return true;
                    }}
                  />
                  <span className="ml-auto" />
                  {limit ? (
                    <Badge variant="warn">{back(limit)}</Badge>
                  ) : (
                    !usable && <Badge variant="warn">{t("fallback.notReady")}</Badge>
                  )}
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={disabled || n === 0}
                    aria-label={t("fallback.earlier", { engine: translateDriver(t, engine.driver) })}
                    onClick={() => swap(n, n - 1)}
                  >
                    <ArrowUp className="h-3.5 w-3.5" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={disabled || n === chain.length - 1}
                    aria-label={t("fallback.later", { engine: translateDriver(t, engine.driver) })}
                    onClick={() => swap(n, n + 1)}
                  >
                    <ArrowDown className="h-3.5 w-3.5" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={disabled}
                    aria-label={t("fallback.remove", { engine: translateDriver(t, engine.driver) })}
                    onClick={() => change(chain.filter((e) => e !== engine))}
                  >
                    <X className="h-3.5 w-3.5" />
                  </Button>
                </li>
              );
            })}
          </ol>
          {chain.length === 0 && (
            <p className="px-1 text-[11px] text-fg-subtle">{t("fallback.empty")}</p>
          )}
          <Button
            variant="ghost"
            size="sm"
            className="h-7 self-start text-[11px]"
            disabled={disabled || free.length === 0}
            onClick={() => change([...chain, { driver: free[0], model: "", reasoning_effort: "" }])}
          >
            <Plus className="h-3 w-3" />
            {t("fallback.add")}
          </Button>
          {(farBots.length > 0 || fallback.far) && (
            <div className="flex items-center justify-between gap-3 border-t border-border/60 px-1 pt-2.5">
              <Label htmlFor="fallback-far" className="text-[11px] font-normal text-fg-muted">
                {t("fallback.far")}
              </Label>
              <Select
                value={fallback.far || NOBODY}
                disabled={disabled}
                onValueChange={(v) => onChange({ ...fallback, far: v === NOBODY ? "" : v })}
              >
                <SelectTrigger id="fallback-far" className="h-8 w-56 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={NOBODY}>{t("fallback.farNobody")}</SelectItem>
                  {farBots.map((bot) => (
                    <SelectItem key={bot.id} value={bot.id}>
                      {`${bot.name} · ${bot.device}`}
                    </SelectItem>
                  ))}
                  {fallback.far && !farBots.some((b) => b.id === fallback.far) && (
                    <SelectItem value={fallback.far}>{t("fallback.farGone")}</SelectItem>
                  )}
                </SelectContent>
              </Select>
            </div>
          )}
        </div>
      )}
      {limits.length > 0 && (
        <ul className="flex flex-col gap-1.5 border-t border-border/60 pt-2.5">
          {limits.map((limit) => (
            <li key={limit.driver} className="flex items-center gap-2 text-[11px] text-fg-muted">
              <Tip label={limit.words}>
                <span className="min-w-0 flex-1 truncate">
                  {t("fallback.used", { engine: translateDriver(t, limit.driver), back: back(limit) })}
                </span>
              </Tip>
              <Button
                variant="ghost"
                size="sm"
                className="h-6 text-[11px]"
                disabled={disabled}
                onClick={() => {
                  void clearEngineLimit(token, limit.driver).then(
                    (next) => setLimits(next.limits),
                    () => toast.error(t("fallback.clearFailed")),
                  );
                }}
              >
                {t("fallback.tryNow")}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** The model picker shows the engine of a Bot. A step of the chain is chosen the same way. */
const PSEUDO_BOT: BotProfile = {
  id: "",
  name: "",
  role: "",
  avatar: "avatar-arch",
  driver: "claude",
  sandbox_tier: "native",
  persona_prompt: "",
  enabled: true,
  builtin: false,
};
