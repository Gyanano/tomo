import {
  Bell,
  CalendarDots,
  ChatCircleDots,
  DotsThree,
  GearSix,
  ListChecks,
  Moon,
  PuzzlePiece,
  Sun,
} from "@phosphor-icons/react";
import type { AppView, ResolvedTheme } from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import type { PluginPage } from "@/lib/plugins";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import { Separator } from "./ui/separator";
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

/** Pages of plugins that get an icon. The others are in the menu below them. */
const MAX_PLUGINS = 5;

function Waiting({ count }: { count: number }) {
  return (
    <Badge
      variant="warn"
      className="absolute -right-0.5 top-0 h-3.5 min-w-[14px] justify-center rounded-full border-sidebar bg-status-warn px-0.5 py-0 text-[9px] leading-none text-black tabular-nums"
    >
      {count > 99 ? "99+" : count}
    </Badge>
  );
}

export function IconRail({
  view,
  prefs,
  onPrefs,
  onNavigate,
  plugins,
  openPlugin,
  waiting,
  onOpenPlugin,
  unread,
  theme,
  onTheme,
  onSettings,
}: {
  view: WorkspaceView;
  prefs: RailPreferences;
  onPrefs: (prefs: RailPreferences) => void;
  onNavigate: (view: WorkspaceView) => void;
  plugins: PluginPage[];
  /** Key of the page that is open. */
  openPlugin: string | null;
  /** How much waits for the user, by plugin. */
  waiting: Record<string, number>;
  onOpenPlugin: (page: PluginPage) => void;
  unread: number;
  theme: ResolvedTheme;
  onTheme: () => void;
  onSettings: () => void;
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
  const pages = plugins.filter((p) => p.pinned || p.key === openPlugin);
  const entry = ([id, Icon, label]: (typeof items)[number]) => {
    if ((id === "schedule" || id === "plugins") && !prefs[id]) return null;
    const active =
      id === "plugins"
        ? view === "plugins" && !openPlugin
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
            {id === "inbox" && unread > 0 && <Waiting count={unread} />}
          </SidebarMenuButton>
        </Tip>
      </SidebarMenuItem>
    );
  };
  return (
    <Sidebar
      collapsible="icon"
      aria-label={t("sidebar.primaryViews")}
      className="w-12"
    >
      <SidebarContent className="w-full px-0 pb-1 pt-2.5">
        <SidebarMenu className="gap-2">
          {items.slice(0, -1).map(entry)}
          {pages.length > 0 && <Separator className="mx-auto w-5" />}
          {pages.slice(0, MAX_PLUGINS).map((page) => {
            const active = page.key === openPlugin;
            const count = waiting[page.plugin.id] ?? 0;
            return (
              <SidebarMenuItem key={page.key}>
                <Tip label={page.label} side="right">
                  <SidebarMenuButton
                    aria-label={page.label}
                    aria-current={active ? "page" : undefined}
                    isActive={active}
                    className="relative h-9 w-9"
                    onClick={() => onOpenPlugin(page)}
                  >
                    <page.Icon size={20} weight={active ? "fill" : "regular"} />
                    {count > 0 && <Waiting count={count} />}
                  </SidebarMenuButton>
                </Tip>
              </SidebarMenuItem>
            );
          })}
          {items.slice(-1).map(entry)}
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
                {pages.slice(MAX_PLUGINS).map((page) => (
                  <DropdownMenuItem key={page.key} onSelect={() => onOpenPlugin(page)}>
                    <page.Icon size={16} />
                    {page.label}
                  </DropdownMenuItem>
                ))}
                {pages.length > MAX_PLUGINS && <DropdownMenuSeparator />}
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
