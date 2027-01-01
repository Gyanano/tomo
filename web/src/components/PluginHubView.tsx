import { useCallback, useEffect, useState } from "react";
import {
  ArrowLeft,
  ArrowSquareOut,
  CaretDown,
  Columns,
  FolderOpen,
  Plus,
  PuzzlePiece,
  SpinnerGap,
  Trash,
  WarningCircle,
} from "@phosphor-icons/react";
import {
  changePlugin,
  fetchPlugins,
  installPlugin,
  lookAtPlugin,
  removePlugin,
  startConnection,
} from "@/lib/api";
import { sameService } from "@/lib/connectors";
import { isTauriRuntime, pickRepositoryFolder } from "@/lib/desktop";
import { useI18n } from "@/lib/i18n";
import type { BotProfile, Connection, InstalledPlugin, PluginContent, PluginOffer } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useConnections } from "@/components/ConnectorsPane";
import { Alert, AlertDescription } from "@/components/ui/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

const words = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Skills, programs and parts without effect. Shown before and after installing. */
function Contents({ plugin, strict, connections, onSignIn }: {
  plugin: PluginContent;
  strict?: boolean;
  connections?: Connection[];
  /** Signs in to a service of the plugin. Without it the plugin is not installed yet. */
  onSignIn?: (service: { name: string; url: string }) => void;
}) {
  const { t } = useI18n();
  return (
    <div className="flex min-w-0 flex-col gap-3 text-[11px]">
      {plugin.servers.length > 0 && (
        <section className="flex min-w-0 flex-col gap-1.5">
          <h4 className="font-medium text-fg">{t(strict ? "plugins.willRun" : "plugins.runs")}</h4>
          {plugin.servers.map((server) => (
            <div key={server.name} className="min-w-0 rounded-md border border-border bg-bg-base px-2.5 py-1.5">
              <p className="font-medium text-fg">{server.name}</p>
              <p className="font-mono text-[10px] text-fg-muted [overflow-wrap:anywhere]">{server.runs}</p>
              {server.signs_in && !onSignIn && <p className="mt-0.5 text-fg-muted">{t("plugins.signsInLater")}</p>}
              {server.signs_in && onSignIn && (connections?.some((c) => !c.sign_in_again && sameService(c.url, server.runs)) ? (
                <p className="mt-0.5 text-status-ok">{t("plugins.signedIn")}</p>
              ) : (
                <div className="mt-1 flex items-center justify-between gap-2">
                  <p className="text-status-warn">{t("plugins.signsIn")}</p>
                  <Button variant="outline" size="sm" type="button" onClick={() => onSignIn({ name: server.name, url: server.runs })}>
                    {t("plugins.signIn")}
                  </Button>
                </div>
              ))}
              {server.needs.length > 0 && (
                <p className="mt-0.5 text-status-warn">{t("plugins.needs", { list: server.needs.join(", ") })}</p>
              )}
            </div>
          ))}
        </section>
      )}
      {plugin.skills.length > 0 && (
        <section className="flex min-w-0 flex-col gap-1">
          <h4 className="font-medium text-fg">{t("plugins.skills", { count: plugin.skills.length })}</h4>
          <ul className="flex max-h-44 flex-col gap-1 overflow-y-auto pr-1 thin-scroll">
            {plugin.skills.map((skill) => (
              <li key={skill.name} className="min-w-0 leading-snug">
                <span className="font-mono text-fg">{skill.name}</span>
                {skill.description && <span className="text-fg-muted"> {skill.description}</span>}
              </li>
            ))}
          </ul>
        </section>
      )}
      {plugin.ignored.length > 0 && (
        <p className="text-fg-subtle">{t("plugins.ignored", { list: plugin.ignored.join(", ") })}</p>
      )}
    </div>
  );
}

