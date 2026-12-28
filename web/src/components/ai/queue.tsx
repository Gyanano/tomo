import { createContext, useContext, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { CaretDown } from "@phosphor-icons/react";
import { COLLAPSE_TRANSITION } from "@/lib/motion";
import { cn } from "@/lib/utils";

export function Queue({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return <div className={cn("flex flex-col gap-2.5", className)}>{children}</div>;
}

const QueueSectionContext = createContext<{
  open: boolean;
  setOpen: (v: boolean) => void;
}>({ open: true, setOpen: () => {} });

export function QueueSection({
  defaultOpen = true,
  className,
  children,
}: {
  defaultOpen?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <QueueSectionContext.Provider value={{ open, setOpen }}>
      <div className={cn("flex flex-col gap-0.5", className)}>{children}</div>
    </QueueSectionContext.Provider>
  );
}

export function QueueSectionTrigger({
  label,
  count,
  className,
}: {
  label: string;
  count: number;
  className?: string;
}) {
  const { open, setOpen } = useContext(QueueSectionContext);
  return (
    <button
      type="button"
      onClick={() => setOpen(!open)}
      className={cn(
        "flex w-full items-center justify-between gap-2 rounded px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-subtle transition-colors hover:bg-bg-hover/60 hover:text-fg-muted",
        className,
      )}
    >
      <span className="flex items-center gap-1">
        <CaretDown
          className={cn(
            "h-3 w-3 transition-transform duration-150",
            !open && "-rotate-90",
          )}
        />
        <span>{label}</span>
      </span>
      <span className="font-mono">{count}</span>
    </button>
  );
}

export function QueueSectionContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  const { open } = useContext(QueueSectionContext);
  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div
          key="queue-body"
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: "auto", opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={COLLAPSE_TRANSITION}
          className={cn("overflow-hidden", className)}
        >
          {children}
        </motion.div>
      )}
    </AnimatePresence>
  );
}

export function QueueList({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return <div className={cn("flex flex-col gap-0.5", className)}>{children}</div>;
}

export function QueueItem({
  selected = false,
  onClick,
  className,
  children,
  type = "button",
  ...props
}: React.ComponentPropsWithRef<"button"> & {
  selected?: boolean;
}) {
  return (
    <button
      type={type}
      onClick={onClick}
      className={cn(
        "press-scale flex w-full flex-col gap-1 rounded-md border px-2.5 py-2 text-left",
        selected
          ? "border-border-strong bg-bg-elevated text-fg"
          : "border-transparent text-fg-muted hover:bg-bg-hover hover:text-fg",
        className,
      )}
      {...props}
    >
      {children}
    </button>
  );
}

export function QueueItemIndicator({
  tone = "neutral",
  className,
}: {
  tone?: "ok" | "warn" | "info" | "danger" | "neutral";
  className?: string;
}) {
  return (
    <span
      className={cn(
        "inline-block h-1.5 w-1.5 shrink-0 rounded-full",
        tone === "ok" && "bg-status-ok",
        tone === "warn" && "bg-status-warn",
        tone === "info" && "bg-accent",
        tone === "danger" && "bg-status-danger",
        tone === "neutral" && "bg-fg-subtle",
        className,
      )}
    />
  );
}
