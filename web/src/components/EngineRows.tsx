import { useEffect, useState, type ReactNode } from "react";
import {
  ArrowsClockwise,
  CaretDown,
  Eye,
  EyeSlash,
  PlugCharging,
  SpinnerGap,
} from "@phosphor-icons/react";
import {
  API_KEY_CLEAR_SENTINEL,
  type ApiConnectionTestResult,
  type ApiProviderConfig,
  type ApiProviderStatus,
  type EngineDefault,
  type ReasoningEffort,
} from "@/lib/types";
import { loadModels, useCatalog } from "@/lib/catalog";
import type { AcpEngine } from "@/lib/engines";
import {
  EFFORT_LABELS,
  engineOwnModel,
  formatModelDisplayLabel,
  normalizeBotEffort,
} from "@/lib/models";
import { useI18n } from "@/lib/i18n";
import { BotModelPicker, BotReasoningSelect } from "./BotModelPicker";
import { EngineLogo } from "./EngineLogo";
import {
  Accordion,
  AccordionContent,
  AccordionItem,
  AccordionTrigger,
} from "@/components/ui/accordion";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Tip } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

export interface CliEngine {
  id: string;
  name: string;
  installed: boolean;
  /** Program that was found. */
  path: string;
  /** Program that the user set. */
  bin: string;
  defaultBin: string;
  own: EngineDefault;
  /** Absent for an engine that cannot choose. */
  keepMcp?: boolean;
  /** Command with which the user signs in, for an engine that cannot say whether that was done. */
  login?: string;
  /** Nobody tried it out with TOMO yet. */
  untested?: boolean;
}

export interface ApiEngine {
  id: string;
  driver: string;
  name: string;
  envVar: string;
  config: ApiProviderConfig;
  status?: ApiProviderStatus;
  testing: boolean;
  result?: ApiConnectionTestResult;
}

/** One line for each engine. A click opens its settings below it. */
export function EngineRows({ label, action, children }: {
  label: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section aria-label={label} className="flex flex-col gap-2">
      <div className="flex min-h-7 items-center justify-between gap-2">
        <h3 className="text-xs font-semibold text-fg">{label}</h3>
        {action}
      </div>
      <Accordion
        type="single"
        collapsible
        className="divide-y divide-border/60 overflow-hidden rounded-lg border border-border bg-bg-base/50"
      >
        {children}
      </Accordion>
    </section>
  );
}

function Row({ id, driver, name, state, children }: {
  id: string;
  driver: string;
  name: string;
  state: ReactNode;
  children: ReactNode;
}) {
  return (
    <AccordionItem
      value={id}
      data-testid={`engine-${driver}`}
      className="rounded-none border-0 bg-transparent"
    >
      <AccordionTrigger className="min-h-11 gap-3 px-3">
        <EngineLogo driver={driver} />
        <span className="shrink-0">{name}</span>
        <span className="ml-auto flex min-w-0 items-center gap-1.5 truncate text-[11px] font-normal text-fg-muted">
          {state}
        </span>
      </AccordionTrigger>
      <AccordionContent className="flex flex-col gap-3.5 px-3 pb-3.5 pt-1">{children}</AccordionContent>
    </AccordionItem>
  );
}

/** Says how many models the engine offers, and asks it again on a click. */
function ModelsFrom({ driver, name }: { driver: string; name: string }) {
  const { t } = useI18n();
  const { models, loading, error } = useCatalog()[driver] ?? { models: [], loading: false, error: "" };
  useEffect(() => void loadModels(driver), [driver]);
  const words = loading
    ? t("engines.asking")
    : error
      ? t("engines.askFailed", { engine: name })
      : t("engines.offers", { engine: name, count: models.length });
  return (
    <div className="flex items-center gap-1 text-[11px] text-fg-subtle">
      <Tip label={error || t("engines.offersHint")}>
        <span className={cn(error && !loading && "text-status-warn")}>{words}</span>
      </Tip>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        disabled={loading}
        aria-label={t("engines.askAgain", { engine: name })}
        onClick={() => void loadModels(driver, true)}
        className="h-6 w-6 text-fg-subtle hover:text-fg"
      >
        <ArrowsClockwise className={cn("h-3 w-3", loading && "animate-spin")} />
      </Button>
    </div>
  );
}

function Choices({ driver, name, model, effort, unset, asks, disabled, onChange }: {
  driver: string;
  name: string;
  model: string;
  effort: "" | ReasoningEffort;
  /** Words for no choice of a model. */
  unset: string;
  /** The engine can be asked for its models now. */
  asks: boolean;
  disabled: boolean;
  onChange: (model: string, effort: "" | ReasoningEffort) => void;
}) {
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-1.5">
      <div className="grid grid-cols-1 gap-3 min-[520px]:grid-cols-2">
        <div className="flex flex-col gap-1">
          <Label className="text-[11px] font-medium text-fg-muted">{t("settings.apiModelLabel")}</Label>
          <BotModelPicker
            driver={driver}
            value={model}
            unset={unset}
            disabled={disabled}
            commitMode="blur"
            onChange={(next) => onChange(next, normalizeBotEffort(driver, next, effort))}
          />
        </div>
        <BotReasoningSelect
          driver={driver}
          model={model}
          value={effort}
          disabled={disabled}
          onChange={(next) => onChange(model, next)}
        />
      </div>
      {asks && <ModelsFrom driver={driver} name={name} />}
    </div>
  );
}