function AddPluginDialog({ open, token, elsewhere, onOpenChange, onInstalled }: {
  open: boolean;
  token: string | null;
  /** Plugins that the user has in Claude Code. */
  elsewhere: PluginOffer[];
  onOpenChange: (open: boolean) => void;
  onInstalled: () => void;
}) {
  const { t } = useI18n();
  const [source, setSource] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const [offers, setOffers] = useState<PluginOffer[] | null>(null);
  const [filter, setFilter] = useState("");
  const [seen, setSeen] = useState<{ plugin: PluginContent; offer: { source: string; path: string }; replaces: boolean } | null>(null);
  useEffect(() => {
    if (!open) return;
    setSource("");
    setProblem("");
    setOffers(null);
    setFilter("");
    setSeen(null);
  }, [open]);

  const look = async (offer: { source: string; path: string }) => {
    if (!offer.source.trim()) return;
    setBusy(true);
    setProblem("");
    try {
      const found = await lookAtPlugin(token, offer);
      if (found.plugin) setSeen({ plugin: found.plugin, offer: { ...offer, path: found.offers[0]?.path ?? offer.path }, replaces: found.replaces });
      else {
        setFilter("");
        setOffers(found.offers);
      }
    } catch (err) {
      setProblem(words(err));
    } finally {
      setBusy(false);
    }
  };
  const install = async () => {
    if (!seen) return;
    setBusy(true);
    setProblem("");
    try {
      await installPlugin(token, seen.offer);
      onInstalled();
      onOpenChange(false);
    } catch (err) {
      setProblem(words(err));
    } finally {
      setBusy(false);
    }
  };
  const pick = async () => {
    const folder = await pickRepositoryFolder();
    if (!folder) return;
    setSource(folder);
    await look({ source: folder, path: "" });
  };
  const all = offers ?? elsewhere;
  const wanted = filter.trim().toLowerCase();
  const list = all.filter((o) => `${o.name} ${o.description}`.toLowerCase().includes(wanted));

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[min(640px,calc(100vh-3rem))] max-w-lg flex-col">
        <DialogHeader>
          <DialogTitle>{seen ? seen.plugin.name : t("plugins.add")}</DialogTitle>
          <DialogDescription>{seen ? seen.plugin.description || t("plugins.noDescription") : t("plugins.addHint")}</DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4 py-4 thin-scroll">
          {seen ? (
            <Contents plugin={seen.plugin} strict />
          ) : (
            <>
              <div className="flex gap-2">
                <Input
                  autoFocus
                  value={source}
                  disabled={busy}
                  onChange={(e) => setSource(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.nativeEvent.isComposing) void look({ source, path: "" });
                  }}
                  placeholder={t("plugins.sourcePlaceholder")}
                  aria-label={t("plugins.source")}
                  className="h-8 min-w-0 flex-1 text-xs"
                />
                {isTauriRuntime() && (
                  <Button variant="outline" size="icon-sm" type="button" disabled={busy} onClick={() => void pick()} aria-label={t("plugins.pickFolder")} className="h-8 w-8">
                    <FolderOpen className="h-3.5 w-3.5" />
                  </Button>
                )}
                <Button type="button" disabled={busy || !source.trim()} onClick={() => void look({ source, path: "" })}>
                  {busy && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
                  {t("plugins.look")}
                </Button>
              </div>
              {all.length > 0 && (
                <section className="flex min-w-0 flex-col gap-1">
                  <h3 className="text-[11px] font-medium text-fg-muted">{t(offers ? "plugins.offers" : "plugins.elsewhere")}</h3>
                  {all.length > 8 && (
                    <Input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder={t("plugins.filter")} aria-label={t("plugins.filter")} className="my-1 h-8 text-xs" />
                  )}
                  {list.length === 0 && <p className="px-2.5 py-3 text-[11px] text-fg-subtle">{t("plugins.noMatch")}</p>}
                  {list.map((offer) => (
                    <Button
                      key={`${offer.source}#${offer.path}#${offer.name}`}
                      variant="ghost"
                      type="button"
                      disabled={busy}
                      onClick={() => void look(offer)}
                      className="h-auto w-full flex-col items-start gap-0.5 whitespace-normal px-2.5 py-2 text-left font-normal"
                    >
                      <span className="text-xs font-medium text-fg">{offer.name}</span>
                      {offer.description && <span className="line-clamp-2 text-[11px] text-fg-muted">{offer.description}</span>}
                    </Button>
                  ))}
                </section>
              )}
            </>
          )}
          {problem && (
            <Alert variant="danger">
              <WarningCircle className="h-4 w-4" />
              <AlertDescription className="[overflow-wrap:anywhere]">{problem}</AlertDescription>
            </Alert>
          )}
        </div>
        {(seen || offers) && (
          <DialogFooter>
            <Button variant="ghost" type="button" disabled={busy} onClick={() => (seen ? setSeen(null) : setOffers(null))} className="mr-auto">
              <ArrowLeft className="h-3.5 w-3.5" />
              {t("plugins.back")}
            </Button>
            {seen && (
              <Button variant="default" type="button" disabled={busy} onClick={() => void install()}>
                {busy && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
                {t(seen.replaces ? "plugins.replace" : "plugins.install")}
              </Button>
            )}
          </DialogFooter>
        )}
      </DialogContent>
    </Dialog>
  );
}

