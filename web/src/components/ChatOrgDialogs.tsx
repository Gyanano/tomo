import { useEffect, useState } from "react";
import { Check, SpinnerGap } from "@phosphor-icons/react";
import type { BotProfile, ChatCategory, ChatGroup } from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import { cn, isImeKey } from "@/lib/utils";
import { Avatar, AvatarFallback } from "./ui/avatar";
import { BotAvatar } from "./BotAvatar";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

export function GroupAvatarMosaic({
  bots,
  size = 24,
  className,
}: {
  bots: BotProfile[];
  size?: number;
  className?: string;
}) {
  const shown = bots.slice(0, 4);
  if (shown.length === 0) {
    return (
      <span
        style={{ width: size, height: size }}
        className={cn(
          "inline-flex shrink-0 items-center justify-center rounded-md border border-border-strong bg-bg-elevated font-mono text-[10px] font-semibold text-fg-muted",
          className,
        )}
      >
        G
      </span>
    );
  }
  if (shown.length === 1) {
    return (
      <BotAvatar avatar={shown[0].avatar} size={size} className={className} />
    );
  }
  const tile = Math.max(8, Math.floor((size - 5) / 2));
  return (
    <span
      style={{ width: size, height: size }}
      className={cn(
        "grid shrink-0 grid-cols-2 grid-rows-2 place-items-center gap-[1px] overflow-hidden rounded-md border border-border bg-bg-base p-[1px]",
        className,
      )}
    >
      {Array.from({ length: 4 }, (_, i) => {
        const bot = shown[i];
        return bot ? (
          <BotAvatar
            key={bot.id}
            label={bot.name}
            avatar={bot.avatar}
            size={tile}
            className="rounded-sm ring-0"
          />
        ) : (
          <Avatar
            aria-hidden
            key={i}
            className="rounded-sm"
            style={{ width: tile, height: tile }}
          >
            <AvatarFallback className="rounded-sm bg-secondary" />
          </Avatar>
        );
      })}
    </span>
  );
}

const NO_CATEGORY = "__none__";

