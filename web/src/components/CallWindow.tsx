import { useEffect, useState } from "react";
import { fetchSettings, setApiRuntimeConfig } from "@/lib/api";
import { endCall, getActiveBackend } from "@/lib/desktop";
import { useI18n } from "@/lib/i18n";
import type { BotProfile } from "@/lib/types";
import { Toaster } from "@/components/ui/sonner";
import { CallPanel } from "./CallPanel";

/** The page of the small window for one call. It lives on when the main window is put away. */
export function CallWindow({ botId }: { botId: string }) {
  const { t } = useI18n();
  const [call, setCall] = useState<{ bot: BotProfile; token: string } | null>(null);
  useEffect(() => {
    let gone = false;
    void (async () => {
      const { active } = await getActiveBackend();
      if (!active) throw new Error("no backend");
      setApiRuntimeConfig({ baseUrl: active.base_url, token: active.token, repoPath: active.repo_path });
      const { settings } = await fetchSettings(active.token);
      const bot = settings.bots?.find((b) => b.id === botId);
      if (!bot) throw new Error("no such Bot");
      if (gone) return;
      const light = settings.theme === "light" || (settings.theme === "system" && window.matchMedia("(prefers-color-scheme: light)").matches);
      document.documentElement.classList.remove("dark", "light");
      document.documentElement.classList.add(light ? "light" : "dark");
      document.title = bot.name;
      setCall({ bot, token: active.token });
    })().catch(() => void endCall());
    return () => {
      gone = true;
    };
  }, [botId]);
  return (
    <div className="h-full w-full bg-bg-surface">
      {call ? (
        <CallPanel bot={call.bot} token={call.token} away={false} onReturn={() => undefined} onHandled={() => undefined} onEnd={() => void endCall()} />
      ) : (
        <p role="status" data-tauri-drag-region className="flex h-full items-center justify-center text-xs text-fg-muted">{t("call.connecting")}</p>
      )}
      <Toaster />
    </div>
  );
}
