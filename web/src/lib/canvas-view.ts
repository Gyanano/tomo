import { useCallback, useMemo, useRef, useState } from "react";

const MIN_ZOOM = 0.4;
const MAX_ZOOM = 2;
/** One notch of a mouse wheel. */
const NOTCH = 1.12;
/** A pause this long starts a new gesture, which may be around another point. */
const GESTURE_PAUSE_MS = 200;

/** Safari and the macOS web view report a pinch this way. Other browsers send wheel events with Ctrl. */
interface PinchEvent extends UIEvent {
  scale: number;
  clientX: number;
  clientY: number;
}

/** A wheel turns in notches. A trackpad sends a stream of small steps. */
function isNotched(e: WheelEvent): boolean {
  const { wheelDeltaX = 0, wheelDeltaY = 0 } = e as WheelEvent & {
    wheelDeltaX?: number;
    wheelDeltaY?: number;
  };
  const delta = Math.abs(wheelDeltaX) || Math.abs(wheelDeltaY);
  return e.deltaMode !== 0 || (delta > 0 && delta % 120 === 0);
}

/** Whether something between the pointer and `view` can still scroll up or down. */
function scrollsVertically(target: EventTarget | null, view: HTMLElement): boolean {
  let el = target instanceof Element ? target : null;
  while (el) {
    if (el.scrollHeight > el.clientHeight + 1) {
      const { overflowY } = getComputedStyle(el);
      if (overflowY === "auto" || overflowY === "scroll") return true;
    }
    if (el === view) return false;
    el = el.parentElement;
  }
  return false;
}

/**
 * Lets a mouse move `view` sideways: with a horizontal wheel, with Shift, or with the normal wheel
 * when there is nothing to scroll up or down. Returns a function that undoes it.
 */
export function scrollSideways(view: HTMLElement): () => void {
  const onWheel = (e: WheelEvent) => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey) return;
    if (view.scrollWidth <= view.clientWidth) return;
    let by = 0;
    if (Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
      // The browser moves a trackpad better than we could.
      if (isNotched(e)) by = e.deltaX;
    } else if (e.shiftKey || !scrollsVertically(e.target, view)) {
      by = e.deltaY;
    }
    if (by === 0) return;
    e.preventDefault();
    view.scrollLeft += e.deltaMode === 1 ? by * 40 : by;
  };
  view.addEventListener("wheel", onWheel, { passive: false });
  return () => view.removeEventListener("wheel", onWheel);
}

/** Ref for a strip that only scrolls sideways. */
export function useSidewaysScroll(): (view: HTMLElement | null) => (() => void) | undefined {
  return useCallback((view) => (view ? scrollSideways(view) : undefined), []);
}

export interface CanvasZoom {
  percent: number;
  /** Ref for the scrolling element. It carries the zoom as the CSS variable `--zoom`. */
  viewRef: (view: HTMLDivElement | null) => (() => void) | undefined;
  zoomBy: (step: number) => void;
  reset: () => void;
}

/**
 * Zooms a canvas with a pinch, Ctrl or Cmd and the wheel, or buttons. What is under the pointer
 * stays there. The zoom is a CSS variable, so the content does not render again.
 */
export function useCanvasZoom(): CanvasZoom {
  const [percent, setPercent] = useState(100);
  const state = useRef({
    view: null as HTMLElement | null,
    zoom: 1,
    target: 1,
    frame: 0,
    /** Point of the canvas that stays at `x`, `y` of the view. */
    hold: { x: 0, y: 0, left: 0, top: 0, at: -Infinity },
  });

  const { zoomTo, target } = useMemo(() => {
    const draw = (zoom: number) => {
      const s = state.current;
      if (!s.view) return;
      s.zoom = zoom;
      s.view.style.setProperty("--zoom", String(zoom));
      s.view.scrollLeft = s.hold.left * zoom - s.hold.x;
      s.view.scrollTop = s.hold.top * zoom - s.hold.y;
      setPercent(Math.round(zoom * 100));
    };
    const step = () => {
      const s = state.current;
      const rest = s.target - s.zoom;
      if (Math.abs(rest) < 0.002) {
        s.frame = 0;
        draw(s.target);
        return;
      }
      draw(s.zoom + rest * 0.28);
      s.frame = requestAnimationFrame(step);
    };
    return {
      target: () => state.current.target,
      zoomTo: (zoom: number, smooth: boolean, point?: { clientX: number; clientY: number }) => {
        const s = state.current;
        if (!s.view) return;
        const box = s.view.getBoundingClientRect();
        const x = point ? point.clientX - box.left : box.width / 2;
        const y = point ? point.clientY - box.top : box.height / 2;
        const now = performance.now();
        const moved = Math.abs(x - s.hold.x) > 2 || Math.abs(y - s.hold.y) > 2;
        if (moved || now - s.hold.at > GESTURE_PAUSE_MS) {
          const left = (s.view.scrollLeft + x) / s.zoom;
          s.hold = { x, y, left, top: (s.view.scrollTop + y) / s.zoom, at: now };
        }
        s.hold.at = now;
        s.target = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom));
        const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
        if (smooth && !still) {
          if (!s.frame) s.frame = requestAnimationFrame(step);
          return;
        }
        cancelAnimationFrame(s.frame);
        s.frame = 0;
        draw(s.target);
      },
    };
  }, []);

  const viewRef = useCallback(
    (view: HTMLDivElement | null) => {
      if (!view) return undefined;
      const s = state.current;
      s.view = view;
      view.style.setProperty("--zoom", String(s.zoom));
      let pinchFrom = 1;
      const onWheel = (e: WheelEvent) => {
        if (!e.ctrlKey && !e.metaKey) return;
        e.preventDefault();
        if (e.deltaY === 0) return;
        if (isNotched(e)) zoomTo(target() * (e.deltaY < 0 ? NOTCH : 1 / NOTCH), true, e);
        else zoomTo(target() * Math.exp(-Math.max(-40, Math.min(40, e.deltaY)) * 0.01), false, e);
      };
      const onPinchStart = (e: Event) => {
        e.preventDefault();
        pinchFrom = target();
      };
      const onPinch = (e: Event) => {
        e.preventDefault();
        zoomTo(pinchFrom * (e as PinchEvent).scale, false, e as PinchEvent);
      };
      view.addEventListener("wheel", onWheel, { passive: false });
      view.addEventListener("gesturestart", onPinchStart, { passive: false });
      view.addEventListener("gesturechange", onPinch, { passive: false });
      return () => {
        cancelAnimationFrame(s.frame);
        s.frame = 0;
        s.view = null;
        view.removeEventListener("wheel", onWheel);
        view.removeEventListener("gesturestart", onPinchStart);
        view.removeEventListener("gesturechange", onPinch);
      };
    },
    [target, zoomTo],
  );

  return {
    percent,
    viewRef,
    zoomBy: useCallback((step) => zoomTo(Math.round((target() + step) * 10) / 10, true), [target, zoomTo]),
    reset: useCallback(() => zoomTo(1, true), [zoomTo]),
  };
}
