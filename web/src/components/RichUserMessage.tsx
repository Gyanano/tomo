import { useMemo, useState, type ReactNode } from "react";
import { useI18n, type TranslateFn } from "@/lib/i18n";
import { tokenizeInline } from "@/lib/markdown";
import type { BotProfile, ChatAttachmentRef } from "@/lib/types";
import { cn } from "@/lib/utils";
import { BotAvatar } from "./BotAvatar";
import {
  AttachmentFilePill,
  AuthenticatedAttachmentImage,
} from "./AttachmentPreview";
import { MessageContent, SafeMarkdown } from "@/components/ai/message";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

type MentionBot = Pick<BotProfile, "id" | "name" | "avatar">;
type AttachmentKind = "image" | "video" | "file";

type MessagePart =
  | { kind: "text"; text: string }
  | { kind: "mention"; label: string; bot: MentionBot | null }
  | {
      kind: "att";
      type: AttachmentKind;
      label: string;
      n: number | null;
      attachment: ChatAttachmentRef | null;
    }
  | { kind: "tool"; label: string };

// Labels are stored in the sender's language, so accept every supported locale.
const KIND_BY_WORD: Record<string, AttachmentKind> = {
  image: "image",
  imagen: "image",
  bild: "image",
  图片: "image",
  圖片: "image",
  画像: "image",
  이미지: "image",
  video: "video",
  vídeo: "video",
  vidéo: "video",
  视频: "video",
  影片: "video",
  動画: "video",
  동영상: "video",
  file: "file",
  datei: "file",
  archivo: "file",
  fichier: "file",
  文件: "file",
  檔案: "file",
  ファイル: "file",
  파일: "file",
};

const TOKEN_SOURCE = "\\[\\[tomo-(?<tok>mention|att|skill|mcp):(?<id>[^\\]]+)\\]\\]";
const NUMBERED_SOURCE = `\\[(?<word>${Object.keys(KIND_BY_WORD).join("|")})\\s*#(?<num>\\d{1,3})\\]`;
const NUMBERED_RE = new RegExp(NUMBERED_SOURCE, "gi");
const WORD_CHAR_RE = /[\p{L}\p{N}_-]/u;

const PILL_CLASS =
  "mx-0.5 inline-flex max-w-full select-none items-center gap-1 rounded-full border px-2 py-0.5 align-middle text-xs font-medium leading-tight";
const PILL_TONE = {
  mention: "border-border-strong bg-bg-elevated text-fg",
  image: "border-status-info/40 bg-status-info-soft text-fg",
  video: "border-status-warn/40 bg-status-warn-soft text-fg",
  file: "border-border-strong bg-bg-elevated text-fg-muted",
  tool: "border-accent/40 bg-accent-soft text-fg",
} as const;

