import { useCallback, useEffect, useRef, useState } from "react";
import { CheckCircle, GearSix, SpinnerGap, WechatLogo } from "@phosphor-icons/react";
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
import { cn } from "@/lib/utils";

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

/** The mark of Feishu comes from ByteDance's IconPark (Apache 2.0). */
function MessengerLogo({ kind }: { kind: MessengerKind }) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        "inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-white",
        kind === "feishu" ? "bg-[#3370ff]" : "bg-[#07c160]",
      )}
    >
      {kind === "weixin" ? (
        <WechatLogo weight="fill" className="h-[18px] w-[18px]" />
      ) : (
        <svg viewBox="0 0 48 48" fill="none" className="h-4 w-4">
          <g stroke="currentColor" strokeWidth="4" strokeLinecap="round" strokeLinejoin="round">
            <path d="M17 29C21 29 25 26.9339 28 23.4065C36 14 41.4242 16.8166 44 17.9998C38.5 20.9998 40.5 29.6233 33 35.9998C28.382 39.9259 23.4945 41.014 19 41C12.5231 40.9799 6.86226 37.7637 4 35.4063V16.9998" />
            <path d="M33.5947 17C32.84 14.7027 30.8551 9.94054 27.5947 7H11.5947C15.2174 10.6757 23.0002 16 27.0002 24" />
          </g>
          <path
            fill="currentColor"
            d="M5.64808 15.8669C5.02231 14.9567 3.77715 14.7261 2.86694 15.3519C1.95673 15.9777 1.72615 17.2228 2.35192 18.1331L5.64808 15.8669ZM36.0021 35.7309C36.958 35.1774 37.2843 33.9539 36.7309 32.9979C36.1774 32.042 34.9539 31.7157 33.9979 32.2691L36.0021 35.7309ZM2.35192 18.1331C5.2435 22.339 10.7992 28.144 16.8865 32.2239C19.9345 34.2667 23.217 35.946 26.449 36.7324C29.6946 37.522 33.0451 37.4428 36.0021 35.7309L33.9979 32.2691C32.2049 33.3072 29.9929 33.478 27.3947 32.8458C24.783 32.2103 21.9405 30.7958 19.1135 28.9011C13.4508 25.106 8.2565 19.661 5.64808 15.8669L2.35192 18.1331Z"
          />
        </svg>
      )}
    </span>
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
              onKeyDown={(e) => e.key === "Enter" && submit()}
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
