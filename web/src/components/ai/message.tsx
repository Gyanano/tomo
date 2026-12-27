import { Separator } from "@/components/ui/separator";
import { Badge } from "@/components/ui/badge";
import { Fragment, useState, type ReactNode } from "react";
import { CaretLeft, CaretRight, Check, Copy } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import { cn, copyText } from "@/lib/utils";
import { BotAvatar } from "@/components/BotAvatar";
import { Button } from "@/components/ui/button";
import { CodeBlock } from "./code-block";

export function MessageDivider({ children }: { children: ReactNode }) {
  return (
    <div className="flex w-full items-center gap-3 py-1">
      <Separator className="flex-1" />
      <Badge className="max-w-[88%] flex-wrap justify-center gap-2 whitespace-normal rounded-full border-transparent bg-transparent text-center text-xs font-normal text-muted-foreground">
        {children}
      </Badge>
      <Separator className="flex-1" />
    </div>
  );
}

export function Message({
  from = "assistant",
  className,
  children,
}: {
  from?: "user" | "assistant" | "system";
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      data-role={from}
      className={cn(
        "group/msg flex w-full gap-2.5",
        from === "user" && "flex-row-reverse",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function MessageAvatar({
  variant,
  label,
  size = 24,
  className,
}: {
  variant?: string | null;
  label?: string;
  size?: number;
  className?: string;
}) {
  return (
    <div className={cn("mt-0.5 shrink-0", className)}>
      <BotAvatar avatar={variant} size={size} label={label} />
    </div>
  );
}

export function MessageContent({
  from = "assistant",
  text,
  className,
  children,
}: {
  from?: "user" | "assistant" | "system";
  text?: string;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <div
      className={cn(
        "min-w-0 max-w-full text-sm leading-relaxed text-foreground [overflow-wrap:anywhere]",
        from === "user"
          ? "max-w-[85%] rounded-3xl bg-secondary px-4 py-2.5"
          : "flex-1",
        className,
      )}
    >
      {children ?? (text ? <SafeMarkdown text={text} /> : null)}
    </div>
  );
}

export function MessageActions({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "mt-1.5 flex items-center gap-1 opacity-0 transition-opacity group-hover/msg:opacity-100 focus-within:opacity-100",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function MessageAction({
  label,
  onClick,
  children,
  className,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
  className?: string;
}) {
  return (
    <Button
      variant="ghost"
      size="icon-sm"
      className={cn("h-6 w-6", className)}
      onClick={onClick}
      aria-label={label}
      title={label}
    >
      {children}
    </Button>
  );
}

export function MessageCopyAction({ text }: { text: string }) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    const ok = await copyText(text);
    if (ok) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }
  };

  return (
    <MessageAction
      label={copied ? t("ai.copied") : t("ai.copy")}
      onClick={() => void handleCopy()}
    >
      {copied ? (
        <Check className="h-3.5 w-3.5 text-status-ok" />
      ) : (
        <Copy className="h-3.5 w-3.5" />
      )}
    </MessageAction>
  );
}

export function MessageBranch({
  currentIndex,
  total,
  onChange,
  label,
  className,
}: {
  currentIndex: number;
  total: number;
  onChange: (nextIndex: number) => void;
  label?: string;
  className?: string;
}) {
  const { t } = useI18n();
  if (total <= 1) return null;

  return (
    <div
      className={cn(
        "inline-flex items-center gap-0.5 rounded-md border border-border bg-bg-elevated p-0.5 text-[10px] text-fg-muted",
        className,
      )}
    >
      <Button
        variant="ghost"
        size="icon-sm"
        className="h-5 w-5"
        disabled={currentIndex <= 0}
        onClick={() => onChange(Math.max(0, currentIndex - 1))}
        aria-label={t("ai.branchPrev")}
      >
        <CaretLeft className="h-3 w-3" />
      </Button>
      <span className="px-1.5 font-mono text-[10px] text-fg">
        {currentIndex + 1}/{total}
        {label ? ` ${label}` : ""}
      </span>
      <Button
        variant="ghost"
        size="icon-sm"
        className="h-5 w-5"
        disabled={currentIndex >= total - 1}
        onClick={() => onChange(Math.min(total - 1, currentIndex + 1))}
        aria-label={t("ai.branchNext")}
      >
        <CaretRight className="h-3 w-3" />
      </Button>
    </div>
  );
}

type MdBlock =
  | { kind: "code"; lang: string; content: string }
  | { kind: "heading"; level: number; content: string }
  | { kind: "list"; items: string[] }
  | { kind: "para"; content: string };

function parseMarkdownBlocks(raw: string): MdBlock[] {
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  const blocks: MdBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Fenced code block
    const fence = line.match(/^```([A-Za-z0-9_+-]*)\s*$/);
    if (fence) {
      const lang = fence[1] || "text";
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length && !/^```\s*$/.test(lines[i])) {
        codeLines.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) i += 1;
      blocks.push({ kind: "code", lang, content: codeLines.join("\n") });
      continue;
    }

    // Blank line
    if (!line.trim()) {
      i += 1;
      continue;
    }

    // Heading
    const heading = line.match(/^(#{1,4})\s+(.+)$/);
    if (heading) {
      blocks.push({
        kind: "heading",
        level: heading[1].length,
        content: heading[2].trim(),
      });
      i += 1;
      continue;
    }

    // Bullet list
    if (/^\s*[-*]\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*[-*]\s+/.test(lines[i])) {
        items.push(lines[i].replace(/^\s*[-*]\s+/, ""));
        i += 1;
      }
      blocks.push({ kind: "list", items });
      continue;
    }

    // Paragraph (gather consecutive plain lines)
    const paraLines: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() !== "" &&
      !/^```/.test(lines[i]) &&
      !/^#{1,4}\s+/.test(lines[i]) &&
      !/^\s*[-*]\s+/.test(lines[i])
    ) {
      paraLines.push(lines[i]);
      i += 1;
    }
    blocks.push({ kind: "para", content: paraLines.join("\n") });
  }

  return blocks;
}

function renderInline(text: string): ReactNode[] {
  const parts: ReactNode[] = [];
  const tokenRe = /(`[^`]+`|\*\*[^*]+\*\*)/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let idx = 0;

  while ((match = tokenRe.exec(text)) !== null) {
    if (match.index > lastIndex) {
      parts.push(
        <Fragment key={`t-${idx++}`}>
          {text.slice(lastIndex, match.index)}
        </Fragment>,
      );
    }
    const token = match[0];
    if (token.startsWith("`") && token.endsWith("`")) {
      parts.push(
        <code
          key={`c-${idx++}`}
          className="rounded border border-border bg-bg-elevated px-1 py-px font-mono text-[11.5px] text-fg"
        >
          {token.slice(1, -1)}
        </code>,
      );
    } else if (token.startsWith("**") && token.endsWith("**")) {
      parts.push(
        <strong key={`b-${idx++}`} className="font-semibold text-fg">
          {token.slice(2, -2)}
        </strong>,
      );
    }
    lastIndex = match.index + token.length;
  }

  if (lastIndex < text.length) {
    parts.push(<Fragment key={`t-${idx++}`}>{text.slice(lastIndex)}</Fragment>);
  }
  return parts;
}

export function SafeMarkdown({ text }: { text: string }) {
  const blocks = parseMarkdownBlocks(text);
  if (blocks.length === 0) return null;

  return (
    <div className="flex flex-col gap-2 break-words">
      {blocks.map((block, idx) => {
        if (block.kind === "code") {
          return (
            <CodeBlock
              key={idx}
              code={block.content}
              language={block.lang}
              className="my-0.5"
            />
          );
        }
        if (block.kind === "heading") {
          return (
            <div
              key={idx}
              className={cn(
                "font-semibold tracking-tight text-fg",
                block.level <= 2 ? "text-[13.5px]" : "text-[13px]",
              )}
            >
              {renderInline(block.content)}
            </div>
          );
        }
        if (block.kind === "list") {
          return (
            <ul key={idx} className="flex list-disc flex-col gap-1 pl-5">
              {block.items.map((item, j) => (
                <li key={j} className="leading-relaxed">
                  {renderInline(item)}
                </li>
              ))}
            </ul>
          );
        }
        return (
          <p key={idx} className="whitespace-pre-wrap leading-relaxed">
            {renderInline(block.content)}
          </p>
        );
      })}
    </div>
  );
}
