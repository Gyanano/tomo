import { createContext, useContext, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { CaretDown, ListChecks } from "@phosphor-icons/react";
import { COLLAPSE_TRANSITION } from "@/lib/motion";
import { cn } from "@/lib/utils";

const PlanContext = createContext<{ open: boolean; setOpen: (v: boolean) => void }>({
  open: true,
  setOpen: () => {},
});

export function Plan({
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
    <PlanContext.Provider value={{ open, setOpen }}>
      <div
        className={cn(
          "overflow-hidden rounded-lg border border-border-strong bg-bg-surface",
          className,
        )}
      >
        {children}
      </div>
    </PlanContext.Provider>
  );
}

export function PlanHeader({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "flex items-center justify-between gap-2 bg-bg-elevated/60 px-3.5 py-2.5",
        className,
      )}
    >
      <div className="flex min-w-0 items-start gap-2">{children}</div>
    </div>
  );
}

export function PlanTitle({ children }: { children: ReactNode }) {
  return (
    <div className="flex items-center gap-1.5 text-xs font-semibold text-fg">
      <ListChecks className="h-3.5 w-3.5 shrink-0 text-accent" />
      <span className="truncate">{children}</span>
    </div>
  );
}

export function PlanDescription({ children }: { children: ReactNode }) {
  return (
    <div className="mt-0.5 text-[11px] leading-snug text-fg-muted">
      {children}
    </div>
  );
}

export function PlanTrigger({ className }: { className?: string }) {
  const { open, setOpen } = useContext(PlanContext);
  return (
    <button
      type="button"
      onClick={() => setOpen(!open)}
      aria-expanded={open}
      className={cn(
        "inline-flex h-6 w-6 shrink-0 items-center justify-center rounded text-fg-muted transition-colors hover:bg-bg-hover hover:text-fg",
        className,
      )}
    >
      <CaretDown
        className={cn(
          "h-3.5 w-3.5 transition-transform duration-200",
          open && "rotate-180",
        )}
      />
    </button>
  );
}

export function PlanContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  const { open } = useContext(PlanContext);
  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div
          key="plan-body"
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: "auto", opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={COLLAPSE_TRANSITION}
          className="overflow-hidden"
        >
          <div
            className={cn(
              "border-t border-border px-3.5 py-2.5 text-xs leading-relaxed text-fg-muted",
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
