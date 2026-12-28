import { User } from "@phosphor-icons/react";
import type { ChatMessage, UserSettings } from "@/lib/types";
import { findBotById } from "@/lib/bots";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { BotAvatar } from "./BotAvatar";
import { TomoLogo } from "./TomoLogo";

/** Avatar of whoever wrote a chat message: the user, a bot, or the dispatcher. */
export function MessageAvatar({
  message,
  settings,
  size = 20,
}: {
  message: ChatMessage;
  settings: UserSettings | null;
  size?: number;
}) {
  if (message.role === "user") {
    return (
      <Avatar style={{ width: size, height: size }} className="shrink-0">
        <AvatarFallback className="bg-accent-soft text-accent">
          <User className="h-3 w-3" weight="fill" />
        </AvatarFallback>
      </Avatar>
    );
  }
  const bot = message.role === "bot" ? findBotById(settings, message.bot_id) : null;
  return bot ? (
    <BotAvatar avatar={bot.avatar} size={size} label={bot.name} />
  ) : (
    <TomoLogo size={size} />
  );
}
