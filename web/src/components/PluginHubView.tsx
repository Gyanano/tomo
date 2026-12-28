import { useMemo, useState } from "react";
import { ArrowSquareOut } from "@phosphor-icons/react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import {
  MAX_PINNED_PLUGINS,
  type PluginHostState,
} from "@/plugins/host";
import type {
  PluginCapability,
  PluginCategory,
} from "@/plugins/registry";

const CATEGORY_LABELS: Record<PluginCategory, TranslationKey> = {
  review: "plugins.category.review",
};

const CAPABILITY_LABELS: Record<PluginCapability, TranslationKey> = {
  dispatch: "plugins.capability.dispatch",
  storage: "plugins.capability.storage",
  fileImport: "plugins.capability.fileImport",
};

export function PluginHubView({
  host,
  onOpenPlugin,
}: {
  host: PluginHostState;
  onOpenPlugin: (pluginId: string) => void;
}) {
  const { t } = useI18n();
  const [categoryFilter, setCategoryFilter] = useState<string>("all");

  const categories = useMemo(() => {
    const set = new Set<PluginCategory>();
    for (const p of host.plugins) set.add(p.category);
    return Array.from(set);
  }, [host.plugins]);

  const visiblePlugins = useMemo(() => {
    if (categoryFilter === "all" || categories.length < 2) {
      return host.plugins;
    }
    return host.plugins.filter((p) => p.category === categoryFilter);
  }, [host.plugins, categoryFilter, categories.length]);

  return (
    <main className="flex h-full min-w-0 flex-1 flex-col bg-background">
      <ScrollArea className="min-h-0 flex-1" viewportClassName="[&>div]:!block">
        <div className="mx-auto flex w-full max-w-[880px] flex-col gap-5 px-6 py-6">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 flex-1">
              <h1 className="text-lg font-semibold tracking-tight text-fg">
                {t("rail.plugins")}
              </h1>
              <p className="mt-1 text-xs leading-relaxed text-fg-muted">
                {t("plugins.hubSubtitle")}
              </p>
            </div>
            <Badge variant="neutral" className="shrink-0 text-[11px] tabular-nums">
              {t("plugins.installedCount", { count: host.plugins.length })}
            </Badge>
          </div>

          {categories.length >= 2 && (
            <ToggleGroup
              type="single"
              value={categoryFilter}
              onValueChange={(v) => {
                if (v) setCategoryFilter(v);
              }}
              className="flex-wrap justify-start rounded-lg"
            >
              <ToggleGroupItem value="all" className="px-2.5 text-xs">
                {t("review.all")}
              </ToggleGroupItem>
              {categories.map((cat) => (
                <ToggleGroupItem
                  key={cat}
                  value={cat}
                  className="px-2.5 text-xs"
                >
                  {t(CATEGORY_LABELS[cat])}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
          )}

          <Separator />

          <div className="flex flex-col gap-3">
            {visiblePlugins.map((plugin) => {
              const IconComp = plugin.icon;
              const name = t(plugin.nameKey);
              const enabled = host.isEnabled(plugin.id);
              const pinned = host.isPinned(plugin.id);
              const pinDisabled = !enabled || (!pinned && !host.canPinMore);
              const pinTooltip =
                enabled && !pinned && !host.canPinMore
                  ? t("plugins.pinLimit", { max: MAX_PINNED_PLUGINS })
                  : undefined;

              return (
                <Card
                  key={plugin.id}
                  data-testid={`plugin-card-${plugin.id}`}
                  className="border-border bg-bg-surface"
                >
                  <CardContent className="flex flex-col gap-4 p-4 sm:flex-row sm:items-center sm:justify-between">
                    <div className="flex min-w-0 flex-1 items-start gap-3.5">
                      <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg border border-border bg-bg-elevated text-fg">
                        <IconComp size={20} weight="duotone" />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-sm font-semibold text-fg">
                            {name}
                          </span>
                          <Badge variant="neutral" className="text-[10px]">
                            {t(CATEGORY_LABELS[plugin.category])}
                          </Badge>
                          <Badge variant="neutral" className="text-[10px]">
                            {t(
                              plugin.source === "builtin"
                                ? "plugins.builtin"
                                : "plugins.local",
                            )}
                          </Badge>
                          <Badge
                            variant="neutral"
                            className="font-mono text-[10px]"
                          >
                            v{plugin.version}
                          </Badge>
                        </div>
                        <p className="mt-1 text-xs leading-relaxed text-fg-muted">
                          {t(plugin.descriptionKey)}
                        </p>
                        <div className="mt-2 flex flex-wrap items-center gap-1.5">
                          {plugin.capabilities.map((cap) => (
                            <Badge
                              key={cap}
                              variant="neutral"
                              className="border-border/70 bg-bg-base/50 text-[10px] font-normal text-fg-subtle"
                            >
                              {t(CAPABILITY_LABELS[cap])}
                            </Badge>
                          ))}
                        </div>
                      </div>
                    </div>

                    <div className="flex shrink-0 flex-wrap items-center gap-3 sm:gap-4">
                      <div className="flex items-center gap-2">
                        <span className="text-[11px] text-fg-muted">
                          {t("plugins.enabledLabel")}
                        </span>
                        <Switch
                          checked={enabled}
                          onCheckedChange={(checked) =>
                            host.setEnabled(plugin.id, checked)
                          }
                          aria-label={t("plugins.enable", { name })}
                        />
                      </div>

                      <Tip label={pinTooltip} side="top">
                        <div className="flex items-center gap-2">
                          <span className="text-[11px] text-fg-muted">
                            {t("plugins.showInSidebar")}
                          </span>
                          <Switch
                            checked={enabled && pinned}
                            disabled={pinDisabled}
                            onCheckedChange={(checked) =>
                              host.setPinned(plugin.id, checked)
                            }
                            aria-label={t("plugins.showInSidebar")}
                          />
                        </div>
                      </Tip>

                      <Button
                        variant="secondary"
                        size="sm"
                        disabled={!enabled}
                        onClick={() => onOpenPlugin(plugin.id)}
                        className="gap-1.5"
                      >
                        <ArrowSquareOut className="h-3.5 w-3.5" />
                        {t("plugins.open")}
                      </Button>
                    </div>
                  </CardContent>
                </Card>
              );
            })}
          </div>
        </div>
      </ScrollArea>
    </main>
  );
}
