import { useEffect, useRef, useState } from "react";
import { ArrowLeft, QrCode, SpinnerGap, X } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { isTauriRuntime } from "@/lib/desktop";
import { TomoLogo } from "@/components/TomoLogo";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { askPhone, grant, type PhoneState } from "./link";
import { explain } from "./parts";

/** Connects a computer with the code that it shows. */
export function PairPage({ first, scanning, onScan, onBack, onPaired }: {
  first: boolean;
  scanning: boolean;
  onScan: () => void;
  onBack: () => void;
  onPaired: () => void;
}) {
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
      onScan();
    } catch {
      setProblem(t("phone.noCamera"));
    }
  };
  if (scanning) {
    return (
      <Scanner
        onFound={(content) => {
          onBack();
          void pair(content);
        }}
        onType={() => {
          setTyping(true);
          onBack();
        }}
        onClose={onBack}
      />
    );
  }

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

/** The page over the picture of the camera. The back gesture closes it too. */
function Scanner({ onFound, onType, onClose }: { onFound: (content: string) => void; onType: () => void; onClose: () => void }) {
  const { t } = useI18n();
  const found = useRef(onFound);
  found.current = onFound;
  useEffect(() => {
    const scanner = import("@tauri-apps/plugin-barcode-scanner");
    let gone = false;
    // The camera lies below the page, so the page lets it show through.
    document.documentElement.classList.add("phone-camera");
    void scanner
      .then((s) => s.scan({ windowed: true, formats: [s.Format.QRCode] }))
      .then(
        (code) => {
          if (!gone) found.current(code.content);
        },
        () => undefined,
      );
    return () => {
      gone = true;
      document.documentElement.classList.remove("phone-camera");
      void scanner.then((s) => s.cancel()).catch(() => undefined);
    };
  }, []);
  const corner = "absolute h-9 w-9 border-white";
  return (
    <div className="phone-top phone-bottom flex h-full flex-col text-white">
      <div className="z-10 flex h-16 items-center px-3">
        <Button variant="ghost" aria-label={t("phone.back")} onClick={onClose} className="h-11 w-11 rounded-full bg-black/45 p-0 hover:bg-black/60">
          <X className="h-6 w-6 text-white" />
        </Button>
      </div>
      <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-7 px-8">
        {/* The rest of the picture is darker, so that the eye goes to the frame. */}
        <div className="relative aspect-square w-full max-w-[280px] rounded-3xl shadow-[0_0_0_100vmax_rgba(0,0,0,0.5)]">
          <span className={`${corner} left-0 top-0 rounded-tl-3xl border-l-4 border-t-4`} />
          <span className={`${corner} right-0 top-0 rounded-tr-3xl border-r-4 border-t-4`} />
          <span className={`${corner} bottom-0 left-0 rounded-bl-3xl border-b-4 border-l-4`} />
          <span className={`${corner} bottom-0 right-0 rounded-br-3xl border-b-4 border-r-4`} />
        </div>
        <p className="z-10 text-center text-[15px] leading-relaxed text-white">{t("phone.aim")}</p>
      </div>
      <div className="z-10 px-6 pb-6">
        <Button variant="ghost" onClick={onType} className="h-[52px] w-full rounded-2xl bg-white/15 text-base text-white hover:bg-white/25 hover:text-white">
          {t("phone.typeCode")}
        </Button>
      </div>
    </div>
  );
}