function PluginCard({ plugin, bots, connections, disabled, onChange, onRemove, onOpen, onSignIn }: {
  plugin: InstalledPlugin;
  bots: BotProfile[];
  connections: Connection[];
  disabled: boolean;
  onChange: (change: { enabled?: boolean; bots?: string[] }) => void;
  onRemove: () => void;
  onOpen?: () => void;
  onSignIn: (service: { name: string; url: string }) => void;
}) {
  const { t } = useI18n();
  const [more, setMore] = useState(false);
  const review = plugin.view === "review";
  const Icon = review ? Columns : PuzzlePiece;
  const name = review ? t("review.name") : plugin.name;
  const parts = [
    plugin.skills.length > 0 && t("plugins.skills", { count: plugin.skills.length }),
    plugin.servers.length > 0 && t("plugins.servers", { count: plugin.servers.length }),
    plugin.version && `v${plugin.version}`,
  ].filter(Boolean);
  return (
    <Card data-testid={`plugin-${plugin.name}`} className={cn("bg-bg-surface", !plugin.enabled && "opacity-75")}>
      <Collapsible open={more} onOpenChange={setMore}>
        <div className="flex items-center gap-3 p-3.5">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border bg-bg-elevated text-fg">
            <Icon size={18} />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-sm font-semibold text-fg">{name}</span>
              {plugin.builtin && <Badge>{t("plugins.builtin")}</Badge>}
            </div>
            <p className="line-clamp-2 text-xs leading-relaxed text-fg-muted">{review ? t("review.description") : plugin.description}</p>
            <CollapsibleTrigger asChild>
              <Button variant="ghost" size="sm" type="button" className="-ml-1.5 h-6 gap-1 px-1.5 text-[11px] font-normal text-fg-subtle">
                {parts.join(" · ")}
                <CaretDown className={cn("h-3 w-3 transition-transform duration-150", !more && "-rotate-90")} />
              </Button>
            </CollapsibleTrigger>
          </div>
          {onOpen && plugin.enabled && (
            <Button variant="outline" size="sm" type="button" onClick={onOpen}>
              <ArrowSquareOut className="h-3.5 w-3.5" />
              {t("plugins.open")}
            </Button>
          )}
          <Switch checked={plugin.enabled} disabled={disabled} onCheckedChange={(enabled) => onChange({ enabled })} aria-label={t("plugins.enable", { name })} />
        </div>
        <CollapsibleContent>
          <div className="flex flex-col gap-4 border-t border-border/60 px-3.5 py-3.5">
            <section className="flex flex-col gap-1.5 text-[11px]">
              <h4 className="font-medium text-fg">{t("plugins.whoHasIt")}</h4>
              <div className="flex flex-wrap items-center gap-1.5">
                <Button variant={plugin.bots.length === 0 ? "secondary" : "ghost"} size="sm" type="button" disabled={disabled} aria-pressed={plugin.bots.length === 0} onClick={() => onChange({ bots: [] })}>
                  {t("plugins.allBots")}
                </Button>
                <ToggleGroup type="multiple" value={plugin.bots} disabled={disabled} onValueChange={(chosen) => onChange({ bots: chosen })} aria-label={t("plugins.whoHasIt")} className="flex-wrap border-0 bg-transparent p-0">
                  {bots.map((bot) => (
                    <ToggleGroupItem key={bot.id} value={bot.id} className="px-2 text-[11px]">{bot.name}</ToggleGroupItem>
                  ))}
                </ToggleGroup>
              </div>
            </section>
            <Contents plugin={plugin} connections={connections} onSignIn={onSignIn} />
            {!plugin.builtin && (
              <div className="flex items-center justify-between gap-3">
                <p className="min-w-0 truncate font-mono text-[10px] text-fg-subtle" title={plugin.from}>{plugin.from}</p>
                <Button variant="ghost" size="sm" type="button" disabled={disabled} onClick={onRemove} className="shrink-0 text-status-danger">
                  <Trash className="h-3.5 w-3.5" />
                  {t("plugins.remove")}
                </Button>
              </div>
            )}
          </div>
        </CollapsibleContent>
      </Collapsible>
    </Card>
  );
}

