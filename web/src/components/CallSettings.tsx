import { useEffect, useState, useSyncExternalStore } from "react";
import { SpeakerHigh, Stop } from "@phosphor-icons/react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { testCallVoice } from "@/lib/api";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { followReading, readAloud, readingState, stopReading } from "@/lib/readAloud";
import { API_KEY_CLEAR_SENTINEL, type ApiProvidersSettings, type ApiProviderStatus, type ApiVendorId } from "@/lib/types";

const preview = "call-preview";

export function callError(code: string, fallback: TranslationKey): TranslationKey {
  switch (code) {
    case "missing_key": return "call.missing";
    case "invalid_key": return "call.invalid";
    case "insufficient_balance": return "call.balance";
    case "rate_limited": return "call.limit";
    case "network": return "call.network";
    case "service_error": return "call.service";
    default: return fallback;
  }
}

export function CallSettings({ status, providers, provider, voice, disabled, onProvider, onVoice, onKey }: {
  status: Record<string, ApiProviderStatus>;
  providers: ApiProvidersSettings;
  provider?: ApiVendorId;
  voice?: string;
  disabled: boolean;
  onProvider: (id: ApiVendorId) => void;
  onVoice: (voice: string) => void;
  onKey: (id: ApiVendorId, key: string) => void;
}) {
  const { t, locale } = useI18n();
  const [error, setError] = useState<TranslationKey>();
  const phase = useSyncExternalStore(followReading, () => readingState(preview));
  const platforms = (Object.keys(providers) as ApiVendorId[]).filter((id) => status[id]?.call_voices?.length);
  const id = provider && platforms.includes(provider) ? provider : platforms[0];
  const key = providers[id]?.api_key ?? "";
  useEffect(() => {
    setError(undefined);
    return () => { if (readingState(preview)) stopReading(); };
  }, [id, voice, key]);

  if (!id) return <Alert><AlertDescription>{t("call.unavailable")}</AlertDescription></Alert>;
  const voices = status[id].call_voices ?? [];
  const selected = voice && voices.includes(voice) ? voice : voices[0];
  const reuse = status[id].configured && !key;
  const free = selected.startsWith("microsoft_");
  const label = (value: string) => {
    if (value === "microsoft_female") return t("call.female");
    if (value === "microsoft_male") return t("call.male");
    return `${status[id].display_name} · ${value}`;
  };

  function test() {
    setError(undefined);
    void readAloud(preview, selected, {
      sentences: async (value) => [value],
      audio: (value, signal) => testCallVoice(value, free ? "" : key, locale === "zh-CN", signal),
    }).catch((e) => setError(callError(e instanceof Error ? e.message : "", "call.playback")));
  }

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-col gap-1.5">
        <Label htmlFor="call-platform">{t("call.platform")}</Label>
        <Select value={id} disabled={disabled} onValueChange={(value) => onProvider(value as ApiVendorId)}>
          <SelectTrigger id="call-platform"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectGroup>
              {platforms.map((p) => <SelectItem key={p} value={p}>{status[p].display_name}</SelectItem>)}
            </SelectGroup>
          </SelectContent>
        </Select>
        <p className="text-xs leading-relaxed text-fg-muted">{t("call.price")}</p>
      </div>
      <div className="flex flex-col gap-1.5">
        {reuse ? (
          <p className="text-xs text-fg">{t("call.reuse")}</p>
        ) : (
          <>
            <Label htmlFor="call-key">{t("settings.apiKeyLabel")}</Label>
            <Input id="call-key" type="password" autoComplete="off" maxLength={512} disabled={disabled}
              value={key === API_KEY_CLEAR_SENTINEL ? "" : key}
              onChange={(e) => onKey(id, e.target.value)} />
            <p className="text-xs text-fg-muted">{t("call.shared")}</p>
          </>
        )}
      </div>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor="call-voice">{t("voice.choice")}</Label>
        <div className="flex items-center gap-2">
          <Select value={selected} disabled={disabled} onValueChange={onVoice}>
            <SelectTrigger id="call-voice"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectGroup>
                {voices.map((v) => <SelectItem key={v} value={v}>{label(v)}</SelectItem>)}
              </SelectGroup>
            </SelectContent>
          </Select>
          <Button type="button" variant="outline" disabled={disabled && !phase} onClick={test}>
            {phase ? <Stop data-icon="inline-start" /> : <SpeakerHigh data-icon="inline-start" />}
            {phase === "loading" ? t("call.cancel") : phase ? t("voice.stop") : t("call.test")}
          </Button>
        </div>
        {free && <p className="text-xs leading-relaxed text-fg-muted">{t("call.microsoft")}</p>}
        {error && <Alert variant="danger"><AlertDescription>{t(error)}</AlertDescription></Alert>}
      </div>
      <p className="text-xs leading-relaxed text-fg-muted">{t("call.privacy")}</p>
    </div>
  );
}
