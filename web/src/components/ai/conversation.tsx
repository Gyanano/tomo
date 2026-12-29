import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { AnimatePresence, motion } from "motion/react";
import { ArrowDown } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { SPRING_SNAPPY } from "@/lib/motion";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";

interface ConversationContextValue {
  isAtBottom: boolean;
  scrollToBottom: (behavior?: ScrollBehavior) => void;
  viewportRef: React.RefObject<HTMLDivElement | null>;
}

const ConversationContext = createContext<ConversationContextValue | null>(
  null,
);

export function useConversation() {
  const ctx = useContext(ConversationContext);
  if (!ctx) {
    throw new Error("useConversation must be used inside <Conversation>");
  }
  return ctx;
}

export function Conversation({
  className,
  children,
  itemCount = 0,
  autoStick = true,
}: {
  className?: string;
  children: ReactNode;
  itemCount?: number;
  autoStick?: boolean;
}) {
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [isAtBottom, setIsAtBottom] = useState(true);

  const checkPosition = useCallback(() => {
    const el = viewportRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    setIsAtBottom(distance < 72);
  }, []);

  const scrollToBottom = useCallback((behavior: ScrollBehavior = "smooth") => {
    const el = viewportRef.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight, behavior });
    setIsAtBottom(true);
  }, []);

  // Open at the latest message, without scrolling through the history first.
  useLayoutEffect(() => {
    const el = viewportRef.current;
    if (autoStick && el) el.scrollTop = el.scrollHeight;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (autoStick && isAtBottom) {
      scrollToBottom("smooth");
    }
  }, [itemCount, autoStick, isAtBottom, scrollToBottom]);

  return (
    <ConversationContext.Provider
      value={{ isAtBottom, scrollToBottom, viewportRef }}
    >
      <div className={cn("relative flex min-h-0 flex-1 flex-col", className)}>
        <div
          ref={viewportRef}
          onScroll={checkPosition}
          className="min-h-0 flex-1 overflow-y-auto thin-scroll"
        >
          {children}
        </div>
      </div>
    </ConversationContext.Provider>
  );
}

export function ConversationContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "mx-auto flex w-full max-w-3xl flex-col gap-5 px-4 py-6",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function ConversationEmptyState({
  icon,
  title,
  description,
  className,
}: {
  icon?: ReactNode;
  title: string;
  description?: string;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex flex-col items-center justify-center gap-2 px-4 py-8 text-center",
        className,
      )}
    >
      {icon && (
        <div className="mb-2 grid h-10 w-10 place-items-center rounded-xl bg-secondary text-foreground">
          {icon}
        </div>
      )}
      <div className="text-lg font-medium tracking-tight text-fg">{title}</div>
      {description && (
        <div className="max-w-sm text-balance text-sm leading-relaxed text-fg-muted">
          {description}
        </div>
      )}
    </div>
  );
}

export function ConversationScrollButton({
  className,
}: {
  className?: string;
}) {
  const { t } = useI18n();
  const { isAtBottom, scrollToBottom } = useConversation();

  return (
    <AnimatePresence>
      {!isAtBottom && (
        <motion.div
          key="scroll-bottom"
          initial={{ opacity: 0, y: 8, scale: 0.94 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: 6, scale: 0.95 }}
          transition={SPRING_SNAPPY}
          className={cn(
            "pointer-events-auto absolute bottom-3 left-1/2 z-20 -translate-x-1/2",
            className,
          )}
        >
          <Button
            variant="secondary"
            size="sm"
            onClick={() => scrollToBottom("smooth")}
            className="rounded-full border-border-strong bg-bg-surface/95 px-3 shadow-panel backdrop-blur-sm"
            aria-label={t("ai.jumpToLatest")}
          >
            <ArrowDown className="h-3.5 w-3.5" />
            <span>{t("ai.jumpToLatest")}</span>
          </Button>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