export function GroupDialog({
  open,
  onOpenChange,
  initial,
  bots,
  categories,
  initialPinned = false,
  onSave,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initial: ChatGroup | null;
  bots: BotProfile[];
  categories: ChatCategory[];
  initialPinned?: boolean;
  onSave: (group: ChatGroup, pinned: boolean) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [memberIds, setMemberIds] = useState<string[]>([]);
  const [categoryId, setCategoryId] = useState<string>(NO_CATEGORY);
  const [pinned, setPinned] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    setName(initial?.name ?? "");
    setDescription(initial?.description ?? "");
    setMemberIds(
      initial?.member_bot_ids ??
        bots
          .filter((b) => b.enabled)
          .slice(0, 2)
          .map((b) => b.id),
    );
    setCategoryId(initial?.category_id || NO_CATEGORY);
    setPinned(Boolean(initial?.pinned || initialPinned));
    setSaving(false);
  }, [open, initial, initialPinned, bots]);

  const toggleMember = (id: string) => {
    setMemberIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const canSave = name.trim().length > 0 && memberIds.length > 0 && !saving;

  const handleSubmit = async () => {
    if (!canSave) return;
    setSaving(true);
    const id = initial?.id ?? `grp-${Date.now().toString(36)}`;
    const ok = await onSave(
      {
        id,
        name: name.trim(),
        description: description.trim(),
        member_bot_ids: memberIds,
        category_id: categoryId === NO_CATEGORY ? null : categoryId,
        pinned,
        created_at_ms: initial?.created_at_ms ?? Date.now(),
      },
      pinned,
    );
    setSaving(false);
    if (ok) {
      onOpenChange(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!saving) onOpenChange(next);
      }}
    >
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>
            {initial ? t("chat.groupDialogEdit") : t("chat.groupDialogCreate")}
          </DialogTitle>
        </DialogHeader>

        <div className="flex flex-col gap-3.5 px-4 py-3">
          <div className="flex flex-col gap-1">
            <label className="text-[11px] font-medium text-fg-muted">
              {t("chat.groupName")}
            </label>
            <Input
              autoFocus
              disabled={saving}
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t("chat.groupNamePlaceholder")}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !isImeKey(e) && canSave) void handleSubmit();
              }}
            />
          </div>

          <div className="flex flex-col gap-1">
            <label className="text-[11px] font-medium text-fg-muted">
              {t("chat.groupDesc")}
            </label>
            <Input
              disabled={saving}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              placeholder={t("chat.groupDescPlaceholder")}
            />
          </div>

          <div className="flex flex-col gap-1.5">
            <label className="text-[11px] font-medium text-fg-muted">
              {t("chat.groupMembers")}
            </label>
            <div className="flex max-h-40 flex-col gap-1 overflow-y-auto thin-scroll">
              {bots.map((bot) => {
                const active = memberIds.includes(bot.id);
                return (
                  <Button
                    variant="ghost"
                    key={bot.id}
                    type="button"
                    disabled={saving}
                    onClick={() => toggleMember(bot.id)}
                    className={cn(
                      "h-auto justify-start whitespace-normal p-0 press-scale flex items-center justify-between gap-2 rounded-md border px-2.5 py-1.5 text-left text-xs disabled:opacity-50",
                      active
                        ? "border-border-strong bg-bg-elevated text-fg"
                        : "border-border bg-bg-base text-fg-muted hover:bg-bg-hover hover:text-fg",
                    )}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <BotAvatar avatar={bot.avatar} size={20} />
                      <span className="truncate font-medium">{bot.name}</span>
                      <span className="truncate text-[10px] text-fg-subtle">
                        {bot.role}
                      </span>
                    </span>
                    {active && (
                      <Check className="h-3.5 w-3.5 shrink-0 text-fg" />
                    )}
                  </Button>
                );
              })}
            </div>
            {memberIds.length === 0 && (
              <span className="text-[11px] text-status-danger">
                {t("chat.groupNeedMembers")}
              </span>
            )}
          </div>

          {categories.length > 0 && (
            <div className="flex flex-col gap-1">
              <label className="text-[11px] font-medium text-fg-muted">
                {t("chat.groupCategory")}
              </label>
              <Select
                value={categoryId}
                disabled={saving}
                onValueChange={setCategoryId}
              >
                <SelectTrigger>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={NO_CATEGORY}>
                    {t("chat.noCategory")}
                  </SelectItem>
                  {categories.map((cat) => (
                    <SelectItem key={cat.id} value={cat.id}>
                      {cat.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}

          <div className="flex items-center justify-between rounded-md border border-border bg-bg-base px-3 py-2">
            <span className="text-xs text-fg">{t("chat.groupPin")}</span>
            <Switch
              checked={pinned}
              disabled={saving}
              onCheckedChange={setPinned}
            />
          </div>
        </div>

        <DialogFooter>
          <Button
            variant="ghost"
            disabled={saving}
            onClick={() => onOpenChange(false)}
          >
            {t("common.cancel")}
          </Button>
          <Button
            variant="default"
            disabled={!canSave}
            onClick={() => void handleSubmit()}
          >
            {saving && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
            {t("common.save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function CategoryDialog({
  open,
  onOpenChange,
  initial,
  existingCategories = [],
  nextOrder = 0,
  onSave,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initial: ChatCategory | null;
  existingCategories?: ChatCategory[];
  nextOrder?: number;
  onSave: (category: ChatCategory) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const [name, setName] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    setName(initial?.name ?? "");
    setSaving(false);
  }, [open, initial]);

  const trimmedName = name.trim();
  const isDuplicate =
    trimmedName.length > 0 &&
    existingCategories.some((c) => {
      if (initial && c.id === initial.id) return false;
      const needle = trimmedName.toLowerCase();
      if (c.name.trim().toLowerCase() === needle) return true;
      if (c.id === "cat-groups" && t("chat.groupsSection").trim().toLowerCase() === needle) {
        return true;
      }
      if (c.id === "cat-bots" && t("chat.botsSection").trim().toLowerCase() === needle) {
        return true;
      }
      return false;
    });
  const canSave = trimmedName.length > 0 && !isDuplicate && !saving;

  const handleSubmit = async () => {
    if (!canSave) return;
    setSaving(true);
    const ok = await onSave({
      id: initial?.id ?? `cat-${Date.now().toString(36)}`,
      name: trimmedName,
      order: initial?.order ?? nextOrder,
      collapsed: initial?.collapsed ?? false,
    });
    setSaving(false);
    if (ok) {
      onOpenChange(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!saving) onOpenChange(next);
      }}
    >
      <DialogContent className="max-w-sm">
        <DialogHeader>
          <DialogTitle>
            {initial ? t("chat.catDialogRename") : t("chat.catDialogCreate")}
          </DialogTitle>
        </DialogHeader>

        <div className="flex flex-col gap-1 px-4 py-3">
          <label className="text-[11px] font-medium text-fg-muted">
            {t("chat.catName")}
          </label>
          <Input
            autoFocus
            disabled={saving}
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={t("chat.catNamePlaceholder")}
            className={isDuplicate ? "border-status-danger" : undefined}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !isImeKey(e) && canSave) void handleSubmit();
            }}
          />
          {isDuplicate && (
            <span className="text-[11px] text-status-danger">
              {t("chat.catNameDuplicate")}
            </span>
          )}
        </div>

        <DialogFooter>
          <Button
            variant="ghost"
            disabled={saving}
            onClick={() => onOpenChange(false)}
          >
            {t("common.cancel")}
          </Button>
          <Button
            variant="default"
            disabled={!canSave}
            onClick={() => void handleSubmit()}
          >
            {saving && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
            {t("common.save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
