import { useEffect, useState } from "react";
import { Paperclip } from "@phosphor-icons/react";
import { fetchChatAttachmentBlob } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import type { ChatAttachmentRef } from "@/lib/types";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

export type AttachmentPreviewHandler = (
  src: string,
  filename: string,
  bytes: number,
) => void;

interface AttachmentSourceProps {
  attachment: ChatAttachmentRef;
  token: string | null;
  repoPath: string | null;
  onPreview?: AttachmentPreviewHandler;
}

export function AttachmentFilePill({
  filename,
  className,
}: {
  filename: string;
  className?: string;
}) {
  return (
    <Badge
      variant="neutral"
      title={filename}
      className={cn(
        "gap-1.5 rounded-full px-2.5 py-1 text-[11px] font-normal",
        className,
      )}
    >
      <Paperclip className="h-3 w-3 shrink-0" />
      <span className="max-w-[200px] truncate">{filename}</span>
    </Badge>
  );
}

/** Loads the image with the arbiter token and shows it as a data URL, which the CSP allows. */
export function AuthenticatedAttachmentImage({
  attachment,
  token,
  repoPath,
  onPreview,
}: AttachmentSourceProps) {
  const { t } = useI18n();
  const [dataUrl, setDataUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    let reader: FileReader | null = null;
    let cancelled = false;
    setDataUrl(null);
    setFailed(false);
    const url =
      attachment.url ||
      `/api/v1/chat/attachments/${encodeURIComponent(attachment.file)}`;
    fetchChatAttachmentBlob(url, token, repoPath, controller.signal)
      .then((blob) => {
        if (cancelled) return;
        const mime = (blob.type || attachment.mime_type || "").toLowerCase();
        if (!mime.startsWith("image/") || mime.includes("svg")) {
          setFailed(true);
          return;
        }
        const safeBlob =
          blob.type && blob.type.toLowerCase().startsWith("image/")
            ? blob
            : new Blob([blob], { type: mime });
        reader = new FileReader();
        reader.onload = () => {
          if (cancelled) return;
          if (
            typeof reader?.result === "string" &&
            reader.result.startsWith("data:image/")
          ) {
            setDataUrl(reader.result);
          } else {
            setFailed(true);
          }
        };
        reader.onerror = () => {
          if (!cancelled) setFailed(true);
        };
        reader.readAsDataURL(safeBlob);
      })
      .catch(() => {
        if (!cancelled && !controller.signal.aborted) {
          setFailed(true);
        }
      });
    return () => {
      cancelled = true;
      controller.abort();
      if (reader && reader.readyState === FileReader.LOADING) {
        reader.abort();
      }
    };
  }, [attachment.file, attachment.url, attachment.mime_type, token, repoPath]);

  if (failed || !dataUrl) {
    return <AttachmentFilePill filename={attachment.filename} />;
  }

  const image = (
    <img
      src={dataUrl}
      alt={attachment.filename}
      className="max-h-56 max-w-full rounded-xl border border-border object-contain"
    />
  );
  if (!onPreview) return image;

  return (
    <Button
      type="button"
      variant="ghost"
      aria-label={`${t("chat.previewAttachment")}: ${attachment.filename}`}
      onClick={() =>
        onPreview(dataUrl, attachment.filename, attachment.bytes)
      }
      className="h-auto max-w-full shrink cursor-zoom-in rounded-xl p-0 hover:bg-transparent hover:opacity-90"
    >
      {image}
    </Button>
  );
}

/** Renders an image attachment inline and any other file as a pill. */
export function AttachmentPreview(props: AttachmentSourceProps) {
  return props.attachment.is_image ? (
    <AuthenticatedAttachmentImage {...props} />
  ) : (
    <AttachmentFilePill filename={props.attachment.filename} />
  );
}
