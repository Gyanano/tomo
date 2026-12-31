import { useEffect, useState, useSyncExternalStore } from "react";
import type { ChatMessage } from "@/lib/types";

/** Messages that were shown to the end, so they never play again. */
const done = new Set<number>();
const listeners = new Set<() => void>();

/** Older messages stand there at once, for example after a restart. */
const FRESH_MS = 20_000;
const LETTERS_PER_SECOND = 42;
/** Long answers go faster, so nobody waits for letters. */
const LONGEST_MS = 4_000;

function plays(message: ChatMessage): boolean {
  return (
    message.typed === true &&
    !done.has(message.id) &&
    Date.now() - message.created_at_ms < FRESH_MS &&
    !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
  );
}

function finish(id: number) {
  done.add(id);
  listeners.forEach((tell) => tell());
}

/** Marks of Markdown that are open at the end would show as letters. */
function closed(text: string): string {
  const bold = (text.match(/\*\*/g)?.length ?? 0) % 2 === 1;
  const code = (text.match(/`/g)?.length ?? 0) % 2 === 1;
  return text.replace(/[*`]$/, "") + (code ? "`" : "") + (bold ? "**" : "");
}

/** Text of a message, which appears word by word when a Bot just wrote it. */
export function useTypedText(message: ChatMessage): string {
  const [length, setLength] = useState(() => (plays(message) ? 0 : -1));
  const { id, content } = message;
  const playing = length >= 0;
  useEffect(() => {
    if (!playing) return undefined;
    const letters = Array.from(content).length;
    const time = Math.min((letters / LETTERS_PER_SECOND) * 1000, LONGEST_MS);
    const began = performance.now();
    // Not an animation frame: those stop while the window is in the background.
    const timer = window.setInterval(() => {
      const part = Math.min(1, (performance.now() - began) / Math.max(time, 1));
      if (part < 1) {
        setLength(Math.floor(letters * part));
        return;
      }
      window.clearInterval(timer);
      setLength(-1);
      finish(id);
    }, 33);
    return () => window.clearInterval(timer);
  }, [playing, id, content]);
  return playing ? closed(Array.from(content).slice(0, length).join("")) : content;
}

/** Whether a message stands there completely, so what belongs to it may appear. */
export function useIsShown(message: ChatMessage | undefined): boolean {
  return useSyncExternalStore(
    (tell) => {
      listeners.add(tell);
      return () => listeners.delete(tell);
    },
    () => message !== undefined && !plays(message),
  );
}
