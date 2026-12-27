import { motion } from "motion/react";
import {
  FolderOpen,
  GitBranch,
  SpinnerGap,
  Trash,
} from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { basename } from "@/lib/utils";
import { SPRING_SMOOTH, VIEW_TRANSITION } from "@/lib/motion";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { TomoLogo } from "@/components/TomoLogo";

interface WelcomeViewProps {
  recentRepos: string[];
  openingPath: string | null;
  onPickFolder: () => void;
  onOpenRepo: (path: string) => void;
  onRemoveRecent: (path: string) => void;
}

export function WelcomeView({
  recentRepos,
  openingPath,
  onPickFolder,
  onOpenRepo,
  onRemoveRecent,
}: WelcomeViewProps) {
  const { t } = useI18n();
  const busy = openingPath !== null;

  return (
    <div className="flex h-full w-full flex-col bg-bg-base">
      {/* Draggable macOS overlay titlebar safe area */}
      <div
        data-tauri-drag-region
        className="flex h-10 w-full shrink-0 items-center justify-end px-4"
      />

      <div className="flex flex-1 items-center justify-center overflow-y-auto p-6 thin-scroll">
        <motion.div
          initial={{ opacity: 0, y: 10 }}
          animate={{ opacity: 1, y: 0 }}
          transition={SPRING_SMOOTH}
          className="flex w-full max-w-md flex-col items-center gap-6"
        >
          {/* Subtle TOMO brand mark */}
          <div className="flex flex-col items-center gap-3 text-center">
            <TomoLogo size={56} className="shadow-panel" />
            <div className="flex flex-col gap-1">
              <h1 className="text-xl font-semibold tracking-tight text-fg">
                {t("desktop.welcomeTitle")}
              </h1>
              <p className="max-w-sm text-xs leading-relaxed text-fg-muted">
                {t("desktop.welcomeSubtitle")}
              </p>
            </div>
          </div>

          <Button
            variant="default"
            size="lg"
            className="w-full max-w-xs justify-center"
            disabled={busy}
            onClick={onPickFolder}
          >
            {busy ? (
              <SpinnerGap className="h-4 w-4 animate-spin" />
            ) : (
              <FolderOpen className="h-4 w-4" weight="duotone" />
            )}
            {busy
              ? t("desktop.openingRepository")
              : t("desktop.openRepoAction")}
          </Button>

          {recentRepos.length > 0 ? (
            <Card className="w-full overflow-hidden">
              <div className="border-b border-border bg-bg-elevated/50 px-3.5 py-2 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
                {t("desktop.recentRepositories")}
              </div>
              <CardContent className="divide-y divide-border p-0">
                {recentRepos.map((repoPath) => {
                  const isOpeningThis = openingPath === repoPath;
                  return (
                    <motion.div
                      key={repoPath}
                      layout
                      transition={VIEW_TRANSITION}
                      className="group flex items-center gap-2 px-3 py-2 transition-colors hover:bg-bg-hover"
                    >
                      <Button variant="ghost"
                        type="button"
                        disabled={busy}
                        onClick={() => onOpenRepo(repoPath)}
                        className="h-auto justify-start whitespace-normal p-0 flex min-w-0 flex-1 items-center gap-2.5 text-left disabled:opacity-50"
                      >
                        {isOpeningThis ? (
                          <SpinnerGap className="h-4 w-4 shrink-0 animate-spin text-accent" />
                        ) : (
                          <GitBranch className="h-4 w-4 shrink-0 text-fg-subtle" />
                        )}
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-xs font-medium text-fg">
                            {basename(repoPath)}
                          </div>
                          <div className="truncate font-mono text-[10px] text-fg-subtle">
                            {repoPath}
                          </div>
                        </div>
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        disabled={busy}
                        onClick={() => onRemoveRecent(repoPath)}
                        aria-label={t("desktop.removeRecent")}
                        className="opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
                      >
                        <Trash className="h-3.5 w-3.5 text-fg-subtle hover:text-status-danger" />
                      </Button>
                    </motion.div>
                  );
                })}
              </CardContent>
            </Card>
          ) : (
            <div className="text-[11px] text-fg-subtle">
              {t("desktop.noRecentRepos")}
            </div>
          )}
        </motion.div>
      </div>
    </div>
  );
}
