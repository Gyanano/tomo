import { useState } from "react";
import { DownloadSimple, File, FolderOpen, SpinnerGap } from "@phosphor-icons/react";
import type { ChatRun } from "@/lib/types";
import { runFileAction } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { formatSize, runTarget, useResults } from "@/lib/results";
import { Button } from "@/components/ui/button";
import { Tip } from "@/components/ui/tooltip";
import { toast } from "@/components/ui/sonner";

/** Files that a task handed over, such as a finished video. */
export function RunFiles({ run, token, disabled }: {
  run: ChatRun;
  token: string | null;
  disabled: boolean;
}) {
  const { t } = useI18n();
  const results = useResults();
  const [busy, setBusy] = useState<number | null>(null);
  if (!run.files?.length) return null;
  const act = async (index: number, action: "reveal" | "fetch") => {
    setBusy(index);
    try {
      await runFileAction(token, run.id, index, action);
    } catch (err) {
      const words = err instanceof Error ? err.message : String(err);
      toast.error(t(action === "fetch" ? "files.fetchFailed" : "files.openFailed"), {
        description: words === "device_offline" ? t("devices.unreachable") : words,
      });
    } finally {
      setBusy(null);
    }
  };
  return (
    <ul data-testid={`run-files-${run.id}`} className="flex flex-col divide-y divide-border/60 rounded-lg border border-border bg-bg-base/50">
      {run.files.map((file, index) => {
        const here = file.path !== "";
        const label = t(here ? "files.reveal" : "files.fetch");
        return (
          <li key={file.name} className="flex min-h-9 items-center gap-2 px-2.5 py-1">
            <File className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
            <Button
              variant="ghost"
              type="button"
              onClick={() => results.open(runTarget(run, index))}
              className="h-auto min-w-0 flex-1 justify-start truncate p-0 text-xs font-medium text-fg hover:bg-transparent hover:underline disabled:opacity-100"
            >
              <span className="truncate">{file.name}</span>
            </Button>
            <span className="shrink-0 text-[11px] tabular-nums text-fg-subtle">{formatSize(file.size)}</span>
            <Tip label={label} side="top">
              <Button
                variant="ghost"
                size="icon-sm"
                type="button"
                disabled={disabled || busy !== null}
                aria-label={`${label}: ${file.name}`}
                onClick={() => void act(index, here ? "reveal" : "fetch")}
                className="h-7 w-7 shrink-0 text-fg-muted hover:text-fg"
              >
                {busy === index ? (
                  <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
                ) : here ? (
                  <FolderOpen className="h-3.5 w-3.5" />
                ) : (
                  <DownloadSimple className="h-3.5 w-3.5" />
                )}
              </Button>
            </Tip>
          </li>
        );
      })}
    </ul>
  );
}
