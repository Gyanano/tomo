import { createContext, useContext, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  CaretDown,
  CheckCircle,
  SpinnerGap,
  Wrench,
  XCircle,
} from "@phosphor-icons/react";
import { COLLAPSE_TRANSITION } from "@/lib/motion";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Shimmer } from "./shimmer";

export type ToolState = "running" | "complete" | "error";

const ToolContext = createContext<{ open: boolean; setOpen: (v: boolean) => void }>({
  open: false,
  setOpen: () => {},
});

export function Tool({
  defaultOpen = false,
  className,
  children,
}: {
  defaultOpen?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <ToolContext.Provider value={{ open, setOpen }}>
      <div
        className={cn(
          "overflow-hidden rounded-md border border-border bg-bg-surface",
          className,
        )}
      >
        {children}
      </div>
    </ToolContext.Provider>
  );
}

export function ToolHeader({
  title,
  state = "complete",
  meta,
  className,
}: {
  title: string;
  state?: ToolState;
  meta?: string;
  className?: string;
}) {
  const { open, setOpen } = useContext(ToolContext);
  return (
    <button
      type="button"
      onClick={() => setOpen(!open)}
      className={cn(
        "flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-[11px] transition-colors hover:bg-bg-hover",
        className,
      )}
    >
      <span className="flex min-w-0 items-center gap-2">
        {state === "running" ? (
          <SpinnerGap className="h-3.5 w-3.5 shrink-0 animate-spin text-accent" />
        ) : state === "error" ? (
          <XCircle className="h-3.5 w-3.5 shrink-0 text-status-danger" weight="fill" />
        ) : (
          <Wrench className="h-3.5 w-3.5 shrink-0 text-fg-subtle" />
        )}
        <Shimmer
          active={state === "running"}
          className="truncate font-mono text-fg"
        >
          {title}
        </Shimmer>
        {state === "complete" && (
          <CheckCircle className="h-3 w-3 shrink-0 text-status-ok" weight="fill" />
        )}
        {state === "error" && (
          <Badge variant="danger" className="py-0 text-[9px]">
            err
          </Badge>
        )}
      </span>
      <span className="flex shrink-0 items-center gap-2">
        {meta && (
          <span className="font-mono text-[10px] text-fg-subtle">{meta}</span>
        )}
        <CaretDown
          className={cn(
            "h-3.5 w-3.5 text-fg-muted transition-transform duration-200",
            open && "rotate-180",
          )}
        />
      </span>
    </button>
  );
}

export function ToolContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  const { open } = useContext(ToolContext);
  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div
          key="tool-content"
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: "auto", opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={COLLAPSE_TRANSITION}
          className="overflow-hidden"
        >
          <div
            className={cn(
              "flex flex-col gap-2 border-t border-border bg-bg-base p-3",
              className,
            )}
          >
            {children}
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

export function ToolInput({
  label,
  value,
}: {
  label: string;
  value: string;
}) {
  return (
    <div className="flex flex-col gap-1">
      <div className="text-[10px] font-semibold uppercase tracking-wider text-fg-subtle">
        {label}
      </div>
      <pre className="max-h-40 overflow-y-auto whitespace-pre-wrap break-words rounded border border-border bg-bg-surface p-2 font-mono text-[11px] leading-relaxed text-fg thin-scroll">
        {value}
      </pre>
    </div>
  );
}

export function ToolOutput({
  label,
  value,
  error = false,
}: {
  label: string;
  value: string;
  error?: boolean;
}) {
  return (
    <div className="flex flex-col gap-1">
      <div
        className={cn(
          "text-[10px] font-semibold uppercase tracking-wider",
          error ? "text-status-danger" : "text-fg-subtle",
        )}
      >
        {label}
      </div>
      <pre
        className={cn(
          "max-h-72 overflow-y-auto whitespace-pre-wrap break-words rounded border p-2 font-mono text-[11px] leading-relaxed thin-scroll",
          error
            ? "border-status-danger/35 bg-status-danger-soft text-status-danger"
            : "border-border bg-bg-surface text-fg-muted",
        )}
      >
        {value}
      </pre>
    </div>
  );
}