function escapeRegExp(raw: string): string {
  return raw.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Removes the attachment notes that the kernel appends to a prompt for the model. */
export function stripAttachmentMarkers(text: string): string {
  let out = text.replace(/\r\n?/g, "\n");

  const open = /(?:^|\n)[ \t]*\[Attached Files\][ \t]*\n(?=- )/.exec(out);
  if (open) {
    // File excerpts can contain anything, so cut to the last closing marker.
    const closeTag = "[/Attached Files]";
    const close = out.lastIndexOf(closeTag);
    const end = close > open.index ? close + closeTag.length : out.length;
    out = `${out.slice(0, open.index)}\n${out.slice(end)}`;
  }

  return out
    .replace(
      /(?:^|\n)[ \t]*\[Attached File References - read on demand\][ \t]*(?:\n- [^\n]*)*/g,
      "",
    )
    .replace(/[ \t]*\[Attachments omitted from public metadata\]/g, "")
    .replace(/[ \t]*\[Attachments: [^\n]*\][ \t]*$/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function attachmentKind(att: ChatAttachmentRef): AttachmentKind {
  if (att.is_image) return "image";
  return att.mime_type.startsWith("video/") ? "video" : "file";
}

/**
 * Maps `[Image #N]` numbers to attachments. Numbers can have gaps when the sender removed an
 * upload, so match by rank when every attachment of that kind is referenced.
 */
function buildNumberedLookup(
  text: string,
  attachments: ChatAttachmentRef[],
): (kind: AttachmentKind, n: number) => ChatAttachmentRef | null {
  const used: Record<AttachmentKind, Set<number>> = {
    image: new Set(),
    video: new Set(),
    file: new Set(),
  };
  for (const m of text.matchAll(NUMBERED_RE)) {
    const kind = KIND_BY_WORD[(m.groups?.word ?? "").toLowerCase()];
    if (kind) used[kind].add(Number(m.groups?.num));
  }
  return (kind, n) => {
    const pool = attachments.filter((a) => attachmentKind(a) === kind);
    const ranked = [...used[kind]].sort((a, b) => a - b);
    const idx = ranked.length === pool.length ? ranked.indexOf(n) : n - 1;
    return pool[idx] ?? null;
  };
}

function createPartParser(
  text: string,
  attachments: ChatAttachmentRef[],
  bots: readonly MentionBot[],
  t: TranslateFn,
): (chunk: string) => MessagePart[] {
  const lookup = buildNumberedLookup(text, attachments);
  const byMention = new Map<string, MentionBot>();
  for (const bot of bots) {
    byMention.set(bot.id, bot);
  }
  for (const bot of bots) {
    if (bot.name.trim()) byMention.set(bot.name.trim(), bot);
  }
  const byFilename = new Map(attachments.map((a) => [a.filename, a]));

  // Longest first, so `@Ann Lee` wins over `@Ann`.
  const alternation = (values: Iterable<string>) =>
    [...values]
      .sort((a, b) => b.length - a.length)
      .map(escapeRegExp)
      .join("|");
  const sources = [TOKEN_SOURCE, NUMBERED_SOURCE];
  if (byFilename.size > 0) {
    sources.push(`\\[(?<fname>${alternation(byFilename.keys())})\\]`);
  }
  if (byMention.size > 0) {
    sources.push(
      `@(?<mention>${alternation(byMention.keys())})(?![\\p{L}\\p{N}_-])`,
    );
  }
  const source = sources.join("|");

  const attachmentPart = (
    type: AttachmentKind,
    attachment: ChatAttachmentRef | null,
    n: number | null,
    fallback: string,
  ): MessagePart => ({
    kind: "att",
    type,
    n,
    attachment,
    label:
      type === "image" && n !== null
        ? t("chat.inlineImageLabel", { n })
        : type === "video" && n !== null
          ? t("chat.inlineVideoLabel", { n })
          : (attachment?.filename ?? fallback),
  });

  return (chunk) => {
    const re = new RegExp(source, "giu");
    const parts: MessagePart[] = [];
    let last = 0;
    let m: RegExpExecArray | null;
    while ((m = re.exec(chunk)) !== null) {
      const g = m.groups ?? {};
      let part: MessagePart | null = null;
      if (g.tok) {
        const id = g.id ?? "";
        if (g.tok === "mention") {
          const bot = bots.find((b) => b.id === id) ?? null;
          part = { kind: "mention", label: bot?.name ?? id, bot };
        } else if (g.tok === "att") {
          const att = attachments.find((a) => a.id === id) ?? null;
          const type = att ? attachmentKind(att) : "file";
          const rank = att
            ? attachments
                .filter((a) => attachmentKind(a) === type)
                .indexOf(att) + 1
            : null;
          part = attachmentPart(type, att, rank, id.slice(0, 8));
        } else {
          part = { kind: "tool", label: `/${id}` };
        }
      } else if (g.word) {
        const type = KIND_BY_WORD[g.word.toLowerCase()] ?? "file";
        const n = Number(g.num);
        part = attachmentPart(type, lookup(type, n), n, m[0].slice(1, -1));
      } else if (g.fname) {
        const att = byFilename.get(g.fname);
        if (att) part = attachmentPart(attachmentKind(att), att, null, g.fname);
      } else if (g.mention) {
        const before = Array.from(chunk.slice(0, m.index)).pop();
        const bot = byMention.get(g.mention);
        if (bot && !(before && WORD_CHAR_RE.test(before))) {
          part = { kind: "mention", label: bot.name, bot };
        }
      }
      if (!part) {
        re.lastIndex = m.index + 1;
        continue;
      }
      if (m.index > last) {
        parts.push({ kind: "text", text: chunk.slice(last, m.index) });
      }
      parts.push(part);
      last = m.index + m[0].length;
    }
    if (last < chunk.length) {
      parts.push({ kind: "text", text: chunk.slice(last) });
    }
    return parts;
  };
}

/** Splits on blank lines, but keeps each fenced code block in one piece. */
function splitParagraphs(text: string): string[] {
  const out: string[] = [];
  let current: string[] = [];
  let fence: string | null = null;
  for (const line of text.split("\n")) {
    const ticks = line.match(/^\s*(`{3,})/)?.[1];
    if (ticks && fence === null) {
      fence = ticks;
    } else if (ticks && fence !== null && ticks.length >= fence.length) {
      fence = null;
    } else if (fence === null && !line.trim()) {
      if (current.length > 0) out.push(current.join("\n"));
      current = [];
      continue;
    }
    current.push(line);
  }
  if (current.length > 0) out.push(current.join("\n"));
  return out;
}

export interface RichUserMessageProps {
  text: string;
  attachments?: ChatAttachmentRef[];
  token?: string | null;
  repoPath?: string | null;
  bots?: readonly MentionBot[];
  className?: string;
}

export function RichUserMessage({
  text,
  attachments,
  token = null,
  repoPath = null,
  bots,
  className,
}: RichUserMessageProps) {
  const { t } = useI18n();
  const [preview, setPreview] = useState<{
    attachment: ChatAttachmentRef;
    src: string | null;
  } | null>(null);

  const body = useMemo(() => stripAttachmentMarkers(text), [text]);

  const content = useMemo<ReactNode[]>(() => {
    const parse = createPartParser(body, attachments ?? [], bots ?? [], t);

    const renderPart = (part: MessagePart, key: string): ReactNode => {
      if (part.kind === "text") return part.text;
      if (part.kind === "mention") {
        return (
          <Badge key={key} className={cn(PILL_CLASS, PILL_TONE.mention)}>
            {part.bot && (
              <BotAvatar
                avatar={part.bot.avatar}
                size={14}
                label={part.bot.name}
                className="rounded"
              />
            )}
            <span className="max-w-[180px] truncate">@{part.label}</span>
          </Badge>
        );
      }
      if (part.kind === "tool") {
        return (
          <Badge key={key} className={cn(PILL_CLASS, PILL_TONE.tool)}>
            <span className="max-w-[180px] truncate">{part.label}</span>
          </Badge>
        );
      }
      const { attachment } = part;
      const pillClass = cn(PILL_CLASS, PILL_TONE[part.type]);
      const label = (
        <span className="max-w-[180px] truncate">{part.label}</span>
      );
      if (part.type === "image" && attachment) {
        return (
          <Button
            key={key}
            type="button"
            variant="ghost"
            title={attachment.filename}
            aria-label={`${t("chat.previewAttachment")}: ${part.label}`}
            onClick={() => setPreview({ attachment, src: null })}
            className={cn(
              pillClass,
              "h-auto cursor-pointer hover:border-ring/70 hover:bg-status-info-soft",
            )}
          >
            {label}
          </Button>
        );
      }
      return (
        <Badge key={key} title={attachment?.filename} className={pillClass}>
          {label}
        </Badge>
      );
    };

    const out: ReactNode[] = [];
    let plain: string[] = [];
    const flushPlain = () => {
      if (plain.length === 0) return;
      out.push(<SafeMarkdown key={`md-${out.length}`} text={plain.join("\n\n")} />);
      plain = [];
    };

    for (const chunk of splitParagraphs(body)) {
      const inline = tokenizeInline(chunk).map((tok) =>
        tok.kind === "text"
          ? { tok, parts: parse(tok.text) }
          : { tok, parts: null },
      );
      const hasPill =
        !/^\s*`{3,}/m.test(chunk) &&
        inline.some(({ parts }) => parts?.some((p) => p.kind !== "text"));
      // Paragraphs without a pill keep full markdown rendering.
      if (!hasPill) {
        plain.push(chunk);
        continue;
      }
      flushPlain();
      out.push(
        <p
          key={`rich-${out.length}`}
          className="whitespace-pre-wrap leading-relaxed"
        >
          {inline.map(({ tok, parts }, i) => {
            if (parts) {
              return parts.map((part, j) => renderPart(part, `${i}-${j}`));
            }
            if (tok.kind === "code") {
              return (
                <code
                  key={i}
                  className="rounded border border-border bg-bg-elevated px-1 py-px font-mono text-[11.5px]"
                >
                  {tok.text}
                </code>
              );
            }
            if (tok.kind === "strong") {
              return <strong key={i}>{tok.text}</strong>;
            }
            if (tok.kind === "em") return <em key={i}>{tok.text}</em>;
            return `${tok.text} (${tok.url})`;
          })}
        </p>,
      );
    }
    flushPlain();
    return out;
  }, [body, attachments, bots, t]);

  const hasAttachments = Boolean(attachments && attachments.length > 0);
  if (content.length === 0 && !hasAttachments) return null;

  return (
    <div
      className={cn(
        "flex min-w-0 max-w-[85%] flex-col items-end gap-2",
        className,
      )}
    >
      {content.length > 0 && (
        <MessageContent from="user" className="max-w-full">
          <div className="flex min-w-0 flex-col gap-2">{content}</div>
        </MessageContent>
      )}

      {hasAttachments && (
        <div
          data-testid="user-message-attachments"
          aria-label={t("thread.attachments")}
          role="group"
          className="flex max-w-full flex-wrap items-center justify-end gap-2 [&_img]:max-h-20 [&_img]:max-w-[160px] [&_img]:rounded-lg"
        >
          {attachments?.map((att) =>
            att.is_image ? (
              <AuthenticatedAttachmentImage
                key={att.id}
                attachment={att}
                token={token}
                repoPath={repoPath}
                onPreview={(src) => setPreview({ attachment: att, src })}
              />
            ) : (
              <AttachmentFilePill key={att.id} filename={att.filename} />
            ),
          )}
        </div>
      )}

      <Dialog
        open={preview !== null}
        onOpenChange={(open) => {
          if (!open) setPreview(null);
        }}
      >
        <DialogContent className="max-w-3xl">
          <DialogHeader>
            <DialogTitle>{t("chat.attachmentPreviewTitle")}</DialogTitle>
            <DialogDescription className="truncate font-mono text-[11px]">
              {preview?.attachment.filename}
            </DialogDescription>
          </DialogHeader>
          {preview && (
            <div className="p-4">
              <div className="flex min-h-24 items-center justify-center overflow-hidden rounded-lg border border-border bg-bg-base p-2 [&_img]:max-h-[60vh] [&_img]:rounded [&_img]:border-0">
                {preview.src ? (
                  <img
                    src={preview.src}
                    alt={preview.attachment.filename}
                    className="max-w-full object-contain"
                  />
                ) : (
                  <AuthenticatedAttachmentImage
                    attachment={preview.attachment}
                    token={token}
                    repoPath={repoPath}
                  />
                )}
              </div>
            </div>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
