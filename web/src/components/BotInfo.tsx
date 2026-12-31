import { useEffect, useRef, useState } from "react";
import { FolderOpen, GearSix, PencilSimple } from "@phosphor-icons/react";
import type { BotProfile, UserSettings } from "@/lib/types";
import { translateDriver, useI18n } from "@/lib/i18n";
import { BotAvatar } from "./BotAvatar";
import { MessengerRow, useMessengerLinks } from "./MessengerLinks";
import { ModelPicker, type UpdateBotModel } from "./ModelPicker";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { Tip } from "@/components/ui/tooltip";

type BasicField = "name" | "role" | "persona_prompt";

/** What a chat app shows behind "...": who this is, and how the chat behaves. */
export function BotInfo({
  bot,
  settings,
  installedClis,
  readyApiProviders,
  pinned,
  token,
  hasToken,
  openingFolder,
  onEditAvatar,
  onChange,
  onUpdateModel,
  onTogglePin,
  onOpenFolder,
  onOpenSettings,
}: {
  bot: BotProfile;
  settings: UserSettings | null;
  installedClis: readonly string[];
  readyApiProviders: readonly string[];
  pinned: boolean;
  token: string | null;
  hasToken: boolean;
  openingFolder: boolean;
  onEditAvatar: () => void;
  /** Resolves to `false` when the change was not saved. */
  onChange: (change: Partial<BotProfile>) => Promise<boolean>;
  onUpdateModel?: UpdateBotModel;
  onTogglePin: () => void;
  onOpenFolder: () => void;
  onOpenSettings: () => void;
}) {
  const { t } = useI18n();
  const messengers = useMessengerLinks(token, true);
  const save = (field: BasicField) => (value: string) => onChange({ [field]: value });
  return (
    <Card data-testid="bot-info" className="flex flex-col gap-3 p-3">
      <div className="flex items-center gap-3">
        <Tip label={t("avatarStudio.clickToEdit")} side="top">
          <Button
            data-no-press-scale
            variant="ghost"
            type="button"
            disabled={!hasToken}
            onClick={onEditAvatar}
            aria-label={t("avatarStudio.clickToEdit")}
            className="group/av relative h-11 w-11 shrink-0 rounded-xl p-0 hover:bg-transparent"
          >
            <BotAvatar avatar={bot.avatar} size={44} label={bot.name} />
            <span className="pointer-events-none absolute inset-0 flex items-center justify-center rounded-xl bg-black/55 text-white opacity-0 transition-opacity group-hover/av:opacity-100">
              <PencilSimple className="h-4 w-4" />
            </span>
          </Button>
        </Tip>
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <SavedText
            label={t("settings.botName")}
            value={bot.name}
            required
            disabled={!hasToken}
            onSave={save("name")}
            className="h-7 text-sm font-semibold"
          />
          <SavedText
            label={t("settings.botRole")}
            value={bot.role}
            required
            disabled={!hasToken}
            onSave={save("role")}
            className="h-6 text-[11px] text-fg-muted"
          />
        </div>
      </div>
      <div className="flex flex-col gap-1">
        <Label className="text-[11px] text-fg-muted">{t("settings.botPersona")}</Label>
        <SavedText
          label={t("settings.botPersona")}
          value={bot.persona_prompt}
          multiline
          disabled={!hasToken}
          onSave={save("persona_prompt")}
          placeholder={t("settings.botPersonaPlaceholder")}
          className="text-[11px] leading-relaxed"
        />
      </div>
      <Separator />
      {bot.driver !== "mock" && onUpdateModel && (
        <div className="flex items-center justify-between gap-2 text-xs">
          <span className="shrink-0 text-fg-muted">
            {translateDriver(t, bot.driver)}
          </span>
          <ModelPicker
            bot={bot}
            settings={settings}
            installedClis={installedClis}
            readyApiProviders={readyApiProviders}
            disabled={!hasToken}
            onUpdate={onUpdateModel}
            className="-mr-2"
          />
        </div>
      )}
      <div className="flex items-center justify-between gap-2">
        <Label htmlFor="bot-pinned" className="text-xs font-normal text-fg-muted">
          {t("botInfo.pin")}
        </Label>
        <Switch
          id="bot-pinned"
          checked={pinned}
          disabled={!hasToken}
          onCheckedChange={onTogglePin}
        />
      </div>
      <MessengerRow
        bot={bot}
        links={messengers.links}
        token={token}
        onChanged={messengers.refresh}
      />
      <Separator />
      <div className="grid grid-cols-2 gap-1.5">
        <Button
          variant="outline"
          size="sm"
          className="w-full gap-1.5 text-xs"
          onClick={onOpenSettings}
        >
          <GearSix className="h-3.5 w-3.5" />
          {t("botInfo.more")}
        </Button>
        <Button
          variant="outline"
          size="sm"
          className="w-full gap-1.5 text-xs"
          disabled={!hasToken || openingFolder}
          onClick={onOpenFolder}
        >
          <FolderOpen className="h-3.5 w-3.5" />
          {t("rightSidebar.openBotFolder")}
        </Button>
      </div>
    </Card>
  );
}

/** Text that is saved when the field is left. */
function SavedText({
  label,
  value,
  required = false,
  multiline = false,
  disabled,
  placeholder,
  className,
  onSave,
}: {
  label: string;
  value: string;
  required?: boolean;
  multiline?: boolean;
  disabled: boolean;
  placeholder?: string;
  className: string;
  onSave: (value: string) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState(value);
  const focused = useRef(false);
  useEffect(() => {
    if (!focused.current) setDraft(value);
  }, [value]);
  const leave = () => {
    focused.current = false;
    const next = draft.trim();
    if (next === value.trim() || (required && !next)) {
      setDraft(value);
      return;
    }
    void onSave(next).then((saved) => {
      if (!saved) setDraft(value);
    });
  };
  const shared = {
    value: draft,
    disabled,
    placeholder,
    "aria-label": label,
    onFocus: () => {
      focused.current = true;
    },
    onBlur: leave,
  };
  if (multiline) {
    return (
      <Textarea
        {...shared}
        rows={3}
        onChange={(e) => setDraft(e.target.value)}
        className={className}
      />
    );
  }
  return (
    <Input
      {...shared}
      onChange={(e) => setDraft(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && !e.nativeEvent.isComposing) e.currentTarget.blur();
        if (e.key === "Escape") {
          e.stopPropagation();
          setDraft(value);
        }
      }}
      className={`border-transparent bg-transparent px-1.5 hover:border-border focus:bg-bg-base ${className}`}
    />
  );
}