/** Installed plugins, and a way to add more. */
export function PluginHubView({ token, hasToken, bots, onOpenReview, onOpenConnectors, onChanged }: {
  token: string | null;
  hasToken: boolean;
  bots: BotProfile[];
  onOpenReview: () => void;
  /** Shows how a sign-in goes on. */
  onOpenConnectors: () => void;
  onChanged: () => void;
}) {
  const { t } = useI18n();
  const { view } = useConnections(token);
  const [plugins, setPlugins] = useState<InstalledPlugin[] | null>(null);
  const [elsewhere, setElsewhere] = useState<PluginOffer[]>([]);
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const found = await fetchPlugins(token);
      setPlugins(found.plugins);
      setElsewhere(found.in_claude_code);
    } catch (err) {
      setPlugins((now) => now ?? []);
      toast.error(words(err));
    }
  }, [token]);
  useEffect(() => void load(), [load]);

  const act = async (work: () => Promise<unknown>) => {
    try {
      await work();
    } catch (err) {
      toast.error(t("plugins.failed"), { description: words(err) });
    }
    await load();
    onChanged();
  };

  return (
    <main data-testid="plugin-hub" className="flex h-full min-w-0 flex-1 flex-col bg-bg-base">
      <ScrollArea className="min-h-0 flex-1" viewportClassName="[&>div]:!block">
        <div className="mx-auto flex w-full max-w-[760px] flex-col gap-5 px-6 py-6">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 flex-1">
              <h1 className="text-lg font-semibold tracking-tight text-fg">{t("rail.plugins")}</h1>
              <p className="mt-1 text-xs leading-relaxed text-fg-muted">{t("plugins.hubSubtitle")}</p>
            </div>
            <Button variant="default" type="button" disabled={!hasToken} onClick={() => setAdding(true)}>
              <Plus className="h-3.5 w-3.5" />
              {t("plugins.add")}
            </Button>
          </div>
          <div className="flex flex-col gap-2.5">
            {plugins === null && <Skeleton className="h-24" />}
            {plugins?.map((plugin) => (
              <PluginCard
                key={plugin.name}
                plugin={plugin}
                bots={bots}
                disabled={!hasToken}
                onOpen={plugin.view === "review" ? onOpenReview : undefined}
                onChange={(change) => {
                  setPlugins((now) => (now ?? []).map((p) => (p.name === plugin.name ? { ...p, ...change } : p)));
                  void act(() => changePlugin(token, plugin.name, change));
                }}
                onRemove={() => setRemoving(plugin.name)}
                connections={view?.connections ?? []}
                onSignIn={(service) => void startConnection(token, service).then(onOpenConnectors, (err) => toast.error(t("connect.failed"), { description: words(err) }))}
              />
            ))}
          </div>
        </div>
      </ScrollArea>
      <AddPluginDialog open={adding} token={token} elsewhere={elsewhere} onOpenChange={setAdding} onInstalled={() => void act(async () => undefined)} />
      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("plugins.removeTitle", { name: removing ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("plugins.removeHint")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => removing && void act(() => removePlugin(token, removing))}>{t("plugins.remove")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </main>
  );
}
