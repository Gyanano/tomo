import { useMemo, useRef, useState } from "react";
import {
  ArrowClockwise,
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
  ORIGINAL_AVATAR_KIT,
  avatarIdToKitSelection,
  encodeAvatarKit,
  getAvatarColorHex,
  getAvatarColorLabelKey,
  isSameAvatarKit,
  randomizeAvatarKit,
  renderAccessoryPreviewDataUrl,
  renderAvatarKitDataUrl,
  type AvatarKitSelection,
  type AvatarSlotKey,
} from "@/lib/avatar-kit";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import type { BotAvatarId } from "@/lib/types";
import { cn } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { Tip } from "@/components/ui/tooltip";

interface AvatarStudioPanelProps {
  botName: string;
  initialAvatar: BotAvatarId | string;
  compact?: boolean;
  saving?: boolean;
  uploading?: boolean;
  canUpload?: boolean;
  onUploadCustom?: (file: File) => Promise<BotAvatarId | null>;
  onSave: (nextAvatar: BotAvatarId) => void | Promise<void>;
  onCancel: () => void;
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
  uploading = false,
  canUpload = false,
  onUploadCustom,
  onSave,
  onCancel,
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
  const [redoStack, setRedoStack] = useState<AvatarKitSelection[]>([]);

  const applySelection = (next: AvatarKitSelection) => {
    if (customId === null && isSameAvatarKit(next, selection)) return;
    setUndoStack((prev) => [...prev.slice(-99), selection]);
    setRedoStack([]);
    setCustomId(null);
    setSelection(next);
  };

  const handleUndo = () => {
    if (undoStack.length === 0) return;
    const prevSel = undoStack[undoStack.length - 1];
    setUndoStack((prev) => prev.slice(0, -1));
    setRedoStack((prev) => [...prev, selection]);
    setCustomId(null);
    setSelection(prevSel);
  };

  const handleRedo = () => {
    if (redoStack.length === 0) return;
    const nextSel = redoStack[redoStack.length - 1];
    setRedoStack((prev) => prev.slice(0, -1));
    setUndoStack((prev) => [...prev, selection]);
    setCustomId(null);
    setSelection(nextSel);
  };

  const handleRandomize = () => {
    applySelection(randomizeAvatarKit(selection));
  };

  const handleReset = () => {
    applySelection({ ...ORIGINAL_AVATAR_KIT });
  };

  const handleFileChange = async (file: File) => {
    if (!onUploadCustom) return;
    const uploaded = await onUploadCustom(file);
    if (uploaded) {
      setCustomId(uploaded);
    }
  };

  const effectiveAvatarId: BotAvatarId =
    customId ?? encodeAvatarKit(selection);
  const heroUrl = useMemo(
    () => (customId ? null : renderAvatarKitDataUrl(selection)),
    [customId, selection],
  );

  const traitLabels = useMemo(() => {
    if (customId) return [t("avatarStudio.customUploadedHint")];
    const items: string[] = [
      t(getAvatarColorLabelKey(selection.color) as TranslationKey),
    ];
    for (const slot of SLOT_ORDER) {
      const id = selection[slot.key];
      if (id === "none") continue;
      const opt = AVATAR_SLOT_OPTIONS[slot.key].find((o) => o.id === id);
      if (opt) items.push(t(opt.labelKey as TranslationKey));
    }
    return items;
  }, [customId, selection, t]);

  const titleLabel = customId
    ? t("avatarStudio.customUploadedHint")
    : isSameAvatarKit(selection, ORIGINAL_AVATAR_KIT)
      ? t("avatarStudio.originalLogo")
      : t("avatarStudio.customAvatar");

  const activeColorHex = getAvatarColorHex(selection.color);

