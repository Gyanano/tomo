import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowCounterClockwise,
  ArrowLeft,
  Check,
  Prohibit,
  Shuffle,
  Upload,
} from "@phosphor-icons/react";
import {
  AVATAR_COLORS,
  AVATAR_SLOT_OPTIONS,
  avatarIdToKitSelection,
  encodeAvatarKit,
  isSameAvatarKit,
  randomizeAvatarKit,
  renderAccessoryPreviewDataUrl,
  renderAvatarKitDataUrl,
  type AvatarKitSelection,
  type AvatarSlotKey,
} from "@/lib/avatar-kit";
import { AvatarError, uploadAvatar } from "@/lib/avatar-upload";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import type { BotAvatarId } from "@/lib/types";
import { cn } from "@/lib/utils";
import { AvatarVeil } from "./AvatarVeil";
import { BotAvatar, resolveBotAvatarUrl } from "./BotAvatar";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { toast } from "@/components/ui/sonner";
import { Tip } from "@/components/ui/tooltip";

interface AvatarStudioPanelProps {
  botName: string;
  initialAvatar: BotAvatarId | string;
  compact?: boolean;
  saving?: boolean;
  /** Needed to upload a picture. */
  token: string | null;
  canUpload?: boolean;
  saveLabel?: string;
  onSave: (nextAvatar: BotAvatarId) => void | Promise<void>;
  onCancel: () => void;
  /** Whether the picture differs from the saved one now. */
  onChanged?: (changed: boolean) => void;
}

const SLOT_ORDER: ReadonlyArray<{
  key: AvatarSlotKey;
  labelKey: TranslationKey;
}> = [
  { key: "head", labelKey: "avatarStudio.slotHead" },
  { key: "eyes", labelKey: "avatarStudio.slotEyes" },
  { key: "body", labelKey: "avatarStudio.slotBody" },
  { key: "side", labelKey: "avatarStudio.slotSide" },
];

