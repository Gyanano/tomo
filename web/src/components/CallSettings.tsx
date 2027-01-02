import { useEffect, useState, useSyncExternalStore } from "react";
import { SpeakerHigh, Stop } from "@phosphor-icons/react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Progress } from "@/components/ui/progress";
import { Skeleton } from "@/components/ui/skeleton";
import { testCallVoice, voiceModel, type VoiceModel } from "@/lib/api";
import { useI18n, type TranslationKey } from "@/lib/i18n";
import { followReading, readAloud, readingState, stopReading } from "@/lib/readAloud";
import { API_KEY_CLEAR_SENTINEL, type ApiProvidersSettings, type ApiProviderStatus, type ApiVendorId, type UserSettings } from "@/lib/types";

const preview = "call-preview";

export function callError(code: string, fallback: TranslationKey): TranslationKey {
  switch (code) {
    case "local_unavailable": return "call.localUnavailable";
    case "missing_key": return "call.missing";
    case "invalid_key": return "call.invalid";
    case "insufficient_balance": return "call.balance";
    case "rate_limited": return "call.limit";
    case "network": return "call.network";
    case "service_error": return "call.service";
    default: return fallback;
  }
}

type RecognitionProps = {
  recognition?: UserSettings["call_recognition"];
  onRecognition: (value: NonNullable<UserSettings["call_recognition"]>) => void;
  disabled: boolean;
};

function CallRecognition({ recognition, onRecognition, disabled, cloud }: RecognitionProps & { cloud: string }) {
  const { t } = useI18n();
  const [model, setModel] = useState<VoiceModel>();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (busy || disabled || failed || (model && !model.running)) return;
    let active = true;
    const timer = setTimeout(() => {
      void voiceModel().then((next) => {
        if (active) setModel(next);
      }).catch(() => { if (active) { setModel(undefined); setFailed(true); } });
    }, model ? 500 : 0);
    return () => { active = false; clearTimeout(timer); };
  }, [model, disabled, busy, failed]);

  async function change() {
    setBusy(true);
    setFailed(false);
    try {
      setModel(await voiceModel(!model ? "status" : model.running ? "cancel" : "download"));
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  }

  const local = recognition === "local" || (recognition !== "cloud" && model?.auto_local);
  const percent = model ? Math.floor(100 * model.bytes / model.total) : 0;
  return (
    <div className="flex flex-col gap-2">
      <Label htmlFor="call-recognition">{t("call.recognition")}</Label>
      {!model && !failed && <Skeleton className="h-8 w-full" />}
      {model && (
        <Select value={local ? "local" : "cloud"} disabled={disabled}
          onValueChange={(value) => onRecognition(value === "cloud" ? "cloud" : "local")}>
          <SelectTrigger id="call-recognition"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectGroup>
              <SelectItem value="local" disabled={!model.ready}>{t("call.local")}</SelectItem>
              <SelectItem value="cloud">{cloud}</SelectItem>
            </SelectGroup>
          </SelectContent>
        </Select>
      )}
      {(!model?.ready && (model || failed)) && (
        <div className="flex items-center gap-3">
          <div className="flex flex-1 flex-col gap-1.5 text-xs text-fg-muted">
            {model && t("call.model", { size: Math.round(model.total / 1e6) })}
            {model && (model.running || model.bytes > 0) && (
              <>
                <Progress aria-label={t("call.download")} value={percent} />
                {model.running && percent === 100 ? t("call.verifying") : `${percent}%`}
              </>
            )}
          </div>
          <Button type="button" variant="outline" size="sm" disabled={disabled || busy} onClick={change}>
            {!model ? t("common.retry") : model.running ? t("common.cancel") :
              model.bytes ? t("call.resume") : t("call.download")}
          </Button>
        </div>
      )}
      {local && model && !model.ready && !model.running && <Alert><AlertDescription>{t("call.localUnavailable")}</AlertDescription></Alert>}
      {(failed || model?.failed) && <Alert variant="danger"><AlertDescription>{t("call.downloadFailed")}</AlertDescription></Alert>}
      {model && <p className="text-xs leading-relaxed text-fg-muted">{local ? t("call.localPrivacy") : t("call.privacy")}</p>}
    </div>
  );
}

export function CallSettings({ status, providers, provider, voice, recognition, disabled, onRecognition, onProvider, onVoice, onKey }: RecognitionProps & {
  status: Record<string, ApiProviderStatus>;
  providers: ApiProvidersSettings;
  provider?: ApiVendorId;
  voice?: string;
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
      <CallRecognition recognition={recognition} onRecognition={onRecognition} disabled={disabled}
        cloud={status[id].display_name} />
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
    </div>
  );
}
