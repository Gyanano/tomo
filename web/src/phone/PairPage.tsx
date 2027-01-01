import { useState } from "react";
import { ArrowLeft, QrCode, SpinnerGap } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { isTauriRuntime } from "@/lib/desktop";
import { TomoLogo } from "@/components/TomoLogo";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { askPhone, grant, type PhoneState } from "./link";
import { explain } from "./parts";

/** Connects a computer with the code that it shows. */
export function PairPage({ first, onBack, onPaired }: { first: boolean; onBack: () => void; onPaired: () => void }) {
  const { t } = useI18n();
  const [typing, setTyping] = useState(!isTauriRuntime());
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");

  const pair = async (code: string) => {
    setBusy(true);
    setProblem("");
    try {
      const phone = await askPhone<PhoneState>("state");
      if (phone?.name) await grant({ do: "name", name: phone.name });
      await grant({ do: "pair", code });
      void askPhone("serve");
      onPaired();
    } catch (err) {
      setProblem(explain(t, err));
      setBusy(false);
    }
  };
  const scan = async () => {
    setProblem("");
    try {
      const scanner = await import("@tauri-apps/plugin-barcode-scanner");
      let may = await scanner.checkPermissions();
      if (may !== "granted") may = await scanner.requestPermissions();
      if (may !== "granted") {
        setProblem(t("phone.noCamera"));
        return;
      }
      const found = await scanner.scan({ formats: [scanner.Format.QRCode] });
      await pair(found.content);
    } catch {
      // The user went back.
    }
  };

  return (
    <div className="phone-top phone-bottom flex h-full flex-col bg-bg-base px-6">
      <div className="h-14 pt-2">
        {!first && (
          <Button variant="ghost" aria-label={t("phone.back")} onClick={onBack} className="-ml-3 h-11 w-11 rounded-full p-0">
            <ArrowLeft className="h-6 w-6 text-fg" />
          </Button>
        )}
      </div>
      <div className="flex min-h-0 flex-1 flex-col justify-center gap-4">
        <TomoLogo size={56} />
        <h1 className="text-[28px] font-bold leading-tight tracking-tight text-fg">
          {t(first ? "phone.pairFirst" : "phone.pairMore")}
        </h1>
        <p className="text-base leading-relaxed text-fg-muted">{t("phone.pairHow")}</p>
      </div>
      <div className="flex flex-col gap-3 pb-6">
        {problem && <p className="text-[15px] leading-snug text-status-danger" role="alert">{problem}</p>}
        {typing && (
          <Textarea
            value={code}
            onChange={(e) => setCode(e.target.value)}
            placeholder="tomo1."
            aria-label={t("phone.code")}
            className="h-28 resize-none break-all rounded-2xl p-4 font-mono text-sm"
          />
        )}
        {typing ? (
          <Button variant="default" disabled={busy || !code.trim()} onClick={() => void pair(code)} className="h-[52px] rounded-2xl text-base">
            {busy && <SpinnerGap className="h-5 w-5 animate-spin" />}
            {t("devices.connect")}
          </Button>
        ) : (
          <Button variant="default" disabled={busy} onClick={() => void scan()} className="h-[52px] gap-2 rounded-2xl text-base">
            {busy ? <SpinnerGap className="h-5 w-5 animate-spin" /> : <QrCode className="h-5 w-5" />}
            {t(busy ? "phone.pairing" : "phone.scan")}
          </Button>
        )}
        {isTauriRuntime() && (
          <Button variant="ghost" disabled={busy} onClick={() => setTyping(!typing)} className="h-11 rounded-2xl text-[15px]">
            {t(typing ? "phone.scan" : "phone.typeCode")}
          </Button>
        )}
      </div>
    </div>
  );
}
