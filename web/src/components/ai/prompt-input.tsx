import {
  forwardRef,
  useEffect,
  useRef,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
  type TextareaHTMLAttributes,
} from "react";
import {
  ArrowUp,
  Lock,
  SpinnerGap,
  Stop,
  WarningCircle,
} from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";

export type PromptSubmitStatus = "ready" | "submitted" | "streaming" | "error";

export function PromptInput({
  onSubmit,
  className,
  children,
}: {
  onSubmit: () => void;
  className?: string;
  children: ReactNode;
}) {
  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    onSubmit();
  };

  return (
    <form
      onSubmit={handleSubmit}
      className={cn(
        "flex flex-col rounded-3xl border border-border bg-card shadow-sm px-4 pt-3 pb-2.5 transition-colors focus-within:border-border-strong",
        className,
      )}
    >
      {children}
    </form>
  );
}

export const PromptInputTextarea = forwardRef<
  HTMLTextAreaElement,
  TextareaHTMLAttributes<HTMLTextAreaElement> & {
    onSubmitShortcut?: () => void;
  }
>(function PromptInputTextarea(
  { className, onSubmitShortcut, value, onKeyDown, ...props },
  forwardedRef,
) {
  const innerRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    const el = innerRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(168, Math.max(36, el.scrollHeight))}px`;
  }, [value]);

  const handleKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    onKeyDown?.(e);
    if (e.defaultPrevented || e.nativeEvent.isComposing) return;
    if (e.key === "Enter" && (!e.shiftKey || e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      onSubmitShortcut?.();
    }
  };

  return (
    <textarea
      ref={(node) => {
        innerRef.current = node;
        if (typeof forwardedRef === "function") {
          forwardedRef(node);
        } else if (forwardedRef) {
          forwardedRef.current = node;
        }
      }}
      value={value}
      rows={1}
      onKeyDown={handleKeyDown}
      className={cn(
        "max-h-[168px] min-h-[50px] w-full resize-none bg-transparent px-0 py-0.5 text-sm leading-relaxed text-fg placeholder:text-fg-subtle outline-none disabled:cursor-not-allowed disabled:opacity-50 thin-scroll",
        className,
      )}
      {...props}
    />
  );
});

export function PromptInputToolbar({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("mt-2 flex items-end justify-between gap-2", className)}>
      {children}
    </div>
  );
}

export function PromptInputTools({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn("flex min-w-0 flex-wrap items-center gap-1.5", className)}
    >
      {children}
    </div>
  );
}

export function PromptInputSubmit({
  status = "ready",
  disabled = false,
  locked = false,
  onStop,
  ariaLabel,
  className,
}: {
  status?: PromptSubmitStatus;
  disabled?: boolean;
  locked?: boolean;
  onStop?: () => void;
  ariaLabel: string;
  className?: string;
}) {
  const isStreaming = status === "streaming";
  const isSubmitted = status === "submitted";
  const isError = status === "error";

  if (isStreaming && onStop) {
    return (
      <Button
        type="button"
        variant="danger"
        size="icon"
        onClick={onStop}
        aria-label={ariaLabel}
        className={cn("h-8 w-8 rounded-full", className)}
      >
        <Stop className="h-3.5 w-3.5" weight="fill" />
      </Button>
    );
  }

  return (
    <Button
      type="submit"
      variant={isError ? "danger" : "default"}
      size="icon"
      disabled={disabled || isSubmitted}
      aria-label={ariaLabel}
      className={cn("h-8 w-8 rounded-full", className)}
    >
      {isSubmitted ? (
        <SpinnerGap className="h-3.5 w-3.5 animate-spin" />
      ) : locked ? (
        <Lock className="h-3.5 w-3.5" />
      ) : isError ? (
        <WarningCircle className="h-3.5 w-3.5" />
      ) : (
        <ArrowUp className="h-3.5 w-3.5" weight="bold" />
      )}
    </Button>
  );
}
