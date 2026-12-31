import { basename } from "@/lib/utils";
import { useEffect, useState } from "react";
import { fetchRemotes } from "@/lib/api";
import { projectLabel } from "@/lib/humanize";
import { useI18n } from "@/lib/i18n";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";

/** Chooses the projects that TOMO pushes to their remote after a merge. */
export function PushProjects({ token, chosen, disabled, onChange }: {
  token: string | null;
  chosen: readonly string[];
  disabled: boolean;
  onChange: (next: string[]) => void;
}) {
  const { t } = useI18n();
  const [remotes, setRemotes] = useState<Record<string, string> | null>(null);
  useEffect(() => {
    fetchRemotes(token).then(setRemotes, () => setRemotes({}));
  }, [token]);
  const paths = Object.keys(remotes ?? {});
  const projects = paths.map((repo_path) => ({ repo_path, name: basename(repo_path) }));
  return (
    <section
      data-testid="push-projects"
      aria-label={t("push.title")}
      className="flex flex-col gap-3 rounded-lg border border-border bg-bg-base/50 p-3.5"
    >
      <div>
        <h3 className="text-xs font-semibold text-fg">{t("push.title")}</h3>
        <p className="mt-0.5 text-[11px] leading-relaxed text-fg-muted">{t("push.hint")}</p>
      </div>
      {remotes && paths.length === 0 && (
        <p className="text-[11px] text-fg-subtle">{t("push.none")}</p>
      )}
      {paths.length > 0 && (
        <ul className="flex flex-col divide-y divide-border/60 rounded-lg border border-border">
          {projects.map(({ repo_path: path, name }) => (
            <li key={path} className="flex items-center justify-between gap-3 px-3 py-2">
              <Label htmlFor={`push-${path}`} className="min-w-0 flex-1">
                <span className="block truncate text-xs">{projectLabel({ repo_path: path, name }, projects)}</span>
                <span className="block truncate text-[11px] font-normal text-fg-subtle">{remotes?.[path]}</span>
              </Label>
              <Switch
                id={`push-${path}`}
                checked={chosen.includes(path)}
                disabled={disabled}
                onCheckedChange={(on) =>
                  onChange(on ? [...chosen, path] : chosen.filter((p) => p !== path))
                }
              />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
