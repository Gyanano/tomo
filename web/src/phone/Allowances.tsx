import { useEffect, useState, type ReactNode } from "react";
import { BatteryWarning, Bell, CaretRight } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { Button } from "@/components/ui/button";
import { askPhone, type PhoneState } from "./link";

/** What the phone has to allow so that it can ring. Nothing when it does. */
export function Allowances() {
  const { t } = useI18n();
  const [phone, setPhone] = useState<PhoneState | null>(null);
  useEffect(() => {
    const look = () => void askPhone<PhoneState>("state").then(setPhone);
    look();
    // The user comes back from the settings of the phone.
    window.addEventListener("focus", look);
    document.addEventListener("visibilitychange", look);
    return () => {
      window.removeEventListener("focus", look);
      document.removeEventListener("visibilitychange", look);
    };
  }, []);
  if (!phone || (phone.notifications && phone.unrestricted)) return null;
  return (
    <div className="rounded-2xl bg-status-warn-soft p-1">
      {!phone.notifications && (
        <Allow icon={<Bell className="h-5 w-5" />} text={t("phone.allowRing")} onClick={() => void askPhone("notifications")} />
      )}
      {!phone.unrestricted && (
        <Allow icon={<BatteryWarning className="h-5 w-5" />} text={t("phone.allowBattery")} onClick={() => void askPhone("battery")} />
      )}
    </div>
  );
}

function Allow({ icon, text, onClick }: { icon: ReactNode; text: string; onClick: () => void }) {
  return (
    <Button
      variant="ghost"
      onClick={onClick}
      className="h-auto min-h-12 w-full justify-start gap-3 whitespace-normal rounded-xl px-3 py-2.5 text-left text-[15px] font-normal leading-snug text-fg"
    >
      <span className="shrink-0 text-status-warn">{icon}</span>
      <span className="flex-1">{text}</span>
      <CaretRight className="h-4 w-4 shrink-0 text-fg-subtle" />
    </Button>
  );
}
