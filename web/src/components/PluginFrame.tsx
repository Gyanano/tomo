import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowClockwise, WarningCircle } from "@phosphor-icons/react";
import { callPlugin, openPluginPage } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import type { PluginPage } from "@/lib/plugins";
import { cn } from "@/lib/utils";
import { words } from "@/components/AddSkill";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { Tip } from "@/components/ui/tooltip";

/** A page that Tomo is on has to answer within this time after it has loaded. */
const ANSWER_MS = 5_000;

/** Colours of the app that a page gets as `--tomo-<name>`. */
const COLORS = {
  background: "--bg-base",
  foreground: "--fg",
  card: "--bg-surface",
  popover: "--bg-elevated",
  muted: "--bg-hover",
  "muted-foreground": "--fg-muted",
  primary: "--accent",
  "primary-foreground": "--accent-fg",
  border: "--border",
  input: "--border-strong",
  ring: "--ring",
  success: "--status-ok",
  warning: "--status-warn",
  destructive: "--status-danger",
};

function theme() {
  const root = document.documentElement;
  const style = getComputedStyle(root);
  return {
    colorScheme: root.classList.contains("dark") ? "dark" : "light",
    colors: Object.fromEntries(Object.entries(COLORS).map(([name, from]) => [name, style.getPropertyValue(from).trim()])),
  };
}

/**
 * A page of a plugin. It is another site than the app, so it reaches nothing here. All it can do is
 * send messages, and the kernel checks every one of them.
 */
export function PluginFrame({ page, token }: { page: PluginPage; token: string | null }) {
  const { t, locale } = useI18n();
  const { id } = page.plugin;
  const [opened, setOpened] = useState<{ url: string; origin: string; methods: string[] } | null>(null);
  const [state, setState] = useState<"opening" | "ready" | "closed">("opening");
  const [problem, setProblem] = useState("");
  const [times, setTimes] = useState(0);
  const frame = useRef<HTMLIFrameElement>(null);
  /** The page that is in the frame now has answered and is the plugin's own. */
  const trusted = useRef(false);
  const timer = useRef(0);

  const close = useCallback((why: string) => {
    trusted.current = false;
    window.clearTimeout(timer.current);
    setOpened(null);
    setProblem(why);
    setState("closed");
  }, []);

  useEffect(() => {
    let gone = false;
    trusted.current = false;
    setState("opening");
    setOpened(null);
    openPluginPage(token, id, page.panel.id).then(
      ({ url, methods }) => !gone && setOpened({ url, methods, origin: new URL(url).origin }),
      (err) => !gone && close(words(err)),
    );
    return () => {
      gone = true;
      window.clearTimeout(timer.current);
    };
  }, [token, id, page.panel.id, times, close]);

  // Goes only to the page of the plugin. Any other page in the frame does not get it.
  const send = useCallback(
    (message: object) => opened && frame.current?.contentWindow?.postMessage({ tomo: 1, ...message }, opened.origin),
    [opened],
  );

  /** Every page that loads in the frame has to say again that it is the plugin's. */
  const greet = () => {
    trusted.current = false;
    setState("opening");
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => close(""), ANSWER_MS);
    send({ type: "hello", locale, panel: page.panel.id, methods: opened?.methods, theme: theme() });
  };

  useEffect(() => {
    if (!opened) return undefined;
    const onMessage = (event: MessageEvent) => {
      const message = event.data as { tomo?: number; type?: string; id?: number; method?: string; params?: unknown } | null;
      if (event.source !== frame.current?.contentWindow) return;
      if (event.origin !== opened.origin) {
        close("");
      } else if (message?.tomo === 1 && message.type === "ready") {
        trusted.current = true;
        window.clearTimeout(timer.current);
        setState("ready");
      } else if (message?.tomo === 1 && message.type === "call" && trusted.current) {
        callPlugin(token, id, String(message.method), message.params ?? {}).then(
          ({ result }) => send({ type: "answer", id: message.id, result }),
          (err) => {
            const [, code, text] = /^(\w+): ([\s\S]*)$/.exec(words(err)) ?? [];
            send({ type: "answer", id: message.id, error: { code: code ?? "action_failed", message: text ?? words(err) } });
          },
        );
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [opened, token, id, send, close]);

  useEffect(() => {
    const watch = new MutationObserver(() => send({ type: "theme", theme: theme() }));
    watch.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "data-accent"] });
    return () => watch.disconnect();
  }, [send]);

  const again = () => setTimes((n) => n + 1);
  return (
    <main data-testid={`plugin-page-${id}`} className="flex h-full min-w-0 flex-1 flex-col bg-bg-base">
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-border/60 px-4">
        <page.Icon size={16} className="shrink-0 text-fg-muted" />
        <h1 className="min-w-0 flex-1 truncate text-xs font-semibold text-fg">{page.label}</h1>
        <Tip label={t("plugins.reload")} side="bottom">
          <Button variant="ghost" size="icon-sm" type="button" aria-label={t("plugins.reload")} onClick={again} className="text-fg-muted hover:text-fg">
            <ArrowClockwise className="h-3.5 w-3.5" />
          </Button>
        </Tip>
      </div>
      <div className="relative min-h-0 flex-1">
        {opened && (
          <iframe
            key={`${opened.url}#${times}`}
            ref={frame}
            src={opened.url}
            title={page.label}
            allow="microphone 'none'; camera 'none'"
            sandbox="allow-scripts allow-same-origin allow-forms"
            referrerPolicy="no-referrer"
            onLoad={greet}
            inert={state !== "ready"}
            className={cn("h-full w-full border-0 transition-opacity duration-150", state !== "ready" && "opacity-0")}
          />
        )}
        {state === "opening" && <Skeleton className="absolute inset-6 rounded-lg" />}
        {state === "closed" && (
          <div className="absolute inset-0 m-auto flex h-fit max-w-sm flex-col items-center gap-3 px-6 text-center">
            <WarningCircle className="h-6 w-6 text-status-warn" />
            <p className="text-xs leading-relaxed text-fg-muted">{t("plugins.pageClosed")}</p>
            {problem && <p className="font-mono text-[10px] text-fg-subtle [overflow-wrap:anywhere]">{problem}</p>}
            <Button variant="outline" size="sm" type="button" onClick={again}>{t("plugins.reload")}</Button>
          </div>
        )}
      </div>
    </main>
  );
}
