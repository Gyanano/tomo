import { useState } from "react";
import { CaretDown } from "@phosphor-icons/react";
import type { ChatStateResponse } from "@/lib/types";
import { useDevices } from "@/lib/devices";
import { formatRelativeTime } from "@/lib/humanize";
import { useI18n } from "@/lib/i18n";
import { BotAvatar } from "./BotAvatar";
import { deviceState, DeviceIcon } from "./DevicesPane";
import { stripMarkdown } from "@/components/ai/message";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Tip } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

/** The Bots of the paired devices, one group for each device. */
export function FarBots({ chatState, query, activeChannelId, onSelect }: {
  chatState: ChatStateResponse | null;
  query: string;
  activeChannelId: string;
  onSelect: (channelId: string) => void;
}) {
  const { t } = useI18n();
  const { on, devices } = useDevices();
  const [closed, setClosed] = useState<readonly string[]>([]);
  if (!on) return null;
  return devices.filter((d) => d.kind !== "phone").map((device) => {
    const online = device.state === "online";
    const bots = device.bots.filter((b) => `${b.name} ${b.role}`.toLowerCase().includes(query));
    const words = deviceState(t, device);
    return (
      <Collapsible
        key={device.id}
        data-testid={`far-${device.id}`}
        open={!closed.includes(device.id)}
        onOpenChange={(open) =>
          setClosed(open ? closed.filter((id) => id !== device.id) : [...closed, device.id])
        }
      >
        <Tip label={words} side="right">
          <CollapsibleTrigger asChild>
            <Button
              variant="ghost"
              type="button"
              className="flex h-auto w-full items-center justify-start gap-1 rounded px-1.5 py-1 text-[10px] font-semibold tracking-wider text-fg-subtle hover:bg-bg-hover/60 hover:text-fg-muted"
            >
              <CaretDown
                className={cn(
                  "h-3 w-3 shrink-0 transition-transform duration-150",
                  closed.includes(device.id) && "-rotate-90",
                )}
              />
              <DeviceIcon os={device.os} className="h-3 w-3 shrink-0" />
              <span className="truncate">{device.name}</span>
              <span className={cn("ml-1 truncate font-normal", !online && "text-status-warn")}>
                {online ? device.bots.length : words}
              </span>
            </Button>
          </CollapsibleTrigger>
        </Tip>
        <CollapsibleContent className="flex flex-col gap-0.5">
          {bots.map((bot) => {
            const channel = `bot:${bot.id}`;
            const last = chatState?.messages[channel]?.filter((m) => !m.system_event).at(-1);
            const live = Boolean(chatState?.live[channel]);
            return (
              <Button
                key={bot.id}
                variant="ghost"
                type="button"
                data-testid={`far-bot-${bot.id}`}
                onClick={() => onSelect(channel)}
                className={cn(
                  "flex h-auto w-full items-center justify-start gap-2.5 rounded-lg px-2.5 py-1.5 text-left font-normal",
                  channel === activeChannelId
                    ? "bg-sidebar-accent text-fg"
                    : "text-fg-muted hover:bg-bg-hover hover:text-fg",
                  !online && "opacity-55",
                )}
              >
                <span className="relative flex shrink-0">
                  <BotAvatar avatar={bot.avatar} size={32} />
                  {online && (
                    <span
                      className={cn(
                        "absolute -bottom-0.5 -right-0.5 h-2.5 w-2.5 rounded-full ring-2 ring-bg-surface",
                        live ? "bg-status-ok" : "bg-fg-subtle/50",
                      )}
                    />
                  )}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-center justify-between gap-1.5">
                    <span className="truncate text-[13px] font-medium text-fg">{bot.name}</span>
                    {last && (
                      <span className="shrink-0 text-[10px] tabular-nums text-fg-subtle">
                        {formatRelativeTime(last.created_at_ms, t)}
                      </span>
                    )}
                  </span>
                  <span className="mt-0.5 block h-4 truncate text-[11px] text-fg-subtle">
                    {last ? stripMarkdown(last.content.slice(0, 200)) : bot.role}
                  </span>
                </span>
              </Button>
            );
          })}
        </CollapsibleContent>
      </Collapsible>
    );
  });
}