export function AvatarStudioPanel({
  botName,
  initialAvatar,
  compact = false,
  saving = false,
  token,
  canUpload = false,
  saveLabel,
  onSave,
  onCancel,
  onChanged,
}: AvatarStudioPanelProps) {
  const { t } = useI18n();
  const fileRef = useRef<HTMLInputElement | null>(null);
  const isInitialCustom = initialAvatar.startsWith("custom:");

  const [selection, setSelection] = useState<AvatarKitSelection>(() =>
    avatarIdToKitSelection(initialAvatar),
  );
  const [customId, setCustomId] = useState<BotAvatarId | null>(
    isInitialCustom ? (initialAvatar as BotAvatarId) : null,
  );
  const [undoStack, setUndoStack] = useState<AvatarKitSelection[]>([]);

  const applySelection = (next: AvatarKitSelection) => {
    if (customId === null && isSameAvatarKit(next, selection)) return;
    setUndoStack((prev) => [...prev.slice(-49), selection]);
    setCustomId(null);
    setSelection(next);
  };

  const handleUndo = () => {
    if (undoStack.length === 0) return;
    const prevSel = undoStack[undoStack.length - 1];
    setUndoStack((prev) => prev.slice(0, -1));
    setCustomId(null);
    setSelection(prevSel);
  };

  const handleRandomize = () => {
    applySelection(randomizeAvatarKit(selection));
  };

  const [upload, setUpload] = useState<{ done: number; open: boolean } | null>(null);
  const here = useRef(true);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  const uploading = upload !== null && !upload.open;

  const handleFileChange = async (file: File) => {
    if (!token || uploading) return;
    const show = (done: number) => here.current && setUpload({ done, open: false });
    show(0);
    try {
      const id = await uploadAvatar(token, file, show);
      // The new picture is ready before the glass opens.
      const picture = new Image();
      picture.src = resolveBotAvatarUrl(id);
      await picture.decode().catch(() => {});
      show(1);
      await new Promise((done) => setTimeout(done, 320));
      if (!here.current) return;
      setCustomId(id);
      setUpload({ done: 1, open: true });
    } catch (err) {
      if (!here.current) return;
      setUpload(null);
      const known = err instanceof AvatarError ? err.problem : null;
      toast.error(t("bot.uploadError"), {
        description:
          known === "tooLarge" ? t("bot.uploadTooLarge")
          : known === "unreadable" ? t("bot.uploadUnreadable")
          : err instanceof Error ? err.message : String(err),
      });
    }
  };

  const effectiveAvatarId: BotAvatarId =
    customId ?? encodeAvatarKit(selection);
  const [firstAvatarId] = useState(effectiveAvatarId);
  const changed = effectiveAvatarId !== firstAvatarId;
  useEffect(() => onChanged?.(changed), [changed, onChanged]);
  const heroUrl = useMemo(
    () => (customId ? null : renderAvatarKitDataUrl(selection)),
    [customId, selection],
  );

  return (
    <div
      data-testid="avatar-studio-panel"
      className="flex flex-col gap-3"
    >
      {/* Compact Header */}
      <div className="flex items-center justify-between gap-2">
        {/* In the sidebar the page has a title and a way back already. */}
        {compact ? (
          <span />
        ) : (
          <div className="flex min-w-0 items-center gap-1">
            <Button
              variant="ghost"
              size="sm"
              type="button"
              onClick={onCancel}
              className="h-7 gap-1 px-1.5 text-xs text-fg-muted hover:text-fg"
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              <span>{t("avatarStudio.back")}</span>
            </Button>
            <span className="truncate text-xs font-semibold text-fg">
              {t("avatarStudio.title")}
            </span>
          </div>
        )}

        <div className="flex shrink-0 items-center gap-1">
          <Tip label={t("avatarStudio.undo")} side="bottom">
            <Button
              variant="ghost"
              size="icon-sm"
              type="button"
              disabled={undoStack.length === 0}
              onClick={handleUndo}
              aria-label={t("avatarStudio.undo")}
              className="h-7 w-7"
            >
              <ArrowCounterClockwise className="h-3.5 w-3.5" />
            </Button>
          </Tip>
          <Button
            variant="secondary"
            size="sm"
            type="button"
            data-testid="avatar-studio-randomize"
            onClick={handleRandomize}
            className="h-7 gap-1 px-2 text-[11px]"
          >
            <Shuffle className="h-3.5 w-3.5" />
            <span>{t("avatarStudio.randomize")}</span>
          </Button>
        </div>
      </div>

      {/* Preview + 10 Color Swatches Side-by-Side (Zero scroll!) */}
      <div className="flex flex-row items-center gap-3 rounded-xl border border-border bg-bg-base/60 p-3">
        <div
          className={cn(
            "relative flex shrink-0 items-center justify-center overflow-hidden rounded-xl border border-border/70 bg-bg-surface",
            compact ? "h-[82px] w-[82px] p-2" : "h-[92px] w-[92px] p-2.5",
          )}
          style={{
            backgroundImage:
              "radial-gradient(hsl(var(--border-strong) / 0.55) 1px, transparent 1px)",
            backgroundSize: "12px 12px",
          }}
        >
          {customId ? (
            <BotAvatar
              avatar={customId}
              size={compact ? 64 : 72}
              label={botName}
            />
          ) : (
            <img
              src={heroUrl ?? ""}
              alt={botName}
              className={cn(
                "select-none object-contain drop-shadow-md",
                compact ? "h-16 w-16" : "h-[72px] w-[72px]",
              )}
            />
          )}
          {upload && (
            <AvatarVeil
              done={upload.done}
              open={upload.open}
              label={t("bot.uploading")}
              onOpened={() => setUpload(null)}
            />
          )}
        </div>

        <div className="flex min-w-0 flex-1 flex-col gap-2">
          <div className="grid grid-cols-5 gap-1.5">
            {AVATAR_COLORS.map((c) => {
              const selected = !customId && selection.color === c.id;
              return (
                <Tip
                  key={c.id}
                  label={t(c.labelKey as TranslationKey)}
                  side="top"
                >
                  <Button
                    data-no-press-scale
                    variant="ghost"
                    size="icon-sm"
                    type="button"
                    aria-pressed={selected}
                    aria-label={t(c.labelKey as TranslationKey)}
                    onClick={() =>
                      applySelection({ ...selection, color: c.id })
                    }
                    style={{ backgroundColor: c.hex }}
                    className={cn(
                      "mx-auto h-6 w-6 rounded-full border border-black/15 p-0 text-black/85 hover:opacity-90",
                      selected &&
                        "ring-2 ring-ring ring-offset-2 ring-offset-bg-base",
                    )}
                  >
                    {selected && <Check className="h-3 w-3" weight="bold" />}
                  </Button>
                </Tip>
              );
            })}
          </div>

          {token && (
            <>
              {/* shadcn-file-input */}
              <input
                ref={fileRef}
                type="file"
                accept="image/*"
                className="hidden"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  e.target.value = "";
                  if (file) void handleFileChange(file);
                }}
              />
              <Button
                variant="outline"
                size="sm"
                type="button"
                disabled={!canUpload || uploading || saving}
                onClick={() => fileRef.current?.click()}
                className="h-7 w-fit gap-1.5 px-2.5 text-[11px]"
              >
                <Upload className="h-3 w-3" />
                <span>
                  {t(uploading ? "bot.uploading" : "avatarStudio.uploadCustom")}
                </span>
              </Button>
            </>
          )}
        </div>
      </div>

      {/* 4 Compact 6-Column Icon Tile Rows (all 21 options fit in ~208px) */}
      <div className="flex flex-col gap-2 rounded-xl border border-border bg-bg-base/40 p-2.5">
        {SLOT_ORDER.map(({ key, labelKey }, idx) => {
          const opts = AVATAR_SLOT_OPTIONS[key];
          const currentId = selection[key];
          return (
            <div key={key} className="flex flex-col gap-1.5">
              {idx > 0 && <Separator className="opacity-50" />}
              <div className="flex items-center gap-2">
                <span className="w-10 shrink-0 text-[10px] font-medium text-fg-muted truncate">
                  {t(labelKey)}
                </span>
                <div className="grid flex-1 grid-cols-6 gap-1">
                  {opts.map((opt) => {
                    const selected = !customId && currentId === opt.id;
                    const previewUrl =
                      opt.id === "none"
                        ? null
                        : renderAccessoryPreviewDataUrl(
                            selection.color,
                            key,
                            opt.id,
                          );
                    const optLabel = t(opt.labelKey as TranslationKey);
                    return (
                      <Tip key={opt.id} label={optLabel} side="top">
                        <Button
                          data-no-press-scale
                          variant="ghost"
                          size="icon-sm"
                          type="button"
                          aria-pressed={selected}
                          aria-label={optLabel}
                          onClick={() =>
                            applySelection({ ...selection, [key]: opt.id })
                          }
                          className={cn(
                            "h-9 w-full rounded-lg border p-0.5",
                            selected
                              ? "border-accent bg-accent-soft text-fg"
                              : "border-border bg-bg-surface text-fg-muted hover:border-border-strong hover:text-fg",
                          )}
                        >
                          {previewUrl ? (
                            <img
                              src={previewUrl}
                              alt={optLabel}
                              className="h-7 w-7 rounded object-contain"
                            />
                          ) : (
                            <Prohibit className="h-3.5 w-3.5 text-fg-subtle" />
                          )}
                        </Button>
                      </Tip>
                    );
                  })}
                </div>
              </div>
            </div>
          );
        })}
      </div>

      {/* Sticky Action Footer */}
      <div className="sticky bottom-0 flex items-center justify-end gap-2 bg-inherit pt-1">
        <Button
          variant="outline"
          size="sm"
          type="button"
          onClick={onCancel}
        >
          {t("common.cancel")}
        </Button>
        <Button
          variant="default"
          size="sm"
          type="button"
          data-testid="avatar-studio-save"
          disabled={saving || uploading}
          onClick={() => void onSave(effectiveAvatarId)}
        >
          {saveLabel ?? t("avatarStudio.save")}
        </Button>
      </div>
    </div>
  );
}
