import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowsClockwise, CheckCircle, Key, WarningCircle } from "@phosphor-icons/react";
import { beginFirstRun, fetchFirstRun } from "@/lib/api";
import { REAL_PROVIDER_PRIORITY } from "@/lib/bots";
import { translateDriver, useI18n } from "@/lib/i18n";
import type { DriverChoice, FirstRun } from "@/lib/types";
import { cn } from "@/lib/utils";
import { AccentPicker } from "@/components/AccentPicker";
import { EngineLogo } from "@/components/EngineLogo";
import { TomoLogo } from "@/components/TomoLogo";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

/** How to sign in to the engines that can tell whether the user is. */
const SIGN_IN: Record<string, string> = {
  claude: "claude auth login",
  codex: "codex login",
};

/** The first screen: an engine and a color. The rest of the introduction is a chat with TOMO. */
export function FirstRunView({ token, apiEngines, onDone, onAddKey }: {
  token: string | null;
  /** Engines that work with a saved key. */
  apiEngines: string[];
  onDone: (begun: boolean) => void;
  onAddKey: () => void;
}) {
  const { t, locale } = useI18n();
  const [seen, setSeen] = useState<FirstRun | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);

  const look = useCallback(async () => {
    setProblem("");
    setSeen(null);
    try {
      setSeen(await fetchFirstRun(token));
    } catch (err) {
      setProblem(err instanceof Error ? err.message : String(err));
      setSeen({ fresh: false, engines: [] });
    }
  }, [token]);
  useEffect(() => void look(), [look]);

  const engines = useMemo(() => {
    const all = [
      ...(seen?.engines ?? []),
      ...apiEngines.map((id) => ({ id, signed_in: true as boolean | null })),
    ];
    const rank = (id: string) => REAL_PROVIDER_PRIORITY.indexOf(id as DriverChoice);
    const state = (signedIn: boolean | null) => (signedIn === true ? 0 : signedIn === null ? 1 : 2);
    return all
      .filter((e) => rank(e.id) >= 0)
      .sort((a, b) => state(a.signed_in) - state(b.signed_in) || rank(a.id) - rank(b.id));
  }, [apiEngines, seen]);
  const engine = engines.find((e) => e.id === picked) ?? engines[0];

  const start = async () => {
    setBusy(true);
    setProblem("");
    try {
      const { begun } = await beginFirstRun(token, engine?.id ?? "claude", locale);
      onDone(begun);
    } catch (err) {
      setProblem(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  return (
    <div data-testid="first-run" className="flex h-full w-full flex-col bg-bg-base text-fg">
      <div data-tauri-drag-region className="h-10 w-full shrink-0 select-none" />
      <div className="flex min-h-0 flex-1 overflow-y-auto px-6 pb-12 thin-scroll">
        <div className="m-auto flex w-full max-w-sm flex-col gap-7">
          <div className="flex flex-col gap-3">
            <TomoLogo size={44} />
            <h1 className="text-xl font-semibold tracking-tight">{t("firstRun.title")}</h1>
            <p className="text-xs leading-relaxed text-fg-muted">{t("firstRun.intro")}</p>
          </div>

          <section className="flex flex-col gap-2">
            <div className="flex items-center justify-between">
              <h2 className="text-xs font-medium">{t("firstRun.engine")}</h2>
              <Button variant="ghost" size="sm" type="button" disabled={!seen} onClick={() => void look()} className="h-6 gap-1 px-1.5 text-[11px] text-fg-muted">
                <ArrowsClockwise className={cn("h-3 w-3", !seen && "animate-spin")} />
                {t("firstRun.lookAgain")}
              </Button>
            </div>
            {!seen ? (
              <div className="flex flex-col gap-1.5">
                <Skeleton className="h-11" />
                <Skeleton className="h-11" />
              </div>
            ) : engines.length === 0 ? (
              <Alert variant="warn">
                <WarningCircle className="h-4 w-4" />
                <AlertDescription>{t("firstRun.noEngine")}</AlertDescription>
              </Alert>
            ) : (
              <ToggleGroup
                type="single"
                value={engine?.id ?? ""}
                onValueChange={(id) => id && setPicked(id)}
                aria-label={t("firstRun.engine")}
                className="flex w-full flex-col gap-1.5 border-0 bg-transparent p-0"
              >
                {engines.map((e) => (
                  <ToggleGroupItem
                    key={e.id}
                    value={e.id}
                    data-testid={`first-engine-${e.id}`}
                    className="h-11 w-full justify-start gap-2.5 rounded-lg border border-border bg-bg-surface px-3 text-left data-[state=on]:border-accent data-[state=on]:bg-bg-elevated"
                  >
                    <EngineLogo driver={e.id} />
                    <span className="min-w-0 flex-1 truncate text-xs font-medium text-fg">{translateDriver(t, e.id)}</span>
                    {e.signed_in !== null && (
                      <Badge variant={e.signed_in ? "ok" : "warn"}>
                        {t(e.signed_in ? "firstRun.signedIn" : "firstRun.signedOut")}
                      </Badge>
                    )}
                    {e.id === engine?.id && <CheckCircle weight="fill" className="h-4 w-4 shrink-0 text-accent" />}
                  </ToggleGroupItem>
                ))}
              </ToggleGroup>
            )}
            {engine?.signed_in === false && SIGN_IN[engine.id] && (
              <p className="text-[11px] leading-relaxed text-fg-muted">
                {t("firstRun.signInHint", { command: SIGN_IN[engine.id] })}
              </p>
            )}
            <Button variant="ghost" size="sm" type="button" onClick={onAddKey} className="h-6 gap-1 self-start px-1.5 text-[11px] text-fg-muted">
              <Key className="h-3 w-3" />
              {t("firstRun.addKey")}
            </Button>
          </section>

          <section className="flex items-center justify-between gap-3">
            <h2 className="text-xs font-medium">{t("accent.label")}</h2>
            <AccentPicker />
          </section>

          <div className="flex flex-col gap-2">
            <Button variant="default" type="button" disabled={!seen || busy} onClick={() => void start()} className="w-full">
              {t(engines.length === 0 && seen ? "firstRun.lookAround" : "firstRun.start")}
            </Button>
            {problem && (
              <p className="text-[11px] text-status-danger [overflow-wrap:anywhere]">{t("firstRun.failed", { reason: problem })}</p>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
