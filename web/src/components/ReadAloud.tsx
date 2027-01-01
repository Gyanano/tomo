import { createContext, useContext, useEffect, useRef, useSyncExternalStore } from "react";
import { SpeakerHigh, SpinnerGap, Stop } from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";
import { toast } from "@/components/ui/sonner";
import { desktopSpeech } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { followReading, readAloud, readingState, stopReading, type SpeechSource } from "@/lib/readAloud";
import { cn } from "@/lib/utils";

export function ReadAloud({ id, text, phone, preview, disabled }: {
  id: string;
  text: string;
  phone?: SpeechSource;
  preview?: boolean;
  disabled?: boolean;
}) {
  const { t } = useI18n();
  const phase = useSyncExternalStore(followReading, () => readingState(id));
  useEffect(() => () => {
    if (preview && readingState(id)) stopReading();
  }, [id, preview]);
  if (!text.trim()) return null;
  const idle = preview ? t("voice.preview") : t("voice.read");
  const status = phase === "loading" ? t("voice.loading") : t("voice.playing");
  const label = phase ? `${status} · ${t("voice.stop")}` : idle;
  const Icon = phase === "loading" ? SpinnerGap : phase ? Stop : SpeakerHigh;
  return (
    <Button
      variant={preview ? "outline" : "ghost"}
      size={phone ? "lg" : preview ? "default" : phase ? "sm" : "icon-sm"}
      className={cn(phone ? "h-11 self-start" : !preview && (phase ? "h-6" : "size-6"))}
      title={label}
      aria-label={label}
      aria-pressed={!!phase}
      disabled={!phase && disabled}
      onClick={() => void readAloud(id, text, phone ?? desktopSpeech).catch(() => toast.error(t("voice.failed")))}
    >
      <Icon data-icon="inline-start" size={phone ? 18 : 14} className={cn(phase === "loading" && "animate-spin")} />
      {phone || preview ? (phase ? t("voice.stop") : idle) : phase && label}
    </Button>
  );
}

export const InCall = createContext(false);

// The first snapshot belongs to history, including after switching to another chat.
export function useReadReplies(scope: string, enabled: boolean, id?: string, text?: string) {
  const { t } = useI18n();
  const calling = useContext(InCall);
  const seen = useRef<string | undefined>(undefined);
  useEffect(() => {
    seen.current = undefined;
    return stopReading;
  }, [scope]);
  useEffect(() => {
    const previous = seen.current;
    seen.current = id;
    if (enabled && !calling && previous !== undefined && id && id !== previous && text?.trim()) {
      void readAloud(id, text, desktopSpeech).catch(() => toast.error(t("voice.failed")));
    }
  }, [scope, calling, enabled, id, text, t]);
}
