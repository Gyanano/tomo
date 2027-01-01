import { useCallback, useEffect, useState } from "react";
import {
  CaretDown,
  Copy,
  CreditCard,
  EnvelopeSimple,
  GithubLogo,
  MagnifyingGlass,
  NotionLogo,
  Plus,
  SpinnerGap,
  Trash,
  X,
  type Icon,
} from "@phosphor-icons/react";
import {
  changeConnection,
  fetchConnections,
  giveUpSignIn,
  removeConnection,
  reopenSignIn,
  startConnection,
  startMailbox,
} from "@/lib/api";
import { ABOUT, CODES, GROUPS, NAMES, sameService, takesNoCode } from "@/lib/connectors";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import type { BotProfile, ConnectProblem, Connection, ConnectionsView, Service, SignInStep } from "@/lib/types";
import { cn, copyText, isImeKey } from "@/lib/utils";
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
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Skeleton } from "@/components/ui/skeleton";
import { toast } from "@/components/ui/sonner";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

const PROBLEMS: Record<ConnectProblem, TranslationKey> = {
  unreachable: "connect.unreachable",
  no_registration: "connect.noRegistration",
  untrusted: "connect.untrusted",
  denied: "connect.denied",
  expired: "connect.expired",
  refused: "connect.refused",
  mail_refused: "connect.mailRefused",
  mail_rejected: "connect.mailRefused",
  mail_unsure: "connect.unreachable",
};

const LOGOS: Record<string, Icon> = { github: GithubLogo, notion: NotionLogo, stripe: CreditCard };

const words = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Follows the connectors, and looks more often while somebody signs in. */
export function useConnections(token: string | null) {
  const [view, setView] = useState<ConnectionsView | null>(null);
  const refresh = useCallback(async () => {
    try {
      setView(await fetchConnections(token));
    } catch {
      // The next look tries again.
    }
  }, [token]);
  const busy = Object.values(view?.sign_ins ?? {}).some((s) => s.step !== "failed");
  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), busy ? 1_000 : 8_000);
    return () => window.clearInterval(timer);
  }, [refresh, busy]);
  return { view, setView, refresh };
}

function Mark({ id, name, mail }: { id: string; name: string; mail?: boolean }) {
  const Logo = LOGOS[id] ?? (mail ? EnvelopeSimple : undefined);
  return (
    <span aria-hidden className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md border border-border bg-bg-elevated text-sm font-semibold text-fg">
      {Logo ? <Logo size={17} /> : name.slice(0, 1).toUpperCase()}
    </span>
  );
}

/** How far a sign-in is, with what the user can do about it. */
function SignInNote({ step, onOpen, onRetry, onGiveUp }: {
  step: SignInStep;
  onOpen: () => void;
  onRetry: () => void;
  onGiveUp: () => void;
}) {
  const { t } = useI18n();
  if (step.step === "failed") {
    return (
      <div role="alert" className="flex flex-wrap items-center gap-1.5 text-[11px]">
        <span className="min-w-0 flex-1 basis-48 leading-snug text-status-danger">{t(PROBLEMS[step.problem])}</span>
        <Button variant="outline" size="sm" type="button" onClick={onRetry}>
          {t("connect.retry")}
        </Button>
        <Button variant="ghost" size="icon" type="button" className="h-7 w-7" aria-label={t("common.close")} onClick={onGiveUp}>
          <X className="h-3.5 w-3.5" />
        </Button>
      </div>
    );
  }
  return (
    <div role="status" className="flex flex-wrap items-center gap-1.5 text-[11px]">
      <span className="flex min-w-0 flex-1 basis-40 items-center gap-1.5 text-fg-muted">
        <SpinnerGap className="h-3.5 w-3.5 shrink-0 animate-spin" />
        {t(step.step === "waiting" ? "connect.waiting" : "connect.asking")}
      </span>
      {step.step === "waiting" && (
        <>
          <Button variant="outline" size="sm" type="button" onClick={onOpen}>
            {t("connect.openAgain")}
          </Button>
          <Button
            variant="ghost"
            size="icon"
            type="button"
            className="h-7 w-7"
            title={t("connect.copyPage")}
            aria-label={t("connect.copyPage")}
            onClick={() => void copyText(step.page).then((ok) => ok && toast.success(t("connect.copied")))}
          >
            <Copy className="h-3.5 w-3.5" />
          </Button>
        </>
      )}
      <Button variant="ghost" size="sm" type="button" onClick={onGiveUp}>
        {t("common.cancel")}
      </Button>
    </div>
  );
}

