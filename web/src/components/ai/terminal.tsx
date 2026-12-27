import { createContext, useContext, useState, type ReactNode } from "react";
import { Check, Copy, TerminalWindow } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn, copyText } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

const TerminalContext = createContext<{ output: string }>({ output: "" });

export function Terminal({
  output,
  status = "neutral",
  className,
  children,
}: {
  output: string;
  status?: "ok" | "error" | "neutral";
  className?: string;
  children: ReactNode;
}) {
  return (
    <TerminalContext.Provider value={{ output }}>
      <div
        className={cn(
          "overflow-hidden rounded-lg border bg-bg-base",
          status === "ok" && "border-status-ok/35",
          status === "error" && "border-status-danger/35",
          status === "neutral" && "border-border",
          className,
        )}
      >
        {children}
      </div>
    </TerminalContext.Provider>
  );
}

export function TerminalHeader({
  title,
  exitCode,
  meta,
  children,
  className,
}: {
  title: string;
  exitCode?: number | null;
  meta?: string;
  children?: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex items-center justify-between gap-2 border-b border-border bg-bg-elevated/80 px-3 py-1.5",
        className,
      )}
    >
      <div className="flex min-w-0 items-center gap-2">
        <TerminalWindow className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
        <span className="truncate font-mono text-[11px] font-medium text-fg">
          {title}
        </span>
        {typeof exitCode === "number" && (
          <Badge variant={exitCode === 0 ? "ok" : "danger"} className="font-mono text-[9px]">
            exit {exitCode}
          </Badge>
        )}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {meta && (
          <span className="font-mono text-[10px] text-fg-subtle">{meta}</span>
        )}
        {children}
      </div>
    </div>
  );
}

export function TerminalContent({
  outputOverride,
  className,
}: {
  outputOverride?: string;
  className?: string;
}) {
  const ctx = useContext(TerminalContext);
  return (
    <pre
      className={cn(
        "max-h-72 overflow-x-auto overflow-y-auto whitespace-pre-wrap break-words p-3 font-mono text-[11px] leading-relaxed text-fg-muted thin-scroll",
        className,
      )}
    >
      {outputOverride ?? ctx.output}
    </pre>
  );
}

export function TerminalCopyButton({ className }: { className?: string }) {
  const { t } = useI18n();
  const ctx = useContext(TerminalContext);
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    const ok = await copyText(ctx.output);
    if (ok) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  };

  return (
    <Button
      variant="ghost"
      size="icon-sm"
      className={cn("h-6 w-6", className)}
      onClick={() => void handleCopy()}
      aria-label={copied ? t("ai.copied") : t("ai.copy")}
      title={copied ? t("ai.copied") : t("ai.copy")}
    >
      {copied ? (
        <Check className="h-3.5 w-3.5 text-status-ok" />
      ) : (
        <Copy className="h-3.5 w-3.5 text-fg-muted" />
      )}
    </Button>
  );
}
