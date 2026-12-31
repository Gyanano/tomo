import type { ReactNode } from "react";
import { useSidewaysScroll } from "@/lib/canvas-view";
import { cn } from "@/lib/utils";

export function Suggestions({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      ref={useSidewaysScroll()}
      className={cn(
        "flex w-full min-w-0 items-center gap-1.5 overflow-x-auto pb-0.5 thin-scroll",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function Suggestion({
  suggestion,
  onClick,
  disabled = false,
  className,
}: {
  suggestion: string;
  onClick: (suggestion: string) => void;
  disabled?: boolean;
  className?: string;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={() => onClick(suggestion)}
      className={cn(
        "press-scale inline-flex h-6 shrink-0 items-center rounded-full border border-border bg-bg-surface px-2.5 text-[11px] text-fg-muted whitespace-nowrap hover:border-border-strong hover:bg-bg-elevated hover:text-fg disabled:pointer-events-none disabled:opacity-45",
        className,
      )}
    >
      {suggestion}
    </button>
  );
}
