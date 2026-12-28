import { ConversationEmptyState } from "./ai/conversation";
import { TomoLogo } from "./TomoLogo";
import { Popover, PopoverTrigger, PopoverContent } from "./ui/popover";
import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowUp,
  Plus,
  CaretDown,
  FlowArrow,
  GitBranch,
  Lock,
  ShieldCheck,
  SpinnerGap,
  Stop,
  TerminalWindow,
} from "@phosphor-icons/react";
import type {
  CreateTaskBody,
  DriverChoice,
  SandboxChoice,
  UserSettings,
  ViewsSnapshot,
  WorkflowPreset,
} from "@/lib/types";
import { translateDriver, useI18n } from "@/lib/i18n";
import { API_PROVIDER_IDS, getEnabledBots } from "@/lib/bots";
import { getAllWorkItemsList } from "@/lib/selectors";
import { COLLAPSE_TRANSITION } from "@/lib/motion";
import { cn, deriveTitle, formatArgs, parseArgs, shortRef } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Badge } from "@/components/ui/badge";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Collapsible, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Tip } from "@/components/ui/tooltip";
import {
  Plan,
  PlanContent,
  PlanDescription,
  PlanHeader,
  PlanTitle,
  PlanTrigger,
} from "@/components/ai/plan";
import { Suggestion, Suggestions } from "@/components/ai/suggestion";

interface ComposerProps {
  views: ViewsSnapshot | null;
  settings: UserSettings | null;
  hasToken: boolean;
  busy: boolean;
  initialDependsOn?: number[];
  onSubmit: (body: CreateTaskBody) => Promise<void>;
  onSubmitFullstackDag: (
    stage1: CreateTaskBody,
    stage2: CreateTaskBody,
  ) => Promise<void>;
  /** Cancels a launch in progress. `onSubmit` must then reject, so the draft is restored. */
  onStop?: () => void;
}

/** Puts an unsent draft back without losing text typed since. */
function restoreText(draft: string, separator: string) {
  return (current: string) =>
    current.trim() && draft.trim()
      ? `${draft}${separator}${current}`
      : draft || current;
}

function combinePrefix(prefix: string, prompt: string): string {
  const p = prefix.trim();
  const body = prompt.trim();
  if (!p) return body;
  if (!body) return p;
  return `${p}\n\n${body}`;
}