function Advanced({ open, children }: { open: boolean; children: ReactNode }) {
  const { t } = useI18n();
  return (
    <Collapsible defaultOpen={open} className="-my-1.5">
      <CollapsibleTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="-ml-1.5 h-7 gap-1 px-1.5 text-[11px] font-normal text-fg-muted hover:text-fg [&[data-state=closed]>svg]:-rotate-90"
        >
          <CaretDown className="h-3 w-3 transition-transform duration-150" />
          {t("settings.advanced")}
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent className="flex flex-col gap-3 pt-1.5">{children}</CollapsibleContent>
    </Collapsible>
  );
}

export function CliEngineRow({ engine, disabled, onOwn, onBin, onKeepMcp }: {
  engine: CliEngine;
  disabled: boolean;
  onOwn: (own: EngineDefault) => void;
  onBin: (bin: string) => void;
  onKeepMcp: (keep: boolean) => void;
}) {
  const { t } = useI18n();
  useCatalog();
  const { id, name, installed, own } = engine;
  const theirs = engineOwnModel(id);
  const effort = normalizeBotEffort(id, own.model, own.reasoning_effort);
  const parts = [
    own.model || theirs
      ? formatModelDisplayLabel(id, own.model || theirs)
      : t("engines.itsDefault"),
    effort && t(EFFORT_LABELS[effort]),
  ];
  return (
    <Row
      id={id}
      driver={id}
      name={name}
      state={installed ? parts.filter(Boolean).join(" · ") : t("settings.providerMissing")}
    >
      {installed && engine.login && (
        <p className="text-[11px] leading-relaxed text-fg-muted">
          {engine.untested && <span className="text-status-warn">{t("engines.untested")} </span>}
          {t("engines.signIn", { command: engine.login })}
        </p>
      )}
      {installed ? (
        <Choices
          driver={id}
          name={name}
          model={own.model}
          effort={own.reasoning_effort}
          unset={
            theirs
              ? t("engines.leaveNow", { model: formatModelDisplayLabel(id, theirs) })
              : t("engines.leave")
          }
          asks
          disabled={disabled}
          onChange={(model, reasoning_effort) => onOwn({ model, reasoning_effort })}
        />
      ) : (
        <p className="text-[11px] leading-relaxed text-fg-muted">
          {t("engines.missing", { bin: engine.defaultBin })}
        </p>
      )}
      <Advanced open={engine.bin.trim().length > 0}>
        <div className="flex flex-col gap-1">
          <Label htmlFor={`settings-${id}-bin`} className="text-[11px] font-medium text-fg-muted">
            {t("settings.customPath")}
          </Label>
          <Input
            id={`settings-${id}-bin`}
            value={engine.bin}
            disabled={disabled}
            onChange={(e) => onBin(e.target.value)}
            placeholder={engine.path || t("settings.providerPathPlaceholder", { bin: engine.defaultBin })}
            className="h-8 font-mono text-[11px]"
          />
        </div>
        {engine.keepMcp !== undefined && (
          <div className="flex items-center justify-between gap-2">
            <Label htmlFor={`settings-${id}-mcp`} className="text-[11px] font-normal text-fg-muted">
              {t("settings.providerKeepMcp")}
            </Label>
            <Switch
              id={`settings-${id}-mcp`}
              checked={engine.keepMcp}
              disabled={disabled}
              onCheckedChange={onKeepMcp}
            />
          </div>
        )}
      </Advanced>
    </Row>
  );
}

