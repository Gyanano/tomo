import { useEffect, useState } from "react";
import {
  AppleLogo,
  Check,
  Copy,
  Desktop,
  DeviceMobile,
  LinuxLogo,
  SpinnerGap,
  WindowsLogo,
} from "@phosphor-icons/react";
import type { DevicesView, PairedDevice } from "@/lib/types";
import { changeDevices, forgetDevice, inviteDevice, joinDevice } from "@/lib/api";
import { refreshDevices, setDevices, useDevices } from "@/lib/devices";
import { formatMoment } from "@/lib/humanize";
import { useI18n, type TranslateFn, type TranslationKey } from "@/lib/i18n";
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
import { Textarea } from "@/components/ui/textarea";
import { toast } from "@/components/ui/sonner";
import { isWindows } from "@/lib/desktop";
import { copyText, isImeKey } from "@/lib/utils";

const LOOK_MS = 2_000;

const PROBLEMS: Record<string, TranslationKey> = {
  code_unreadable: "devices.codeUnreadable",
  code_own: "devices.codeOwn",
  code_invalid: "devices.codeInvalid",
  device_unreachable: "devices.unreachable",
};

function problemOf(t: TranslateFn, err: unknown): string {
  const words = err instanceof Error ? err.message : String(err);
  const key = PROBLEMS[words.trim()];
  return key ? t(key) : words;
}

export function DeviceIcon({ os, className }: { os: string; className?: string }) {
  if (os === "macos") return <AppleLogo weight="fill" className={className} />;
  if (os === "windows") return <WindowsLogo weight="fill" className={className} />;
  if (os === "linux") return <LinuxLogo weight="fill" className={className} />;
  if (os === "android" || os === "ios") return <DeviceMobile className={className} />;
  return <Desktop className={className} />;
}

/** What the user should know about the connection, in a few words. */
export function deviceState(t: TranslateFn, device: PairedDevice): string {
  if (device.kind === "phone") {
    return device.state === "online" ? t("devices.phoneHere") : t("devices.phoneAway", { time: formatMoment(device.since_ms) });
  }
  switch (device.state) {
    case "online":
      if (device.their_route && device.route && device.their_route !== device.route) return t("devices.online");
      return t(
        device.route === "lan"
          ? "devices.onlineLan"
          : device.route === "tailscale"
            ? "devices.onlineTailscale"
            : "devices.online",
      );
    case "offline":
      return t("devices.offlineSince", { time: formatMoment(device.since_ms) });
    case "unpaired":
      return t("devices.unpairedThere");
    default:
      return t("devices.connecting");
  }
}

