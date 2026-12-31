import {
  Bell,
  CalendarDots,
  ChatCircleDots,
  Command,
  DotsThree,
  GearSix,
  ListChecks,
  Moon,
  PuzzlePiece,
  Sun,
} from "@phosphor-icons/react";
import type { AppView, ResolvedTheme } from "@/lib/types";
import type { PluginDescriptor } from "@/plugins/registry";
import { useI18n } from "@/lib/i18n";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from "./ui/sidebar";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "./ui/dropdown-menu";
import { Tip } from "./ui/tooltip";

export type WorkspaceView = AppView | "schedule" | "plugins";
export const taskTabs = [
  "panorama",
  "threads",
  "board",
  "dag",
  "timeline",
] as const;
export type RailPreferences = {
  schedule: boolean;
  plugins: boolean;
  autoHide: boolean;
};

export function IconRail({
  view,
  prefs,
  onPrefs,
  onNavigate,
  pinnedPlugins = [],
  activePluginId = null,
  onOpenPlugin,
  unread,
  theme,
  onTheme,
  onSettings,
  onOpenPalette,
}: {
  view: WorkspaceView;
  prefs: RailPreferences;
  onPrefs: (prefs: RailPreferences) => void;
  onNavigate: (view: WorkspaceView) => void;
  pinnedPlugins?: readonly PluginDescriptor[];
  activePluginId?: string | null;
  onOpenPlugin?: (pluginId: string) => void;
  unread: number;
  theme: ResolvedTheme;
  onTheme: () => void;
  onSettings: () => void;
  onOpenPalette: () => void;
}) {
  const { t } = useI18n();
  const items = [
    ["chat", ChatCircleDots, t("chat.navTab")],
    ["inbox", Bell, t("inbox.activityTitle")],
    ["panorama", ListChecks, t("rail.tasks")],
    ["schedule", CalendarDots, t("rail.schedule")],
    ["plugins", PuzzlePiece, t("rail.plugins")],
  ] as const;
  const themeLabel = t(
    theme === "dark" ? "sidebar.switchToLight" : "sidebar.switchToDark",
  );
  const ThemeIcon = theme === "dark" ? Sun : Moon;
  return (
    <Sidebar
      collapsible="icon"
      aria-label={t("sidebar.primaryViews")}
      className="w-12"
    >
      <SidebarContent className="w-full px-0 pb-1 pt-2.5">
        <SidebarMenu className="gap-2">
          {items.map(([id, Icon, label]) => {
            if ((id === "schedule" || id === "plugins") && !prefs[id])
              return null;
            const active =
              id === "plugins"
                ? view === "plugins" && activePluginId == null
                : id === view ||
                  (id === "panorama" && taskTabs.some((tab) => tab === view));
            const tipLabel =
              id === "inbox" && unread > 0
                ? t("inbox.railTooltipPending", { count: unread })
                : label;
            return (
              <SidebarMenuItem key={id}>
                <Tip label={tipLabel} side="right">
                  <SidebarMenuButton
                    aria-label={tipLabel}
                    aria-current={active ? "page" : undefined}
                    isActive={active}
                    className="relative h-9 w-9"
                    onClick={() => onNavigate(id)}
                  >
                    <Icon size={20} weight={active ? "fill" : "regular"} />
                    {id === "inbox" && unread > 0 && (
                      <Badge
                        variant="warn"
                        className="absolute -right-0.5 top-0 h-3.5 min-w-[14px] justify-center rounded-full border-sidebar bg-status-warn px-0.5 py-0 text-[9px] leading-none text-black tabular-nums"
                      >
                        {unread > 99 ? "99+" : unread}
                      </Badge>
                    )}
                  </SidebarMenuButton>
                </Tip>
              </SidebarMenuItem>
            );
          })}
          {prefs.plugins &&
            pinnedPlugins.map((plugin) => {
              const PluginIcon = plugin.icon;
              const pluginLabel = t(plugin.nameKey);
              const isActive =
                view === "plugins" && activePluginId === plugin.id;
              return (
                <SidebarMenuItem key={`plugin:${plugin.id}`}>
                  <Tip label={pluginLabel} side="right">
                    <SidebarMenuButton
                      aria-label={pluginLabel}
                      aria-current={isActive ? "page" : undefined}
                      isActive={isActive}
                      className="relative h-9 w-9"
                      onClick={() => onOpenPlugin?.(plugin.id)}
                    >
                      <PluginIcon
                        size={20}
                        weight={isActive ? "fill" : "regular"}
                      />
                    </SidebarMenuButton>
                  </Tip>
                </SidebarMenuItem>
              );
            })}
          <SidebarMenuItem>
            <DropdownMenu>
              <Tip label={t("rail.more")} side="right">
                <DropdownMenuTrigger asChild>
                  <SidebarMenuButton
                    aria-label={t("rail.more")}
                    className="h-9 w-9"
                  >
                    <DotsThree size={22} weight="bold" />
                  </SidebarMenuButton>
                </DropdownMenuTrigger>
              </Tip>
              <DropdownMenuContent
                side="right"
                align="start"
                className="rounded-xl p-1.5"
              >
                {items.map(
                  ([id, Icon, label]) =>
                    (id === "schedule" || id === "plugins") && (
                      <DropdownMenuCheckboxItem
                        key={id}
                        checked={prefs[id]}
                        onSelect={(e) => e.preventDefault()}
                        onCheckedChange={(checked) => {
                          onPrefs({ ...prefs, [id]: checked });
                          if (!checked && id === view) onNavigate("chat");
                        }}
                      >
                        <Icon size={16} />
                        {label}
                      </DropdownMenuCheckboxItem>
                    ),
                )}
                <DropdownMenuItem onSelect={onOpenPalette} className="gap-2">
                  <Command size={16} />
                  {t("chat.searchCommands")}
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuCheckboxItem
                  checked={prefs.autoHide}
                  onCheckedChange={(autoHide) =>
                    onPrefs({ ...prefs, autoHide })
                  }
                >
                  {t("rail.autoHide")}
                </DropdownMenuCheckboxItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarContent>
      <SidebarFooter className="px-0 py-3">
        <Tip label={themeLabel} side="right">
          <Button
            variant="ghost"
            size="icon"
            aria-label={themeLabel}
            onClick={onTheme}
          >
            <ThemeIcon size={19} />
          </Button>
        </Tip>
        <Tip label={t("sidebar.settings")} side="right">
          <Button
            variant="ghost"
            size="icon"
            aria-label={t("sidebar.settings")}
            onClick={onSettings}
          >
            <GearSix size={19} />
          </Button>
        </Tip>
      </SidebarFooter>
    </Sidebar>
  );
}
