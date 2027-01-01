import { useState } from "react";
import { QrCode } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { DeviceIcon } from "@/components/DevicesPane";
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
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { Allowances } from "./Allowances";
import { grant, type Computer } from "./link";
import { shortTime } from "./parts";

/** The computers of the user, and what the phone must allow so that it can ring. */
export function DevicesSheet({ open, computers, onClose, onPair }: {
  open: boolean;
  computers: Computer[];
  onClose: () => void;
  onPair: () => void;
}) {
  const { t, locale } = useI18n();
  const [leaving, setLeaving] = useState<Computer | null>(null);

  const stateOf = (computer: Computer) => {
    switch (computer.state) {
      case "online":
        return t(computer.route === "lan" ? "phone.onLan" : computer.route === "tailscale" ? "phone.onTailscale" : "phone.on");
      case "offline":
        return t("phone.awayShort", { time: shortTime(computer.since_ms, locale) });
      case "unpaired":
        return t("phone.unpairedShort");
      default:
        return t("phone.connectingShort");
    }
  };

  return (
    <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
      <SheetContent side="bottom" className="phone-bottom max-h-[88%] rounded-t-3xl px-5 pt-2.5">
        <span className="mx-auto mb-4 h-1 w-9 shrink-0 rounded-full bg-border-strong" />
        <SheetTitle className="text-xl font-bold text-fg">{t("phone.yourComputers")}</SheetTitle>
        <SheetDescription className="sr-only">{t("phone.yourComputers")}</SheetDescription>
        <ul className="my-3 min-h-0 overflow-y-auto">
          {computers.map((computer) => (
            <li key={computer.id} className="flex items-center gap-3.5 py-3">
              <DeviceIcon os={computer.os} className="h-7 w-7 shrink-0 text-fg" />
              <div className="min-w-0 flex-1">
                <div className="truncate text-base font-medium text-fg">{computer.name}</div>
                <div className={computer.state === "online" ? "text-sm text-status-ok" : "text-sm text-fg-muted"}>{stateOf(computer)}</div>
              </div>
              <Button variant="ghost" onClick={() => setLeaving(computer)} className="h-11 rounded-xl px-3 text-sm text-fg-muted">
                {t("devices.unpair")}
              </Button>
            </li>
          ))}
        </ul>
        <div className="mb-4 empty:hidden">
          <Allowances />
        </div>
        <Button variant="secondary" onClick={onPair} className="mb-5 h-[52px] shrink-0 gap-2 rounded-2xl text-base">
          <QrCode className="h-5 w-5" />
          {t("phone.addComputer")}
        </Button>
        <AlertDialog open={leaving !== null} onOpenChange={(next) => !next && setLeaving(null)}>
          <AlertDialogContent className="max-w-[calc(100vw-48px)] rounded-3xl">
            <AlertDialogHeader>
              <AlertDialogTitle className="text-lg">{t("devices.unpairTitle", { name: leaving?.name ?? "" })}</AlertDialogTitle>
              <AlertDialogDescription className="text-[15px]">{t("phone.unpairHint")}</AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter className="flex-row gap-2.5">
              <AlertDialogCancel className="h-12 flex-1 rounded-xl text-[15px]">{t("common.cancel")}</AlertDialogCancel>
              <AlertDialogAction
                className="h-12 flex-1 rounded-xl text-[15px]"
                onClick={() => leaving && void grant({ do: "unpair", computer: leaving.id }).catch(() => undefined)}
              >
                {t("devices.unpair")}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </SheetContent>
    </Sheet>
  );
}