function ConnectedCard({ connection, mark, bots, step, disabled, onChange, onAgain, onRemove, note }: {
  connection: Connection;
  /** The service in the list, if it is there. */
  mark: string;
  bots: BotProfile[];
  step: SignInStep | undefined;
  disabled: boolean;
  onChange: (change: { enabled?: boolean; bots?: string[] }) => void;
  onAgain: () => void;
  onRemove: () => void;
  note: React.ReactNode;
}) {
  const { t } = useI18n();
  const [more, setMore] = useState(false);
  const { name } = connection;
  const who = connection.bots.length === 0 ? t("plugins.allBots") : t("connect.someBots", { count: connection.bots.length });
  return (
    <Card data-testid={`connector-${connection.id}`} className="p-0">
      <Collapsible open={more} onOpenChange={setMore}>
        <div className="flex items-center gap-3 px-3.5 py-3">
          <Mark id={mark} name={name} mail={connection.access === "mail"} />
          <div className="min-w-0 flex-1">
            <p className="truncate text-xs font-semibold text-fg">{name}</p>
            <CollapsibleTrigger asChild>
              <Button variant="ghost" size="sm" type="button" className="-ml-1.5 h-6 gap-1 px-1.5 text-[11px] font-normal text-fg-subtle">
                {connection.sign_in_again ? (
                  <span className="text-status-warn">{t("connect.over")}</span>
                ) : (
                  `${connection.access === "mail" ? t("connect.mailKind") : t("connect.tools", { count: connection.tools })} · ${who}`
                )}
                <CaretDown className={cn("h-3 w-3 transition-transform duration-150", !more && "-rotate-90")} />
              </Button>
            </CollapsibleTrigger>
          </div>
          {connection.sign_in_again && !step && (
            <Button variant="default" size="sm" type="button" disabled={disabled} onClick={onAgain}>
              {t("connect.signInAgain")}
            </Button>
          )}
          <Switch
            checked={connection.enabled}
            disabled={disabled}
            aria-label={t("plugins.enable", { name })}
            onCheckedChange={(enabled) => onChange({ enabled })}
          />
        </div>
        {step && <div className="border-t border-border/60 px-3.5 py-2.5">{note}</div>}
        <CollapsibleContent>
          <div className="flex flex-col gap-3 border-t border-border/60 px-3.5 py-3 text-[11px]">
            <div className="flex flex-col gap-1.5">
              <h4 className="font-medium text-fg">{t("plugins.whoHasIt")}</h4>
              <div className="flex flex-wrap items-center gap-1.5">
                <Button
                  variant={connection.bots.length === 0 ? "secondary" : "ghost"}
                  size="sm"
                  type="button"
                  disabled={disabled}
                  aria-pressed={connection.bots.length === 0}
                  onClick={() => onChange({ bots: [] })}
                >
                  {t("plugins.allBots")}
                </Button>
                <ToggleGroup
                  type="multiple"
                  value={connection.bots}
                  disabled={disabled}
                  onValueChange={(chosen) => onChange({ bots: chosen })}
                  aria-label={t("plugins.whoHasIt")}
                  className="flex-wrap border-0 bg-transparent p-0"
                >
                  {bots.map((bot) => (
                    <ToggleGroupItem key={bot.id} value={bot.id} className="px-2 text-[11px]">
                      {bot.name}
                    </ToggleGroupItem>
                  ))}
                </ToggleGroup>
              </div>
            </div>
            <div className="flex items-center justify-between gap-3">
              <p className="min-w-0 flex-1 truncate font-mono text-[10px] text-fg-subtle" title={connection.url}>
                {connection.access !== "mail" && connection.url}
              </p>
              {(connection.access === "mail" || connection.access === "key") && (
                <Button variant="ghost" size="sm" type="button" disabled={disabled} onClick={onAgain} className="shrink-0">
                  {t(connection.access === "mail" ? "connect.newCode" : "connect.newKey")}
                </Button>
              )}
              <Button variant="ghost" size="sm" type="button" disabled={disabled} onClick={onRemove} className="shrink-0 text-status-danger">
                <Trash className="h-3.5 w-3.5" />
                {t("connect.remove")}
              </Button>
            </div>
          </div>
        </CollapsibleContent>
      </Collapsible>
    </Card>
  );
}