/** Settings of this device towards the user's other ones: name, pairing, connections. */
export function DevicesPane({ token, disabled }: { token: string | null; disabled: boolean }) {
  const { t } = useI18n();
  const view = useDevices();
  const [name, setName] = useState<string | null>(null);
  const [open, setOpen] = useState<"invite" | "phone" | "join" | null>(null);
  const [leaving, setLeaving] = useState<PairedDevice | null>(null);
  useEffect(() => {
    void refreshDevices(token);
    const timer = window.setInterval(() => void refreshDevices(token), LOOK_MS);
    return () => window.clearInterval(timer);
  }, [token]);

  const change = async (next: { on?: boolean; name?: string }) => {
    try {
      setDevices(await changeDevices(token, next));
    } catch (err) {
      toast.error(t("settings.settingsSaveFailed"), { description: problemOf(t, err) });
    }
  };
  const rename = () => {
    if (name !== null && name.trim() && name.trim() !== view.name) void change({ name });
    setName(null);
  };

  return (
    <div className="flex flex-col gap-4">
      <section className="flex flex-col gap-3 rounded-lg border border-border bg-bg-base/50 p-3.5">
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0">
            <Label htmlFor="devices-on">{t("devices.on")}</Label>
            <p className="mt-0.5 text-[11px] leading-relaxed text-fg-muted">
              {t("devices.onHint")}
              {isWindows && ` ${t("devices.firewallHint")}`}
            </p>
          </div>
          <Switch
            id="devices-on"
            checked={view.on}
            disabled={disabled}
            onCheckedChange={(on) => void change({ on })}
          />
        </div>
        {view.on && (
          <div className="flex items-center justify-between gap-3 border-t border-border/60 pt-3">
            <Label htmlFor="devices-name" className="text-[11px] font-medium text-fg-muted">
              {t("devices.name")}
            </Label>
            <Input
              id="devices-name"
              value={name ?? view.name}
              maxLength={40}
              disabled={disabled}
              onChange={(e) => setName(e.target.value)}
              onBlur={rename}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !isImeKey(e)) e.currentTarget.blur();
              }}
              className="h-8 w-56 text-xs"
            />
          </div>
        )}
      </section>

      <section aria-label={t("devices.paired")} className="flex flex-col gap-2">
        <div className="flex min-h-7 flex-wrap items-center justify-between gap-2">
          <h3 className="text-xs font-semibold text-fg">{t("devices.paired")}</h3>
          <div className="flex gap-1.5">
            <Button variant="outline" size="sm" className="h-7 text-[11px]" disabled={disabled} onClick={() => setOpen("join")}>
              {t("devices.join")}
            </Button>
            <Button variant="outline" size="sm" className="h-7 text-[11px]" disabled={disabled} onClick={() => setOpen("invite")}>
              {t("devices.invite")}
            </Button>
            <Button size="sm" className="h-7 text-[11px]" disabled={disabled} onClick={() => setOpen("phone")}>
              <DeviceMobile className="h-3.5 w-3.5" />
              {t("devices.addPhone")}
            </Button>
          </div>
        </div>
        {view.devices.length === 0 ? (
          <p className="rounded-lg border border-dashed border-border px-3 py-5 text-center text-[11px] leading-relaxed text-fg-muted">
            {t("devices.none")}
          </p>
        ) : (
          <ul className="flex flex-col divide-y divide-border/60 rounded-lg border border-border bg-bg-base/50">
            {view.devices.map((device) => (
              <li key={device.id} data-testid={`device-${device.id}`} className="flex min-h-12 items-center gap-3 px-3 py-2">
                <DeviceIcon os={device.os} className="h-5 w-5 shrink-0 text-fg" />
                <div className="min-w-0 flex-1">
                  <div className="truncate text-xs font-medium text-fg">{device.name}</div>
                  <div className="truncate text-[11px] text-fg-muted">
                    {device.kind === "phone" ? t("devices.phone") : t("devices.bots", { count: device.bots.length })}
                  </div>
                  {device.kind !== "phone" && device.state === "online" && device.route !== device.their_route && (
                    <div className="mt-0.5 text-[11px] leading-relaxed text-fg-muted">
                      {device.route === "tailscale" && device.their_route === "lan" && t("devices.theirWall")}
                      {device.route === "lan" && device.their_route === "tailscale" && t("devices.ownWall")}
                    </div>
                  )}
                </div>
                <Badge variant={device.state === "online" ? "ok" : device.state === "connecting" || device.kind === "phone" ? "neutral" : "warn"}>
                  {deviceState(t, device)}
                </Badge>
                <Button
                  variant="outline"
                  size="sm"
                  className="h-7 text-[11px]"
                  disabled={disabled}
                  onClick={() => setLeaving(device)}
                >
                  {t("devices.unpair")}
                </Button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <InviteDialog open={open === "invite" || open === "phone"} phone={open === "phone"} onClose={() => setOpen(null)} token={token} view={view} />
      <JoinDialog open={open === "join"} onClose={() => setOpen(null)} token={token} />
      <AlertDialog open={leaving !== null} onOpenChange={(next) => !next && setLeaving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("devices.unpairTitle", { name: leaving?.name ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("devices.unpairHint")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                if (!leaving) return;
                forgetDevice(token, leaving.id).then(setDevices, (err) =>
                  toast.error(t("devices.unpairFailed"), { description: problemOf(t, err) }),
                );
              }}
            >
              {t("devices.unpair")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

function InviteDialog({ open, phone, onClose, token, view }: {
  open: boolean;
  phone: boolean;
  onClose: () => void;
  token: string | null;
  view: DevicesView;
}) {
  const { t } = useI18n();
  const [code, setCode] = useState("");
  const [qr, setQr] = useState("");
  const [asText, setAsText] = useState(false);
  const [problem, setProblem] = useState("");
  const [copied, setCopied] = useState(false);
  const [before, setBefore] = useState<number | null>(null);
  useEffect(() => {
    if (!open) return;
    setCode("");
    setQr("");
    setAsText(false);
    setProblem("");
    setCopied(false);
    setBefore(Date.now());
    let gone = false;
    inviteDevice(token, phone).then(
      (made) => {
        if (gone) return;
        setCode(made.code);
        setQr(made.qr ?? "");
      },
      (err) => !gone && setProblem(problemOf(t, err)),
    );
    return () => {
      gone = true;
    };
  }, [open, phone, token, t]);
  const joined = before === null ? undefined : view.devices.find((d) => d.paired_at_ms >= before);
  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t(joined ? "devices.joinedTitle" : phone ? "devices.phoneTitle" : "devices.inviteTitle")}</DialogTitle>
          <DialogDescription>
            {joined ? t("devices.joined", { name: joined.name }) : t(phone ? "devices.phoneHint" : "devices.inviteHint")}
          </DialogDescription>
        </DialogHeader>
        {!joined && (
          <div className="flex flex-col gap-2 px-4 py-3">
            {problem ? (
              <Alert variant="warn">
                <AlertDescription>{problem}</AlertDescription>
              </Alert>
            ) : (
              <>
                {phone && !asText && (
                  <>
                    {qr ? (
                      <img src={qr} alt={t("devices.phoneTitle")} data-testid="device-qr" className="mx-auto h-64 w-64 rounded-lg bg-white" />
                    ) : (
                      <Skeleton className="mx-auto h-64 w-64 rounded-lg" />
                    )}
                    <p className="pt-1 text-[11px] leading-relaxed text-fg-muted">{t("devices.phoneRights")}</p>
                  </>
                )}
                {(!phone || asText) && <Textarea
                  readOnly
                  value={code}
                  aria-label={t("devices.inviteTitle")}
                  data-testid="device-code"
                  placeholder={t("devices.making")}
                  onFocus={(e) => e.currentTarget.select()}
                  className="h-28 resize-none break-all font-mono text-[11px]"
                />}
                <p className="flex items-center gap-1.5 text-[11px] text-fg-muted">
                  <SpinnerGap className="h-3 w-3 animate-spin" />
                  {t("devices.waiting")}
                </p>
              </>
            )}
          </div>
        )}
        <DialogFooter>
          <Button variant="ghost" onClick={onClose}>{t("common.close")}</Button>
          {!joined && !problem && phone && !asText && (
            <Button variant="outline" onClick={() => setAsText(true)}>{t("devices.showCode")}</Button>
          )}
          {!joined && !problem && (!phone || asText) && (
            <Button
              disabled={!code}
              onClick={() => {
                void copyText(code).then((ok) => setCopied(ok));
              }}
            >
              {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
              {t(copied ? "devices.copied" : "devices.copy")}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function JoinDialog({ open, onClose, token }: {
  open: boolean;
  onClose: () => void;
  token: string | null;
}) {
  const { t } = useI18n();
  const [code, setCode] = useState("");
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (open) {
      setCode("");
      setProblem("");
    }
  }, [open]);
  const join = async () => {
    setBusy(true);
    setProblem("");
    try {
      const { devices } = await joinDevice(token, code);
      setDevices(devices);
      onClose();
    } catch (err) {
      setProblem(problemOf(t, err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t("devices.joinTitle")}</DialogTitle>
          <DialogDescription>{t("devices.joinHint")}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-2 px-4 py-3">
          <Textarea
            value={code}
            autoFocus
            aria-label={t("devices.joinTitle")}
            placeholder="tomo1."
            onChange={(e) => setCode(e.target.value)}
            className="h-28 resize-none break-all font-mono text-[11px]"
          />
          {problem && (
            <Alert variant="warn">
              <AlertDescription>{problem}</AlertDescription>
            </Alert>
          )}
        </div>
        <DialogFooter>
          <Button variant="ghost" onClick={onClose}>{t("common.cancel")}</Button>
          <Button disabled={busy || !code.trim()} onClick={() => void join()}>
            {busy && <SpinnerGap className="h-3.5 w-3.5 animate-spin" />}
            {t("devices.connect")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
