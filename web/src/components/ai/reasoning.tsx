import {
  createContext,
  useContext,
  useEffect,
  useState,
  type ReactNode,
} from "react";
import { AnimatePresence, motion } from "motion/react";
import { Brain, CaretDown } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { COLLAPSE_TRANSITION } from "@/lib/motion";
import { cn } from "@/lib/utils";
import { SafeMarkdown } from "./message";
import { Shimmer } from "./shimmer";

interface ReasoningContextValue {
  open: boolean;
  setOpen: (v: boolean) => void;
  isStreaming: boolean;
  elapsedSec: number;
}

const ReasoningContext = createContext<ReasoningContextValue | null>(null);

export function Reasoning({
  isStreaming = false,
  defaultOpen = false,
  startedAtMs,
  className,
  children,
}: {
  isStreaming?: boolean;
  defaultOpen?: boolean;
  startedAtMs?: number;
  className?: string;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(isStreaming ? true : defaultOpen);
  const [elapsedSec, setElapsedSec] = useState(() =>
    startedAtMs ? Math.max(0, Math.floor((Date.now() - startedAtMs) / 1000)) : 0,
  );

  // Auto-collapse smoothly when streaming finishes.
  useEffect(() => {
    if (!isStreaming) {
      setOpen(false);
    }
  }, [isStreaming]);

  useEffect(() => {
    if (!isStreaming) return;
    const base = startedAtMs ?? Date.now();
    const tick = () => setElapsedSec(Math.max(0, Math.floor((Date.now() - base) / 1000)));
    tick();
    const id = window.setInterval(tick, 1000);
    return () => window.clearInterval(id);
  }, [isStreaming, startedAtMs]);

  return (
    <ReasoningContext.Provider value={{ open, setOpen, isStreaming, elapsedSec }}>
      <div
        className={cn(
          "overflow-hidden rounded-md border border-border bg-bg-surface/80",
          className,
        )}
      >
        {children}
      </div>
    </ReasoningContext.Provider>
  );
}

export function ReasoningTrigger({
  title,
  className,
}: {
  title?: string;
  className?: string;
}) {
  const { t } = useI18n();
  const ctx = useContext(ReasoningContext);
  if (!ctx) return null;

  const label = ctx.isStreaming
    ? t("ai.reasoningActive", { sec: ctx.elapsedSec })
    : title || t("ai.reasoningDone");

  return (
    <button
      type="button"
      onClick={() => ctx.setOpen(!ctx.open)}
      className={cn(
        "flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-[11px] font-medium text-fg-muted transition-colors hover:bg-bg-hover hover:text-fg",
        className,
      )}
    >
      <span className="flex min-w-0 items-center gap-2">
        <Brain className="h-3.5 w-3.5 shrink-0 text-accent" />
        <Shimmer active={ctx.isStreaming} className="truncate">
          {label}
        </Shimmer>
      </span>
      <CaretDown
        className={cn(
          "h-3.5 w-3.5 shrink-0 text-fg-subtle transition-transform duration-200",
          ctx.open && "rotate-180",
        )}
      />
    </button>
  );
}

export function ReasoningContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  const ctx = useContext(ReasoningContext);
  if (!ctx) return null;

  return (
    <AnimatePresence initial={false}>
      {ctx.open && (
        <motion.div
          key="reasoning-body"
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: "auto", opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={COLLAPSE_TRANSITION}
          className="overflow-hidden"
        >
          <div
            className={cn(
              "max-h-64 overflow-y-auto break-words border-t border-border bg-bg-base/70 px-3 py-2.5 text-xs leading-relaxed text-fg-muted thin-scroll",
              className,
            )}
          >
            {typeof children === "string" ? (
              <SafeMarkdown text={children} />
            ) : (
              children
            )}
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
