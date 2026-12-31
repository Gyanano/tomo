import { isImeKey } from "@/lib/utils";
import { useCallback, useEffect, useState } from "react";
import type { LinearSyncProject, LinearSyncView } from "@/lib/types";
import { fetchLinearSync, setLinearSync } from "@/lib/api";
import { formatRelativeTime } from "@/lib/humanize";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { toast } from "@/components/ui/sonner";

const REFRESH_MS = 5000;

const STATES: Record<LinearSyncView["state"], TranslationKey> = {
  off: "linear.off",
  ok: "linear.ok",
  offline: "linear.offline",
  login: "linear.login",
};

/** Chooses which projects keep their tasks in step with Linear. Changes apply at once. */
export function LinearSync({ token, disabled }: { token: string | null; disabled: boolean }) {
  const { t } = useI18n();
  const [view, setView] = useState<LinearSyncView | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setView(await fetchLinearSync(token));
    } catch {
      // The next look tries again.
    }
  }, [token]);
  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const change = async (project: LinearSyncProject, team: string | null, name: string) => {
    setBusy(project.repo_path);
    try {
      setView(await setLinearSync(token, { repo_path: project.repo_path, team, name }));
    } catch (err) {
      toast.error(t("linear.changeFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
      void refresh();
    } finally {
      setBusy(null);
    }
  };

  if (!view) return <Skeleton className="h-16 w-full" />;
  const blocked = disabled || view.teams.length === 0;
  return (
    <div data-testid="linear-sync" className="flex flex-col gap-2 border-t border-border/60 pt-3">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] font-medium text-fg">{t("linear.title")}</span>
        <span className="flex items-center gap-1.5 text-[10px] text-fg-subtle">
          {view.state === "ok" && view.synced_at_ms > 0 && formatRelativeTime(view.synced_at_ms, t)}
          <Badge
            variant={view.state === "ok" ? "ok" : view.state === "off" ? "neutral" : "warn"}
          >
            {t(STATES[view.state])}
          </Badge>
        </span>
      </div>
      <p className="text-[11px] leading-relaxed text-fg-muted">{t("linear.hint")}</p>
      <div className="flex flex-wrap items-center gap-1 text-[11px] text-fg-muted">
        <span>{t("linear.labels")}</span>
        {view.labels.map((label) => (
          <Badge key={label} className="select-text">
            {label}
          </Badge>
        ))}
      </div>
      {!view.connected ? (
        <p className="text-[11px] text-fg-subtle">{t("linear.needsKey")}</p>
      ) : (
        <ul className="flex flex-col divide-y divide-border/60">
          {view.projects.map((project) => (
            <li key={project.repo_path} className="flex items-center gap-2 py-1.5">
              <Switch
                checked={project.synced}
                disabled={blocked || busy !== null}
                aria-label={t("linear.syncProject", { project: project.project })}
                onCheckedChange={(on) =>
                  void change(project, on ? view.teams[0].key : null, project.name)
                }
              />
              <span className="min-w-0 flex-1 truncate text-xs text-fg" title={project.repo_path}>
                {project.project}
              </span>
              {project.synced && (
                <>
                  <NameField
                    project={project}
                    disabled={blocked}
                    onSave={(name) => void change(project, project.team, name)}
                  />
                  {view.teams.length > 1 && (
                    <Select
                      value={project.team ?? undefined}
                      disabled={blocked || busy !== null}
                      onValueChange={(team) => void change(project, team, project.name)}
                    >
                      <SelectTrigger className="h-7 w-24 text-[11px]" aria-label={t("linear.team")}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {view.teams.map((team) => (
                          <SelectItem key={team.key} value={team.key}>
                            {team.key}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  )}
                </>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function NameField({
  project,
  disabled,
  onSave,
}: {
  project: LinearSyncProject;
  disabled: boolean;
  onSave: (name: string) => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(project.name);
  useEffect(() => setName(project.name), [project.name]);
  return (
    <Input
      value={name}
      disabled={disabled}
      maxLength={60}
      aria-label={t("linear.name")}
      placeholder={t("linear.name")}
      title={t("linear.name")}
      onChange={(e) => setName(e.target.value.replace(/[[\]]/g, ""))}
      onBlur={() => name.trim() !== project.name && onSave(name.trim())}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !isImeKey(e)) e.currentTarget.blur();
      }}
      className="h-7 w-32 text-[11px]"
    />
  );
}
