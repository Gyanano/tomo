import { useCallback, useEffect, useState } from "react";
import { ArrowSquareOut, CaretDown, Columns, PuzzlePiece } from "@phosphor-icons/react";
import { changePlugin, fetchPlugins } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import type { BotProfile, InstalledPlugin } from "@/lib/types";
import { cn } from "@/lib/utils";
import { words } from "@/components/AddSkill";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

function PluginCard({ plugin, bots, disabled, onChange, onOpen }: {
  plugin: InstalledPlugin;
  bots: BotProfile[];
  disabled: boolean;
  onChange: (change: { enabled?: boolean; bots?: string[] }) => void;
  onOpen?: () => void;
}) {
  const { t } = useI18n();
  const [more, setMore] = useState(false);
  const review = plugin.view === "review";
  const Icon = review ? Columns : PuzzlePiece;
  const name = review ? t("review.name") : plugin.name;
  const chosen = bots.filter((b) => plugin.bots.includes(b.id)).map((b) => b.name);
  return (
    <Card data-testid={`plugin-${plugin.name}`} className={cn("bg-bg-surface", !plugin.enabled && "opacity-75")}>
      <Collapsible open={more} onOpenChange={setMore}>
        <div className="flex items-center gap-3 p-3.5">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border bg-bg-elevated text-fg">
            <Icon size={18} />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-sm font-semibold text-fg">{name}</span>
              <Badge>{t("plugins.builtin")}</Badge>
            </div>
            {review && <p className="line-clamp-2 text-xs leading-relaxed text-fg-muted">{t("review.description")}</p>}
            <CollapsibleTrigger asChild>
              <Button variant="ghost" size="sm" type="button" className="-ml-1.5 h-6 max-w-full gap-1 px-1.5 text-[11px] font-normal text-fg-subtle">
                <span className="truncate">{t("plugins.whoHasIt")}: {plugin.bots.length === 0 ? t("plugins.allBots") : chosen.join(t("skills.comma"))}</span>
                <CaretDown className={cn("h-3 w-3 transition-transform duration-150", !more && "-rotate-90")} />
              </Button>
            </CollapsibleTrigger>
          </div>
          {onOpen && plugin.enabled && (
            <Button variant="outline" size="sm" type="button" onClick={onOpen}>
              <ArrowSquareOut className="h-3.5 w-3.5" />
              {t("plugins.open")}
            </Button>
          )}
          <Switch checked={plugin.enabled} disabled={disabled} onCheckedChange={(enabled) => onChange({ enabled })} aria-label={t("plugins.enable", { name })} />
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
    </Card>
  );
}

/** The plugins of Tomo itself. Skills belong to the Bots and have pages of their own. */
export function PluginHubView({ token, hasToken, bots, onOpenReview, onChanged }: {
  token: string | null;
  hasToken: boolean;
  bots: BotProfile[];
  onOpenReview: () => void;
  onChanged: () => void;
}) {
  const { t } = useI18n();
  const [plugins, setPlugins] = useState<InstalledPlugin[] | null>(null);

  const load = useCallback(async () => {
    try {
      setPlugins((await fetchPlugins(token)).plugins);
    } catch (err) {
      setPlugins((now) => now ?? []);
      toast.error(words(err));
    }
  }, [token]);
  useEffect(() => void load(), [load]);

  const change = async (plugin: InstalledPlugin, to: { enabled?: boolean; bots?: string[] }) => {
    setPlugins((now) => (now ?? []).map((p) => (p.name === plugin.name ? { ...p, ...to } : p)));
    try {
      await changePlugin(token, plugin.name, to);
    } catch (err) {
      toast.error(t("plugins.failed"), { description: words(err) });
    }
    await load();
    onChanged();
  };

  return (
    <main data-testid="plugin-hub" className="flex h-full min-w-0 flex-1 flex-col bg-bg-base">
      <ScrollArea className="min-h-0 flex-1" viewportClassName="[&>div]:!block">
        <div className="mx-auto flex w-full max-w-[760px] flex-col gap-5 px-6 py-6">
          <div>
            <h1 className="text-lg font-semibold tracking-tight text-fg">{t("rail.plugins")}</h1>
            <p className="mt-1 text-xs leading-relaxed text-fg-muted">{t("plugins.hubSubtitle")}</p>
          </div>
          <div className="flex flex-col gap-2.5">
            {plugins === null && <Skeleton className="h-24" />}
            {plugins?.map((plugin) => (
              <PluginCard
                key={plugin.name}
                plugin={plugin}
                bots={bots}
                disabled={!hasToken}
                onOpen={plugin.view === "review" ? onOpenReview : undefined}
                onChange={(to) => void change(plugin, to)}
              />
            ))}
          </div>
        </div>
      </ScrollArea>
    </main>
  );
}
