import { useEffect, useMemo, useRef, useState } from "react";
import {
  MagnifyingGlass,
  PencilSimple,
  Plus,
  SquaresFour,
} from "@phosphor-icons/react";
import { uploadCustomAvatar } from "@/lib/api";
import {
  BOT_ROLE_PRESETS,
  ORIGINAL_AVATAR_KIT,
  encodeAvatarKit,
  randomizeAvatarKit,
  type BotRolePreset,
} from "@/lib/avatar-kit";
import { translateDriver, useI18n, type TranslationKey } from "@/lib/i18n";
import {
  API_PROVIDER_IDS,
  CLI_PROVIDER_IDS,
  getInstalledRealProviders,
  isBotProviderAvailable,
  pickPreferredProvider,
} from "@/lib/bots";
import { WarningCircle } from "@phosphor-icons/react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import type {
  BotAvatarId,
  BotProfile,
  DriverChoice,
  ProjectSummary,
  ReasoningEffort,
  SandboxChoice,
} from "@/lib/types";
import { basename, cn } from "@/lib/utils";
import { AvatarStudioPanel } from "./AvatarStudioPanel";
import { BotAvatar } from "./BotAvatar";
import { BotModelPicker } from "./BotModelPicker";
import {
  driverSupportsOffReasoning,
  driverSupportsReasoningEffort,
  isValidModelIdInput,
} from "@/lib/models";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "@/components/ui/sonner";
import { Textarea } from "@/components/ui/textarea";
import { Tip } from "@/components/ui/tooltip";

const FOLLOW_ACTIVE_PROJECT = "__follow__";

/**
 * Select items for a driver dropdown. Lists only drivers that work on this machine, plus the
 * current value when it is unavailable, so the trigger never goes blank.
 */
export function DriverOptions({
  value,
  installedClis,
  readyApiProviders = [],
  includeCompare = false,
}: {
  value: string;
  installedClis: readonly string[];
  readyApiProviders?: readonly string[];
  includeCompare?: boolean;
}) {
  const { t } = useI18n();
  const ready = getInstalledRealProviders(installedClis, readyApiProviders);
  const groups = [
    { label: t("settings.groupCli"), ids: CLI_PROVIDER_IDS },
    { label: t("settings.groupApi"), ids: API_PROVIDER_IDS },
  ]
    .map(({ label, ids }) => ({
      label,
      ids: ids.filter((id) => ready.includes(id)),
    }))
    .filter((group) => group.ids.length > 0);
  // Compare runs Claude and Codex side by side.
  const canCompare =
    includeCompare && ready.includes("claude") && ready.includes("codex");
  const isListed =
    ready.includes(value as DriverChoice) ||
    value === "auto" ||
    (value === "compare" && canCompare);

  return (
    <>
      {groups.map((group) => (
        <SelectGroup key={group.label}>
          <SelectLabel>{group.label}</SelectLabel>
          {group.ids.map((id) => (
            <SelectItem key={id} value={id}>
              {translateDriver(t, id)}
            </SelectItem>
          ))}
        </SelectGroup>
      ))}
      {canCompare && (
        <SelectItem value="compare">{t("composer.driverCompare")}</SelectItem>
      )}
      {value && !isListed && (
        <SelectItem value={value}>
          {t("settings.driverUnavailable", {
            driver: translateDriver(t, value),
          })}
        </SelectItem>
      )}
    </>
  );
}

interface CreateBotDialogProps {
  open: boolean;
  initialDraft?: Partial<BotProfile> | null;
  token: string | null;
  hasToken: boolean;
  defaultDriver: DriverChoice;
  defaultSandboxTier: SandboxChoice;
  projects: ProjectSummary[];
  installedClis: string[];
  readyApiProviders?: string[];
  onOpenChange: (open: boolean) => void;
  onOpenTemplates: () => void;
  onOpenProviderSettings: () => void;
  onCreateBot: (bot: BotProfile) => Promise<boolean>;
}

