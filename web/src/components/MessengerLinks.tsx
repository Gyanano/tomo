import { useCallback, useEffect, useRef, useState } from "react";
import {
  CheckCircle,
  DeviceMobile,
  SpinnerGap,
} from "@phosphor-icons/react";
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
  if (!links) return null;
  const mine = (kind: MessengerKind) =>
    links.find((l) => l.bot_id === bot.id && l.kind === kind) ?? null;
  return (
    <div
      data-testid={`messengers-${bot.id}`}
      className="flex flex-wrap items-center gap-2 text-[11px] text-fg-muted"
    >
      <DeviceMobile className="h-3.5 w-3.5 shrink-0" />
      <span>{t("messenger.row")}</span>
      {KINDS.map((kind) => {
        const link = mine(kind);
        return (
          <Button
            key={kind}
            type="button"
            variant="outline"
            size="sm"
            disabled={!token}
            data-testid={`messenger-${kind}-${bot.id}`}
            onClick={() => setOpen(kind)}
            className="h-7 gap-1.5 text-[11px]"
          >
            {t(MESSENGER_NAMES[kind])}
            {link ? (
              <Badge variant={stateVariant(link)}>{t(STATES[link.state])}</Badge>
            ) : (
              <span className="text-fg-subtle">{t("messenger.connect")}</span>
            )}
          </Button>
        );
      })}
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
    </div>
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
            onClose={onClose}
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
  onClose,
}: {
  link: MessengerLink;
  name: string;
  token: string | null;
  onChanged: () => Promise<void>;
  onScan: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [asking, setAsking] = useState(false);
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
        <Button type="button" variant="danger" onClick={() => setAsking(true)}>
          {t("messenger.disconnect")}
        </Button>
        <Button type="button" variant="outline" onClick={onScan}>
          {t("messenger.rescan")}
        </Button>
      </DialogFooter>
      <AlertDialog open={asking} onOpenChange={setAsking}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("messenger.disconnectTitle", { app: name })}</AlertDialogTitle>
            <AlertDialogDescription>
              {t(link.kind === "feishu" ? "messenger.disconnectFeishu" : "messenger.disconnectWeixin")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                void change(removeMessengerLink(token, link));
                onClose();
              }}
            >
              {t("messenger.disconnect")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
