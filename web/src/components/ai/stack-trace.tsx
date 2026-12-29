import {
  createContext,
  useContext,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import {
  CaretDown,
  Check,
  Copy,
  WarningCircle,
} from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn, copyText } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";

export interface ParsedStackTrace {
  errorType: string;
  errorMessage: string;
  frames: string[];
  raw: string;
}

export function parseStackTrace(rawTrace: string): ParsedStackTrace {
  const raw = rawTrace.trim();
  if (!raw) {
    return {
      errorType: "Error",
      errorMessage: "",
      frames: [],
      raw: "",
    };
  }

  // Match kernel verification format:
  // `Verification ended with InfraError: outcome=InfraError, env=..., detail=...`
  const verifyMatch = /^Verification ended with ([A-Za-z0-9_]+):\s*(.+)$/s.exec(raw);
  if (verifyMatch) {
    const errorType = verifyMatch[1];
    const body = verifyMatch[2].trim();
    const detailIdx = body.indexOf("detail=");
    const summaryMsg =
      detailIdx >= 0 ? body.slice(detailIdx + "detail=".length).trim() : body;
    const frames = body
      .split(/,\s+(?=[a-zA-Z_][a-zA-Z0-9_]*=)|\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    return {
      errorType,
      errorMessage: summaryMsg,
      frames,
      raw,
    };
  }

  const lines = raw.split(/\r?\n/).map((l) => l.trimEnd());
  const first = (lines[0] ?? "").trim();
  const typedMatch = /^([A-Za-z][A-Za-z0-9_.:]*(?:Error|Exception|Failure|Panic)):\s*(.+)$/.exec(first);
  if (typedMatch) {
    return {
      errorType: typedMatch[1],
      errorMessage: typedMatch[2].trim(),
      frames: lines.slice(1).filter((l) => l.trim().length > 0),
      raw,
    };
  }

  return {
    errorType: "Error",
    errorMessage: first,
    frames: lines.slice(1).filter((l) => l.trim().length > 0),
    raw,
  };
}

interface StackTraceContextValue {
  parsed: ParsedStackTrace;
  open: boolean;
  setOpen: (open: boolean) => void;
}

const StackTraceContext = createContext<StackTraceContextValue | null>(null);

function useStackTraceContext(): StackTraceContextValue {
  const ctx = useContext(StackTraceContext);
  if (!ctx) {
    throw new Error("StackTrace sub-components must be rendered inside <StackTrace>");
  }
  return ctx;
}

export function StackTrace({
  trace,
  defaultOpen = false,
  className,
  children,
}: {
  trace: string;
  defaultOpen?: boolean;
  className?: string;
  children?: ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const parsed = useMemo(() => parseStackTrace(trace), [trace]);
  const value = useMemo<StackTraceContextValue>(
    () => ({ parsed, open, setOpen }),
    [parsed, open],
  );

  return (
    <StackTraceContext.Provider value={value}>
      <Collapsible open={open} onOpenChange={setOpen}>
        <div
          data-testid="error-stack-trace"
          className={cn(
            "overflow-hidden rounded-lg border border-status-danger/35 bg-bg-base",
            className,
          )}
        >
          {children ?? (
            <>
              <StackTraceHeader>
                <StackTraceError>
                  <StackTraceErrorType />
                  <StackTraceErrorMessage />
                </StackTraceError>
                <StackTraceActions>
                  <StackTraceCopyButton />
                  <StackTraceExpandButton />
                </StackTraceActions>
              </StackTraceHeader>
              <StackTraceContent>
                <StackTraceFrames />
              </StackTraceContent>
            </>
          )}
        </div>
      </Collapsible>
    </StackTraceContext.Provider>
  );
}

export function StackTraceHeader({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "flex items-center justify-between gap-2 bg-status-danger-soft/40 px-3 py-2",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function StackTraceError({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("flex min-w-0 flex-1 items-center gap-2", className)}>
      <WarningCircle
        className="h-3.5 w-3.5 shrink-0 text-status-danger"
        weight="fill"
      />
      <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-1.5 gap-y-0.5 text-xs">
        {children}
      </div>
    </div>
  );
}

export function StackTraceErrorType({ className }: { className?: string }) {
  const { parsed } = useStackTraceContext();
  return (
    <span
      className={cn(
        "shrink-0 font-mono text-[11px] font-semibold text-status-danger",
        className,
      )}
    >
      {parsed.errorType}
    </span>
  );
}

export function StackTraceErrorMessage({
  className,
  override,
}: {
  className?: string;
  override?: string;
}) {
  const { parsed } = useStackTraceContext();
  const msg = override ?? parsed.errorMessage;
  if (!msg) return null;
  return (
    <span
      className={cn("min-w-0 truncate text-[11px] text-fg-muted", className)}
      title={msg}
    >
      {msg}
    </span>
  );
}

export function StackTraceActions({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("flex shrink-0 items-center gap-0.5", className)}>
      {children}
    </div>
  );
}

export function StackTraceCopyButton({ className }: { className?: string }) {
  const { t } = useI18n();
  const { parsed } = useStackTraceContext();
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    const ok = await copyText(parsed.raw);
    if (ok) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  };

  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-sm"
      onClick={() => void handleCopy()}
      aria-label={copied ? t("ai.copied") : t("ai.copy")}
      title={copied ? t("ai.copied") : t("ai.copy")}
      className={cn("h-6 w-6 text-fg-muted hover:text-fg", className)}
    >
      {copied ? (
        <Check className="h-3.5 w-3.5 text-status-ok" />
      ) : (
        <Copy className="h-3.5 w-3.5" />
      )}
    </Button>
  );
}

export function StackTraceExpandButton({ className }: { className?: string }) {
  const { t } = useI18n();
  const { open } = useStackTraceContext();
  return (
    <CollapsibleTrigger asChild>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        aria-label={open ? t("ai.traceCollapse") : t("ai.traceExpand")}
        title={open ? t("ai.traceCollapse") : t("ai.traceExpand")}
        className={cn("h-6 w-6 text-fg-muted hover:text-fg", className)}
      >
        <CaretDown
          className={cn(
            "h-3.5 w-3.5 transition-transform duration-150",
            !open && "-rotate-90",
          )}
        />
      </Button>
    </CollapsibleTrigger>
  );
}

export function StackTraceContent({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <CollapsibleContent>
      <div
        className={cn(
          "border-t border-border/80 bg-bg-surface/40 px-3 py-2",
          className,
        )}
      >
        {children}
      </div>
    </CollapsibleContent>
  );
}

export function StackTraceFrames({ className }: { className?: string }) {
  const { parsed } = useStackTraceContext();
  const lines = parsed.frames.length > 0 ? parsed.frames : [parsed.raw];
  return (
    <pre
      className={cn(
        "max-h-60 overflow-x-auto overflow-y-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-fg-muted thin-scroll",
        className,
      )}
    >
      {lines.join("\n")}
    </pre>
  );
}