/** Engines that would work too, once they are installed. */
export function MoreEngines({ engines }: { engines: readonly AcpEngine[] }) {
  const { t } = useI18n();
  if (engines.length === 0) return null;
  return (
    <Collapsible className="-mt-2">
      <CollapsibleTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="h-7 gap-1 px-1.5 text-[11px] font-normal text-fg-muted hover:text-fg [&[data-state=closed]>svg]:-rotate-90"
        >
          <CaretDown className="h-3 w-3 transition-transform duration-150" />
          {t("engines.more", { count: engines.length })}
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent className="flex flex-col gap-2 px-1.5 pt-1.5">
        <p className="text-[11px] leading-relaxed text-fg-muted">{t("engines.moreHint")}</p>
        <div className="flex flex-wrap gap-1.5">
          {engines.map((e) => (
            <Tip key={e.id} label={`${e.vendor} · ${e.bins[0]}`}>
              <Badge variant="neutral">{e.name}</Badge>
            </Tip>
          ))}
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}

export function ApiEngineRow({ engine, disabled, onChange, onTest }: {
  engine: ApiEngine;
  disabled: boolean;
  onChange: (patch: Partial<ApiProviderConfig>) => void;
  onTest: () => void;
}) {
  const { t } = useI18n();
  const [showKey, setShowKey] = useState(false);
  useCatalog();
  const { id, driver, name, config, status, testing, result } = engine;
  const clearing = config.api_key === API_KEY_CLEAR_SENTINEL;
  const typed = !clearing && config.api_key.trim().length > 0;
  const saved = !clearing && status?.source === "saved" && Boolean(status.key_hint);
  const fromEnv = !clearing && Boolean(status?.source.startsWith("env:"));
  const hasKey = typed || (!clearing && Boolean(status?.configured));
  const ready = config.enabled && hasKey;
  const effort = normalizeBotEffort(driver, config.model, config.reasoning_effort);
  const usual = status?.default_model ?? "";
  const placeholder = clearing
    ? t("settings.apiKeyCleared")
    : saved
      ? t("settings.apiKeySavedHint", { hint: status?.key_hint ?? "" })
      : fromEnv
        ? t("settings.apiKeyEnvHint", { env: status?.source.slice(4) ?? engine.envVar })
        : t("settings.apiKeyPlaceholder");
  const showLabel = t(showKey ? "settings.apiKeyHide" : "settings.apiKeyShow");
  return (
    <Row
      id={id}
      driver={driver}
      name={name}
      state={
        ready
          ? [formatModelDisplayLabel(driver, config.model), effort && t(EFFORT_LABELS[effort])]
              .filter(Boolean)
              .join(" · ")
          : t(hasKey ? "settings.apiStatusDisabled" : "engines.noKey")
      }
    >
      <div className="flex items-center justify-between gap-2">
        <Label htmlFor={`api-enable-${id}`} className="text-[11px] font-medium text-fg-muted">
          {t("engines.use", { engine: name })}
        </Label>
        <Switch
          id={`api-enable-${id}`}
          checked={config.enabled}
          disabled={disabled}
          onCheckedChange={(enabled) => onChange({ enabled })}
        />
      </div>
      <div className="flex flex-col gap-1">
        <Label htmlFor={`api-key-${id}`} className="text-[11px] font-medium text-fg-muted">
          {t("settings.apiKeyLabel")}
        </Label>
        <div className="flex items-center gap-1.5">
          <Input
            id={`api-key-${id}`}
            type={showKey ? "text" : "password"}
            autoComplete="off"
            disabled={disabled}
            value={clearing ? "" : config.api_key}
            // Whoever enters the first key wants to use it.
            onChange={(e) =>
              onChange({ api_key: e.target.value, ...(hasKey ? {} : { enabled: true }) })
            }
            placeholder={placeholder}
            className="h-8 flex-1 font-mono text-[11px]"
          />
          {typed && (
            <Tip label={showLabel} side="top">
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="h-8 w-8 shrink-0"
                onClick={() => setShowKey(!showKey)}
                aria-label={showLabel}
              >
                {showKey ? <EyeSlash className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
              </Button>
            </Tip>
          )}
          {(saved || typed) && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={disabled}
              className="h-8 shrink-0 px-2 text-[11px]"
              onClick={() => onChange({ api_key: saved ? API_KEY_CLEAR_SENTINEL : "" })}
            >
              {t("settings.apiKeyClear")}
            </Button>
          )}
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={disabled || testing || !hasKey}
            onClick={onTest}
            className="h-8 shrink-0 text-[11px]"
          >
            {testing ? (
              <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <PlugCharging className="h-3.5 w-3.5" />
            )}
            {t(testing ? "settings.apiTesting" : "settings.apiTestConnection")}
          </Button>
        </div>
        {result && (
          <Badge variant={result.ok ? "ok" : "warn"} className="max-w-full self-start truncate text-[10px]">
            {result.ok
              ? t("settings.apiTestOk", { ms: result.latency_ms })
              : result.message || t("settings.apiTestFailed")}
          </Badge>
        )}
        <p className="text-[10px] text-fg-subtle">{t("settings.apiSecurityNote")}</p>
      </div>
      {hasKey && <Choices
        driver={driver}
        name={name}
        model={config.model === usual ? "" : config.model}
        effort={config.reasoning_effort}
        unset={
          usual
            ? t("model.defaultIs", { model: formatModelDisplayLabel(driver, usual) })
            : t("model.default")
        }
        // The kernel asks with the key that is saved.
        asks={!clearing && Boolean(status?.configured)}
        disabled={disabled}
        onChange={(model, reasoning_effort) =>
          onChange({ model: model || usual, reasoning_effort: reasoning_effort || "medium" })
        }
      />}
      <Advanced open={config.base_url.trim().length > 0}>
        <div className="flex flex-col gap-1">
          <Label htmlFor={`api-url-${id}`} className="text-[11px] font-medium text-fg-muted">
            {t("settings.apiBaseUrlLabel")}
          </Label>
          <Input
            id={`api-url-${id}`}
            disabled={disabled}
            value={config.base_url}
            onChange={(e) => onChange({ base_url: e.target.value })}
            placeholder={status?.default_base_url}
            className="h-8 font-mono text-[11px]"
          />
        </div>
      </Advanced>
    </Row>
  );
}
