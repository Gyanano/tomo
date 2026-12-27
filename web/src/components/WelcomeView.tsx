import { useEffect, useState } from "react";
import { motion } from "motion/react";
import {
  ArrowCounterClockwise,
  ArrowLeft,
  ArrowRight,
  CaretDown,
  CheckCircle,
  FolderOpen,
  GearSix,
  Sparkle,
  Trash,
  WarningCircle,
} from "@phosphor-icons/react";
import { TomoLogo } from "./TomoLogo";
import { BotAvatar } from "./BotAvatar";
import { translateDriver, useI18n } from "@/lib/i18n";
import { getInstalledRealProviders } from "@/lib/bots";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { Tip } from "@/components/ui/tooltip";

interface WelcomeViewProps {
  recentRepos: string[];
  openingPath: string | null;
  errorMessage?: string | null;
  onRetry?: () => void;
  onPickFolder: () => void;
  onOpenRepo: (repoPath: string) => void;
  onRemoveRecent: (repoPath: string) => void;
}

function repoBasename(p: string): string {
  const parts = p.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? p;
}

/** Honest boot-failure recovery page shown only if the local workbench daemon failed to start. */
export function WelcomeView({
  recentRepos,
  openingPath,
  errorMessage,
  onRetry,
  onPickFolder,
  onOpenRepo,
  onRemoveRecent,
}: WelcomeViewProps) {
  const { t } = useI18n();
  const isBusy = openingPath !== null;

  return (
    <div className="flex h-full w-full flex-col bg-bg-base text-fg">
      <div
        data-tauri-drag-region
        className="h-10 w-full shrink-0 select-none"
      />
      <div className="flex flex-1 flex-col items-center justify-center px-6 pb-12">
        <div className="flex w-full max-w-md flex-col items-center gap-6">
          <div className="flex flex-col items-center gap-2.5 text-center">
            <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-status-warn/40 bg-status-warn/10 text-status-warn">
              <WarningCircle className="h-6 w-6" />
            </div>
            <h1 className="text-lg font-semibold tracking-tight text-fg">
              {t("onboarding.bootFailedTitle")}
            </h1>
            <p className="max-w-sm text-xs leading-relaxed text-fg-muted">
              {errorMessage || t("onboarding.bootFailedDesc")}
            </p>
          </div>

          <div className="flex w-full max-w-xs items-center gap-2">
            {onRetry && (
              <Button
                className="flex-1"
                disabled={isBusy}
                onClick={onRetry}
              >
                <ArrowCounterClockwise className="h-4 w-4" />
                {t("onboarding.retryBoot")}
              </Button>
            )}
            <Button
              variant="outline"
              className="flex-1"
              disabled={isBusy}
              onClick={onPickFolder}
            >
              <FolderOpen className="h-4 w-4" />
              {t("desktop.openRepository")}
            </Button>
          </div>

          {recentRepos.length > 0 && (
            <div className="w-full">
              <div className="mb-2 px-1 text-[11px] font-medium text-fg-subtle">
                {t("desktop.recentRepos")}
              </div>
              <Card className="max-h-48 divide-y divide-border overflow-y-auto thin-scroll">
                {recentRepos.map((repo) => (
                  <div
                    key={repo}
                    className="group flex items-center gap-2 px-3 py-2"
                  >
                    <Button
                      variant="ghost"
                      disabled={isBusy}
                      className="h-auto min-w-0 flex-1 flex-col items-start gap-0.5 px-1 py-1 text-left"
                      onClick={() => onOpenRepo(repo)}
                    >
                      <span className="w-full truncate text-xs font-medium text-fg">
                        {repoBasename(repo)}
                      </span>
                      <span className="w-full truncate font-mono text-[10px] text-fg-subtle">
                        {repo}
                      </span>
                    </Button>
                    <Tip label={t("desktop.removeRecent")} side="left">
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        disabled={isBusy}
                        className="opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
                        onClick={() => onRemoveRecent(repo)}
                        aria-label={t("desktop.removeRecent")}
                      >
                        <Trash className="h-3.5 w-3.5 text-fg-subtle hover:text-status-danger" />
                      </Button>
                    </Tip>
                  </div>
                ))}
              </Card>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

interface OnboardingViewProps {
  installedClis: string[];
  readyApiProviders: string[];
  onComplete: () => void;
  onOpenModelsSettings: () => void;
}

const IMPORT_SOURCES = ["Orca", "T3 Code", "Claude Code", "Codex", "Alma"];

/** 2-step Agent Team Onboarding (1280x720 zero-scroll, 4-beat ~6s replayable micro-animation). */
export function OnboardingView({
  installedClis,
  readyApiProviders,
  onComplete,
  onOpenModelsSettings,
}: OnboardingViewProps) {
  const { t } = useI18n();
  const [step, setStep] = useState<1 | 2>(1);
  const [beat, setBeat] = useState<number>(0);
  const [importOpen, setImportOpen] = useState(false);

  const readyProviders = getInstalledRealProviders(
    installedClis,
    readyApiProviders,
  );

  useEffect(() => {
    if (step !== 1) return;
    const prefersReduced =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    if (prefersReduced) {
      setBeat(3);
      return;
    }
    if (beat >= 3) return;
    const delays = [1100, 1600, 1800];
    const timer = window.setTimeout(() => {
      setBeat((b) => Math.min(3, b + 1));
    }, delays[beat] ?? 1500);
    return () => window.clearTimeout(timer);
  }, [step, beat]);

  return (
    <div
      data-testid="onboarding-view"
      className="flex h-full w-full flex-col bg-bg-base text-fg"
    >
      <div
        data-tauri-drag-region
        className="flex h-11 shrink-0 items-center justify-end px-4 select-none"
      >
        <Button
          variant="ghost"
          size="sm"
          className="h-7 gap-1 text-xs text-fg-muted hover:text-fg"
          onClick={onComplete}
          data-no-drag
        >
          {t("onboarding.enterDirectly")}
          <ArrowRight className="h-3.5 w-3.5" />
        </Button>
      </div>

      <div className="flex flex-1 items-center justify-center px-8 pb-10">
        {step === 1 ? (
          <div className="grid w-full max-w-4xl grid-cols-1 items-center gap-10 md:grid-cols-[1fr_1.15fr]">
            <div className="flex flex-col items-start gap-5">
              <div className="flex items-center gap-2.5">
                <TomoLogo size={38} />
                <Badge variant="neutral" className="font-mono text-[10px]">
                  TOMO
                </Badge>
              </div>
              <div className="flex flex-col gap-2.5">
                <h1 className="text-2xl font-semibold tracking-tight text-fg">
                  {t("onboarding.heroTitle")}
                </h1>
                <p className="text-sm leading-relaxed text-fg-muted">
                  {t("onboarding.heroSubtitle")}
                </p>
              </div>
              <div className="flex items-center gap-3 pt-1">
                <Button onClick={() => setStep(2)}>
                  {t("onboarding.continue")}
                  <ArrowRight className="h-4 w-4" />
                </Button>
                <div className="flex items-center gap-1.5" aria-hidden="true">
                  <span className="h-1.5 w-5 rounded-full bg-fg" />
                  <span className="h-1.5 w-1.5 rounded-full bg-border-strong" />
                </div>
              </div>
            </div>

            <Card className="relative flex flex-col gap-3.5 overflow-hidden border-border-strong bg-bg-surface p-5">
              <div className="flex items-center justify-between">
                <Badge variant="info" className="gap-1 text-[10px]">
                  <Sparkle className="h-3 w-3" weight="fill" />
                  {t("onboarding.demoBadge")}
                </Badge>
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-6 gap-1 px-2 text-[10px] text-fg-muted"
                  onClick={() => setBeat(0)}
                >
                  <ArrowCounterClockwise className="h-3 w-3" />
                  {t("onboarding.replay")}
                </Button>
              </div>

              <motion.div
                initial={{ opacity: 0.35, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ duration: 0.3 }}
                className="self-end rounded-xl border border-border-strong bg-bg-elevated px-3.5 py-2 text-xs text-fg"
              >
                {t("onboarding.demoPrompt")}
              </motion.div>

              <motion.div
                initial={false}
                animate={{ opacity: beat >= 1 ? 1 : 0.2, y: beat >= 1 ? 0 : 8 }}
                transition={{ duration: 0.35 }}
                className="grid grid-cols-2 gap-2.5"
              >
                <div className="flex items-center gap-2 rounded-lg border border-border bg-bg-base/70 px-3 py-2">
                  <BotAvatar avatar="avatar-arch" size={24} />
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-[11px] font-medium text-fg">
                      {t("onboarding.demoBotApi")}
                    </div>
                    <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-bg-elevated">
                      <motion.div
                        className="h-full rounded-full bg-accent"
                        animate={{ width: beat >= 2 ? "100%" : beat >= 1 ? "65%" : "0%" }}
                        transition={{ duration: 0.6 }}
                      />
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-2 rounded-lg border border-border bg-bg-base/70 px-3 py-2">
                  <BotAvatar avatar="avatar-ui" size={24} />
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-[11px] font-medium text-fg">
                      {t("onboarding.demoBotUi")}
                    </div>
                    <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-bg-elevated">
                      <motion.div
                        className="h-full rounded-full bg-status-ok"
                        animate={{ width: beat >= 2 ? "100%" : beat >= 1 ? "55%" : "0%" }}
                        transition={{ duration: 0.6 }}
                      />
                    </div>
                  </div>
                </div>
              </motion.div>

              <motion.div
                initial={false}
                animate={{ opacity: beat >= 2 ? 1 : 0.15, y: beat >= 2 ? 0 : 8 }}
                transition={{ duration: 0.35 }}
                className="flex items-center gap-2.5 rounded-lg border border-border bg-bg-base/70 px-3 py-2"
              >
                <BotAvatar avatar="avatar-codex" size={24} />
                <span className="flex-1 text-xs text-fg-muted">
                  {t("onboarding.demoReview")}
                </span>
                <Badge variant="ok" className="text-[10px]">
                  LGTM
                </Badge>
              </motion.div>

              <motion.div
                initial={false}
                animate={{ opacity: beat >= 3 ? 1 : 0.15, y: beat >= 3 ? 0 : 8 }}
                transition={{ duration: 0.35 }}
                className="flex items-center justify-between rounded-lg border border-status-ok/40 bg-status-ok/10 px-3 py-2 text-xs text-fg"
              >
                <span className="flex items-center gap-1.5 font-medium">
                  <CheckCircle className="h-4 w-4 text-status-ok" weight="fill" />
                  {t("onboarding.demoReady")}
                </span>
                <Badge variant="ok" className="text-[10px]">
                  {t("onboarding.demoApprove")}
                </Badge>
              </motion.div>
            </Card>
          </div>
        ) : (
          <div className="flex w-full max-w-lg flex-col gap-4">
            <div className="flex items-center justify-between">
              <Button
                variant="ghost"
                size="sm"
                className="h-7 gap-1 px-2 text-xs text-fg-muted"
                onClick={() => setStep(1)}
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                {t("onboarding.back")}
              </Button>
              <div className="flex items-center gap-1.5" aria-hidden="true">
                <span className="h-1.5 w-1.5 rounded-full bg-border-strong" />
                <span className="h-1.5 w-5 rounded-full bg-fg" />
              </div>
            </div>

            <Card className="flex items-center justify-between gap-4 border-border-strong bg-bg-surface p-5">
              <div className="min-w-0">
                <div className="text-sm font-semibold text-fg">
                  {t("onboarding.startFreshTitle")}
                </div>
                <p className="mt-1 text-xs text-fg-muted">
                  {t("onboarding.startFreshDesc")}
                </p>
              </div>
              <Button onClick={onComplete} className="shrink-0">
                {t("onboarding.enterWorkbench")}
                <ArrowRight className="h-4 w-4" />
              </Button>
            </Card>

            <Collapsible open={importOpen} onOpenChange={setImportOpen}>
              <Card className="overflow-hidden border-border bg-bg-base/50">
                <CollapsibleTrigger asChild>
                  <Button
                    variant="ghost"
                    className="flex h-auto w-full items-center justify-between gap-3 rounded-none px-5 py-3.5 text-left"
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-xs font-semibold text-fg">
                          {t("onboarding.importTitle")}
                        </span>
                        <Badge variant="neutral" className="text-[10px]">
                          {t("onboarding.comingSoon")}
                        </Badge>
                      </div>
                      <div className="mt-0.5 truncate text-[11px] text-fg-subtle">
                        {IMPORT_SOURCES.join(" · ")}
                      </div>
                    </div>
                    <CaretDown
                      className={
                        importOpen
                          ? "h-4 w-4 shrink-0 rotate-180 text-fg-muted transition-transform"
                          : "h-4 w-4 shrink-0 text-fg-muted transition-transform"
                      }
                    />
                  </Button>
                </CollapsibleTrigger>
                <CollapsibleContent>
                  <div className="border-t border-border px-5 py-3 text-xs leading-relaxed text-fg-muted">
                    {t("onboarding.importPlaceholderDesc")}
                  </div>
                </CollapsibleContent>
              </Card>
            </Collapsible>

            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-bg-base/40 px-4 py-2.5 text-xs">
              {readyProviders.length > 0 ? (
                <span className="flex items-center gap-1.5 text-fg-muted">
                  <CheckCircle className="h-3.5 w-3.5 text-status-ok" weight="fill" />
                  {t("onboarding.providersReady", {
                    list: readyProviders
                      .slice(0, 3)
                      .map((p) => translateDriver(t, p))
                      .join(" · "),
                  })}
                </span>
              ) : (
                <span className="flex items-center gap-1.5 text-status-warn">
                  <WarningCircle className="h-3.5 w-3.5" />
                  {t("onboarding.noProvidersYet")}
                </span>
              )}
              <Button
                variant="ghost"
                size="sm"
                className="h-6 gap-1 px-2 text-[11px]"
                onClick={onOpenModelsSettings}
              >
                <GearSix className="h-3 w-3" />
                {t("onboarding.configureModels")}
              </Button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
