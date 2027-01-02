import { useEffect, useState } from "react";
import { ArrowSquareOut, CaretDown, DotsThree, PuzzlePiece, ShieldCheck, SidebarSimple, WarningCircle } from "@phosphor-icons/react";
import { changePlugin } from "@/lib/api";
import { useI18n, type TranslateFn, type TranslationKey } from "@/lib/i18n";
import { pluginIcon, pluginWords, type Plugins } from "@/lib/plugins";
import type { BotProfile, BrokenPlugin, InstalledPlugin } from "@/lib/types";
import { cn } from "@/lib/utils";
import { words } from "@/components/AddSkill";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

type Change = { enabled?: boolean; sidebar?: boolean; bots?: string[]; approve?: string[] };
type Kind = "all" | "pages" | "tools";

/** With fewer plugins than this, one look is quicker than a search. */
const SEARCH_FROM = 5;

const CAPABILITIES: Record<string, TranslationKey> = {
  "bots:read": "plugins.can.botsRead",
  "tasks:read": "plugins.can.tasksRead",
};

const KINDS: [Kind, TranslationKey][] = [
  ["all", "plugins.kind.all"],
  ["pages", "plugins.kind.pages"],
  ["tools", "plugins.kind.tools"],
];

/** What a plugin adds to Tomo, in a few words each. */
function adds(t: TranslateFn, plugin: InstalledPlugin): string[] {
  return [
    plugin.panels.length > 0 && t("plugins.adds.page"),
    plugin.tools.length > 0 && t("plugins.adds.tools"),
    plugin.skills > 0 && t("plugins.adds.skills"),
  ].filter((w): w is string => Boolean(w));
}

/** What a plugin adds and what it may do. Shown before it is switched on, and whenever the user asks. */
function Permissions({ plugin, onClose, onAgree }: {
  plugin: InstalledPlugin;
  onClose: () => void;
  onAgree?: () => void;
}) {
  const { t } = useI18n();
  const { name, about } = pluginWords(t, plugin);
  const lines = [
    { title: t("plugins.itAdds"), all: adds(t, plugin) },
    {
      title: t("plugins.itCan"),
      all: [...plugin.capabilities.map((c) => (CAPABILITIES[c] ? t(CAPABILITIES[c]) : c)), t("plugins.can.own")],
    },
  ];
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{onAgree ? t("plugins.agreeTitle", { name }) : name}</DialogTitle>
          <DialogDescription>{about || t("plugins.noDescription")}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-4 px-4 py-4 text-xs">
          <p className="text-fg-muted">{t("plugins.source")}{plugin.builtin ? t("plugins.builtin") : t("plugins.folder")} · {plugin.version}</p>
          {lines.map(({ title, all }) => (
            <section key={title} className="flex flex-col gap-1.5">
              <h4 className="font-medium text-fg">{title}</h4>
              <ul className="flex list-disc flex-col gap-1 pl-4 leading-relaxed text-fg-muted">
                {all.map((line) => <li key={line}>{line}</li>)}
              </ul>
            </section>
          ))}
          {!plugin.builtin && <p className="leading-relaxed text-fg-muted">{t("plugins.limits")}</p>}
        </div>
        {onAgree && (
          <DialogFooter>
            <Button variant="outline" size="sm" type="button" onClick={onClose}>{t("common.cancel")}</Button>
            <Button variant="default" size="sm" type="button" onClick={onAgree}>{t("plugins.agree")}</Button>
          </DialogFooter>
        )}
      </DialogContent>
    </Dialog>
  );
}

