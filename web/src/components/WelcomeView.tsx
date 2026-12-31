import {
  ArrowCounterClockwise,
  FolderOpen,
  Trash,
  WarningCircle,
} from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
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
