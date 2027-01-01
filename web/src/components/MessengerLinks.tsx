import { useCallback, useEffect, useRef, useState } from "react";
import { CheckCircle, GearSix, SpinnerGap } from "@phosphor-icons/react";
import { toast } from "sonner";
import type {
  MessengerKind,
  MessengerLink,
  MessengerLogin,
  MessengerLoginStep,
} from "@/lib/types";
import {
  cancelMessengerLogin,
  fetchMessengerLinks,
  fetchMessengerLogin,
  removeMessengerLink,
  sendMessengerCode,
  setMessengerReports,
  startMessengerLogin,
} from "@/lib/api";
import { useI18n, type TranslationKey } from "@/lib/i18n";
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
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Skeleton } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { Tip } from "@/components/ui/tooltip";
import { cn, isImeKey } from "@/lib/utils";

const KINDS: MessengerKind[] = ["feishu", "weixin"];
const LINKS_EVERY_MS = 3000;
const LOGIN_EVERY_MS = 1500;

export const MESSENGER_NAMES: Record<MessengerKind, TranslationKey> = {
  feishu: "messenger.feishu",
  weixin: "messenger.weixin",
};

const STATES: Record<MessengerLink["state"], TranslationKey> = {
  connecting: "messenger.connecting",
  online: "messenger.online",
  offline: "messenger.offline",
  login_expired: "messenger.loginExpired",
  not_enabled: "messenger.notEnabled",
};

const FAILURES: Partial<Record<MessengerLoginStep, TranslationKey>> = {
  expired: "messenger.stepExpired",
  denied: "messenger.stepDenied",
  already_linked: "messenger.stepAlreadyLinked",
  lark_account: "messenger.stepLark",
  failed: "messenger.stepFailed",
};

function stateVariant(link: MessengerLink): "ok" | "warn" | "neutral" {
  if (link.state === "online") return link.problem ? "warn" : "ok";
  return link.state === "connecting" ? "neutral" : "warn";
}

/** Links of all Bots, kept current while `active`. */
export function useMessengerLinks(token: string | null, active: boolean) {
  const [links, setLinks] = useState<MessengerLink[] | null>(null);
  const refresh = useCallback(async () => {
    try {
      setLinks((await fetchMessengerLinks(token)).links);
    } catch {
      // The next look tries again.
    }
  }, [token]);
  useEffect(() => {
    if (!active || !token) return;
    void refresh();
    const timer = window.setInterval(() => void refresh(), LINKS_EVERY_MS);
    return () => window.clearInterval(timer);
  }, [active, token, refresh]);
  return { links, refresh };
}