  return (
    <div
      data-testid="avatar-studio-panel"
      className="flex flex-col gap-3"
    >
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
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
          {!compact && (
            <Badge variant="neutral" className="max-w-[140px] truncate">
              {botName}
            </Badge>
          )}
        </div>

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
          <Tip label={t("avatarStudio.redo")} side="bottom">
            <Button
              variant="ghost"
              size="icon-sm"
              type="button"
              disabled={redoStack.length === 0}
              onClick={handleRedo}
              aria-label={t("avatarStudio.redo")}
              className="h-7 w-7"
            >
              <ArrowClockwise className="h-3.5 w-3.5" />
            </Button>
          </Tip>
          <Button
            variant="outline"
            size="sm"
            type="button"
            onClick={handleReset}
            className="h-7 px-2 text-[11px]"
          >
            {t("avatarStudio.resetOriginal")}
          </Button>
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

      {/* Live Preview Stage */}
      <div
        className={cn(
          "flex flex-col items-center gap-3 rounded-xl border border-border bg-bg-base/70 p-4",
          !compact && "min-[580px]:flex-row min-[580px]:justify-between",
        )}
      >
        <div
          className={cn(
            "flex items-center justify-center rounded-xl border border-border/70 bg-bg-surface p-3",
            compact ? "w-full" : "w-full min-[580px]:w-auto",
          )}
          style={{
            backgroundImage:
              "radial-gradient(hsl(var(--border-strong) / 0.55) 1px, transparent 1px)",
            backgroundSize: "14px 14px",
          }}
        >
          {customId ? (
            <BotAvatar
              avatar={customId}
              size={compact ? 96 : 116}
              label={botName}
            />
          ) : (
            <img
              src={heroUrl ?? ""}
              alt={botName}
              className={cn(
                "select-none object-contain drop-shadow-md",
                compact ? "h-24 w-24" : "h-[116px] w-[116px]",
              )}
            />
          )}
        </div>

        <div className="flex min-w-0 flex-1 flex-col items-center gap-2.5 min-[580px]:items-start">
          <div className="flex flex-col items-center gap-1 min-[580px]:items-start">
            <span className="text-xs font-semibold text-fg">{titleLabel}</span>
            <div className="flex flex-wrap items-center justify-center gap-1 min-[580px]:justify-start">
              {traitLabels.map((lbl) => (
                <Badge
                  key={lbl}
                  variant="neutral"
                  className="px-1.5 py-0 text-[10px] font-normal"
                >
                  {lbl}
                </Badge>
              ))}
            </div>
          </div>

          <div className="flex items-center gap-3 text-[10px] font-mono text-fg-subtle">
            <div className="flex items-center gap-1">
              <BotAvatar avatar={effectiveAvatarId} size={24} label={botName} />
              <span>24</span>
            </div>
            <div className="flex items-center gap-1">
              <BotAvatar avatar={effectiveAvatarId} size={36} label={botName} />
              <span>36</span>
            </div>
          </div>

          {onUploadCustom && (
            <>
              {/* shadcn-file-input */}
              <input
                ref={fileRef}
                type="file"
                accept="image/png,image/jpeg,image/webp"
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
                className="h-7 gap-1.5 text-[11px]"
              >
                <Upload className="h-3.5 w-3.5" />
                <span>
                  {t(uploading ? "bot.uploading" : "avatarStudio.uploadCustom")}
                </span>
              </Button>
            </>
          )}
        </div>
      </div>

      {/* Controls Card */}
      <div className="flex flex-col gap-3 rounded-xl border border-border bg-bg-base/50 p-3.5">
        {/* Color Swatches */}
        <div className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] font-semibold text-fg">
              {t("avatarStudio.slotColor")}
            </span>
            <span className="font-mono text-[10px] text-fg-subtle">
              {t(getAvatarColorLabelKey(selection.color) as TranslationKey)} ·{" "}
              {activeColorHex}
            </span>
          </div>
          <div
            className={cn(
              "grid gap-2",
              compact ? "grid-cols-5" : "grid-cols-10",
            )}
          >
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
                      "mx-auto h-7 w-7 rounded-full border border-black/15 p-0 text-black/85 hover:opacity-90",
                      selected &&
                        "ring-2 ring-ring ring-offset-2 ring-offset-bg-base",
                    )}
                  >
                    {selected && <Check className="h-3.5 w-3.5" weight="bold" />}
                  </Button>
                </Tip>
              );
            })}
          </div>
        </div>

        {/* Accessory Slot Grids */}
        {SLOT_ORDER.map(({ key, labelKey }) => {
          const opts = AVATAR_SLOT_OPTIONS[key];
          const currentId = selection[key];
          const currentOpt = opts.find((o) => o.id === currentId);
          return (
            <div key={key} className="flex flex-col gap-2">
              <Separator className="opacity-60" />
              <div className="flex items-center justify-between gap-2">
                <span className="text-[11px] font-semibold text-fg">
                  {t(labelKey)}
                </span>
                <span className="text-[10px] text-fg-subtle">
                  {currentOpt
                    ? t(currentOpt.labelKey as TranslationKey)
                    : t("avatarStudio.optNone")}
                </span>
              </div>
              <div
                className={cn(
                  "grid gap-1.5",
                  compact ? "grid-cols-3" : "grid-cols-6",
                )}
              >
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
                  return (
                    <Button
                      key={opt.id}
                      data-no-press-scale
                      variant="ghost"
                      type="button"
                      aria-pressed={selected}
                      onClick={() =>
                        applySelection({ ...selection, [key]: opt.id })
                      }
                      className={cn(
                        "h-auto flex-col gap-1 whitespace-normal rounded-lg border px-1 py-1.5 text-[10px]",
                        selected
                          ? "border-accent bg-accent-soft text-fg"
                          : "border-border bg-bg-surface text-fg-muted hover:border-border-strong hover:text-fg",
                      )}
                    >
                      {previewUrl ? (
                        <img
                          src={previewUrl}
                          alt={t(opt.labelKey as TranslationKey)}
                          className="h-9 w-9 rounded object-contain"
                        />
                      ) : (
                        <span className="flex h-9 w-9 items-center justify-center rounded bg-bg-elevated/60 text-fg-subtle">
                          <Prohibit className="h-4 w-4" />
                        </span>
                      )}
                      <span className="max-w-full truncate">
                        {t(opt.labelKey as TranslationKey)}
                      </span>
                    </Button>
                  );
                })}
              </div>
            </div>
          );
        })}
      </div>

      {/* Actions */}
      <div className="flex items-center justify-end gap-2 pt-1">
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
          {t("avatarStudio.save")}
        </Button>
      </div>
    </div>
  );
}
