import { Separator } from "@/components/ui/separator";
import { Badge } from "@/components/ui/badge";
import { Fragment, useMemo, useState, type ReactNode } from "react";
import { CaretLeft, CaretRight, Check, Copy } from "@phosphor-icons/react";
import { useI18n } from "@/lib/i18n";
import {
  parseMarkdownBlocks,
  tokenizeInline,
  type MdBlock,
} from "@/lib/markdown";
import { cn, copyText } from "@/lib/utils";
import { BotAvatar } from "@/components/BotAvatar";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { CodeBlock } from "./code-block";

export { stripMarkdown } from "@/lib/markdown";

/** The path in a `file:` address. Before the letter of a Windows drive stands a slash. */
function pathOf(url: string): string {
  const path = url.replace(/^file:\/\//, "").replace(/^\/(?=[A-Za-z]:)/, "");
  try {
    return decodeURIComponent(path);
  } catch {
    return path;
  }
}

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
        "mt-1.5 flex items-center gap-1 opacity-0 transition-opacity group-hover/msg:opacity-100 focus-within:opacity-100 has-[[aria-pressed=true]]:opacity-100",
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

function renderInline(text: string): ReactNode[] {
  return tokenizeInline(text).map((tok, idx) => {
    switch (tok.kind) {
      case "code":
        return (
          <code
            key={idx}
            className="rounded border border-border bg-bg-elevated px-1 py-px font-mono text-[11.5px] text-fg"
          >
            {tok.text}
          </code>
        );
      case "strong":
        return (
          <strong key={idx} className="font-semibold text-fg">
            {renderInline(tok.text)}
          </strong>
        );
      case "em":
        return <em key={idx}>{renderInline(tok.text)}</em>;
      case "link":
        // Some engines link every file they name. The name is enough; its path shows on hover.
        if (tok.url.startsWith("file:") && tok.text !== tok.url) {
          return (
            <code
              key={idx}
              title={pathOf(tok.url)}
              className="rounded border border-border bg-bg-elevated px-1 py-0.5 font-mono text-[0.85em] text-fg"
            >
              {tok.text.replace(/^`|`$/g, "")}
            </code>
          );
        }
        // Shown as text plus URL: a real anchor would navigate the desktop webview away.
        return (
          <Fragment key={idx}>
            {tok.text === tok.url ? null : <>{renderInline(tok.text)} </>}
            <span className="select-all break-all font-mono text-[11.5px] text-fg-muted">
              {tok.text === tok.url ? tok.url : `(${tok.url})`}
            </span>
          </Fragment>
        );
      default:
        return <Fragment key={idx}>{tok.text}</Fragment>;
    }
  });
}

function MarkdownBlocks({ blocks }: { blocks: MdBlock[] }) {
  return (
    <div className="flex min-w-0 flex-col gap-2 break-words">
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
          const items = block.items.map((item, j) => (
            <li key={j} className="whitespace-pre-wrap leading-relaxed">
              {renderInline(item)}
            </li>
          ));
          return block.ordered ? (
            <ol
              key={idx}
              start={block.start}
              className="flex list-decimal flex-col gap-1 pl-6"
            >
              {items}
            </ol>
          ) : (
            <ul key={idx} className="flex list-disc flex-col gap-1 pl-5">
              {items}
            </ul>
          );
        }
        if (block.kind === "quote") {
          return (
            <blockquote
              key={idx}
              className="border-l-2 border-border-strong pl-3 text-fg-muted"
            >
              <MarkdownBlocks blocks={block.blocks} />
            </blockquote>
          );
        }
        if (block.kind === "table") {
          const alignClass = (a: "left" | "center" | "right" | null) =>
            a === "center"
              ? "text-center"
              : a === "right"
                ? "text-right"
                : "text-left";
          return (
            <div
              key={idx}
              className="my-0.5 overflow-hidden rounded-md border border-border bg-bg-base/40"
            >
              <Table>
                <TableHeader>
                  <TableRow className="hover:bg-transparent">
                    {block.headers.map((cell, ci) => (
                      <TableHead
                        key={ci}
                        className={cn(
                          "whitespace-nowrap",
                          alignClass(block.alignments[ci] ?? null),
                        )}
                      >
                        {cell ? renderInline(cell) : null}
                      </TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                {block.rows.length > 0 && (
                  <TableBody>
                    {block.rows.map((row, ri) => (
                      <TableRow key={ri}>
                        {row.map((cell, ci) => (
                          <TableCell
                            key={ci}
                            className={cn(
                              "min-w-[80px] max-w-[360px] break-words",
                              alignClass(block.alignments[ci] ?? null),
                            )}
                          >
                            {cell ? renderInline(cell) : null}
                          </TableCell>
                        ))}
                      </TableRow>
                    ))}
                  </TableBody>
                )}
              </Table>
            </div>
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

export function SafeMarkdown({ text }: { text: string }) {
  const blocks = useMemo(() => parseMarkdownBlocks(text), [text]);
  if (blocks.length === 0) return null;
  return <MarkdownBlocks blocks={blocks} />;
}