function PluginCard({ plugin, bots, disabled, onChange, onOpen }: {
  plugin: InstalledPlugin;
  bots: BotProfile[];
  disabled: boolean;
  onChange: (change: Change) => void;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const [more, setMore] = useState(false);
  const [looking, setLooking] = useState<"look" | "agree" | null>(null);
  const Icon = pluginIcon(plugin.panels[0]?.icon);
  const { name, about } = pluginWords(t, plugin);
  const chosen = bots.filter((b) => plugin.bots.includes(b.id)).map((b) => b.name);
  const forBots = plugin.tools.length > 0 || plugin.skills > 0;
  const who = plugin.bots.length === 0 ? t("plugins.allBots") : chosen.join(t("skills.comma"));
  return (
    <Card data-testid={`plugin-${plugin.id}`} className={cn("bg-bg-surface", !plugin.enabled && "opacity-75")}>
      <Collapsible open={more} onOpenChange={setMore}>
        <div className="flex items-start gap-3 p-3.5">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border bg-bg-elevated text-fg">
            <Icon size={18} />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-sm font-semibold text-fg">{name}</span>
              <Badge>{t(plugin.builtin ? "plugins.builtin" : "plugins.folder")}</Badge>
              {plugin.asks && plugin.grants.length > 0 && <Badge variant="warn">{t("plugins.asks")}</Badge>}
            </div>
            {about && <p className="line-clamp-2 text-xs leading-relaxed text-fg-muted">{about}</p>}
            <div className="mt-1 flex min-h-6 flex-wrap items-center gap-x-1.5 text-[11px] text-fg-subtle">
              <span>{adds(t, plugin).join(" · ")}</span>
              {forBots && (
                <CollapsibleTrigger asChild>
                  <Button variant="ghost" size="sm" type="button" className="h-6 max-w-full gap-1 px-1.5 text-[11px] font-normal text-fg-subtle">
                    <span className="truncate">{t("plugins.givenTo", { who })}</span>
                    <CaretDown className={cn("h-3 w-3 transition-transform duration-150", !more && "-rotate-90")} />
                  </Button>
                </CollapsibleTrigger>
              )}
            </div>
          </div>
          <div className="flex h-9 shrink-0 items-center gap-2">
            {plugin.panels.length > 0 && plugin.enabled && (
              <Button variant="outline" size="sm" type="button" onClick={onOpen}>
                <ArrowSquareOut className="h-3.5 w-3.5" />
                {t("plugins.open")}
              </Button>
            )}
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="ghost" size="icon-sm" type="button" aria-label={t("plugins.more", { name })}>
                  <DotsThree weight="bold" className="h-4 w-4" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                {plugin.panels.length > 0 && (
                  <DropdownMenuCheckboxItem checked={plugin.sidebar} disabled={disabled} onCheckedChange={(sidebar) => onChange({ sidebar })}>
                    <SidebarSimple size={14} />
                    {t("plugins.inSidebar")}
                  </DropdownMenuCheckboxItem>
                )}
                <DropdownMenuItem onSelect={() => setLooking("look")}>
                  <ShieldCheck size={14} />
                  {t("plugins.permissions")}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
            <Switch
              checked={plugin.enabled}
              disabled={disabled}
              onCheckedChange={(enabled) => (enabled && plugin.asks ? setLooking("agree") : onChange({ enabled }))}
              aria-label={t("plugins.enable", { name })}
            />
          </div>
        </div>
        <CollapsibleContent>
          <div className="flex flex-wrap items-center gap-1.5 border-t border-border/60 px-3.5 py-3">
            <Button variant={plugin.bots.length === 0 ? "secondary" : "ghost"} size="sm" type="button" disabled={disabled} aria-pressed={plugin.bots.length === 0} onClick={() => onChange({ bots: [] })}>
              {t("plugins.allBots")}
            </Button>
            <ToggleGroup type="multiple" value={plugin.bots} disabled={disabled} onValueChange={(now) => onChange({ bots: now })} aria-label={t("plugins.whoHasIt")} className="flex-wrap border-0 bg-transparent p-0">
              {bots.map((bot) => (
                <ToggleGroupItem key={bot.id} value={bot.id} className="px-2 text-[11px]">{bot.name}</ToggleGroupItem>
              ))}
            </ToggleGroup>
          </div>
        </CollapsibleContent>
      </Collapsible>
      {looking && (
        <Permissions
          plugin={plugin}
          onClose={() => setLooking(null)}
          onAgree={looking === "agree" ? () => {
            setLooking(null);
            onChange({ enabled: true, approve: plugin.grants });
          } : undefined}
        />
      )}
    </Card>
  );
}

function BrokenCard({ plugin }: { plugin: BrokenPlugin }) {
  const { t } = useI18n();
  const newer = plugin.problem.code === "newer_tomo";
  return (
    <Card data-testid={`plugin-${plugin.id}`} className="flex items-start gap-3 bg-bg-surface p-3.5">
      <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border bg-bg-elevated text-fg-subtle">
        <PuzzlePiece size={18} />
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <span className="truncate text-sm font-semibold text-fg">{plugin.id}</span>
          <WarningCircle className="h-4 w-4 shrink-0 text-status-warn" />
        </div>
        <p className="text-xs leading-relaxed text-fg-muted">{newer ? t("plugins.newerTomo", { version: plugin.problem.detail }) : t("plugins.badManifest")}</p>
        {!newer && <p className="mt-1 font-mono text-[10px] text-fg-subtle [overflow-wrap:anywhere]">{plugin.problem.detail}</p>}
      </div>
    </Card>
  );
}

/** The plugins of Tomo itself. Skills belong to the Bots and have pages of their own. */
export function PluginHubView({ token, hasToken, bots, plugins, onOpen, onChanged }: {
  token: string | null;
  hasToken: boolean;
  bots: BotProfile[];
  plugins: Plugins;
  onOpen: (id: string) => void;
  onChanged: () => void;
}) {
  const { t } = useI18n();
  const { all, reload } = plugins;
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<Kind>("all");
  const [failed, setFailed] = useState(false);

  // Folders can have come or gone since the last look.
  useEffect(() => void reload().then(() => setFailed(false), () => setFailed(true)), [reload]);

  const change = async (plugin: InstalledPlugin, to: Change) => {
    try {
      await changePlugin(token, plugin.id, to);
    } catch (err) {
      toast.error(t("plugins.failed"), { description: words(err) });
    }
    await reload().catch(() => undefined);
    onChanged();
  };

  const q = query.trim().toLowerCase();
  const fits = (plugin: InstalledPlugin | BrokenPlugin) => {
    if ("problem" in plugin) return kind === "all" && plugin.id.includes(q);
    const { name, about } = pluginWords(t, plugin);
    const of = kind === "all" || (kind === "pages" ? plugin.panels.length : plugin.tools.length) > 0;
    return of && `${plugin.id} ${name} ${about}`.toLowerCase().includes(q);
  };
  const shown = (all ?? []).filter(fits);

  return (
    <main data-testid="plugin-hub" className="flex h-full min-w-0 flex-1 flex-col bg-bg-base">
      <ScrollArea className="min-h-0 flex-1" viewportClassName="[&>div]:!block">
        <div className="mx-auto flex w-full max-w-[760px] flex-col gap-5 px-6 py-6">
          <div>
            <h1 className="text-lg font-semibold tracking-tight text-fg">{t("rail.plugins")}</h1>
            <p className="mt-1 text-xs leading-relaxed text-fg-muted">{t("plugins.hubSubtitle")}</p>
          </div>
          {(all?.length ?? 0) >= SEARCH_FROM && (
            <div className="flex items-center gap-2">
              <Input value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t("plugins.search")} aria-label={t("plugins.search")} className="flex-1" />
              <ToggleGroup type="single" value={kind} onValueChange={(v) => v && setKind(v as Kind)} aria-label={t("plugins.kinds")}>
                {KINDS.map(([id, label]) => <ToggleGroupItem key={id} value={id} className="px-2 text-[11px]">{t(label)}</ToggleGroupItem>)}
              </ToggleGroup>
            </div>
          )}
          <div className="flex flex-col gap-2.5">
            {all === null && !failed && <Skeleton className="h-24" />}
            {failed && <p className="text-xs text-fg-muted">{t("plugins.loadFailed")}</p>}
            {all !== null && shown.length === 0 && <p className="text-xs text-fg-muted">{t("plugins.noMatch")}</p>}
            {shown.map((plugin) => "problem" in plugin ? (
              <BrokenCard key={plugin.id} plugin={plugin} />
            ) : (
              <PluginCard
                key={plugin.id}
                plugin={plugin}
                bots={bots}
                disabled={!hasToken}
                onOpen={() => onOpen(plugin.id)}
                onChange={(to) => void change(plugin, to)}
              />
            ))}
          </div>
        </div>
      </ScrollArea>
    </main>
  );
}
