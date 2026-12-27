import { createContext, useContext, useState, type ReactNode } from "react";
import { Check, Copy } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn, copyText } from "@/lib/utils";
import { Button } from "@/components/ui/button";

const CodeBlockContext = createContext<{ code: string }>({ code: "" });

export function CodeBlock({
  code,
  language,
  className,
  children,
}: {
  code: string;
  language?: string;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <CodeBlockContext.Provider value={{ code }}>
      <div
        className={cn(
          "overflow-hidden rounded-md border border-border bg-bg-base text-fg",
          className,
        )}
      >
        {children ?? (
          <CodeBlockHeader language={language}>
            <CodeBlockCopyButton />
          </CodeBlockHeader>
        )}
        <pre className="max-h-96 overflow-x-auto overflow-y-auto p-3 font-mono text-[11px] leading-relaxed text-fg thin-scroll">
          <code>{code}</code>
        </pre>
      </div>
    </CodeBlockContext.Provider>
  );
}

export function CodeBlockHeader({
  language,
  className,
  children,
}: {
  language?: string;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <div
      className={cn(
        "flex items-center justify-between gap-2 border-b border-border bg-bg-elevated/80 px-2.5 py-1.5",
        className,
      )}
    >
      <span className="font-mono text-[10px] font-medium uppercase tracking-wider text-fg-subtle">
        {language || "text"}
      </span>
      <div className="flex items-center gap-1">{children}</div>
    </div>
  );
}

export function CodeBlockCopyButton({
  codeOverride,
  className,
}: {
  codeOverride?: string;
  className?: string;
}) {
  const { t } = useI18n();
  const ctx = useContext(CodeBlockContext);
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    const ok = await copyText(codeOverride ?? ctx.code);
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
