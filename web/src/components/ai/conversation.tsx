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
  resetKey,
}: {
  className?: string;
  children: ReactNode;
  /** A new value shows the newest message: another conversation, or something the reader sent. */
  resetKey?: string | number | null;
}) {
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const [isAtBottom, setIsAtBottom] = useState(true);
  // Follows the newest content until the reader scrolls up, and again once they return.
  const followRef = useRef(true);
  const lastTopRef = useRef(0);
  const lastHeightRef = useRef(0);

  const checkPosition = useCallback(() => {
    const el = viewportRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    // Content can grow before the event of our own scrolling arrives. Only a move upwards means
    // that the reader wants to stay where they are, unless the browser made it because the
    // content changed its height.
    if (distance < 72) followRef.current = true;
    else if (
      el.scrollTop < lastTopRef.current - 2 &&
      el.scrollHeight === lastHeightRef.current
    )
      followRef.current = false;
    lastTopRef.current = el.scrollTop;
    lastHeightRef.current = el.scrollHeight;
    setIsAtBottom(followRef.current || distance < 72);
  }, []);

  const scrollToBottom = useCallback((behavior: ScrollBehavior = "smooth") => {
    const el = viewportRef.current;
    if (!el) return;
    followRef.current = true;
    el.scrollTo({ top: el.scrollHeight, behavior });
    setIsAtBottom(true);
  }, []);

  // Open at the latest message, without scrolling through the history first.
  useLayoutEffect(() => {
    const el = viewportRef.current;
    followRef.current = true;
    setIsAtBottom(true);
    if (el) el.scrollTop = el.scrollHeight;
  }, [resetKey]);

  // Logs, Markdown and images arrive after the first render and change the height.
  useEffect(() => {
    const el = viewportRef.current;
    const content = contentRef.current;
    if (!el || !content) return;
    const observer = new ResizeObserver(() => {
      if (followRef.current) el.scrollTop = el.scrollHeight;
      lastTopRef.current = el.scrollTop;
      lastHeightRef.current = el.scrollHeight;
    });
    observer.observe(content);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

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
          <div ref={contentRef}>{children}</div>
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