export function Composer({
  views,
  settings,
  hasToken,
  busy,
  initialDependsOn = [],
  onSubmit,
  onSubmitFullstackDag,
  onStop,
}: ComposerProps) {
  const { t } = useI18n();
  const [submitting, setSubmitting] = useState(false);
  const isLaunching = busy || submitting;

  const [title, setTitle] = useState("");
  const [prompt, setPrompt] = useState("");
  const [stage2Title, setStage2Title] = useState("");
  const [stage2Prompt, setStage2Prompt] = useState("");
  const [driver, setDriver] = useState<DriverChoice>(
    settings?.default_driver ?? "claude",
  );
  const [sandbox, setSandbox] = useState<SandboxChoice>(
    settings?.default_sandbox_tier ?? "native",
  );
  const [advancedOpen, setAdvancedOpen] = useState(initialDependsOn.length > 0);
  const [verifyProgram, setVerifyProgram] = useState(
    settings?.default_verify_program ?? "",
  );
  const [verifyArgs, setVerifyArgs] = useState(
    formatArgs(settings?.default_verify_args ?? []),
  );
  const [dependsOn, setDependsOn] = useState<number[]>(initialDependsOn);
  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(null);
  const [selectedBotId, setSelectedBotId] = useState<string | null>(null);
  const [compareBotId, setCompareBotId] = useState<string | null>(null);
  const [stage2BotId, setStage2BotId] = useState<string | null>(null);
  const appliedSettingsRef = useRef<string | null>(null);

  const enabledBots = useMemo(() => getEnabledBots(settings), [settings]);

  const pickBotForDriver = (targetDriver: string, excludeId?: string) =>
    enabledBots.find((b) => b.driver === targetDriver && b.id !== excludeId) ??
    null;

  const isCompareDriver = driver === "compare";
  const primaryBot = useMemo(() => {
    const explicit = enabledBots.find((b) => b.id === selectedBotId) ?? null;
    if (isCompareDriver) {
      return explicit ?? enabledBots[0] ?? null;
    }
    if (explicit && explicit.driver === driver) {
      return explicit;
    }
    return enabledBots.find((b) => b.driver === driver) ?? null;
  }, [enabledBots, selectedBotId, driver, isCompareDriver]);

  const secondBot = useMemo(() => {
    const explicitId = compareBotId ?? stage2BotId;
    const explicit = explicitId
      ? (enabledBots.find((b) => b.id === explicitId) ?? null)
      : null;
    if (explicit && explicit.id !== primaryBot?.id) {
      return explicit;
    }
    if (isCompareDriver) {
      const wantDriver = primaryBot?.driver === "codex" ? "claude" : "codex";
      return (
        enabledBots.find(
          (b) => b.driver === wantDriver && b.id !== primaryBot?.id,
        ) ??
        enabledBots.find((b) => b.id !== primaryBot?.id) ??
        null
      );
    }
    return enabledBots.find((b) => b.id !== primaryBot?.id) ?? primaryBot;
  }, [enabledBots, compareBotId, stage2BotId, primaryBot, isCompareDriver]);

  const syncBotsForDriver = (nextDriver: DriverChoice) => {
    if (nextDriver === "compare") {
      const first = pickBotForDriver("claude");
      const second = pickBotForDriver("codex", first?.id);
      setSelectedBotId(first?.id ?? null);
      setCompareBotId(second?.id ?? null);
    } else {
      setSelectedBotId(pickBotForDriver(nextDriver)?.id ?? null);
      setCompareBotId(null);
    }
  };

  const handleDriverChange = (nextDriver: DriverChoice) => {
    setDriver(nextDriver);
    syncBotsForDriver(nextDriver);
  };

  const enabledWorkflows = useMemo<WorkflowPreset[]>(
    () => (settings?.workflows ?? []).filter((w) => w.enabled),
    [settings?.workflows],
  );

  const activePreset = useMemo<WorkflowPreset | null>(
    () => enabledWorkflows.find((w) => w.id === selectedPresetId) ?? null,
    [enabledWorkflows, selectedPresetId],
  );

  // Sync defaults from loaded settings without clobbering mid-edit typing.
  useEffect(() => {
    if (!settings) return;
    const key = JSON.stringify({
      d: settings.default_driver,
      s: settings.default_sandbox_tier,
      vp: settings.default_verify_program,
      va: settings.default_verify_args,
    });
    if (appliedSettingsRef.current === key) return;
    appliedSettingsRef.current = key;
    if (!activePreset) {
      setDriver(settings.default_driver);
      syncBotsForDriver(settings.default_driver);
      setSandbox(settings.default_sandbox_tier);
      if (!verifyProgram.trim()) {
        setVerifyProgram(settings.default_verify_program);
        setVerifyArgs(formatArgs(settings.default_verify_args));
      }
    }
  }, [settings, activePreset, verifyProgram]);

  // Clear preset selection if it was disabled in Settings.
  useEffect(() => {
    if (
      selectedPresetId &&
      !enabledWorkflows.some((w) => w.id === selectedPresetId)
    ) {
      setSelectedPresetId(null);
    }
  }, [selectedPresetId, enabledWorkflows]);

  useEffect(() => {
    setDependsOn(initialDependsOn);
    if (initialDependsOn.length > 0) {
      setAdvancedOpen(true);
    }
  }, [initialDependsOn]);

  const workItems = getAllWorkItemsList(views);
  const targetRef = views ? shortRef(views.default_target_ref) : "main";

  const toggleDep = (id: number) => {
    setDependsOn((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const applyPreset = (preset: WorkflowPreset | null) => {
    if (!preset) {
      setSelectedPresetId(null);
      const nextDriver = settings?.default_driver ?? "claude";
      setDriver(nextDriver);
      syncBotsForDriver(nextDriver);
      setVerifyProgram(settings?.default_verify_program ?? "");
      setVerifyArgs(formatArgs(settings?.default_verify_args ?? []));
      return;
    }
    setSelectedPresetId(preset.id);
    const nextDriver: DriverChoice =
      preset.mode === "compare" ? "compare" : preset.driver;
    setDriver(nextDriver);
    syncBotsForDriver(nextDriver);
    if (preset.verify_program.trim()) {
      setVerifyProgram(preset.verify_program);
      setVerifyArgs(formatArgs(preset.verify_args));
    } else {
      setVerifyProgram(settings?.default_verify_program ?? "");
      setVerifyArgs(formatArgs(settings?.default_verify_args ?? []));
    }
    if (preset.mode === "fullstack_dag" && !stage2Title.trim()) {
      const nextStage2 =
        preset.builtin &&
        preset.second_stage_title.trim().toLowerCase() ===
          "frontend integration"
          ? t("composer.stage2DefaultTitle")
          : preset.second_stage_title || "";
      setStage2Title(nextStage2);
    }
  };

  const isDagMode = activePreset?.mode === "fullstack_dag";
  const effectiveCompare =
    driver === "compare" || activePreset?.mode === "compare";
  const canSubmit = isDagMode
    ? Boolean(prompt.trim() && stage2Prompt.trim())
    : Boolean(prompt.trim());

  const buildVerifyRecipe = () =>
    verifyProgram.trim()
      ? {
          program: verifyProgram.trim(),
          args: parseArgs(verifyArgs),
        }
      : null;

  /** Clears the form right away and puts the draft back when the launch fails. */
  const launch = async (send: () => Promise<void>) => {
    const draft = { title, prompt, stage2Title, stage2Prompt, dependsOn };
    setTitle("");
    setPrompt("");
    if (isDagMode) {
      setStage2Title("");
      setStage2Prompt("");
    }
    setDependsOn([]);
    setSubmitting(true);
    try {
      await send();
    } catch {
      // The caller already reported the error.
      setTitle((current) => current || draft.title);
      setPrompt(restoreText(draft.prompt, "\n\n"));
      if (isDagMode) {
        setStage2Title((current) => current || draft.stage2Title);
        setStage2Prompt(restoreText(draft.stage2Prompt, "\n\n"));
      }
      setDependsOn((current) =>
        Array.from(new Set([...draft.dependsOn, ...current])),
      );
    } finally {
      setSubmitting(false);
    }
  };

  const handleSubmit = async () => {
    if (!canSubmit || !hasToken || isLaunching) return;

    const verifyRecipe = buildVerifyRecipe();
    const autoReview = Boolean(activePreset?.auto_review);

    if (isDagMode && activePreset) {
      const s1Prompt = combinePrefix(activePreset.prompt_prefix, prompt);
      const s2Prompt = combinePrefix(
        activePreset.second_stage_prompt_prefix,
        stage2Prompt,
      );
      const s1Title = title.trim() || deriveTitle(prompt);
      const s2Title =
        stage2Title.trim() ||
        (activePreset.builtin &&
        activePreset.second_stage_title.trim().toLowerCase() ===
          "frontend integration"
          ? t("composer.stage2DefaultTitle")
          : activePreset.second_stage_title.trim()) ||
        deriveTitle(stage2Prompt);
      const stageDriver = driver === "compare" ? "claude" : driver;

      const buildComparePayload = () => {
        const b1 = primaryBot ?? pickBotForDriver("claude");
        const b2 =
          secondBot && secondBot.id !== b1?.id
            ? secondBot
            : pickBotForDriver(
                b1?.driver === "codex" ? "claude" : "codex",
                b1?.id,
              );
        if (b1 && b2 && b1.id !== b2.id) {
          return {
            driver: b1.driver,
            drivers: [b1.driver, b2.driver],
            bot_ids: [b1.id, b2.id],
          };
        }
        return {
          driver: "claude",
          drivers: ["claude", "codex"],
          bot_ids: undefined as string[] | undefined,
        };
      };

      const stage1Compare = driver === "compare" ? buildComparePayload() : null;
      const stage1SingleBot =
        driver !== "compare" && primaryBot && primaryBot.driver === driver
          ? primaryBot
          : null;

      const stage1Body: CreateTaskBody = {
        title: s1Title,
        prompt: s1Prompt,
        driver: stage1Compare ? undefined : stageDriver,
        drivers: stage1Compare?.drivers,
        bot_ids: stage1Compare
          ? stage1Compare.bot_ids
          : stage1SingleBot
            ? [stage1SingleBot.id]
            : undefined,
        best_of_n: stage1Compare ? 2 : 1,
        sandbox_tier: sandbox,
        depends_on: dependsOn.length > 0 ? dependsOn : undefined,
        verify_recipe: verifyRecipe,
        auto_review: autoReview || undefined,
      };
      const stage2Body: CreateTaskBody = {
        title: s2Title,
        prompt: s2Prompt,
        driver: stage1Compare ? undefined : (secondBot?.driver ?? stageDriver),
        drivers: stage1Compare?.drivers,
        bot_ids: stage1Compare
          ? stage1Compare.bot_ids
          : secondBot
            ? [secondBot.id]
            : undefined,
        best_of_n: stage1Compare ? 2 : 1,
        sandbox_tier: sandbox,
        verify_recipe: verifyRecipe,
        auto_review: autoReview || undefined,
      };

      await launch(() => onSubmitFullstackDag(stage1Body, stage2Body));
      return;
    }

    const finalPrompt = activePreset
      ? combinePrefix(activePreset.prompt_prefix, prompt)
      : prompt.trim();
    const finalTitle = title.trim() || deriveTitle(prompt);

    const compareSpec = effectiveCompare
      ? (() => {
          const b1 = primaryBot ?? pickBotForDriver("claude");
          const b2 =
            secondBot && secondBot.id !== b1?.id
              ? secondBot
              : pickBotForDriver(
                  b1?.driver === "codex" ? "claude" : "codex",
                  b1?.id,
                );
          if (b1 && b2 && b1.id !== b2.id) {
            return {
              driver: b1.driver,
              drivers: [b1.driver, b2.driver],
              bot_ids: [b1.id, b2.id],
            };
          }
          return {
            driver: "claude",
            drivers: ["claude", "codex"],
            bot_ids: undefined as string[] | undefined,
          };
        })()
      : null;

    const singleMatchedBot =
      !effectiveCompare && primaryBot && primaryBot.driver === driver
        ? primaryBot
        : null;

    const body: CreateTaskBody = {
      title: finalTitle,
      prompt: finalPrompt,
      driver: compareSpec ? undefined : driver,
      drivers: compareSpec?.drivers,
      bot_ids: compareSpec
        ? compareSpec.bot_ids
        : singleMatchedBot
          ? [singleMatchedBot.id]
          : undefined,
      best_of_n: effectiveCompare ? 2 : 1,
      sandbox_tier: sandbox,
      depends_on: dependsOn.length > 0 ? dependsOn : undefined,
      verify_recipe: verifyRecipe,
      auto_review: autoReview || undefined,
    };

    await launch(() => onSubmit(body));
  };

  return (
    <div className="flex h-full w-full min-w-0 flex-col overflow-y-auto p-4 sm:p-6 thin-scroll">
      <div className="mx-auto flex min-h-full w-full max-w-3xl flex-col gap-4">
        <div className="flex items-center gap-2 text-xs text-muted-foreground">
          <GitBranch size={14} />
          <span className="font-mono">{targetRef}</span> ·{" "}
          {t("composer.eyebrow")}
        </div>
        <ConversationEmptyState
          className="flex-1"
          icon={
            <TomoLogo
              size={40}
              className="rounded-xl ring-0 dark:bg-secondary"
            />
          }
          title={t("composer.title")}
          description={t("composer.subtitle")}
        />
        <div className="rounded-3xl border border-border bg-card px-4 pt-3 pb-2.5 shadow-sm focus-within:border-border-strong">
          <AnimatePresence mode="wait" initial={false}>
            {isDagMode ? (
              <motion.div
                key="dag-mode"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: "auto" }}
                exit={{ opacity: 0, height: 0 }}
                transition={COLLAPSE_TRANSITION}
                className="flex flex-col divide-y divide-border overflow-hidden"
              >
                {/* Stage 1: Backend */}
                <div className="flex flex-col gap-2 px-4 py-3">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[11px] font-semibold text-fg">
                      {t("composer.stage1Label")}
                    </span>
                    {activePreset?.auto_review && (
                      <Badge variant="accent">
                        {t("composer.autoReviewBadge")}
                      </Badge>
                    )}
                  </div>
                  <Input
                    value={title}
                    onChange={(e) => setTitle(e.target.value)}
                    placeholder={t("composer.stage1TitlePlaceholder")}
                    className="border-border bg-bg-base/50 text-xs font-medium"
                    aria-label={t("composer.stage1Label")}
                  />
                  <Textarea
                    value={prompt}
                    onChange={(e) => setPrompt(e.target.value)}
                    placeholder={t("composer.stage1PromptPlaceholder")}
                    className="min-h-[84px] border-border bg-bg-base/50 text-[13px] leading-relaxed"
                    aria-label={t("composer.stage1PromptPlaceholder")}
                    onKeyDown={(e) => {
                      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                        e.preventDefault();
                        void handleSubmit();
                      }
                    }}
                  />
                </div>

                {/* Stage 2: Frontend */}
                <div className="flex flex-col gap-2 px-4 py-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] font-semibold text-fg">
                      {t("composer.stage2Label")}
                    </span>
                    <span className="inline-flex items-center gap-1 text-[10px] text-fg-subtle">
                      <FlowArrow className="h-3 w-3" />
                      {t("composer.stage2Hint")}
                    </span>
                  </div>
                  <Input
                    value={stage2Title}
                    onChange={(e) => setStage2Title(e.target.value)}
                    placeholder={t("composer.stage2TitlePlaceholder")}
                    className="border-border bg-bg-base/50 text-xs font-medium"
                    aria-label={t("composer.stage2Label")}
                  />
                  <Textarea
                    value={stage2Prompt}
                    onChange={(e) => setStage2Prompt(e.target.value)}
                    placeholder={t("composer.stage2PromptPlaceholder")}
                    className="min-h-[84px] border-border bg-bg-base/50 text-[13px] leading-relaxed"
                    aria-label={t("composer.stage2PromptPlaceholder")}
                    onKeyDown={(e) => {
                      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                        e.preventDefault();
                        void handleSubmit();
                      }
                    }}
                  />
                </div>
              </motion.div>
            ) : (
              <motion.div
                key="single-mode"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={COLLAPSE_TRANSITION}
              >
                <div className="pb-1">
                  <div className="flex items-center gap-2">
                    <Input
                      value={title}
                      onChange={(e) => setTitle(e.target.value)}
                      placeholder={t("composer.titlePlaceholder")}
                      className="flex-1 border-transparent bg-transparent px-0 text-xs font-medium focus-visible:border-transparent focus-visible:ring-0"
                      aria-label={t("composer.titleAria")}
                    />
                    {activePreset?.auto_review && (
                      <Badge variant="accent">
                        {t("composer.autoReviewBadge")}
                      </Badge>
                    )}
                  </div>
                </div>

                <div className="py-1">
                  <Textarea
                    value={prompt}
                    onChange={(e) => setPrompt(e.target.value)}
                    placeholder={t("composer.promptPlaceholder")}
                    className="min-h-[60px] border-transparent bg-transparent px-0 py-0 text-[13px] leading-relaxed focus-visible:border-transparent focus-visible:ring-0"
                    aria-label={t("composer.promptAria")}
                    onKeyDown={(e) => {
                      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                        e.preventDefault();
                        void handleSubmit();
                      }
                    }}
                  />
                </div>
              </motion.div>
            )}
          </AnimatePresence>

          <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen}>
            <div className="flex items-end gap-2 pt-2">
              <Tip label={t("composer.advancedOptions")}>
                <CollapsibleTrigger asChild>
                  <Button
                    variant="outline"
                    size="icon"
                    data-no-press-scale
                    aria-label={t("composer.advancedOptions")}
                    className="rounded-full border-border-strong data-[state=open]:bg-secondary"
                  >
                    <Plus
                      size={16}
                      className={cn(
                        "transition-transform",
                        advancedOpen && "rotate-45",
                      )}
                    />
                  </Button>
                </CollapsibleTrigger>
              </Tip>
              <div className="ml-auto flex min-w-0 flex-wrap items-center justify-end gap-1.5">
                {enabledBots.length > 0 && (
                  <Popover>
                    <PopoverTrigger asChild>
                      <Button
                        variant="outline"
                        className="max-w-full rounded-full border-border-strong text-muted-foreground"
                        aria-label={t("bot.pickBot")}
                      >
                        {primaryBot && (
                          <BotAvatar avatar={primaryBot.avatar} size={18} />
                        )}
                        <span className="truncate">
                          {primaryBot?.name ?? t("bot.pickBot")}
                          {(effectiveCompare || isDagMode) &&
                            secondBot &&
                            " + " + secondBot.name}
                        </span>
                        <CaretDown size={13} />
                      </Button>
                    </PopoverTrigger>
                    <PopoverContent
                      side="top"
                      className="max-h-[50vh] w-72 overflow-auto rounded-xl p-3"
                    >
                      {/* Bot teammate assignment row */}
                      <div className="flex w-full min-w-0 flex-wrap items-center gap-1.5">
                        <span className="mr-0.5 shrink-0 whitespace-nowrap text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                          {isDagMode
                            ? t("bot.dagHandoff")
                            : effectiveCompare
                              ? t("bot.compareBots")
                              : t("bot.pickBot")}
                        </span>
                        {enabledBots.map((bot) => {
                          const isPrimary = primaryBot?.id === bot.id;
                          const isSecond =
                            (effectiveCompare || isDagMode) &&
                            secondBot?.id === bot.id &&
                            bot.id !== primaryBot?.id;
                          return (
                            <Button
                              variant="ghost"
                              key={bot.id}
                              type="button"
                              onClick={() => {
                                if (isDagMode) {
                                  if (!isPrimary) {
                                    setStage2BotId(bot.id);
                                  }
                                  return;
                                }
                                if (effectiveCompare && !isPrimary) {
                                  setCompareBotId(bot.id);
                                  return;
                                }
                                setSelectedBotId(bot.id);
                                if (driver !== "compare") {
                                  setDriver(bot.driver);
                                }
                                setSandbox(bot.sandbox_tier);
                              }}
                              className={cn(
                                "h-auto justify-start whitespace-normal p-0 press-scale inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full border pl-1 pr-2.5 text-[11px] font-medium whitespace-nowrap",
                                isPrimary
                                  ? "border-accent/55 bg-accent-soft text-fg"
                                  : isSecond
                                    ? "border-border-strong bg-bg-elevated text-fg"
                                    : "border-border bg-bg-surface text-fg-muted hover:border-border-strong hover:text-fg",
                              )}
                            >
                              <BotAvatar avatar={bot.avatar} size={18} />
                              <span>{bot.name}</span>
                              <span className="text-[10px] text-fg-subtle">
                                {bot.role}
                              </span>
                            </Button>
                          );
                        })}
                        {(effectiveCompare || isDagMode) &&
                          primaryBot &&
                          secondBot && (
                            <span className="ml-1 inline-flex items-center gap-1 rounded-full border border-border bg-bg-base px-2 py-0.5 text-[10px] text-fg-muted">
                              <span>{primaryBot.name}</span>
                              <span>{isDagMode ? "→" : "+"}</span>
                              <span>{secondBot.name}</span>
                            </span>
                          )}
                      </div>
                    </PopoverContent>
                  </Popover>
                )}
                <div className="min-w-0 max-w-full">
                  <Select
                    value={driver}
                    onValueChange={(v) => handleDriverChange(v as DriverChoice)}
                  >
                    <SelectTrigger
                      className="max-w-[min(170px,100%)] rounded-full border-border-strong bg-transparent text-muted-foreground"
                      aria-label={t("composer.driverAria")}
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectGroup>
                        <SelectLabel>{t("settings.groupCli")}</SelectLabel>
                        <SelectItem value="claude">
                          {t("composer.driverClaude")}
                        </SelectItem>
                        <SelectItem value="codex">
                          {t("composer.driverCodex")}
                        </SelectItem>
                        <SelectItem value="compare">
                          {t("composer.driverCompare")}
                        </SelectItem>
                      </SelectGroup>
                      <SelectGroup>
                        <SelectLabel>{t("settings.groupApi")}</SelectLabel>
                        {API_PROVIDER_IDS.map((id) => (
                          <SelectItem key={id} value={id}>
                            {translateDriver(t, id)}
                          </SelectItem>
                        ))}
                      </SelectGroup>
                    </SelectContent>
                  </Select>
                </div>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <Tip
                  label={
                    !hasToken
                      ? t("common.readonlyTooltip")
                      : isLaunching
                        ? onStop
                          ? t("chat.stop")
                          : t("composer.launching")
                        : t("composer.runShortcut")
                  }
                >
                  <span>
                    {isLaunching && onStop && hasToken ? (
                      <Button
                        type="button"
                        variant="danger"
                        size="icon"
                        className="rounded-full"
                        aria-label={t("chat.stop")}
                        onClick={onStop}
                      >
                        <Stop className="h-3.5 w-3.5" weight="fill" />
                      </Button>
                    ) : (
                      <Button
                        variant="default"
                        size="icon"
                        className="rounded-full"
                        disabled={!hasToken || !canSubmit || isLaunching}
                        onClick={() => void handleSubmit()}
                      >
                        {!hasToken ? (
                          <Lock className="h-3.5 w-3.5" />
                        ) : isLaunching ? (
                          <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <ArrowUp className="h-3.5 w-3.5" weight="bold" />
                        )}
                        <span className="sr-only">
                          {isLaunching
                            ? t("composer.launching")
                            : isDagMode
                              ? t("composer.launchDag")
                              : effectiveCompare
                                ? t("composer.compareRun")
                                : t("composer.startTask")}
                        </span>
                      </Button>
                    )}
                  </span>
                </Tip>
              </div>
            </div>

            <div className="flex flex-wrap gap-2">
              {verifyProgram.trim() && (
                <Badge variant="info">{t("composer.verifyRecipeBadge")}</Badge>
              )}
              {dependsOn.length > 0 && (
                <Badge variant="accent">
                  {dependsOn.length === 1
                    ? t("composer.depsBadge", { count: dependsOn.length })
                    : t("composer.depsBadgePlural", {
                        count: dependsOn.length,
                      })}
                </Badge>
              )}
            </div>
            <AnimatePresence initial={false}>
              {advancedOpen && (
                <motion.div
                  key="advanced-body"
                  initial={{ height: 0, opacity: 0 }}
                  animate={{ height: "auto", opacity: 1 }}
                  exit={{ height: 0, opacity: 0 }}
                  transition={COLLAPSE_TRANSITION}
                  className="overflow-hidden"
                >
                  <div className="flex flex-col gap-3 pb-1 pt-3">
                    {/* Optional workflow preset bar (hidden completely if all disabled) */}
                    {enabledWorkflows.length > 0 && (
                      <div className="flex w-full min-w-0 flex-wrap items-center gap-1.5">
                        <span className="mr-0.5 shrink-0 whitespace-nowrap text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                          {t("composer.presetsLabel")}
                        </span>
                        <Button
                          variant="ghost"
                          type="button"
                          onClick={() => applyPreset(null)}
                          className={cn(
                            "h-auto justify-start whitespace-normal p-0 inline-flex h-7 shrink-0 items-center rounded-full border px-2.5 text-[11px] font-medium whitespace-nowrap transition-colors",
                            activePreset === null
                              ? "border-border-strong bg-bg-elevated text-fg"
                              : "border-border bg-bg-surface text-fg-muted hover:border-border-strong hover:text-fg",
                          )}
                        >
                          {t("common.none")}
                        </Button>
                        {enabledWorkflows.map((wf) => {
                          const selected = activePreset?.id === wf.id;
                          return (
                            <Button
                              variant="ghost"
                              key={wf.id}
                              type="button"
                              onClick={() => applyPreset(wf)}
                              title={wf.description || wf.name}
                              className={cn(
                                "h-auto justify-start whitespace-normal p-0 inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full border px-2.5 text-[11px] font-medium whitespace-nowrap transition-colors",
                                selected
                                  ? "border-accent/55 bg-accent-soft text-accent"
                                  : "border-border bg-bg-surface text-fg-muted hover:border-border-strong hover:text-fg",
                              )}
                            >
                              {wf.mode === "fullstack_dag" && (
                                <FlowArrow className="h-3 w-3 shrink-0" />
                              )}
                              <span>{wf.name}</span>
                              {wf.auto_review && (
                                <span className="rounded bg-bg-base/70 px-1 py-px text-[9px] uppercase tracking-wide text-fg-muted">
                                  {t("composer.autoReviewBadge")}
                                </span>
                              )}
                            </Button>
                          );
                        })}
                      </div>
                    )}

                    {!prompt.trim() && !isDagMode && (
                      <Suggestions className="flex-wrap">
                        {[
                          t("ai.suggestComposer1"),
                          t("ai.suggestComposer2"),
                          t("ai.suggestComposer3"),
                        ].map((s) => (
                          <Suggestion
                            key={s}
                            suggestion={s}
                            onClick={(val) => setPrompt(val)}
                          />
                        ))}
                      </Suggestions>
                    )}
                    <div className="w-[112px] sm:w-[120px]">
                      <Select
                        value={sandbox}
                        onValueChange={(v) => setSandbox(v as SandboxChoice)}
                      >
                        <SelectTrigger aria-label={t("composer.sandboxAria")}>
                          <ShieldCheck className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="native">
                            {t("composer.sandboxNative")}
                          </SelectItem>
                          <SelectItem value="local">
                            {t("composer.sandboxLocal")}
                          </SelectItem>
                        </SelectContent>
                      </Select>
                    </div>

                    <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                      <div className="flex flex-col gap-1">
                        <label
                          htmlFor="verify-program"
                          className="flex items-center gap-1.5 text-[11px] font-medium text-fg-muted"
                        >
                          <TerminalWindow className="h-3.5 w-3.5" />
                          {t("composer.verifyExecutable")}
                        </label>
                        <Input
                          id="verify-program"
                          value={verifyProgram}
                          onChange={(e) => setVerifyProgram(e.target.value)}
                          placeholder="cargo"
                          className="font-mono"
                        />
                      </div>
                      <div className="flex flex-col gap-1">
                        <label
                          htmlFor="verify-args"
                          className="text-[11px] font-medium text-fg-muted"
                        >
                          {t("composer.verifyArguments")}
                        </label>
                        <Input
                          id="verify-args"
                          value={verifyArgs}
                          onChange={(e) => setVerifyArgs(e.target.value)}
                          placeholder="test --workspace"
                          className="font-mono"
                        />
                      </div>
                    </div>

                    {workItems.length > 0 && (
                      <div className="flex flex-col gap-1.5">
                        <div className="text-[11px] font-medium text-fg-muted">
                          {t("composer.dependsOn")}
                        </div>
                        <div className="flex max-h-28 flex-wrap gap-1.5 overflow-y-auto thin-scroll">
                          {workItems.map((wi) => {
                            const selected = dependsOn.includes(wi.id);
                            return (
                              <Button
                                variant="ghost"
                                key={wi.id}
                                type="button"
                                onClick={() => toggleDep(wi.id)}
                                className={cn(
                                  "h-auto justify-start whitespace-normal p-0 press-scale inline-flex items-center gap-1.5 rounded-md border px-2 py-1 text-[11px]",
                                  selected
                                    ? "border-accent bg-accent-soft text-accent"
                                    : "border-border bg-bg-elevated text-fg-muted hover:border-border-strong hover:text-fg",
                                )}
                              >
                                <span className="font-mono">#{wi.id}</span>
                                <span className="max-w-[160px] truncate">
                                  {wi.title}
                                </span>
                              </Button>
                            );
                          })}
                        </div>
                      </div>
                    )}
                  </div>
                </motion.div>
              )}
            </AnimatePresence>
          </Collapsible>
        </div>

        {/* Starter suggestions when empty OR live 2-stage DAG Plan preview */}
        {isDagMode ? (
          <Plan defaultOpen>
            <PlanHeader>
              <div className="min-w-0 flex-1">
                <PlanTitle>{t("ai.planDagTitle")}</PlanTitle>
                <PlanDescription>{t("ai.planDagDesc")}</PlanDescription>
              </div>
              <PlanTrigger />
            </PlanHeader>
            <PlanContent className="flex flex-col gap-2">
              <div className="flex items-center gap-2 text-xs text-fg">
                {primaryBot && (
                  <BotAvatar avatar={primaryBot.avatar} size={18} />
                )}
                <span className="font-medium">
                  1. {title.trim() || t("composer.stage1Label")}
                </span>
                {primaryBot && (
                  <span className="text-[11px] text-fg-subtle">
                    ({primaryBot.name})
                  </span>
                )}
              </div>
              <div className="flex items-center gap-2 text-xs text-fg">
                {secondBot && <BotAvatar avatar={secondBot.avatar} size={18} />}
                <span className="font-medium">
                  2. {stage2Title.trim() || t("composer.stage2DefaultTitle")}
                </span>
                {secondBot && (
                  <span className="text-[11px] text-fg-subtle">
                    ({secondBot.name})
                  </span>
                )}
              </div>
            </PlanContent>
          </Plan>
        ) : null}
      </div>
    </div>
  );
}