/** Lets the user go on with the main chat of a Bot in Feishu or WeChat. */
export function MessengerRow({
  bot,
  links,
  token,
  onChanged,
}: {
  bot: { id: string; name: string };
  links: MessengerLink[] | null;
  token: string | null;
  onChanged: () => Promise<void>;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState<MessengerKind | null>(null);
  const [leaving, setLeaving] = useState<MessengerKind | null>(null);
  if (!links) return null;
  const mine = (kind: MessengerKind) =>
    links.find((l) => l.bot_id === bot.id && l.kind === kind) ?? null;
  const asking = leaving ? mine(leaving) : null;
  return (
    <section
      data-testid={`messengers-${bot.id}`}
      aria-label={t("messenger.row")}
      className="flex flex-col gap-1.5"
    >
      <h4 className="text-xs font-normal text-fg-muted">{t("messenger.row")}</h4>
      <ul className="flex flex-col divide-y divide-border/60 rounded-lg border border-border bg-bg-base/40">
        {KINDS.map((kind) => {
          const link = mine(kind);
          const name = t(MESSENGER_NAMES[kind]);
          return (
            <li
              key={kind}
              data-testid={`messenger-${kind}-${bot.id}`}
              className="flex min-h-11 items-center gap-2.5 px-2.5 py-1.5"
            >
              <MessengerLogo kind={kind} />
              <span className="text-xs font-medium text-fg">{name}</span>
              {link && <LinkState link={link} />}
              <div className="ml-auto flex shrink-0 items-center gap-1">
                {link?.state === "login_expired" && (
                  <Button
                    type="button"
                    size="sm"
                    disabled={!token}
                    onClick={() => setOpen(kind)}
                    className="h-7 text-[11px]"
                  >
                    {t("messenger.again")}
                  </Button>
                )}
                {link && link.state !== "login_expired" && (
                  <Tip label={t("messenger.settings", { app: name })}>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      disabled={!token}
                      aria-label={t("messenger.settings", { app: name })}
                      onClick={() => setOpen(kind)}
                      className="text-fg-subtle hover:text-fg"
                    >
                      <GearSix className="h-3.5 w-3.5" />
                    </Button>
                  </Tip>
                )}
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={!token}
                  onClick={() => (link ? setLeaving(kind) : setOpen(kind))}
                  className="h-7 min-w-14 text-[11px]"
                >
                  {t(link ? "messenger.leave" : "messenger.connect")}
                </Button>
              </div>
            </li>
          );
        })}
      </ul>
      {open && (
        <MessengerDialog
          key={open}
          kind={open}
          bot={bot}
          link={mine(open)}
          token={token}
          onChanged={onChanged}
          onClose={() => setOpen(null)}
        />
      )}
      {asking && (
        <DisconnectDialog
          link={asking}
          token={token}
          onChanged={onChanged}
          onClose={() => setLeaving(null)}
        />
      )}
    </section>
  );
}

/** The marks of the apps in their own colors, on no background. */
function MessengerLogo({ kind }: { kind: MessengerKind }) {
  if (kind === "weixin") {
    return (
      <svg aria-hidden="true" viewBox="0 0 24 24" className="h-6 w-6 shrink-0">
        <path
          fill="#07c160"
          d="M8.691 2.188C3.891 2.188 0 5.476 0 9.53c0 2.212 1.17 4.203 3.002 5.55a.59.59 0 0 1 .213.665l-.39 1.48c-.019.07-.048.141-.048.213 0 .163.13.295.29.295a.326.326 0 0 0 .167-.054l1.903-1.114a.864.864 0 0 1 .717-.098 10.16 10.16 0 0 0 2.837.403c.276 0 .543-.027.811-.05-.857-2.578.157-4.972 1.932-6.446 1.703-1.415 3.882-1.98 5.853-1.838-.576-3.583-4.196-6.348-8.596-6.348zM5.785 5.991c.642 0 1.162.529 1.162 1.18a1.17 1.17 0 0 1-1.162 1.178A1.17 1.17 0 0 1 4.623 7.17c0-.651.52-1.18 1.162-1.18zm5.813 0c.642 0 1.162.529 1.162 1.18a1.17 1.17 0 0 1-1.162 1.178 1.17 1.17 0 0 1-1.162-1.178c0-.651.52-1.18 1.162-1.18zm5.34 2.867c-1.797-.052-3.746.512-5.28 1.786-1.72 1.428-2.687 3.72-1.78 6.22.942 2.453 3.666 4.229 6.884 4.229.826 0 1.622-.12 2.361-.336a.722.722 0 0 1 .598.082l1.584.926a.272.272 0 0 0 .14.047c.134 0 .24-.111.24-.247 0-.06-.023-.12-.038-.177l-.327-1.233a.582.582 0 0 1-.023-.156.49.49 0 0 1 .201-.398C23.024 18.48 24 16.82 24 14.98c0-3.21-2.931-5.837-6.656-6.088V8.89c-.135-.01-.27-.027-.407-.03zm-2.53 3.274c.535 0 .969.44.969.982a.976.976 0 0 1-.969.983.976.976 0 0 1-.969-.983c0-.542.434-.982.97-.982zm4.844 0c.535 0 .969.44.969.982a.976.976 0 0 1-.969.983.976.976 0 0 1-.969-.983c0-.542.434-.982.969-.982z"
        />
      </svg>
    );
  }
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" className="h-6 w-6 shrink-0">
      <path
        fill="#00d6b9"
        d="m12.924 12.803.056-.054c.038-.034.076-.072.11-.11l.077-.076.23-.227 1.334-1.319.335-.331c.063-.063.13-.123.195-.183a7.777 7.777 0 0 1 1.823-1.24 7.607 7.607 0 0 1 1.014-.4 13.177 13.177 0 0 0-2.5-5.013 1.203 1.203 0 0 0-.94-.448h-9.65c-.173 0-.246.224-.107.325a28.23 28.23 0 0 1 8 9.098c.007-.006.016-.013.023-.022Z"
      />
      <path
        fill="#3370ff"
        d="M9.097 21.299a13.258 13.258 0 0 0 11.82-7.247 5.576 5.576 0 0 1-.731 1.076 5.315 5.315 0 0 1-.745.7 5.117 5.117 0 0 1-.615.404 4.626 4.626 0 0 1-.726.331 5.312 5.312 0 0 1-1.883.312 5.892 5.892 0 0 1-.524-.031 6.509 6.509 0 0 1-.729-.126c-.06-.016-.12-.029-.18-.044-.166-.044-.33-.092-.494-.14-.082-.024-.164-.046-.246-.072-.123-.038-.247-.072-.366-.11l-.3-.095-.284-.094-.192-.067c-.08-.025-.155-.053-.234-.082a3.49 3.49 0 0 1-.167-.06c-.11-.04-.221-.079-.328-.12-.063-.025-.126-.047-.19-.072l-.252-.098c-.088-.035-.18-.07-.268-.107l-.174-.07c-.072-.028-.141-.06-.214-.088l-.164-.07c-.057-.024-.114-.05-.17-.075l-.149-.066-.135-.06-.14-.063a90.183 90.183 0 0 1-.141-.066 4.808 4.808 0 0 0-.18-.083c-.063-.028-.123-.06-.186-.088a5.697 5.697 0 0 1-.199-.098 27.762 27.762 0 0 1-8.067-5.969.18.18 0 0 0-.312.123l.006 9.21c0 .4.199.779.533 1a13.177 13.177 0 0 0 7.326 2.205Z"
      />
      <path
        fill="#133c9a"
        d="M23.732 9.295a7.55 7.55 0 0 0-3.35-.776 7.521 7.521 0 0 0-2.284.35c-.054.016-.107.035-.158.05a8.297 8.297 0 0 0-.855.35 7.14 7.14 0 0 0-.552.297 6.716 6.716 0 0 0-.533.347c-.123.089-.243.18-.363.275-.13.104-.252.211-.375.321-.067.06-.13.123-.196.184l-.334.328-1.338 1.321-.23.228-.076.075c-.038.038-.076.073-.11.11l-.057.054a1.914 1.914 0 0 1-.085.08c-.032.028-.063.06-.095.088a13.286 13.286 0 0 1-2.748 1.946c.06.028.12.057.18.082l.14.066c.044.022.091.041.139.063l.135.06.149.067.17.075.164.07c.073.031.142.06.215.088.056.025.116.047.173.07.088.034.177.072.268.107.085.031.168.066.253.098l.189.072c.11.041.218.082.328.12.057.019.11.041.167.06.08.028.155.053.234.082l.192.066.284.095.3.095c.123.037.243.075.366.11l.246.072c.164.048.331.095.495.14.06.015.12.03.18.043.114.029.227.05.34.07.13.022.26.04.389.057a5.815 5.815 0 0 0 .994.019 5.172 5.172 0 0 0 1.413-.3 5.405 5.405 0 0 0 .726-.334c.06-.035.122-.07.182-.108a7.96 7.96 0 0 0 .432-.297 5.362 5.362 0 0 0 .577-.517 5.285 5.285 0 0 0 .37-.429 5.797 5.797 0 0 0 .527-.827l.13-.258 1.166-2.325-.003.006a7.391 7.391 0 0 1 1.527-2.186Z"
      />
    </svg>
  );
}

