import {
  Bell,
  CalendarDots,
  ChatCircleDots,
  DotsThree,
  FolderOpen,
  GearSix,
  ListChecks,
  Moon,
  PuzzlePiece,
  Sun,
} from "@phosphor-icons/react";
import type { AppView, ResolvedTheme } from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import { basename } from "@/lib/utils";
import { TomoLogo } from "./TomoLogo";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarHeader,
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
import { Separator } from "./ui/separator";
import { Tip } from "./ui/tooltip";

export type WorkspaceView = AppView | "schedule" | "plugins";
export const taskTabs = ["threads", "board", "dag", "timeline"] as const;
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
  unread,
  theme,
  onTheme,
  onSettings,
  desktop,
  repos,
  onOpen,
  onSwitch,
}: {
  view: WorkspaceView;
  prefs: RailPreferences;
  onPrefs: (prefs: RailPreferences) => void;
  onNavigate: (view: WorkspaceView) => void;
  unread: number;
  theme: ResolvedTheme;
  onTheme: () => void;
  onSettings: () => void;
  desktop: boolean;
  repos: string[];
  onOpen: () => void;
  onSwitch: (path: string) => void;
}) {
  const { t } = useI18n();
  const items = [
    ["chat", ChatCircleDots, t("chat.navTab")],
    ["inbox", Bell, t("inbox.activityTitle")],
    ["threads", ListChecks, t("rail.tasks")],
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
      {desktop && (
        <div className="h-9 w-full shrink-0" data-tauri-drag-region />
      )}
      <SidebarHeader className="px-0 py-3">
        <Button
          variant="ghost"
          size="icon"
          onClick={() => onNavigate("chat")}
          aria-label="TOMO"
        >
          <TomoLogo size={26} />
        </Button>
      </SidebarHeader>
      <Separator className="mb-2 w-6" />
      <SidebarContent className="w-full px-0 py-1">
        <SidebarMenu className="gap-2">
          {items.map(([id, Icon, label]) => {
            if ((id === "schedule" || id === "plugins") && !prefs[id])
              return null;
            const active =
              id === view ||
              (id === "threads" && taskTabs.some((tab) => tab === view));
            return (
              <SidebarMenuItem key={id}>
                <Tip label={label} side="right">
                  <SidebarMenuButton
                    aria-label={label}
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
        {desktop && (
          <DropdownMenu>
            <Tip label={t("desktop.switchRepository")} side="right">
              <DropdownMenuTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t("desktop.switchRepository")}
                >
                  <FolderOpen size={19} />
                </Button>
              </DropdownMenuTrigger>
            </Tip>
            <DropdownMenuContent side="right">
              {repos.map((path) => (
                <DropdownMenuItem
                  key={path}
                  title={path}
                  onSelect={() => onSwitch(path)}
                >
                  {basename(path)}
                </DropdownMenuItem>
              ))}
              <DropdownMenuSeparator />
              <DropdownMenuItem onSelect={onOpen}>
                {t("desktop.openRepository")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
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
