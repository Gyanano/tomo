import { createContext, useContext, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  CaretDown,
  CheckCircle,
  Circle,
  SpinnerGap,
  XCircle,
} from "@phosphor-icons/react";
import { COLLAPSE_TRANSITION } from "@/lib/motion";
import { cn } from "@/lib/utils";

const CoTContext = createContext<{ open: boolean; setOpen: (v: boolean) => void }>(
  { open: false, setOpen: () => {} },
);

export function ChainOfThought({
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
    <CoTContext.Provider value={{ open, setOpen }}>
      <div
        className={cn(
          "overflow-hidden rounded-lg border border-border bg-bg-surface/70",
          className,
        )}
      >
        {children}
      </div>
    </CoTContext.Provider>
  );
}

export function ChainOfThoughtHeader({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  const { open, setOpen } = useContext(CoTContext);
  return (
    <button
      type="button"
      onClick={() => setOpen(!open)}
      className={cn(
        "flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-[11px] font-medium text-fg-muted transition-colors hover:bg-bg-hover hover:text-fg",
        className,
      )}
    >
      <span className="flex min-w-0 items-center gap-2 truncate">{children}</span>
      <CaretDown
        className={cn(
          "h-3.5 w-3.5 shrink-0 text-fg-subtle transition-transform duration-200",
          open && "rotate-180",
        )}
      />
    </button>
  );
}

export function ChainOfThoughtContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  const { open } = useContext(CoTContext);
  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div
          key="cot-content"
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: "auto", opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={COLLAPSE_TRANSITION}
          className="overflow-hidden"
        >
          <div
            className={cn(
              "flex flex-col gap-2 border-t border-border bg-bg-base/50 px-3 py-2.5",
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

export function ChainOfThoughtStep({
  status = "complete",
  label,
  description,
  className,
}: {
  status?: "complete" | "active" | "pending" | "error";
  label: string;
  description?: string;
  className?: string;
}) {
  return (
    <div className={cn("flex items-start gap-2 text-[11px]", className)}>
      {status === "complete" ? (
        <CheckCircle
          className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-ok"
          weight="fill"
        />
      ) : status === "active" ? (
        <SpinnerGap className="mt-0.5 h-3.5 w-3.5 shrink-0 animate-spin text-accent" />
      ) : status === "error" ? (
        <XCircle
          className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-danger"
          weight="fill"
        />
      ) : (
        <Circle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-subtle" />
      )}
      <div className="min-w-0 flex-1">
        <div
          className={cn(
            "truncate font-medium",
            status === "pending"
              ? "text-fg-subtle"
              : status === "error"
                ? "text-status-danger"
                : "text-fg",
          )}
        >
          {label}
        </div>
        {description && (
          <div
            className={cn(
              "font-mono text-[10px]",
              status === "error"
                ? "whitespace-pre-wrap break-words text-status-danger"
                : "truncate text-fg-muted",
            )}
          >
            {description}
          </div>
        )}
      </div>
    </div>
  );
}
