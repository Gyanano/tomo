import { MagnifyingGlassMinus, MagnifyingGlassPlus } from "@phosphor-icons/react";
import type { CanvasZoom } from "@/lib/canvas-view";
import { useI18n } from "@/lib/i18n";
import { Button } from "@/components/ui/button";

/** Buttons for the zoom of a canvas. */
export function ZoomControl({ zoom }: { zoom: CanvasZoom }) {
  const { t } = useI18n();
  return (
    <div className="inline-flex items-center gap-1 rounded-md border border-border bg-bg-surface p-0.5">
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={t("dag.zoomOut")}
        onClick={() => zoom.zoomBy(-0.1)}
      >
        <MagnifyingGlassMinus className="h-3.5 w-3.5" />
      </Button>
      <Button
        variant="ghost"
        size="sm"
        className="w-12 px-0 font-mono tabular-nums"
        title={t("dag.zoomReset")}
        onClick={zoom.reset}
      >
        {zoom.percent}%
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={t("dag.zoomIn")}
        onClick={() => zoom.zoomBy(0.1)}
      >
        <MagnifyingGlassPlus className="h-3.5 w-3.5" />
      </Button>
    </div>
  );
}