const DOTS = { ok: "bg-status-ok", warn: "bg-status-warn", neutral: "bg-fg-subtle" };

function LinkState({ link }: { link: MessengerLink }) {
  const { t } = useI18n();
  const variant = stateVariant(link);
  return (
    <span className="flex min-w-0 items-center gap-1.5 text-[11px] text-fg-muted" role="status">
      <span className={cn("h-1.5 w-1.5 shrink-0 rounded-full", DOTS[variant])} />
      <span className="truncate">{t(STATES[link.state])}</span>
    </span>
  );
}

/** Asks before a link is removed, because the phone has to scan again afterwards. */
function DisconnectDialog({
  link,
  token,
  onChanged,
  onClose,
}: {
  link: MessengerLink;
  token: string | null;
  onChanged: () => Promise<void>;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const disconnect = async () => {
    try {
      await removeMessengerLink(token, link);
      await onChanged();
    } catch {
      toast.error(t("messenger.changeFailed"));
    }
  };
  return (
    <AlertDialog open onOpenChange={(next) => !next && onClose()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {t("messenger.disconnectTitle", { app: t(MESSENGER_NAMES[link.kind]) })}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {t(link.kind === "feishu" ? "messenger.disconnectFeishu" : "messenger.disconnectWeixin")}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction onClick={() => void disconnect()}>
            {t("messenger.disconnect")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

function MessengerDialog({
  kind,
  bot,
  link,
  token,
  onChanged,
  onClose,
}: {
  kind: MessengerKind;
  bot: { id: string; name: string };
  link: MessengerLink | null;
  token: string | null;
  onChanged: () => Promise<void>;
  onClose: () => void;
}) {
  const { t } = useI18n();
  // A link that needs a new scan opens on its state first, so the user reads why.
  const [scanning, setScanning] = useState(!link);
  const name = t(MESSENGER_NAMES[kind]);
  return (
    <Dialog open onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="max-w-sm" data-testid={`messenger-dialog-${kind}`}>
        <DialogHeader>
          <DialogTitle>{t("messenger.title", { bot: bot.name, app: name })}</DialogTitle>
          <DialogDescription>{t("messenger.intro", { app: name })}</DialogDescription>
        </DialogHeader>
        {scanning ? (
          <LoginPane
            kind={kind}
            botId={bot.id}
            token={token}
            onConnected={onChanged}
            onClose={onClose}
          />
        ) : link ? (
          <LinkPane
            link={link}
            name={name}
            token={token}
            onChanged={onChanged}
            onScan={() => setScanning(true)}
          />
        ) : null}
      </DialogContent>
    </Dialog>
  );
}

function LoginPane({
  kind,
  botId,
  token,
  onConnected,
  onClose,
}: {
  kind: MessengerKind;
  botId: string;
  token: string | null;
  onConnected: () => Promise<void>;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [login, setLogin] = useState<MessengerLogin | null>(null);
  const [unreachable, setUnreachable] = useState(false);
  const [code, setCode] = useState("");
  const [round, setRound] = useState(0);
  const connected = useRef(onConnected);
  connected.current = onConnected;

  useEffect(() => {
    let over = false;
    let timer = 0;
    setLogin(null);
    setUnreachable(false);
    const look = async () => {
      try {
        const next = await fetchMessengerLogin(token, kind, botId);
        if (over) return;
        setLogin(next);
        if (next.step === "connected") void connected.current();
        if (next.step === "connected" || FAILURES[next.step]) return;
      } catch {
        // A look that fails says nothing about the login.
      }
      if (!over) timer = window.setTimeout(() => void look(), LOGIN_EVERY_MS);
    };
    startMessengerLogin(token, kind, botId).then(
      (first) => {
        if (over) return;
        setLogin(first);
        timer = window.setTimeout(() => void look(), LOGIN_EVERY_MS);
      },
      () => !over && setUnreachable(true),
    );
    return () => {
      over = true;
      window.clearTimeout(timer);
      void cancelMessengerLogin(token, kind, botId).catch(() => undefined);
    };
  }, [token, kind, botId, round]);

  const failure = unreachable
    ? "messenger.unreachable"
    : login && FAILURES[login.step];
  if (failure) {
    return (
      <>
        <div className="px-4 py-4">
          <Alert variant="warn">
            <AlertDescription>{t(failure)}</AlertDescription>
          </Alert>
        </div>
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t("common.close")}
          </Button>
          <Button type="button" onClick={() => setRound((n) => n + 1)}>
            {t("messenger.again")}
          </Button>
        </DialogFooter>
      </>
    );
  }
  if (login?.step === "connected") {
    return (
      <>
        <div className="flex items-start gap-2 px-4 py-4 text-xs text-fg">
          <CheckCircle className="h-4 w-4 shrink-0 text-status-ok" weight="fill" />
          <span>
            {t(kind === "feishu" ? "messenger.doneFeishu" : "messenger.doneWeixin")}
          </span>
        </div>
        <DialogFooter>
          <Button type="button" onClick={onClose}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </>
    );
  }
  const wantsCode = login?.step === "needs_code" || login?.step === "wrong_code";
  const submit = () => {
    const typed = code.trim();
    if (!typed) return;
    setCode("");
    void sendMessengerCode(token, kind, botId, typed).catch(() =>
      toast.error(t("messenger.codeFailed")),
    );
  };
  return (
    <div className="flex flex-col items-center gap-3 px-4 py-4">
      {login ? (
        // The code is black on white in both themes, so every camera can read it.
        <img
          src={login.qr}
          alt={t("messenger.qrAlt")}
          className="h-64 w-64 rounded-lg bg-white p-2"
        />
      ) : (
        <Skeleton className="h-64 w-64 rounded-lg" />
      )}
      <p className="text-center text-xs text-fg-muted" role="status">
        {login?.step === "scanned" ? (
          <span className="flex items-center justify-center gap-1.5">
            <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
            {t("messenger.stepScanned")}
          </span>
        ) : (
          t(kind === "feishu" ? "messenger.scanFeishu" : "messenger.scanWeixin")
        )}
      </p>
      {wantsCode && (
        <div className="flex w-full flex-col gap-1.5">
          <Label htmlFor="messenger-code">
            {t(login?.step === "wrong_code" ? "messenger.wrongCode" : "messenger.code")}
          </Label>
          <div className="flex gap-2">
            <Input
              id="messenger-code"
              inputMode="numeric"
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))}
              onKeyDown={(e) => e.key === "Enter" && !isImeKey(e) && submit()}
            />
            <Button type="button" disabled={!code} onClick={submit}>
              {t("messenger.sendCode")}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

function LinkPane({
  link,
  name,
  token,
  onChanged,
  onScan,
}: {
  link: MessengerLink;
  name: string;
  token: string | null;
  onChanged: () => Promise<void>;
  onScan: () => void;
}) {
  const { t } = useI18n();
  const change = async (work: Promise<unknown>) => {
    try {
      await work;
      await onChanged();
    } catch {
      toast.error(t("messenger.changeFailed"));
    }
  };
  const note: TranslationKey | null =
    link.state === "login_expired"
      ? "messenger.noteLoginExpired"
      : link.state === "not_enabled"
        ? "messenger.noteNotEnabled"
        : link.state === "offline"
          ? "messenger.noteOffline"
          : link.problem === "needs_message"
            ? "messenger.noteNeedsMessage"
            : link.problem === "refused"
              ? "messenger.noteRefused"
              : null;
  return (
    <>
      <div className="flex flex-col gap-3 px-4 py-4">
        <div className="flex items-center justify-between gap-2 text-xs">
          <span className="text-fg-muted">{t("messenger.state")}</span>
          <Badge variant={stateVariant(link)}>{t(STATES[link.state])}</Badge>
        </div>
        {note && (
          <Alert variant="warn">
            <AlertDescription>{t(note, { app: name })}</AlertDescription>
          </Alert>
        )}
        {link.kind === "feishu" && (
          <p className="text-[11px] leading-relaxed text-fg-muted">{t(link.buttons ? "messenger.groups" : "messenger.noButtons")}</p>
        )}
        {link.unsent > 0 && (
          <p className="text-[11px] text-fg-muted">
            {t("messenger.unsent", { count: link.unsent })}
          </p>
        )}
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0">
            <Label htmlFor="messenger-reports">{t("messenger.allReports")}</Label>
            <p className="mt-0.5 text-[11px] text-fg-muted">
              {t("messenger.allReportsHint", { app: name })}
            </p>
          </div>
          <Switch
            id="messenger-reports"
            checked={link.all_reports}
            onCheckedChange={(on) => void change(setMessengerReports(token, link, on))}
          />
        </div>
      </div>
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onScan}>
          {t("messenger.rescan")}
        </Button>
      </DialogFooter>
    </>
  );
}
