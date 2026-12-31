import { useSyncExternalStore } from "react";
import type { TranslationKey } from "@/lib/i18n";

/** Colors of buttons, switches and other things that stand out. `index.css` has their values. */
export const ACCENTS = [
  { id: "mono", labelKey: "accent.mono" },
  { id: "blue", labelKey: "accent.blue" },
  { id: "teal", labelKey: "accent.teal" },
  { id: "orange", labelKey: "accent.orange" },
  { id: "rose", labelKey: "accent.rose" },
  { id: "violet", labelKey: "accent.violet" },
] as const satisfies ReadonlyArray<{ id: string; labelKey: TranslationKey }>;

export type AccentId = (typeof ACCENTS)[number]["id"];

const STORAGE_KEY = "tomo.accent.v1";
const listeners = new Set<() => void>();

function saved(): AccentId {
  try {
    const id = window.localStorage.getItem(STORAGE_KEY);
    return ACCENTS.find((a) => a.id === id)?.id ?? "mono";
  } catch {
    return "mono";
  }
}

let current: AccentId = "mono";

function apply(id: AccentId) {
  current = id;
  document.documentElement.dataset.accent = id;
  listeners.forEach((tell) => tell());
}

/** Shows the saved color before the first paint. */
export function startAccent() {
  apply(saved());
}

export function setAccent(id: AccentId) {
  apply(id);
  try {
    window.localStorage.setItem(STORAGE_KEY, id);
  } catch {
    // It holds until the page closes.
  }
}

export function useAccent(): AccentId {
  return useSyncExternalStore(
    (tell) => {
      listeners.add(tell);
      return () => listeners.delete(tell);
    },
    () => current,
  );
}