/** For a service that wants a key, and for one that is not in the list. */
function KeyDialog({ service, onClose, onConnect }: {
  service: Service | "other" | null;
  onClose: () => void;
  onConnect: (service: { name: string; url: string; key?: string }) => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [key, setKey] = useState("");
  useEffect(() => {
    setName("");
    setUrl("");
    setKey("");
  }, [service]);
  const known = service === "other" ? null : service;
  const typed = url.trim();
  const ready = known ? key.trim() !== "" : name.trim() !== "" && /^\S+[.:]\S+$/.test(typed);
  const connect = () => {
    if (!ready) return;
    onConnect({
      name: known?.name ?? name.trim(),
      url: known?.url ?? typed,
      ...(key.trim() && { key: key.trim() }),
    });
    onClose();
  };
  return (
    <Dialog open={service !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        className="max-w-md"
        onKeyDown={(e) => {
          if (e.key === "Enter" && !isImeKey(e) && e.target instanceof HTMLInputElement) connect();
        }}
      >
        <DialogHeader>
          <DialogTitle>{known ? t("connect.keyTitle", { name: known.name }) : t("connect.otherTitle")}</DialogTitle>
          <DialogDescription>{t(known ? "connect.githubKey" : "connect.otherHint")}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-5 py-4">
          {!known && (
            <>
              <Label className="flex flex-col gap-1.5 text-xs">
                {t("connect.name")}
                <Input value={name} maxLength={60} onChange={(e) => setName(e.target.value)} />
              </Label>
              <Label className="flex flex-col gap-1.5 text-xs">
                {t("connect.url")}
                <Input value={url} placeholder="mcp.example.com/mcp" className="font-mono" onChange={(e) => setUrl(e.target.value)} />
              </Label>
            </>
          )}
          <Label className="flex flex-col gap-1.5 text-xs">
            {t(known ? "connect.key" : "connect.keyIfAny")}
            <Input type="password" autoComplete="off" value={key} className="font-mono" onChange={(e) => setKey(e.target.value)} />
          </Label>
        </div>
        <DialogFooter>
          <Button variant="ghost" type="button" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button variant="default" type="button" disabled={!ready} onClick={connect}>
            {t("connect.connect")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Asks for the address of a mailbox and the code that it gives out for programs. */
function MailboxDialog({ ask, onClose, onConnect }: {
  ask: { service: Service; address: string } | null;
  onClose: () => void;
  onConnect: (mailbox: { address: string; secret: string; imap: string; smtp: string }) => void;
}) {
  const { t } = useI18n();
  const [address, setAddress] = useState("");
  const [secret, setSecret] = useState("");
  const [imap, setImap] = useState("");
  const [smtp, setSmtp] = useState("");
  useEffect(() => {
    setAddress(ask?.address ?? "");
    setSecret("");
    setImap("");
    setSmtp("");
  }, [ask]);
  const service = ask?.service;
  const other = service?.id === "mailbox";
  const never = takesNoCode(address);
  const ready = /^\S+@\S+\.\S+$/.test(address.trim()) && secret.trim() !== "" && !never;
  const connect = () => {
    if (!ready) return;
    onConnect({ address: address.trim(), secret, imap: imap.trim(), smtp: smtp.trim() });
    onClose();
  };
  return (
    <Dialog open={ask !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        className="max-w-md"
        onKeyDown={(e) => {
          if (e.key === "Enter" && !isImeKey(e) && e.target instanceof HTMLInputElement) connect();
        }}
      >
        <DialogHeader>
          <DialogTitle>{service && (other ? t("connect.mailTitle") : t("connect.keyTitle", { name: NAMES[service.id] ? t(NAMES[service.id]) : service.name }))}</DialogTitle>
          <DialogDescription>{service && CODES[service.id] && t(CODES[service.id])}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3 px-5 py-4">
          <Label className="flex flex-col gap-1.5 text-xs">
            {t("connect.address")}
            <Input type="email" autoComplete="off" value={address} placeholder={service?.mail?.domains[0] && `name@${service.mail.domains[0]}`} onChange={(e) => setAddress(e.target.value)} />
          </Label>
          <Label className="flex flex-col gap-1.5 text-xs">
            {t(other ? "connect.anyCode" : service?.id === "gmail" || service?.id === "icloud" ? "connect.appPassword" : "connect.code")}
            <Input type="password" autoComplete="off" value={secret} className="font-mono" onChange={(e) => setSecret(e.target.value)} />
          </Label>
          {other && (
            <div className="grid grid-cols-2 gap-3">
              <Label className="flex flex-col gap-1.5 text-xs">
                {t("connect.imap")}
                <Input value={imap} placeholder={t("connect.auto")} className="font-mono" onChange={(e) => setImap(e.target.value)} />
              </Label>
              <Label className="flex flex-col gap-1.5 text-xs">
                {t("connect.smtp")}
                <Input value={smtp} placeholder={t("connect.auto")} className="font-mono" onChange={(e) => setSmtp(e.target.value)} />
              </Label>
            </div>
          )}
          {never && <p role="alert" className="text-[11px] leading-snug text-status-warn">{t("connect.noOutlook")}</p>}
          <p className="text-[11px] leading-snug text-fg-subtle">{t("connect.mailRule")}</p>
        </div>
        <DialogFooter>
          <Button variant="ghost" type="button" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button variant="default" type="button" disabled={!ready} onClick={connect}>
            {t("connect.connect")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Services that the user signs in to once, for the Bots. */
export function ConnectorsPane({ token, bots, disabled }: { token: string | null; bots: BotProfile[]; disabled: boolean }) {
  const { t } = useI18n();
  const { view, setView, refresh } = useConnections(token);
  const [filter, setFilter] = useState("");
  const [asks, setAsks] = useState<Service | "other" | null>(null);
  const [removing, setRemoving] = useState<Connection | null>(null);

  const act = async (work: () => Promise<ConnectionsView>) => {
    try {
      setView(await work());
    } catch (err) {
      toast.error(t("connect.failed"), { description: words(err) });
      void refresh();
    }
  };
  const connect = ({ name, url, key }: { name: string; url: string; key?: string }) =>
    act(() => startConnection(token, { name, url, key }));
  const [mailbox, setMailbox] = useState<{ service: Service; address: string } | null>(null);
  const begin = (service: Service) => (service.mail ? setMailbox({ service, address: "" }) : service.key ? setAsks(service) : void connect({ name: service.name, url: service.url }));

  if (!view) return <Skeleton className="h-40 w-full" />;
  const note = (id: string, retry: () => void) => {
    const step = view.sign_ins[id];
    return (
      step && (
        <SignInNote
          step={step}
          onOpen={() => void act(() => reopenSignIn(token, id))}
          onRetry={retry}
          onGiveUp={() => void act(() => giveUpSignIn(token, id))}
        />
      )
    );
  };
  const all = view.services;
  /** A mailbox belongs to the service of its domain, or to the last one, which takes any. */
  const mailOf = (url: string) => {
    const address = url.replace(/^mailto:/, "");
    const mails = all.filter((s) => s.mail);
    const service = mails.find((s) => s.mail?.domains.includes(address.split("@")[1]?.toLowerCase() ?? "")) ?? mails.at(-1);
    return service && { service, address };
  };
  const isMail = (url: string) => url.startsWith("mailto:");
  const listed = (url: string) => all.find((s) => sameService(s.url, url));
  const connected = (url: string) => view.connections.find((c) => sameService(c.url, url));
  const signInOf = (service: Service) =>
    Object.keys(view.sign_ins).find((id) => sameService(view.sign_ins[id].url, service.url));
  // Sign-ins that belong to no card below.
  const loose = Object.keys(view.sign_ins).filter(
    (id) => !view.connections.some((c) => c.id === id) && !all.some((s) => signInOf(s) === id),
  );
  const sought = filter.trim().toLowerCase();
  const about = (s: Service) => (ABOUT[s.id] ? t(ABOUT[s.id]) : "");
  const nameOf = (s: Service) => (NAMES[s.id] ? t(NAMES[s.id]) : s.name);
  const groups = GROUPS.map((g) => ({
    ...g,
    services: all.filter(
      (s) => s.group === g.id && !connected(s.url) && (!sought || `${nameOf(s)} ${s.name} ${about(s)}`.toLowerCase().includes(sought)),
    ),
  })).filter((g) => g.services.length > 0);

  return (
    <div data-testid="connectors" className="flex flex-col gap-5">
      <p className="max-w-xl text-xs leading-relaxed text-fg-muted">{t("connect.hint")}</p>
      {(view.connections.length > 0 || loose.length > 0) && (
        <section className="flex flex-col gap-2">
          <h3 className="text-xs font-medium text-fg">{t("connect.mine")}</h3>
          {view.connections.map((c) => {
            const again = () => {
              if (c.access === "mail") {
                setMailbox(mailOf(c.url) ?? null);
                return;
              }
              const service = listed(c.url);
              if (service?.key) setAsks(service);
              else void connect({ name: c.name, url: c.url });
            };
            return (
              <ConnectedCard
                key={c.id}
                connection={c}
                mark={listed(c.url)?.id ?? c.id}
                bots={bots}
                step={view.sign_ins[c.id]}
                disabled={disabled}
                note={note(c.id, again)}
                onChange={(change) => void act(() => changeConnection(token, c.id, change))}
                onAgain={again}
                onRemove={() => setRemoving(c)}
              />
            );
          })}
          {loose.map((id) => (
            <Card key={id} className="flex flex-col gap-2 px-3.5 py-3">
              <p className="text-xs font-semibold text-fg">{view.sign_ins[id].name}</p>
              {note(id, () => {
                const { url } = view.sign_ins[id];
                if (isMail(url)) setMailbox(mailOf(url) ?? null);
                else void connect(view.sign_ins[id]);
              })}
            </Card>
          ))}
        </section>
      )}
      <section className="flex flex-col gap-3">
        <div className="flex items-center gap-2">
          <div className="relative min-w-0 flex-1">
            <MagnifyingGlass className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-fg-subtle" />
            <Input value={filter} placeholder={t("connect.search")} aria-label={t("connect.search")} className="pl-8" onChange={(e) => setFilter(e.target.value)} />
          </div>
          <Button variant="outline" size="sm" type="button" disabled={disabled} onClick={() => setAsks("other")}>
            <Plus className="h-3.5 w-3.5" />
            {t("connect.other")}
          </Button>
        </div>
        {groups.length === 0 && <p className="py-4 text-center text-xs text-fg-subtle">{t("connect.noMatch")}</p>}
        {groups.map((group) => (
          <div key={group.title} className="flex flex-col gap-1.5">
            <h4 className="text-[11px] text-fg-subtle">{t(group.title)}</h4>
            <div className="grid gap-2 sm:grid-cols-2">
              {group.services.map((service) => {
                const running = signInOf(service);
                return (
                  <Card key={service.id} data-testid={`service-${service.id}`} className="flex flex-col gap-2 px-3 py-2.5">
                    <div className="flex items-center gap-2.5">
                      <Mark id={service.id} name={nameOf(service)} mail={!!service.mail} />
                      <div className="min-w-0 flex-1">
                        <p className="truncate text-xs font-semibold text-fg">{nameOf(service)}</p>
                        <p className="text-[11px] leading-snug text-fg-muted">{about(service)}</p>
                      </div>
                      {!running && (
                        <Button variant="outline" size="sm" type="button" disabled={disabled} aria-label={t("connect.connectTo", { name: nameOf(service) })} onClick={() => begin(service)}>
                          {t("connect.connect")}
                        </Button>
                      )}
                    </div>
                    {running && note(running, () => begin(service))}
                  </Card>
                );
              })}
            </div>
          </div>
        ))}
      </section>
      <KeyDialog service={asks} onClose={() => setAsks(null)} onConnect={(s) => void connect(s)} />
      <MailboxDialog ask={mailbox} onClose={() => setMailbox(null)} onConnect={(m) => void act(() => startMailbox(token, m))} />
      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("connect.removeTitle", { name: removing?.name ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("connect.removeHint")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => removing && void act(() => removeConnection(token, removing.id))}>{t("connect.remove")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
