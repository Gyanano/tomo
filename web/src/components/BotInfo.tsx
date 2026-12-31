import { useEffect, useState, type ReactNode } from "react";
import {
  Brain,
  CaretDown,
  CaretRight,
  FolderOpen,
  GearSix,
  PencilSimple,
  SpinnerGap,
} from "@phosphor-icons/react";
import type { BotProfile, UserSettings } from "@/lib/types";
import { fetchBotMemory } from "@/lib/api";
import { translateDriver, useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import { FocusPage } from "./FocusPage";
import { MessengerRow, useMessengerLinks } from "./MessengerLinks";
import { ModelPicker, type UpdateBotModel } from "./ModelPicker";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { Tip } from "@/components/ui/tooltip";

/** Page that takes over the sidebar. */
export type BotPage = "profile" | "avatar" | "persona" | "memory";

/** The first words of the instructions, without the marks of Markdown. */
function introduction(persona: string): string {
  const [first] = persona.trim().split(/\n(?=#{1,6}\s)/);
  const body = /^#{1,6}\s/.test(first) ? first.replace(/^.*\n?/, "") : first;
  return (body.trim() || persona.trim())
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/\*\*|`/g, "")
    .replace(/\s*\n\s*/g, " ");
}

/** What a chat app shows behind "...": who this is, and how the chat behaves. It is there to read;
 *  a change opens a page of its own. */
export function BotInfo({
  bot,
  settings,
  installedClis,
  readyApiProviders,
  pinned,
  token,
  hasToken,
  openingFolder,
  onOpenPage,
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
  onOpenPage: (page: BotPage) => void;
  onUpdateModel?: UpdateBotModel;
  onTogglePin: () => void;
  onOpenFolder: () => void;
  onOpenSettings: () => void;
}) {
  const { t } = useI18n();
  const messengers = useMessengerLinks(token, true);
  const intro = introduction(bot.persona_prompt);
  return (
    <Card data-testid="bot-info" className="flex flex-col gap-3 p-3">
      <div className="flex items-center gap-3">
        <BotAvatar avatar={bot.avatar} size={44} label={bot.name} />
        <div className="min-w-0 flex-1 select-text">
          <h3 className="truncate text-sm font-semibold text-fg">{bot.name}</h3>
          <p className="truncate text-[11px] text-fg-muted">{bot.role}</p>
        </div>
        <Tip label={t("botInfo.editProfile")} side="left">
          <Button
            variant="ghost"
            size="icon-sm"
            className="shrink-0 text-fg-subtle hover:text-fg"
            disabled={!hasToken}
            aria-label={t("botInfo.editProfile")}
            onClick={() => onOpenPage("profile")}
          >
            <PencilSimple className="h-3.5 w-3.5" />
          </Button>
        </Tip>
      </div>
      <div className="flex flex-col items-start gap-1">
        {intro && (
          <p className="line-clamp-4 select-text text-xs leading-relaxed text-fg-muted">{intro}</p>
        )}
        <Button
          variant="ghost"
          size="sm"
          className="-ml-1.5 h-6 gap-0.5 px-1.5 text-[11px] font-normal text-fg-subtle hover:text-fg"
          onClick={() => onOpenPage("persona")}
        >
          {t(intro ? "botInfo.readPersona" : "botInfo.addPersona")}
          <CaretRight className="h-3 w-3" />
        </Button>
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
      <Collapsible className="-my-1.5">
        <CollapsibleTrigger asChild>
          <Button
            variant="ghost"
            className="group h-8 w-full justify-between px-0 text-xs font-normal text-fg-muted hover:bg-transparent hover:text-fg"
          >
            {t("botInfo.advanced")}
            <CaretDown className="h-3 w-3 -rotate-90 text-fg-subtle transition-transform duration-200 group-data-[state=open]:rotate-0" />
          </Button>
        </CollapsibleTrigger>
        <CollapsibleContent className="-mx-1.5 flex flex-col pb-1">
          <MemoryLine
            botId={bot.id}
            token={token}
            onOpen={() => onOpenPage("memory")}
          />
          <Line
            icon={<GearSix className="h-3.5 w-3.5" />}
            label={t("botInfo.more")}
            onClick={onOpenSettings}
          />
          <Line
            icon={<FolderOpen className="h-3.5 w-3.5" />}
            label={t("rightSidebar.openBotFolder")}
            disabled={!hasToken || openingFolder}
            onClick={onOpenFolder}
          />
        </CollapsibleContent>
      </Collapsible>
    </Card>
  );
}

function Line({
  icon,
  label,
  detail,
  disabled = false,
  onClick,
}: {
  icon: ReactNode;
  label: string;
  detail?: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      variant="ghost"
      disabled={disabled}
      onClick={onClick}
      className="h-8 w-full justify-start gap-2 px-1.5 text-xs font-normal text-fg"
    >
      <span className="shrink-0 text-fg-subtle">{icon}</span>
      <span className="min-w-0 flex-1 truncate text-left">{label}</span>
      {detail && <span className="shrink-0 text-[11px] text-fg-subtle">{detail}</span>}
      <CaretRight className="h-3 w-3 shrink-0 text-fg-subtle" />
    </Button>
  );
}

/** Looks up how much the Bot remembers once the user unfolds the section. */
function MemoryLine({
  botId,
  token,
  onOpen,
}: {
  botId: string;
  token: string | null;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const [length, setLength] = useState<number | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    fetchBotMemory(botId, token, controller.signal).then(
      (memory) => setLength((memory.content ?? "").trim().length),
      () => undefined,
    );
    return () => controller.abort();
  }, [botId, token]);
  const detail =
    length === null
      ? undefined
      : length === 0
        ? t("botInfo.memoryEmpty")
        : t("botInfo.memoryLength", { n: length.toLocaleString() });
  return (
    <Line
      icon={<Brain className="h-3.5 w-3.5" />}
      label={t("botInfo.memory")}
      detail={detail}
      onClick={onOpen}
    />
  );
}

/** Name, role and picture of a Bot on a page of their own. */
export function BotProfilePage({
  bot,
  onChange,
  onEditAvatar,
  onBack,
  onClose,
}: {
  bot: BotProfile;
  /** Resolves to `false` when the change was not saved. */
  onChange: (change: Partial<BotProfile>) => Promise<boolean>;
  onEditAvatar: () => void;
  onBack: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(bot.name);
  const [role, setRole] = useState(bot.role);
  const [saving, setSaving] = useState(false);
  const changed = name.trim() !== bot.name || role.trim() !== bot.role;
  const valid = name.trim() !== "" && role.trim() !== "";
  const save = async () => {
    if (!changed || !valid || saving) return;
    setSaving(true);
    const saved = await onChange({ name: name.trim(), role: role.trim() });
    setSaving(false);
    if (saved) onBack();
  };
  const onEnter = (e: React.KeyboardEvent) => {
    if (e.key === "Enter" && !e.nativeEvent.isComposing) void save();
  };
  return (
    <FocusPage
      title={t("botInfo.editProfile")}
      unsaved={changed}
      onBack={onBack}
      onClose={onClose}
      actions={
        <Button
          size="sm"
          className="h-7 text-[11px]"
          disabled={!changed || !valid || saving}
          onClick={() => void save()}
        >
          {saving && <SpinnerGap className="h-3 w-3 animate-spin" />}
          {t("common.save")}
        </Button>
      }
    >
      <div className="flex flex-col gap-4 px-4 py-5">
        <div className="flex flex-col items-center gap-2">
          <BotAvatar avatar={bot.avatar} size={72} label={bot.name} />
          {/* The picture has a page of its own, so words that are not saved come first. */}
          <Button
            variant="outline"
            size="sm"
            className="h-7 text-[11px]"
            disabled={changed}
            onClick={onEditAvatar}
          >
            {t("botInfo.changeAvatar")}
          </Button>
        </div>
        <Field id="bot-name" label={t("settings.botName")} value={name} onChange={setName} onKeyDown={onEnter} />
        <Field id="bot-role" label={t("settings.botRole")} value={role} onChange={setRole} onKeyDown={onEnter} />
      </div>
    </FocusPage>
  );
}

function Field({
  id,
  label,
  value,
  onChange,
  onKeyDown,
}: {
  id: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
  onKeyDown: (e: React.KeyboardEvent) => void;
}) {
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id} className="text-[11px] text-fg-muted">
        {label}
      </Label>
      <Input
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={onKeyDown}
        className={cn("h-9 text-xs", !value.trim() && "border-status-danger")}
      />
    </div>
  );
}
