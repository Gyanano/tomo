import { isWindows } from "@/lib/desktop";
import { useEffect, useState } from "react";
import {
  Check,
  FolderPlus,
  HandPalm,
  NotePencil,
  ShieldCheck,
  ShieldWarning,
  Trash,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import type { PermissionPresetId } from "@/lib/types";
import {
  addExtraWritableDir,
  getPermissionPresets,
  removeExtraWritableDir,
  updatePermissionPreset,
} from "@/lib/api";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Tip } from "@/components/ui/tooltip";

interface PresetMeta {
  id: PermissionPresetId;
  labelKey: TranslationKey;
  descKey: TranslationKey;
  icon: typeof ShieldCheck;
  tint?: string;
}

const PRESETS: PresetMeta[] = [
  {
    id: "ask",
    labelKey: "preset.ask",
    descKey: "preset.askDesc",
    icon: HandPalm,
  },
  {
    id: "accept_edits",
    labelKey: "preset.acceptEdits",
    descKey: "preset.acceptEditsDesc",
    icon: NotePencil,
  },
  {
    id: "approve_for_me",
    labelKey: "preset.approveForMe",
    descKey: "preset.approveForMeDesc",
    icon: ShieldCheck,
  },
  {
    id: "full_access",
    labelKey: "preset.fullAccess",
    descKey: "preset.fullAccessDesc",
    icon: ShieldWarning,
    tint: "text-status-warn",
  },
];

export function PermissionPresetMenu({
  token,
  repoPath,
  hasToken,
  sessionKey,
  onChanged,
}: {
  token: string | null;
  repoPath: string | null;
  hasToken: boolean;
  sessionKey?: string | null;
  onChanged?: (preset: PermissionPresetId) => void;
}) {
  const { t } = useI18n();
  const [active, setActive] = useState<PermissionPresetId>("approve_for_me");
  const [globalDefault, setGlobalDefault] =
    useState<PermissionPresetId>("approve_for_me");
  const [busy, setBusy] = useState(false);
  const [dirDialogOpen, setDirDialogOpen] = useState(false);
  const [dirInput, setDirInput] = useState("");
  const [extraDirs, setExtraDirs] = useState<string[]>([]);

  useEffect(() => {
    let cancelled = false;
    getPermissionPresets(token, repoPath, sessionKey)
      .then((res) => {
        if (cancelled) return;
        const g = res.global_default ?? "approve_for_me";
        setGlobalDefault(g);
        setActive(res.effective_preset ?? res.session_preset ?? g);
        setExtraDirs(res.extra_writable_dirs ?? []);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [token, repoPath, sessionKey]);

  const currentMeta = PRESETS.find((p) => p.id === active) ?? PRESETS[2];
  const CurrentIcon = currentMeta.icon;

  const selectSessionPreset = async (id: PermissionPresetId) => {
    if (!hasToken || busy) return;
    setBusy(true);
    try {
      await updatePermissionPreset(token, repoPath, {
        scope: "session",
        preset: id,
        session_key: sessionKey ?? "default",
      });
      setActive(id);
      onChanged?.(id);
      toast.success(t("preset.sessionSaved"));
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const setAsGlobalDefault = async () => {
    if (!hasToken || busy || active === "full_access") return;
    setBusy(true);
    try {
      await updatePermissionPreset(token, repoPath, {
        scope: "global",
        preset: active,
        apply_policy_ceiling: true,
      });
      setGlobalDefault(active);
      toast.success(t("preset.globalSaved"));
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleAddDir = async () => {
    const trimmed = dirInput.trim();
    if (!trimmed || !hasToken) return;
    setBusy(true);
    try {
      const res = await addExtraWritableDir(token, repoPath, trimmed);
      setExtraDirs(res.extra_writable_dirs ?? []);
      toast.success(t("preset.writableDirAdded"));
      setDirInput("");
    } catch (err) {
      toast.error(t("preset.writableDirFailed"), {
        description: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveDir = async (path: string) => {
    if (!hasToken || busy) return;
    setBusy(true);
    try {
      const res = await removeExtraWritableDir(token, repoPath, path);
      setExtraDirs(res.extra_writable_dirs ?? []);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <DropdownMenu>
        <Tip label={t(currentMeta.labelKey)}>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              disabled={!hasToken || busy}
              aria-label={t("preset.title")}
              className={cn(
                "h-8 w-8 rounded-full border border-border-strong",
                currentMeta.tint,
              )}
            >
              <CurrentIcon size={15} />
            </Button>
          </DropdownMenuTrigger>
        </Tip>
        <DropdownMenuContent align="start" className="w-64">
          <DropdownMenuLabel>{t("preset.title")}</DropdownMenuLabel>
          {PRESETS.map((preset) => {
            const Icon = preset.icon;
            const selected = active === preset.id;
            return (
              <DropdownMenuItem
                key={preset.id}
                onSelect={() => void selectSessionPreset(preset.id)}
                className="items-start gap-2 py-2"
              >
                <Icon
                  size={15}
                  className={cn("mt-0.5 shrink-0", preset.tint)}
                />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5 text-xs font-medium">
                    <span className={preset.tint}>{t(preset.labelKey)}</span>
                    {selected && <Check size={12} className="text-accent" />}
                  </div>
                  <div className="text-[10px] leading-snug text-fg-muted">
                    {t(preset.descKey)}
                  </div>
                </div>
              </DropdownMenuItem>
            );
          })}
          <DropdownMenuSeparator />
          <Tip
            label={
              active === "full_access"
                ? t("preset.fullAccessGlobalBlocked")
                : undefined
            }
          >
            <DropdownMenuItem
              disabled={
                !hasToken ||
                busy ||
                active === "full_access" ||
                active === globalDefault
              }
              onSelect={() => void setAsGlobalDefault()}
            >
              <ShieldCheck size={14} />
              <span>{t("preset.setGlobalDefault")}</span>
            </DropdownMenuItem>
          </Tip>
          {!isWindows && (
            <DropdownMenuItem
              disabled={!hasToken || busy}
              onSelect={() => setDirDialogOpen(true)}
            >
              <FolderPlus size={14} />
              <span>{t("preset.addWritableDir")}</span>
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>

      <Dialog open={dirDialogOpen} onOpenChange={setDirDialogOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("preset.addWritableDir")}</DialogTitle>
          </DialogHeader>
          <Input
            value={dirInput}
            onChange={(e) => setDirInput(e.target.value)}
            placeholder={t("preset.writableDirPlaceholder")}
          />
          {extraDirs.length > 0 && (
            <div className="flex max-h-40 flex-col gap-1.5 overflow-y-auto pt-1">
              {extraDirs.map((dir) => (
                <div
                  key={dir}
                  className="flex items-center justify-between gap-2 rounded-md border border-border bg-bg-elevated/60 px-2.5 py-1.5"
                >
                  <span className="min-w-0 flex-1 truncate font-mono text-[11px] text-fg">
                    {dir}
                  </span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    disabled={busy || !hasToken}
                    aria-label={t("common.delete")}
                    onClick={() => void handleRemoveDir(dir)}
                  >
                    <Trash size={13} />
                  </Button>
                </div>
              ))}
            </div>
          )}
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => setDirDialogOpen(false)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              type="button"
              variant="success"
              disabled={!dirInput.trim() || busy}
              onClick={() => void handleAddDir()}
            >
              {t("preset.addWritableDir")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
