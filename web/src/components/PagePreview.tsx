import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ArrowClockwise, ArrowsOut, Desktop, DeviceMobile } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tip } from "@/components/ui/tooltip";

type Device = "desktop" | "phone";
type Opened = { url?: string; needs_build?: boolean };

const SIZES: Record<Device, { width: number; height: number }> = {
  desktop: { width: 1280, height: 800 },
  phone: { width: 390, height: 780 },
};

/** A page at the width of a device, made smaller until it fits. It is another site than the app, so
 * it cannot reach anything here. */
function Frame({ url, name, device, tall }: { url: string; name: string; device: Device; tall: number }) {
  const box = useRef<HTMLDivElement>(null);
  const [space, setSpace] = useState(0);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return undefined;
    const measure = () => setSpace(el.clientWidth);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, []);
  const size = SIZES[device];
  const scale = Math.min(1, space / size.width, device === "phone" ? tall / size.height : 1);
  const height = device === "phone" ? size.height : Math.max(size.height, tall / (scale || 1));
  return (
    <div ref={box} className="w-full overflow-hidden" style={{ height: Math.min(tall, height * (scale || 1)) }}>
      {space > 0 && (
        <iframe
          src={url}
          title={name}
          allow="microphone 'none'; camera 'none'"
          sandbox="allow-scripts allow-same-origin allow-forms allow-modals"
          referrerPolicy="no-referrer"
          className="origin-top-left border-0 bg-white"
          style={{
            width: size.width,
            height,
            transform: `scale(${scale})`,
            marginLeft: Math.max(0, (space - size.width * scale) / 2),
          }}
        />
      )}
    </div>
  );
}

/** A web page of a result, in place. */
export function PagePreview({ name, load }: { name: string; load: () => Promise<Opened> }) {
  const { t } = useI18n();
  const [opened, setOpened] = useState<Opened | null>(null);
  const [failed, setFailed] = useState(false);
  const [device, setDevice] = useState<Device>("desktop");
  const [large, setLarge] = useState(false);
  const [times, setTimes] = useState(0);
  const loadRef = useRef(load);
  useLayoutEffect(() => {
    loadRef.current = load;
  });
  // The port of an old preview may be closed, so the address is asked for again.
  const reload = useCallback(() => setTimes((n) => n + 1), []);
  useEffect(() => {
    let gone = false;
    setFailed(false);
    loadRef.current().then((next) => !gone && setOpened(next), () => !gone && setFailed(true));
    return () => {
      gone = true;
    };
  }, [times]);

  if (failed) return <p className="px-3 py-4 text-center text-[11px] text-fg-muted">{t("results.noPreview")}</p>;
  if (!opened) return <Skeleton className="m-3 h-40" />;
  if (!opened.url) return <p className="px-3 py-4 text-center text-[11px] leading-relaxed text-fg-muted">{t("results.needsBuild")}</p>;

  const bar = (inLarge: boolean) => (
    <div className={cn("flex items-center gap-1 px-2 py-1.5", inLarge && "pr-12")}>
      <ToggleGroup type="single" value={device} onValueChange={(v) => v && setDevice(v as Device)} aria-label={t("results.width")}>
        <ToggleGroupItem value="desktop" className="gap-1 px-2 text-[11px]">
          <Desktop className="h-3.5 w-3.5" />
          {t("results.desktop")}
        </ToggleGroupItem>
        <ToggleGroupItem value="phone" className="gap-1 px-2 text-[11px]">
          <DeviceMobile className="h-3.5 w-3.5" />
          {t("results.phone")}
        </ToggleGroupItem>
      </ToggleGroup>
      <span className="flex-1" />
      <Tip label={t("results.reload")}>
        <Button variant="ghost" size="icon-sm" type="button" aria-label={t("results.reload")} onClick={reload} className="h-7 w-7 text-fg-muted hover:text-fg">
          <ArrowClockwise className="h-3.5 w-3.5" />
        </Button>
      </Tip>
      {!inLarge && (
        <Tip label={t("results.enlarge")}>
          <Button variant="ghost" size="icon-sm" type="button" aria-label={`${t("results.enlarge")}: ${name}`} onClick={() => setLarge(true)} className="h-7 w-7 text-fg-muted hover:text-fg">
            <ArrowsOut className="h-3.5 w-3.5" />
          </Button>
        </Tip>
      )}
    </div>
  );
  return (
    <div data-testid="page-preview">
      {bar(false)}
      <div className="border-t border-border/60 bg-bg-base">
        {!large && <Frame key={times} url={opened.url} name={name} device={device} tall={460} />}
      </div>
      <Dialog open={large} onOpenChange={setLarge}>
        <DialogContent className="flex h-[92vh] w-[94vw] max-w-none flex-col gap-0 overflow-hidden p-0">
          <DialogTitle className="sr-only">{name}</DialogTitle>
          <DialogDescription className="sr-only">{t("results.enlarge")}</DialogDescription>
          {bar(true)}
          <div className="min-h-0 flex-1 border-t border-border/60 bg-bg-base">
            {large && <Frame key={times} url={opened.url} name={name} device={device} tall={Math.round(window.innerHeight * 0.92) - 44} />}
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

/** A film or a sound of a result, in place. */
export function MediaPreview({ name, sound, load }: { name: string; sound: boolean; load: () => Promise<Opened> }) {
  const { t } = useI18n();
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const loadRef = useRef(load);
  useEffect(() => {
    let gone = false;
    loadRef.current().then((next) => !gone && (next.url ? setUrl(next.url) : setFailed(true)), () => !gone && setFailed(true));
    return () => {
      gone = true;
    };
  }, []);
  if (failed) return <p className="px-3 py-4 text-center text-[11px] text-fg-muted">{t("results.noPreview")}</p>;
  if (!url) return <Skeleton className="m-3 h-24" />;
  return sound ? (
    <audio src={url} controls preload="metadata" aria-label={name} onError={() => setFailed(true)} className="w-full p-2" />
  ) : (
    <video src={url} controls playsInline preload="metadata" aria-label={name} onError={() => setFailed(true)} className="max-h-[460px] w-full bg-black" />
  );
}
