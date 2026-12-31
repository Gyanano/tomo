import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowsClockwise, CheckCircle, Key, WarningCircle, X } from "@phosphor-icons/react";
import { chooseFirstEngine, dropBotDraft, fetchFirstRun } from "@/lib/api";
import { REAL_PROVIDER_PRIORITY } from "@/lib/bots";
import { translateDriver, useI18n } from "@/lib/i18n";
import type { BotDraft, DriverChoice, FirstRun } from "@/lib/types";
import { cn } from "@/lib/utils";
import { AccentPicker } from "@/components/AccentPicker";
import { EngineLogo } from "@/components/EngineLogo";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";

/** How to sign in to the engines that can tell whether the user is. */
const SIGN_IN: Record<string, string> = {
  claude: "claude auth login",
  codex: "codex login",
};

/** In the first chat: the user chooses an engine for TOMO and a color. */
export function EngineCard({ token, apiEngines, onChosen, onAddKey }: {
  token: string | null;
  /** Engines that work with a saved key. */
  apiEngines: string[];
  onChosen: () => void;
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
      setSeen({ fresh: false, engine: "", engines: [] });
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

  const choose = async () => {
    setBusy(true);
    setProblem("");
    try {
      await chooseFirstEngine(token, engine?.id ?? seen?.engine ?? "claude", locale);
      onChosen();
    } catch (err) {
      setProblem(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  return (
    <Card data-testid="engine-card" className="ml-[34px] flex w-[calc(100%-34px)] max-w-md flex-col gap-4 p-4">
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
            <Button variant="default" type="button" disabled={!seen || busy} onClick={() => void choose()} className="w-full">
              {engine ? t("firstRun.use", { engine: translateDriver(t, engine.id) }) : t("firstRun.goOn")}
            </Button>
            {problem && (
              <p className="text-[11px] text-status-danger [overflow-wrap:anywhere]">{t("firstRun.failed", { reason: problem })}</p>
            )}
          </div>
    </Card>
  );
}

/** A Bot that TOMO suggests. The usual window creates it, filled in with this. */
export function BotDraftCard({ draft, token, disabled, onCreate }: {
  draft: BotDraft;
  token: string | null;
  disabled: boolean;
  onCreate: (draft: BotDraft) => void;
}) {
  const { t } = useI18n();
  const drop = async () => {
    try {
      await dropBotDraft(token, draft.id);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
  };
  return (
    <Card data-testid={`bot-draft-${draft.id}`} className="ml-[34px] flex w-[calc(100%-34px)] max-w-md items-center gap-3 p-3">
      <EngineLogo driver={draft.driver} />
      <div className="min-w-0 flex-1">
        <p className="truncate text-xs font-semibold text-fg">{draft.name}</p>
        <p className="truncate text-[11px] text-fg-muted">{draft.role} · {translateDriver(t, draft.driver)}</p>
      </div>
      <Button variant="default" size="sm" type="button" disabled={disabled} onClick={() => onCreate(draft)}>
        {t("botDraft.create")}
      </Button>
      <Tip label={t("botDraft.dismiss")}>
        <Button variant="ghost" size="icon-sm" type="button" disabled={disabled} onClick={() => void drop()} aria-label={`${t("botDraft.dismiss")}: ${draft.name}`} className="h-7 w-7">
          <X className="h-3.5 w-3.5" />
        </Button>
      </Tip>
    </Card>
  );
}
