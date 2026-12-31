import { useCallback, useLayoutEffect, useRef } from "react";

const EASE = "cubic-bezier(0.23, 1, 0.32, 1)";

function isStill(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** Ref for an element that fades in again whenever `key` changes. The first time it is just there. */
export function useFadeOnChange<T extends HTMLElement>(key: unknown) {
  const ref = useRef<T>(null);
  const last = useRef(key);
  useLayoutEffect(() => {
    if (last.current === key) return;
    last.current = key;
    if (isStill()) return;
    ref.current?.animate(
      [
        { opacity: 0, transform: "translateY(4px)" },
        { opacity: 1, transform: "none" },
      ],
      { duration: 200, easing: EASE },
    );
  }, [key]);
  return ref;
}

const ACTIVE = '[data-state="active"], [data-state="on"]';

interface Look {
  left: number;
  top: number;
  width: number;
  height: number;
  style: Pick<CSSStyleDeclaration, "backgroundColor" | "border" | "borderRadius" | "boxShadow">;
}

function lookOf(el: HTMLElement): Look {
  const { backgroundColor, border, borderRadius, boxShadow } = getComputedStyle(el);
  return {
    left: el.offsetLeft,
    top: el.offsetTop,
    width: el.offsetWidth,
    height: el.offsetHeight,
    style: { backgroundColor, border, borderRadius, boxShadow },
  };
}

/** Slides the background of the chosen item from the old one to the new one. */
function slideChoice(list: HTMLElement): () => void {
  let current: HTMLElement | null = list.querySelector<HTMLElement>(ACTIVE);
  let ghost: HTMLElement | null = null;
  const observer = new MutationObserver(() => {
    const active = list.querySelectorAll<HTMLElement>(ACTIVE);
    const next = active.length === 1 ? active[0] : null;
    const from = current;
    current = next;
    if (!next || !from || from === next || !from.isConnected || isStill()) return;
    // The new item is still fading, so the look comes from the item that was chosen until now. Its
    // own fade has not begun to show either, as this runs before the next frame.
    const start = lookOf(from);
    ghost?.remove();
    const moving = document.createElement("span");
    ghost = moving;
    moving.setAttribute("aria-hidden", "true");
    Object.assign(moving.style, start.style, {
      position: "absolute",
      boxSizing: "border-box",
      pointerEvents: "none",
      left: "0",
      top: "0",
      width: `${start.width}px`,
      height: `${start.height}px`,
    });
    list.prepend(moving);
    const place = (l: number, t: number, w: number, h: number) => ({
      transform: `translate(${l}px, ${t}px)`,
      width: `${w}px`,
      height: `${h}px`,
    });
    const timing = { duration: 220, easing: EASE };
    const bare = { backgroundColor: "transparent", borderColor: "transparent", boxShadow: "none" };
    next.animate([bare, bare], { duration: timing.duration });
    from.animate([bare, bare], { duration: timing.duration });
    const slide = moving.animate(
      [
        place(start.left, start.top, start.width, start.height),
        place(next.offsetLeft, next.offsetTop, next.offsetWidth, next.offsetHeight),
      ],
      { ...timing, fill: "forwards" },
    );
    slide.onfinish = () => moving.remove();
  });
  observer.observe(list, { subtree: true, attributes: true, attributeFilter: ["data-state"] });
  return () => {
    observer.disconnect();
    ghost?.remove();
  };
}

/** Ref for a list of tabs or toggles, together with the ref that the caller passed. */
export function useSlidingChoice<T extends HTMLElement>(outer: React.ForwardedRef<T>) {
  return useCallback(
    (list: T | null) => {
      if (typeof outer === "function") outer(list);
      else if (outer) outer.current = list;
      return list ? slideChoice(list) : undefined;
    },
    [outer],
  );
}