export function CreateBotDialog({
  open,
  initialDraft = null,
  token,
  hasToken,
  defaultDriver,
  defaultSandboxTier,
  projects,
  installedClis,
  readyApiProviders = [],
  onOpenChange,
  onOpenTemplates,
  onOpenProviderSettings,
  onCreateBot,
}: CreateBotDialogProps) {
  const { t } = useI18n();
  const installedReal = useMemo(
    () => getInstalledRealProviders(installedClis, readyApiProviders),
    [installedClis, readyApiProviders],
  );
  const [name, setName] = useState("");
  const [role, setRole] = useState("");
  const [avatar, setAvatar] = useState<BotAvatarId>(() =>
    encodeAvatarKit(ORIGINAL_AVATAR_KIT),
  );
  const [personaPrompt, setPersonaPrompt] = useState("");
  const [driver, setDriver] = useState<DriverChoice | "">("");
  const [modelOverride, setModelOverride] = useState("");
  const [reasoningEffort, setReasoningEffort] = useState<"" | ReasoningEffort>("");
  const [repoChoice, setRepoChoice] = useState<string>(FOLLOW_ACTIVE_PROJECT);
  const [editingAvatar, setEditingAvatar] = useState(false);
  const [creating, setCreating] = useState(false);
  const [uploading, setUploading] = useState(false);
  const uploadEpochRef = useRef(0);

  const wasOpenRef = useRef(false);

  useEffect(() => {
    uploadEpochRef.current += 1;
    setUploading(false);
    setCreating(false);
    setEditingAvatar(false);
    if (!open) {
      wasOpenRef.current = false;
      return;
    }
    if (wasOpenRef.current) return;
    wasOpenRef.current = true;
    setName(initialDraft?.name ?? "");
    setRole(initialDraft?.role ?? "");
    setAvatar(
      initialDraft?.avatar ??
        encodeAvatarKit(randomizeAvatarKit(ORIGINAL_AVATAR_KIT)),
    );
    setPersonaPrompt(initialDraft?.persona_prompt ?? "");
    setModelOverride(initialDraft?.model_override ?? "");
    setReasoningEffort(initialDraft?.reasoning_effort ?? "");
    const preferred = pickPreferredProvider(installedClis, readyApiProviders);
    const seedDriver = initialDraft?.driver;
    if (
      seedDriver &&
      isBotProviderAvailable(seedDriver, installedClis, readyApiProviders)
    ) {
      setDriver(seedDriver);
    } else if (
      isBotProviderAvailable(defaultDriver, installedClis, readyApiProviders)
    ) {
      setDriver(defaultDriver);
    } else {
      setDriver(preferred ?? "");
    }
    setRepoChoice(initialDraft?.default_repo_path ?? FOLLOW_ACTIVE_PROJECT);
  }, [open, initialDraft, defaultDriver, installedClis, readyApiProviders]);

  const providerReady =
    installedReal.length > 0 &&
    isBotProviderAvailable(driver, installedClis, readyApiProviders);

  const handleUploadCustom = async (
    file: File,
  ): Promise<BotAvatarId | null> => {
    if (!token || uploading) return null;
    const epoch = uploadEpochRef.current;
    setUploading(true);
    const notice = toast.loading(t("bot.uploading"));
    try {
      const res = await uploadCustomAvatar(token, file);
      if (epoch !== uploadEpochRef.current) return null;
      if (
        !res.ok ||
        !/^custom:[a-f0-9]{16,32}\.(png|jpg|webp)$/.test(res.avatar_id)
      ) {
        throw new Error(t("bot.uploadError"));
      }
      toast.success(t("bot.uploaded"));
      return res.avatar_id as BotAvatarId;
    } catch (err) {
      toast.error(t("bot.uploadError"), {
        description: err instanceof Error ? err.message : String(err),
      });
      return null;
    } finally {
      toast.dismiss(notice);
      if (epoch === uploadEpochRef.current) setUploading(false);
    }
  };

  const modelInvalid =
    driver !== "" && driver !== "mock" && !isValidModelIdInput(modelOverride);

  const handleSubmit = async () => {
    const trimmedName = name.trim();
    if (!trimmedName) {
      toast.error(t("createBot.nameRequired"));
      return;
    }
    if (modelInvalid) {
      toast.error(t("settings.settingsSaveFailed"));
      return;
    }
    if (!hasToken || creating || !providerReady || !driver) return;
    setCreating(true);
    try {
      const bot: BotProfile = {
        id: `bot-${Date.now().toString(36)}`,
        name: trimmedName,
        role: role.trim() || t("settings.botDefaultRole"),
        avatar,
        driver,
        sandbox_tier: defaultSandboxTier,
        persona_prompt: personaPrompt.trim(),
        enabled: true,
        builtin: false,
        default_repo_path:
          repoChoice === FOLLOW_ACTIVE_PROJECT ? null : repoChoice,
        model_override: driver === "mock" ? "" : modelOverride.trim(),
        reasoning_effort: driver === "mock" ? "" : reasoningEffort,
      };
      const ok = await onCreateBot(bot);
      if (ok) {
        onOpenChange(false);
      }
    } finally {
      setCreating(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        data-testid="create-bot-dialog"
        className="max-w-[520px] gap-0 overflow-hidden p-0"
      >
        {editingAvatar ? (
          <div className="max-h-[min(86vh,720px)] overflow-y-auto p-5">
            <AvatarStudioPanel
              botName={name.trim() || t("createBot.title")}
              initialAvatar={avatar}
              uploading={uploading}
              canUpload={hasToken}
              saveLabel={t("avatarStudio.useAvatar")}
              onUploadCustom={handleUploadCustom}
              onSave={(nextAvatar) => {
                setAvatar(nextAvatar);
                setEditingAvatar(false);
              }}
              onCancel={() => setEditingAvatar(false)}
            />
          </div>
        ) : (
          <div
            className="flex flex-col gap-4 p-5"
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                void handleSubmit();
              }
            }}
          >
            <DialogHeader className="pr-8">
              <DialogTitle className="text-[15px] font-semibold text-fg">
                {t("createBot.title")}
              </DialogTitle>
            </DialogHeader>

            <div className="flex items-center gap-3.5">
              <Tip label={t("avatarStudio.clickToEdit")} side="top">
                <Button
                  data-no-press-scale
                  variant="ghost"
                  type="button"
                  onClick={() => setEditingAvatar(true)}
                  aria-label={t("avatarStudio.clickToEdit")}
                  className="group/av relative h-14 w-14 shrink-0 rounded-2xl p-0 hover:bg-transparent"
                >
                  <BotAvatar
                    avatar={avatar}
                    size={56}
                    label={name.trim() || t("createBot.title")}
                  />
                  <span className="pointer-events-none absolute -bottom-1 -right-1 flex h-6 w-6 items-center justify-center rounded-full border border-border-strong bg-bg-surface text-fg-muted shadow-sm transition-colors group-hover/av:text-fg">
                    <PencilSimple className="h-3 w-3" />
                  </span>
                </Button>
              </Tip>

              <div className="flex min-w-0 flex-1 flex-col gap-2">
                <Input
                  autoFocus
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder={t("createBot.namePlaceholder")}
                  className="h-9 text-sm font-medium"
                />
                <Input
                  value={role}
                  onChange={(e) => setRole(e.target.value)}
                  placeholder={t("createBot.rolePlaceholder")}
                  className="h-8 text-xs"
                />
              </div>
            </div>

            <Textarea
              value={personaPrompt}
              onChange={(e) => setPersonaPrompt(e.target.value)}
              placeholder={t("createBot.personaPlaceholder")}
              className="min-h-[96px] resize-y text-xs leading-relaxed"
            />

            <div className="grid grid-cols-1 gap-3 min-[420px]:grid-cols-2">
              <div className="flex flex-col gap-1.5">
                <label className="text-[11px] font-medium text-fg-muted">
                  {t("createBot.engineLabel")}
                </label>
                <Select
                  value={driver}
                  disabled={installedReal.length === 0}
                  onValueChange={(v) => {
                    const next = v as DriverChoice;
                    setDriver(next);
                    if (next !== driver) {
                      setModelOverride("");
                      setReasoningEffort("");
                    }
                  }}
                >
                  <SelectTrigger>
                    <SelectValue placeholder={t("provider.missingBadge")} />
                  </SelectTrigger>
                  <SelectContent>
                    <DriverOptions
                      value={driver}
                      installedClis={installedClis}
                      readyApiProviders={readyApiProviders}
                    />
                  </SelectContent>
                </Select>
              </div>

              <div className="flex flex-col gap-1.5">
                <label className="text-[11px] font-medium text-fg-muted">
                  {t("createBot.projectLabel")}
                </label>
                <Select value={repoChoice} onValueChange={setRepoChoice}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={FOLLOW_ACTIVE_PROJECT}>
                      {t("settings.botDefaultRepoNone")}
                    </SelectItem>
                    {projects.map((p) => (
                      <SelectItem key={p.repo_path} value={p.repo_path}>
                        {basename(p.repo_path)}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>

            {driver !== "mock" && (
              <div className="grid grid-cols-1 gap-3 min-[420px]:grid-cols-2">
                <div className="flex flex-col gap-1.5">
                  <label className="text-[11px] font-medium text-fg-muted">
                    {t("settings.botModelOverride")}
                  </label>
                  <BotModelPicker
                    driver={driver}
                    value={modelOverride}
                    onChange={setModelOverride}
                  />
                </div>
                {driverSupportsReasoningEffort(driver) && (
                  <div className="flex flex-col gap-1.5">
                    <label className="text-[11px] font-medium text-fg-muted">
                      {t("settings.botThinkingOverride")}
                    </label>
                    <Select
                      value={reasoningEffort || "__inherit__"}
                      onValueChange={(v) =>
                        setReasoningEffort(
                          v === "__inherit__" ? "" : (v as ReasoningEffort),
                        )
                      }
                    >
                      <SelectTrigger className="h-8 text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="__inherit__">
                          {t("settings.apiThinkingInherit")}
                        </SelectItem>
                        {driverSupportsOffReasoning(driver) && (
                          <SelectItem value="off">
                            {t("settings.apiThinkingOff")}
                          </SelectItem>
                        )}
                        <SelectItem value="low">
                          {t("settings.apiThinkingLow")}
                        </SelectItem>
                        <SelectItem value="medium">
                          {t("settings.apiThinkingMedium")}
                        </SelectItem>
                        <SelectItem value="high">
                          {t("settings.apiThinkingHigh")}
                        </SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                )}
              </div>
            )}

            {!providerReady && (
              <Alert
                variant="warn"
                className="flex flex-wrap items-center justify-between gap-2 py-2.5"
              >
                <AlertDescription className="flex min-w-0 flex-1 items-center gap-2 text-xs">
                  <WarningCircle className="h-4 w-4 shrink-0" />
                  <span>
                    {installedReal.length === 0
                      ? t("provider.noneInstalledDesc")
                      : t("provider.requiredHint")}
                  </span>
                </AlertDescription>
                <Button
                  variant="outline"
                  size="sm"
                  type="button"
                  onClick={onOpenProviderSettings}
                  className="h-7 shrink-0 text-[11px]"
                >
                  {t("provider.configureBtn")}
                </Button>
              </Alert>
            )}

            <div className="flex items-center justify-between gap-2 pt-1">
              <Button
                variant="ghost"
                size="sm"
                type="button"
                data-testid="create-bot-open-templates"
                onClick={onOpenTemplates}
                className="gap-1.5 text-fg-muted hover:text-fg"
              >
                <SquaresFour className="h-4 w-4" />
                <span>{t("createBot.templatesBtn")}</span>
              </Button>
              <Button
                variant="default"
                size="sm"
                type="button"
                data-testid="create-bot-submit"
                disabled={
                  !hasToken ||
                  creating ||
                  !name.trim() ||
                  !providerReady ||
                  modelInvalid
                }
                onClick={() => void handleSubmit()}
                className="px-4"
              >
                {t("createBot.createBtn")}
              </Button>
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}

interface BotTemplatesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSelectTemplate: (preset: BotRolePreset) => void;
  onCreateBlank: () => void;
}

export function BotTemplatesDialog({
  open,
  onOpenChange,
  onSelectTemplate,
  onCreateBlank,
}: BotTemplatesDialogProps) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<BotRolePreset["id"]>("arch");

  useEffect(() => {
    if (open) {
      setQuery("");
      setSelectedId("arch");
    }
  }, [open]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return BOT_ROLE_PRESETS;
    return BOT_ROLE_PRESETS.filter((p) => {
      const hay = `${t(p.nameKey as TranslationKey)} ${t(p.roleKey as TranslationKey)} ${t(p.descKey as TranslationKey)} ${p.id}`.toLowerCase();
      return hay.includes(q);
    });
  }, [query, t]);

  const activePreset =
    filtered.find((p) => p.id === selectedId) ?? filtered[0] ?? null;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        data-testid="bot-templates-dialog"
        className="flex h-[min(560px,calc(100vh-2rem))] max-w-[740px] flex-col gap-0 overflow-hidden p-0"
      >
        {/* Header */}
        <div className="flex shrink-0 items-center justify-between gap-3 border-b border-border px-5 py-3.5 pr-12">
          <DialogTitle className="text-[15px] font-semibold text-fg">
            {t("botTemplates.title")}
          </DialogTitle>
          <Button
            variant="outline"
            size="sm"
            type="button"
            data-testid="bot-templates-blank"
            onClick={onCreateBlank}
            className="gap-1.5"
          >
            <Plus className="h-3.5 w-3.5" />
            <span>{t("botTemplates.blankBot")}</span>
          </Button>
        </div>

        {/* 2-Column Body */}
        <div className="flex min-h-0 flex-1 flex-col min-[620px]:flex-row">
          {/* Left Preset List */}
          <div className="flex min-h-0 flex-1 flex-col gap-2.5 border-b border-border p-4 min-[620px]:w-[340px] min-[620px]:flex-none min-[620px]:border-b-0 min-[620px]:border-r">
            <div className="relative">
              <MagnifyingGlass className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-fg-subtle" />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("botTemplates.searchPlaceholder")}
                className="h-8 pl-8 text-xs"
              />
            </div>

            <ScrollArea
              className="min-h-0 flex-1 pr-1"
              viewportClassName="[&>div]:!block"
            >
              {filtered.length === 0 ? (
                <div className="py-8 text-center text-xs text-fg-subtle">
                  {t("botTemplates.noMatches")}
                </div>
              ) : (
                <div className="flex flex-col gap-1">
                  {filtered.map((preset) => {
                    const isSelected = activePreset?.id === preset.id;
                    return (
                      <div
                        key={preset.id}
                        className={cn(
                          "group/tpl flex items-center gap-2 rounded-lg border px-2 py-2 transition-colors",
                          isSelected
                            ? "border-border-strong bg-bg-elevated"
                            : "border-transparent hover:bg-bg-hover/70",
                        )}
                      >
                        <Button
                          variant="ghost"
                          type="button"
                          onClick={() => setSelectedId(preset.id)}
                          className="h-auto min-w-0 flex-1 items-center justify-start gap-2.5 whitespace-normal p-0 text-left hover:bg-transparent"
                        >
                          <BotAvatar avatar={preset.avatar} size={32} />
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5">
                              <span className="truncate text-xs font-semibold text-fg">
                                {t(preset.nameKey as TranslationKey)}
                              </span>
                              <span className="truncate text-[10px] text-fg-subtle">
                                {t(preset.roleKey as TranslationKey)}
                              </span>
                            </div>
                            <div className="truncate text-[11px] text-fg-muted">
                              {t(preset.descKey as TranslationKey)}
                            </div>
                          </div>
                        </Button>
                        <Button
                          variant="secondary"
                          size="sm"
                          type="button"
                          onClick={() => onSelectTemplate(preset)}
                          className={cn(
                            "h-6 shrink-0 px-2 text-[10px]",
                            isSelected
                              ? "opacity-100"
                              : "opacity-0 group-hover/tpl:opacity-100 focus-visible:opacity-100",
                          )}
                        >
                          {t("botTemplates.useBtn")}
                        </Button>
                      </div>
                    );
                  })}
                </div>
              )}
            </ScrollArea>
          </div>

          {/* Right Preview Pane */}
          <div className="flex min-h-0 flex-1 flex-col justify-between gap-4 p-5">
            {activePreset ? (
              <>
                <div className="flex flex-col gap-4">
                  <div className="flex items-center gap-3.5">
                    <BotAvatar
                      avatar={activePreset.avatar}
                      size={48}
                      label={t(activePreset.nameKey as TranslationKey)}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-sm font-semibold text-fg">
                        {t(activePreset.nameKey as TranslationKey)}
                      </div>
                      <div className="mt-1 flex flex-wrap items-center gap-1.5">
                        <Badge variant="neutral">
                          {t(activePreset.roleKey as TranslationKey)}
                        </Badge>
                        <Badge variant="info">
                          {t("botTemplates.defaultEngine")}:{" "}
                          {translateDriver(t, activePreset.defaultDriver)}
                        </Badge>
                      </div>
                    </div>
                  </div>

                  <p className="text-xs leading-relaxed text-fg-muted">
                    {t(activePreset.descKey as TranslationKey)}
                  </p>

                  <div className="flex flex-col gap-1.5 rounded-xl border border-border bg-bg-base/60 p-3.5">
                    <span className="text-[11px] font-semibold text-fg">
                      {t("botTemplates.personaTitle")}
                    </span>
                    <p className="text-xs leading-relaxed text-fg-muted">
                      {activePreset.personaPrompt}
                    </p>
                  </div>
                </div>

                <Button
                  variant="default"
                  size="default"
                  type="button"
                  data-testid="bot-templates-use-selected"
                  onClick={() => onSelectTemplate(activePreset)}
                  className="w-full"
                >
                  {t("botTemplates.useTemplateBtn")}
                </Button>
              </>
            ) : (
              <div className="flex flex-1 items-center justify-center text-xs text-fg-subtle">
                {t("botTemplates.noMatches")}
              </div>
            )}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
